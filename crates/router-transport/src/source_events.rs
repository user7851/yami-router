use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    task::{Context, Poll},
    time::Duration,
};

use router_core::{AdmittedGeneration, EventId, GenerationId, JsonPayload, PayloadRole};
use router_protocol::v1::{self as wire, CauseCategory};
use sha2::{Digest, Sha256};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::time::Instant;

use crate::{TransportError, route_owner::volatile_source::SourceGate};

pub const VOLATILE_SOURCE_EVENT_PROFILE: &str = "volatile-accepted-1";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceEventLimits {
    pub queue_count: usize,
    pub queue_bytes: usize,
    pub dedup_count: usize,
    pub dedup_bytes: usize,
    pub dedup_retention: Duration,
}

impl SourceEventLimits {
    pub(crate) fn validate(&self) -> Result<(), TransportError> {
        if self.queue_count == 0
            || self.queue_count > Semaphore::MAX_PERMITS
            || self.queue_bytes == 0
            || self.queue_bytes > Semaphore::MAX_PERMITS
            || self.dedup_count == 0
            || self.dedup_bytes == 0
            || self.dedup_retention.is_zero()
            || Instant::now().checked_add(self.dedup_retention).is_none()
        {
            return Err(TransportError::InvalidLimits);
        }
        Ok(())
    }
}

pub struct AcceptedSourceEvent {
    pub module_id: Arc<str>,
    pub generation_id: GenerationId,
    pub event: wire::SourceEvent,
}

pub struct SourceEventReceiver {
    receiver: mpsc::Receiver<QueuedSourceEvent>,
    attached: Arc<AtomicBool>,
}

impl SourceEventReceiver {
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.receiver.is_empty()
    }

    pub(crate) fn attach(self) -> Self {
        self.attached.store(true, Ordering::Release);
        self
    }

    pub async fn recv(&mut self) -> Option<AcceptedSourceEvent> {
        self.receiver.recv().await.map(|queued| queued.event)
    }

    pub(crate) fn poll_recv(&mut self, cx: &mut Context<'_>) -> Poll<Option<AcceptedSourceEvent>> {
        self.receiver
            .poll_recv(cx)
            .map(|queued| queued.map(|queued| queued.event))
    }
}

struct QueuedSourceEvent {
    event: AcceptedSourceEvent,
    _bytes: OwnedSemaphorePermit,
}

pub(crate) struct SourceEventConfig {
    pub limits: SourceEventLimits,
    pub module_id: Arc<str>,
    pub allowed_operations: BTreeSet<String>,
}

pub(crate) struct SourceEvents {
    config: Arc<SourceEventConfig>,
    sender: mpsc::Sender<QueuedSourceEvent>,
    attached: Arc<AtomicBool>,
    queue_bytes: Arc<Semaphore>,
    retained: HashMap<Arc<str>, DedupEntry>,
    expiry: VecDeque<(Instant, Arc<str>)>,
    retained_bytes: usize,
    owner: Option<(Arc<SourceGate>, Arc<OwnedSemaphorePermit>)>,
}

struct DedupEntry {
    operation_id: String,
    digest: [u8; 32],
}

impl DedupEntry {
    // Bound retained heap as well as wire-sized key/value data. The fixed
    // allowance covers the Arc/HashMap entry and String bookkeeping; it is
    // intentionally conservative and independent of allocator layout.
    fn charge(event_id: &str, operation_id: &str) -> usize {
        event_id
            .len()
            .saturating_add(operation_id.len())
            .saturating_add(32)
            .saturating_add(64)
    }
}

impl SourceEvents {
    pub fn new(config: Arc<SourceEventConfig>) -> (Self, SourceEventReceiver) {
        let (sender, receiver) = mpsc::channel(config.limits.queue_count);
        let attached = Arc::new(AtomicBool::new(false));
        (
            Self {
                queue_bytes: Arc::new(Semaphore::new(config.limits.queue_bytes)),
                config,
                sender,
                attached: attached.clone(),
                retained: HashMap::new(),
                expiry: VecDeque::new(),
                retained_bytes: 0,
                owner: None,
            },
            SourceEventReceiver { receiver, attached },
        )
    }

    pub(crate) fn bind_owner(
        &mut self,
        gate: Arc<SourceGate>,
        receiver: SourceEventReceiver,
    ) -> bool {
        let Some(reservation) = gate.install(receiver) else {
            return false;
        };
        self.owner = Some((gate, reservation));
        true
    }

    pub fn next_expiry(&self) -> Option<Instant> {
        self.expiry.front().map(|(expires, _)| *expires)
    }

    pub fn expire(&mut self, now: Instant) {
        while self.next_expiry().is_some_and(|expires| expires <= now) {
            let (_, id) = self.expiry.pop_front().expect("expiry entry exists");
            let entry = self.retained.remove(&id).expect("retained entry exists");
            self.retained_bytes -= DedupEntry::charge(&id, &entry.operation_id);
        }
    }

