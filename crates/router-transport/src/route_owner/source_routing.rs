//! Dispatch of owner-admitted source events, independent of invocation scopes.

use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
    },
};

use router_core::{
    CauseCategory as Cause, ConnectRuntime, EventId, ExecutionKnowledge, InvocationId,
    InvocationTiming, JsonPayload, OutcomeKind, PayloadDigest, PayloadRole,
};
use startup_config::{ConfigGenerationId, PinnedRouteExecution, ServingStartup};
use tokio::{sync::mpsc, task::JoinHandle, time::Instant};

use crate::{
    ConfiguredInvocationGate, ConnectSender, InvocationRequest, TransportError,
    route_dispatch::terminal_or_closed, session_registry::SessionRegistryError, wire,
};

use super::{
    State, VolatileSourceOptions,
    volatile_source::{GateState, VolatileSource, VolatileSourceEvent, VolatileSourceEvents},
};

/// The typed rule selects a route in the startup snapshot. Both modes use
/// `volatile-accepted-1`; ordering affects only processing after acceptance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceRouteOrdering {
    /// Process admitted events in FIFO order; sequence is ignored.
    AcceptanceOrder,
    /// Require ordered-source v1.0 on the source. The first sequence sets the
    /// baseline; a missing or nonconsecutive sequence permanently stops this
    /// route for that source registration, without buffering or reordering.
    Ordered,
}

pub struct SourceRoutingOptions {
    pub source: VolatileSourceOptions,
    /// Select only these snapshot routes, keyed by route ID. The source
    /// module/operation must match the source policy. The router passes the
    /// JSON bytes unchanged and validates them using the target input schema.
    pub routes: BTreeMap<String, SourceRouteOrdering>,
    /// Maximum local reports buffered independently of source acceptance.
    pub report_capacity: usize,
}

/// A local processing outcome. Payload and peer-provided causal IDs are not retained.
#[derive(Debug)]
pub struct SourceRouteReport {
    pub event_id: EventId,
    pub route_id: String,
    pub source_registration: super::SessionRegistration,
    pub config_generation: ConfigGenerationId,
    pub invocation_id: Option<InvocationId>,
    pub outcome: OutcomeKind,
    pub cause: Option<Cause>,
    pub execution: ExecutionKnowledge,
}

pub struct SourceRouteReports {
    receiver: mpsc::Receiver<SourceRouteReport>,
    dropped: Arc<AtomicU64>,
}

impl SourceRouteReports {
    pub async fn recv(&mut self) -> Option<SourceRouteReport> {
        self.receiver.recv().await
    }

