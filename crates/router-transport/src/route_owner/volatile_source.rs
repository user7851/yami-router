//! Bounded local consumption of the owner's one explicitly configured source.

use std::{
    collections::{BTreeMap, BTreeSet},
    future::poll_fn,
    sync::{Arc, Mutex, MutexGuard},
    task::{Poll, Waker},
};

use router_core::{AdmittedGeneration, CauseCategory, PayloadRole};
use startup_config::{
    ConfigGenerationId, EffectiveRoute, PinnedModuleGeneration, ValidatedSnapshot,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::{
    SourceEventLimits, SourceEventReceiver,
    session_registry::{SessionRegistration, SessionRegistryError as Error},
    source_events::SourceEventConfig,
    wire,
};

use super::source_routing::SourceRouteOrdering;

/// Local startup opt-in. This policy cannot be changed after owner creation.
pub struct VolatileSourceOptions {
    pub module_id: String,
    pub allowed_operations: BTreeSet<String>,
    pub limits: SourceEventLimits,
}

pub(super) struct VolatileSource {
    pub(super) config_generation: ConfigGenerationId,
    pub(super) config: Arc<SourceEventConfig>,
    slot: Arc<Semaphore>,
    current: Mutex<Current>,
    routes: Option<Vec<(Arc<EffectiveRoute>, SourceRouteOrdering)>>,
}

#[derive(Default)]
struct Current {
    closed: bool,
    gate: Option<Arc<SourceGate>>,
}

impl VolatileSource {
    pub(super) fn new(
        snapshot: &ValidatedSnapshot,
        config_generation: ConfigGenerationId,
        options: VolatileSourceOptions,
        route_rules: Option<BTreeMap<String, SourceRouteOrdering>>,
    ) -> Result<Self, Error> {
        if snapshot.module(&options.module_id).is_none() {
            return Err(Error::UnknownModule);
        }
        if options.allowed_operations.is_empty() || options.limits.validate().is_err() {
            return Err(Error::InvalidSourcePolicy);
        }
        let routes = route_rules
            .map(|rules| {
                if rules.is_empty() {
                    return Err(Error::InvalidSourcePolicy);
                }
                rules
                    .into_iter()
                    .map(|(id, ordering)| {
                        let route = snapshot.route(&id).ok_or(Error::InvalidSourcePolicy)?;
                        if route.definition.source_module != options.module_id
                            || !options
                                .allowed_operations
                                .contains(&route.definition.source_operation)
                        {
                            return Err(Error::InvalidSourcePolicy);
                        }
                        Ok((Arc::new(route.clone()), ordering))
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .transpose()?;
        Ok(Self {
            config_generation,
            config: Arc::new(SourceEventConfig {
                module_id: options.module_id.into(),
                allowed_operations: options.allowed_operations,
                limits: options.limits,
            }),
            slot: Arc::new(Semaphore::new(1)),
            current: Mutex::default(),
            routes,
        })
    }

    pub(super) fn reserve(&self, max_frame_bytes: usize) -> Result<Arc<SourceGate>, Error> {
        // Account for FIFO, retention, and one max-frame delivery. Count bounds
        // are supplied by those two structures and the single issued guard.
        let limits = &self.config.limits;
        limits
            .queue_bytes
            .checked_add(limits.dedup_bytes)
            .and_then(|bytes| bytes.checked_add(max_frame_bytes))
            .ok_or(Error::InvalidSourcePolicy)?;
        limits
            .queue_count
            .checked_add(limits.dedup_count)
            .and_then(|count| count.checked_add(1))
            .ok_or(Error::InvalidSourcePolicy)?;
        let mut current = self.current.lock().expect("source owner lock poisoned");
        if current.closed {
            return Err(Error::NotReady);
        }
        let permit = self
            .slot
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::AtCapacity)?;
        let gate = Arc::new(SourceGate {
            retired: tokio::sync::Notify::new(),
            state: Mutex::new(GateState {
                reservation: Some(Arc::new(permit)),
                routes: self.routes.as_ref().map(|routes| {
                    routes
                        .iter()
                        .map(|(route, ordering)| SourceRoute {
                            route: route.clone(),
                            sequence: (*ordering == SourceRouteOrdering::Ordered)
                                .then_some(Sequence::Baseline),
                        })
                        .collect()
                }),
                ..GateState::default()
            }),
        });
        current.gate = Some(gate.clone());
        Ok(gate)
    }

    pub(super) fn owns(&self, gate: &Arc<SourceGate>) -> bool {
        let current = self.current.lock().expect("source owner lock poisoned");
        !current.closed
            && current
                .gate
                .as_ref()
                .is_some_and(|own| Arc::ptr_eq(own, gate))
    }

    pub(super) fn stop(&self) {
        let gate = {
            let mut current = self.current.lock().expect("source owner lock poisoned");
            current.closed = true;
            current.gate.take()
        };
        if let Some(gate) = gate {
            gate.stop();
        }
    }

    pub(super) fn take_events(&self, routed: bool) -> Option<VolatileSourceEvents> {
        if routed != self.routes.is_some() {
            return None;
        }
        let gate = self
            .current
            .lock()
            .expect("source owner lock poisoned")
            .gate
            .clone()?;
        {
            let mut state = gate.lock();
            state.provenance.as_ref()?;
            if state.reader_taken {
                return None;
            }
            state.reader_taken = true;
        }
        Some(VolatileSourceEvents { gate })
    }

    pub(super) fn routes(&self) -> impl Iterator<Item = &EffectiveRoute> {
        self.routes
            .iter()
            .flatten()
            .map(|(route, _)| route.as_ref())
    }

    #[cfg(test)]
    pub(super) fn is_fifo_empty(&self) -> bool {
        self.current
            .lock()
            .expect("source owner lock poisoned")
            .gate
            .as_ref()
            .expect("test source gate")
            .lock()
            .receiver
            .as_ref()
            .expect("test source receiver")
            .is_empty()
    }
}

/// The FIFO and all provenance are scoped to this exact connection. Holding
/// the lock serializes admission (including dedup), dequeue, and retirement.
pub(crate) struct SourceGate {
    state: Mutex<GateState>,
    retired: tokio::sync::Notify,
}

#[derive(Default)]
pub(crate) struct GateState {
    reservation: Option<Arc<OwnedSemaphorePermit>>,
    receiver: Option<SourceEventReceiver>,
    provenance: Option<Arc<Provenance>>,
    reader_taken: bool,
    issued: bool,
    waiter: Option<Waker>,
    routes: Option<Vec<SourceRoute>>,
}

impl GateState {
    pub(crate) fn admits(&self, generation: &AdmittedGeneration) -> bool {
        self.provenance
            .as_ref()
            .is_some_and(|pin| generation.same_admission(pin.generation.admitted()))
    }
}

impl SourceGate {
    pub(super) async fn retired(&self) {
        let retired = self.retired.notified();
        if self.lock().provenance.is_some() {
            retired.await;
        }
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, GateState> {
        self.state.lock().expect("source gate lock poisoned")
    }

    pub(crate) fn install(
        &self,
        receiver: SourceEventReceiver,
    ) -> Option<Arc<OwnedSemaphorePermit>> {
        let mut state = self.lock();
        let reservation = state.reservation.clone()?;
        state.receiver = Some(receiver);
        Some(reservation)
    }

    pub(crate) fn activate(
        &self,
        config: &SourceEventConfig,
        registration: SessionRegistration,
        generation: PinnedModuleGeneration,
    ) -> Result<(), Error> {
        let admission = generation.admitted();
        for operation in &config.allowed_operations {
            if admission.operation(operation).is_none()
                || admission
                    .schemas()
                    .schema_identity(operation, PayloadRole::Event)
                    .is_none()
            {
                return Err(Error::InvalidSourcePolicy);
            }
        }
        let mut state = self.lock();
        if state.receiver.is_none() {
            return Err(Error::NotReady);
        }
        if state
            .routes
            .iter()
            .flatten()
            .any(|route| route.sequence.is_some())
            && !admission.ordered_source_negotiated()
        {
            return Err(Error::InvalidSourcePolicy);
        }
        if state.provenance.is_none() {
            state.provenance = Some(Arc::new(Provenance {
                registration,
                generation,
            }));
        }
        Ok(())
    }

    pub(crate) fn stop(&self) {
        let (receiver, waiter, reservation) = {
            let mut state = self.lock();
            state.provenance = None;
            (
                state.receiver.take(),
                state.waiter.take(),
                state.reservation.take(),
            )
        };
        drop(receiver);
        drop(reservation);
        self.retired.notify_waiters();
        if let Some(waiter) = waiter {
            waiter.wake();
        }
    }
}

struct Provenance {
    registration: SessionRegistration,
    generation: PinnedModuleGeneration,
}

struct SourceRoute {
    route: Arc<EffectiveRoute>,
    sequence: Option<Sequence>,
}

enum Sequence {
    Baseline,
    Last(u64),
    Stopped,
}

impl SourceRoute {
    fn process(&mut self, event: &wire::SourceEvent) -> Option<OrderedSourceRouteOutcome> {
        if self.route.definition.source_operation != event.operation_id {
            return None;
        }
        let in_order = match self.sequence {
            None => true,
            Some(Sequence::Baseline) => event.source_sequence.is_some(),
            Some(Sequence::Last(last)) => last
                .checked_add(1)
                .is_some_and(|next| event.source_sequence == Some(next)),
            Some(Sequence::Stopped) => return None,
        };
        if self.sequence.is_some() {
            self.sequence = Some(if in_order {
                Sequence::Last(event.source_sequence.expect("ordered event has a sequence"))
            } else {
                Sequence::Stopped
            });
        }
        Some(OrderedSourceRouteOutcome {
            route: self.route.clone(),
            cause: (!in_order).then_some(CauseCategory::EventGap),
        })
    }
}

/// Local processing result for one pinned route, correlated by its enclosing event.
pub struct OrderedSourceRouteOutcome {
    route: Arc<EffectiveRoute>,
    cause: Option<CauseCategory>,
}

impl OrderedSourceRouteOutcome {
    pub fn route(&self) -> &EffectiveRoute {
        &self.route
    }

    /// `None` means deliver to the local consumer; `EventGap` stops this route.
    pub fn cause(&self) -> Option<CauseCategory> {
        self.cause
    }
}

pub struct OrderedSourceEvents(pub(super) VolatileSourceEvents);

impl OrderedSourceEvents {
    /// Read the next delivery or processing gap. A stopped route produces no
    /// further outcomes on this admission. Acceptance ACKs are independent.
    pub async fn recv(&mut self) -> Option<OrderedSourceEvent> {
        self.0.recv().await.map(OrderedSourceEvent)
    }
}

pub struct OrderedSourceEvent(VolatileSourceEvent);

impl OrderedSourceEvent {
    pub fn event(&self) -> &wire::SourceEvent {
        self.0.event()
    }

    pub fn registration(&self) -> &SessionRegistration {
        self.0.registration()
    }

    pub fn generation(&self) -> &PinnedModuleGeneration {
        self.0.generation()
    }

    pub fn outcomes(&self) -> &[OrderedSourceRouteOutcome] {
        &self.0.outcomes
    }
}

/// A single local reader tied to one exact registration. Dropping it ends
/// acceptance for that attachment. It never follows a replacement stream.
pub struct VolatileSourceEvents {
    gate: Arc<SourceGate>,
}

impl VolatileSourceEvents {
    /// Wait for the next event in acceptance order. If an item is already
    /// issued, wait for its guard to be dropped or for the source to retire.
    pub async fn recv(&mut self) -> Option<VolatileSourceEvent> {
        poll_fn(|cx| {
            let mut state = self.gate.lock();
            let Some(provenance) = state.provenance.clone() else {
                return Poll::Ready(None);
            };
            state.waiter = Some(cx.waker().clone());
            if state.issued {
                return Poll::Pending;
            }
            let receiver = state.receiver.as_mut().expect("active source receiver");
            let event = match receiver.poll_recv(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => {
                    state.waiter = None;
                    return Poll::Ready(None);
                }
                Poll::Ready(Some(event)) => event.event,
            };
            let mut outcomes = Vec::new();
            if let Some(routes) = &mut state.routes {
                outcomes.extend(routes.iter_mut().filter_map(|route| route.process(&event)));
                if outcomes.is_empty() {
                    // No extra buffering. Yield the gate before polling again.
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
            }
            state.waiter = None;
            state.issued = true;
            Poll::Ready(Some(VolatileSourceEvent {
                event: Some(event),
                outcomes,
                provenance,
                gate: self.gate.clone(),
                _reservation: state
                    .reservation
                    .clone()
                    .expect("active source reservation"),
            }))
        })
        .await
    }
}

impl Drop for VolatileSourceEvents {
    fn drop(&mut self) {
        self.gate.stop();
    }
}

/// An issued event occupies the source's delivery slot until dropped, even
/// after close. Copies explicitly made by the trusted reader are its own budget.
pub struct VolatileSourceEvent {
    event: Option<wire::SourceEvent>,
    outcomes: Vec<OrderedSourceRouteOutcome>,
    provenance: Arc<Provenance>,
    gate: Arc<SourceGate>,
    _reservation: Arc<OwnedSemaphorePermit>,
}

impl VolatileSourceEvent {
    pub(super) fn gate(&self) -> &SourceGate {
        &self.gate
    }

    pub(super) fn route_outcomes(&self) -> &[OrderedSourceRouteOutcome] {
        &self.outcomes
    }

    pub fn event(&self) -> &wire::SourceEvent {
        self.event.as_ref().expect("issued source event")
    }

    pub fn registration(&self) -> &SessionRegistration {
        &self.provenance.registration
    }

    pub fn generation(&self) -> &PinnedModuleGeneration {
        &self.provenance.generation
    }
}

impl Drop for VolatileSourceEvent {
    fn drop(&mut self) {
        drop(self.event.take());
        let waiter = {
            let mut state = self.gate.lock();
            state.issued = false;
            state.waiter.take()
        };
        if let Some(waiter) = waiter {
            waiter.wake();
        }
    }
}