    fn admit(
        &mut self,
        generation: &AdmittedGeneration,
        event_id: &EventId,
        event: wire::SourceEvent,
        frame_bytes: usize,
    ) -> Result<(), CauseCategory> {
        let handshake = generation.handshake();
        if handshake.descriptor().module_id() != self.config.module_id.as_ref()
            || !self.config.allowed_operations.contains(&event.operation_id)
            || generation.operation(&event.operation_id).is_none()
        {
            return Err(CauseCategory::PermissionDenied);
        }
        if let Some((gate, _)) = &self.owner {
            if !gate.lock().admits(generation) {
                return Err(CauseCategory::Unavailable);
            }
        } else if !self.attached.load(Ordering::Acquire) {
            return Err(CauseCategory::Unavailable);
        }
        let payload = event.payload.as_ref().ok_or(CauseCategory::InvalidInput)?;
        let digest: [u8; 32] = Sha256::digest(&payload.utf8_json).into();
        if !event.payload_digest.as_ref().is_some_and(|declared| {
            declared.algorithm == "sha-256" && declared.value.as_slice() == digest
        }) {
            return Err(CauseCategory::ProtocolError);
        }
        generation
            .schemas()
            .validate_payload(
                &event.operation_id,
                PayloadRole::Event,
                &JsonPayload::from(payload),
            )
            .map_err(|error| match error.cause(PayloadRole::Event) {
                router_core::CauseCategory::ResourceExhausted => CauseCategory::ResourceExhausted,
                _ => CauseCategory::ProtocolError,
            })?;

        let owner = self.owner.as_ref().map(|(gate, _)| gate.clone());
        let gate = owner.as_ref().map(|gate| gate.lock());
        if gate.as_ref().is_some_and(|gate| !gate.admits(generation)) {
            return Err(CauseCategory::Unavailable);
        }
        let now = Instant::now();
        self.expire(now);
        if let Some(entry) = self.retained.get(event_id.as_str()) {
            return if entry.digest == digest && entry.operation_id == event.operation_id {
                Ok(())
            } else {
                Err(CauseCategory::ProtocolError)
            };
        }
        if self.sender.is_closed() {
            return Err(CauseCategory::Unavailable);
        }
        let charge = DedupEntry::charge(event_id.as_str(), &event.operation_id);
        let limits = &self.config.limits;
        if self.retained.len() >= limits.dedup_count
            || charge > limits.dedup_bytes - self.retained_bytes
        {
            return Err(CauseCategory::ResourceExhausted);
        }
        let expires = now
            .checked_add(limits.dedup_retention)
            .ok_or(CauseCategory::ResourceExhausted)?;
        let bytes = u32::try_from(frame_bytes).map_err(|_| CauseCategory::ResourceExhausted)?;
        let bytes = self
            .queue_bytes
            .clone()
            .try_acquire_many_owned(bytes)
            .map_err(|_| CauseCategory::ResourceExhausted)?;
        let operation_id = event.operation_id.clone();
        self.sender
            .try_send(QueuedSourceEvent {
                event: AcceptedSourceEvent {
                    module_id: self.config.module_id.clone(),
                    generation_id: handshake.generation_id().clone(),
                    event,
                },
                _bytes: bytes,
            })
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => CauseCategory::ResourceExhausted,
                mpsc::error::TrySendError::Closed(_) => CauseCategory::Unavailable,
            })?;
        let key = Arc::<str>::from(event_id.as_str());
        self.retained.insert(
            key.clone(),
            DedupEntry {
                operation_id,
                digest,
            },
        );
        self.expiry.push_back((expires, key));
        self.retained_bytes += charge;
        Ok(())
    }
}

impl Drop for SourceEvents {
    fn drop(&mut self) {
        if let Some((gate, _)) = &self.owner {
            gate.stop();
        }
    }
}

pub(crate) fn acknowledge(
    source: Option<&mut SourceEvents>,
    generation: &AdmittedGeneration,
    event: wire::SourceEvent,
    frame_bytes: usize,
) -> wire::EventAck {
    let event_id = event
        .event_id
        .as_ref()
        .and_then(|id| EventId::new(&id.value).ok());
    let result = match (&event_id, source) {
        (None, _) => Err(CauseCategory::InvalidInput),
        (Some(_), _) if event.delivery_profile != VOLATILE_SOURCE_EVENT_PROFILE => {
            Err(CauseCategory::Unsupported)
        }
        (Some(_), None) => Err(CauseCategory::Unavailable),
        (Some(id), Some(source)) => source.admit(generation, id, event, frame_bytes),
    };
    wire::EventAck {
        event_id: event_id.map(|id| wire::Id {
            value: id.to_string(),
        }),
        accepted: result.is_ok(),
        rejection_cause: result.err().unwrap_or(CauseCategory::CauseUnspecified) as i32,
        retry_after_ms: 0,
        ack_point: if result.is_ok() {
            VOLATILE_SOURCE_EVENT_PROFILE.into()
        } else {
            String::new()
        },
    }
}