    /// Reports are best effort. A full report queue drops the newest report.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

pub(super) struct SourceRouting {
    reports: mpsc::Sender<SourceRouteReport>,
    dropped: Arc<AtomicU64>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl SourceRouting {
    pub(super) fn new(capacity: usize) -> Result<(Self, SourceRouteReports), SessionRegistryError> {
        if !(1..=tokio::sync::Semaphore::MAX_PERMITS).contains(&capacity) {
            return Err(SessionRegistryError::InvalidSourcePolicy);
        }
        let (reports, receiver) = mpsc::channel(capacity);
        let dropped = Arc::new(AtomicU64::new(0));
        Ok((
            Self {
                reports,
                dropped: dropped.clone(),
                task: Mutex::new(None),
            },
            SourceRouteReports { receiver, dropped },
        ))
    }

    pub(super) fn start(
        &self,
        state: Arc<State>,
        startup: ServingStartup,
        events: VolatileSourceEvents,
    ) {
        let mut task = self
            .task
            .lock()
            .expect("source dispatch task lock poisoned");
        // A new FIFO reservation implies the old reader has no issued event.
        if let Some(previous) = task.take() {
            previous.abort();
        }
        *task = Some(tokio::spawn(run(
            state,
            startup,
            events,
            self.reports.clone(),
            self.dropped.clone(),
        )));
    }

    pub(super) async fn join(&mut self) {
        if let Some(task) = self
            .task
            .get_mut()
            .expect("source dispatch task lock poisoned")
            .as_mut()
        {
            let _ = task.await;
        }
        self.task
            .get_mut()
            .expect("source dispatch task lock poisoned")
            .take();
    }
}

impl Drop for SourceRouting {
    fn drop(&mut self) {
        if let Some(task) = self
            .task
            .get_mut()
            .expect("source dispatch task lock poisoned")
            .take()
        {
            task.abort();
        }
    }
}

pub(super) fn validate_targets(
    source: &VolatileSource,
    startup: &ServingStartup,
) -> Result<(), SessionRegistryError> {
    let execution =
        startup.pin_invocation(InvocationId::new("source-route-preflight").expect("valid ID"));
    for route in source.routes() {
        let pin = execution
            .pin_route(&route.definition.id)
            .map_err(|_| SessionRegistryError::InvalidSourcePolicy)?;
        if !pin
            .operation_metadata()
            .is_some_and(|metadata| matches!(metadata.output_mode.as_str(), "unary" | "events"))
        {
            return Err(SessionRegistryError::InvalidSourcePolicy);
        }
    }
    Ok(())
}

async fn run(
    state: Arc<State>,
    startup: ServingStartup,
    mut events: VolatileSourceEvents,
    reports: mpsc::Sender<SourceRouteReport>,
    dropped: Arc<AtomicU64>,
) {
    // One issued frame, no staging channel, and one target attempt at a time.
    while let Some(event) = events.recv().await {
        for route in event.route_outcomes() {
            let route_id = &route.route().definition.id;
            let mut report = SourceRouteReport {
                event_id: EventId::new(
                    &event
                        .event()
                        .event_id
                        .as_ref()
                        .expect("admitted event ID")
                        .value,
                )
                .expect("valid admitted event ID"),
                route_id: route_id.clone(),
                source_registration: event.registration().clone(),
                config_generation: event.generation().config_generation_id().clone(),
                invocation_id: None,
                outcome: OutcomeKind::Failed,
                cause: route.cause(),
                execution: ExecutionKnowledge::NotStarted,
            };
            if report.cause.is_none() {
                if let Err(cause) = dispatch(&state, &startup, &event, &mut report).await {
                    report.cause = Some(cause);
                }
            }
            if reports.try_send(report).is_err() {
                dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

static NEXT_SOURCE_INVOCATION: AtomicU64 = AtomicU64::new(0);

async fn dispatch(
    state: &State,
    startup: &ServingStartup,
    event: &VolatileSourceEvent,
    report: &mut SourceRouteReport,
) -> Result<(), Cause> {
    let deadline = Instant::now() + state.timeout;
    #[allow(deprecated)] // `try_update` is unavailable at the workspace MSRV.
    let serial = NEXT_SOURCE_INVOCATION
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .map_err(|_| Cause::ResourceExhausted)?;
    let invocation_id =
        InvocationId::new(format!("router-source-{serial}")).expect("valid router invocation ID");
    let pin = startup
        .admit_invocation(invocation_id.clone(), &report.route_id)
        .map_err(|_| Cause::Unavailable)?;
    let (schema_id, profile, digest) = pin
        .target_generation()
        .admitted()
        .schemas()
        .schema_identity(pin.target_operation(), PayloadRole::Input)
        .ok_or(Cause::Unavailable)?;
    // Identity mapping of the JSON bytes, with the destination's schema identity.
    // The event has already passed its source schema; now validate the target's.
    let payload = JsonPayload {
        utf8_json: event
            .event()
            .payload
            .as_ref()
            .expect("admitted event payload")
            .utf8_json
            .clone(),
        schema_id: schema_id.into(),
        schema_profile: profile.into(),
        schema_digest: Some(PayloadDigest {
            algorithm: "sha-256".into(),
            value: digest.to_vec(),
        }),
    };
    let timing = InvocationTiming::new(Some(deadline.into_std()), state.timeout);
    let mut request = InvocationRequest::from_pinned_route(&pin, &payload, timing).map_err(
        |error| match error {
            crate::InvocationBuildError::InvalidInput(error) => error.cause(PayloadRole::Input),
            _ => Cause::Unsupported,
        },
    )?;
    // Only router-generated budget; do not forward an event's untrusted causal IDs.
    request.invocation.causal = Some(wire::CausalContext {
        remaining_budget_ms: u32::MAX,
        ..Default::default()
    });

    let enqueue = async {
        let permit = state
            .dispatch_slots
            .acquire()
            .await
            .map_err(|_| Cause::Unavailable)?;
        let target = state
            .sessions
            .lock()
            .await
            .sender_for_pin(&pin)
            .await
            .ok_or(Cause::Unavailable)?;
        let guard = DispatchGuard { event, pin: &pin };
        target
            .enqueue_body(
                wire::client_frame::Body::Invocation(request.invocation.clone()),
                Some(request),
                None,
                None,
                false,
                Some(ConfiguredInvocationGate::SourceEvent(guard)),
            )
            .await
            .map_err(|error| match error {
                TransportError::InvocationDeadline => Cause::Deadline,
                TransportError::InvocationCapacity
                | TransportError::QueueFull
                | TransportError::FrameTooLarge { .. } => Cause::ResourceExhausted,
                _ => Cause::Unavailable,
            })?;
        Ok::<_, Cause>((target, permit))
    };
    let (target, _permit) = tokio::select! {
        biased;
        _ = event.gate().retired() => return Err(Cause::Unavailable),
        result = tokio::time::timeout_at(deadline, enqueue) => result.map_err(|_| Cause::Deadline)??,
    };
    // Once enqueued, finish on the same target, even if the source retires.
    // Connect owns the invocation deadline and cancellation grace.
    report.invocation_id = Some(invocation_id.clone());
    let outcome = terminal_or_closed(&target, &invocation_id).await;
    report.outcome = outcome.outcome;
    report.cause = outcome.cause;
    report.execution = outcome.execution;
    Ok(())
}

pub(crate) struct DispatchGuard<'a> {
    event: &'a VolatileSourceEvent,
    pin: &'a PinnedRouteExecution,
}

impl DispatchGuard<'_> {
    pub(crate) fn check(
        &self,
        target: &ConnectSender,
        runtime: &ConnectRuntime,
        frame: &mut wire::ClientFrame,
        timing: InvocationTiming,
    ) -> Result<MutexGuard<'_, GateState>, TransportError> {
        let gate = self.event.gate().lock();
        if !gate.admits(self.event.generation().admitted())
            || !target
                .verified(runtime)
                .is_some_and(|ready| ready.same_admission(self.pin.target_generation().admitted()))
        {
            return Err(TransportError::AdmissionRejected);
        }
        let Some(wire::client_frame::Body::Invocation(invocation)) = &mut frame.body else {
            return Err(TransportError::InvalidInvocation);
        };
        invocation
            .causal
            .as_mut()
            .expect("router budget")
            .remaining_budget_ms = timing
            .remaining_budget(Instant::now().into_std())
            .expect("source dispatch deadline")
            .as_millis()
            .clamp(1, u32::MAX as u128) as u32;
        Ok(gate)
    }
}
