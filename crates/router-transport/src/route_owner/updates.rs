use std::{fmt, sync::Arc};

use router_core::InvocationUpdate;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};

use crate::{TransportError, TransportFailure, estimate_invocation_update};

/// Per-session limits for pending host updates. The byte limit uses Connect's
/// estimated update size; it does not count updates already read by the host.
#[derive(Clone, Copy, Debug)]
pub struct RouteUpdateLimits {
    max_updates: usize,
    max_bytes: usize,
}

impl RouteUpdateLimits {
    pub fn new(max_updates: usize, max_bytes: usize) -> Result<Self, TransportError> {
        if !(1..=Semaphore::MAX_PERMITS).contains(&max_updates)
            || !(1..=Semaphore::MAX_PERMITS).contains(&max_bytes)
        {
            return Err(TransportError::InvalidLimits);
        }
        Ok(Self {
            max_updates,
            max_bytes,
        })
    }
}

/// Permanent end of the update stream, after delivery of any queued prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteUpdateError {
    /// A count or byte limit was exceeded. Any unresolved calls on this stream
    /// may be missing updates (including terminal); this is not a call outcome.
    Overflow,
    /// Connect reported a session failure.
    SessionFailed(TransportFailure),
    /// The owner or pump stopped without a Connect failure event. Pending
    /// invocations need not have produced a terminal before shutdown.
    Closed,
}

impl fmt::Display for RouteUpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Overflow => f.write_str("host route update queue overflowed"),
            Self::SessionFailed(failure) => write!(f, "Connect session failed ({failure:?})"),
            Self::Closed => f.write_str("host route update stream closed"),
        }
    }
}

impl std::error::Error for RouteUpdateError {}

/// Single consumer of invocation updates from one RouteOwner attachment.
/// Dropping this receiver opts out without affecting calls or routing.
pub struct RouteUpdates {
    receiver: mpsc::Receiver<QueuedUpdate>,
    end: watch::Receiver<RouteUpdateError>,
}

impl RouteUpdates {
    /// Receive the next update in Connect order. Once the queued prefix is
    /// drained, returns the same end reason on every call. Cancellation safe.
    pub async fn recv(&mut self) -> Result<InvocationUpdate, RouteUpdateError> {
        match self.receiver.recv().await {
            Some(queued) => Ok(queued.update),
            None => Err(*self.end.borrow()),
        }
    }
}

struct QueuedUpdate {
    update: InvocationUpdate,
    _bytes: OwnedSemaphorePermit,
}

pub(super) struct UpdateSink {
    sender: mpsc::Sender<QueuedUpdate>,
    bytes: Arc<Semaphore>,
    end: watch::Sender<RouteUpdateError>,
}

impl UpdateSink {
    pub(super) fn channel(limits: RouteUpdateLimits) -> (Self, RouteUpdates) {
        let (sender, receiver) = mpsc::channel(limits.max_updates);
        let (end, end_rx) = watch::channel(RouteUpdateError::Closed);
        (
            Self {
                sender,
                bytes: Arc::new(Semaphore::new(limits.max_bytes)),
                end,
            },
            RouteUpdates {
                receiver,
                end: end_rx,
            },
        )
    }

    pub(super) fn publish(self, update: InvocationUpdate) -> Option<Self> {
        use mpsc::error::TrySendError;

        let slot = match self.sender.try_reserve() {
            Ok(slot) => slot,
            Err(TrySendError::Closed(())) => return None,
            Err(TrySendError::Full(())) => {
                self.end.send_replace(RouteUpdateError::Overflow);
                return None;
            }
        };
        let bytes = estimate_invocation_update(&update)
            .and_then(|charge| u32::try_from(charge).ok())
            .and_then(|charge| self.bytes.clone().try_acquire_many_owned(charge).ok());
        let Some(bytes) = bytes else {
            self.end.send_replace(RouteUpdateError::Overflow);
            return None;
        };
        slot.send(QueuedUpdate {
            update,
            _bytes: bytes,
        });
        Some(self)
    }

    pub(super) fn finish(self, end: RouteUpdateError) {
        // Publish out of band, even when every update slot is occupied.
        self.end.send_replace(end);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use router_core::InvocationId;

    #[tokio::test]
    async fn byte_budget_is_released_on_read_and_enforced_before_enqueue() {
        let update = InvocationUpdate::Accepted(InvocationId::new("parent").unwrap());
        let charge = estimate_invocation_update(&update).unwrap();
        let (sink, mut updates) = UpdateSink::channel(RouteUpdateLimits::new(2, charge).unwrap());

        let sink = sink.publish(update.clone()).unwrap();
        assert_eq!(updates.recv().await, Ok(update.clone()));
        let sink = sink.publish(update.clone()).unwrap();
        assert!(sink.publish(update.clone()).is_none());
        assert_eq!(updates.recv().await, Ok(update));
        assert_eq!(updates.recv().await, Err(RouteUpdateError::Overflow));
    }

    #[tokio::test]
    async fn finish_preserves_queued_prefix_before_stable_end_reason() {
        let update = InvocationUpdate::Accepted(InvocationId::new("parent").unwrap());
        let (sink, mut updates) = UpdateSink::channel(RouteUpdateLimits::new(1, 1024).unwrap());

        let sink = sink.publish(update.clone()).unwrap();
        sink.finish(RouteUpdateError::Closed);

        assert_eq!(updates.recv().await, Ok(update));
        assert_eq!(updates.recv().await, Err(RouteUpdateError::Closed));
        assert_eq!(updates.recv().await, Err(RouteUpdateError::Closed));
    }
}
