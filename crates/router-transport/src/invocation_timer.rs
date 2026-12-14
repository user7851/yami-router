use std::collections::HashSet;

use router_core::{CancellationReason, InvocationUpdate};
use tokio::time::{Instant, sleep_until};

use super::*;

impl ConnectSender {
    // Start grace even if the control queue is full.
    pub(super) async fn record_cancel_intent(
        &self,
        id: &InvocationId,
    ) -> Result<Option<std::time::Instant>, TransportError> {
        let mut closed = self.cancellation.subscribe();
        let mut runtime = tokio::select! {
            _ = closed.wait_for(|closed| *closed) => return Err(TransportError::QueueClosed),
            _ = self.sender.closed() => return Err(TransportError::QueueClosed),
            guard = self.runtime.lock() => guard,
        };
        let call = runtime
            .invocation_lifecycle(id)
            .ok_or(TransportError::Runtime(
                RuntimeFrameError::UnknownInvocation,
            ))?;
        if call.terminal().is_some() {
            return Err(TransportError::Runtime(
                RuntimeFrameError::InvalidTransition,
            ));
        }
        let now = Instant::now().into_std();
        let deadline = call
            .timing()
            .and_then(|timing| timing.deadline())
            .filter(|deadline| *deadline <= now);
        let deadline_won = call
            .cancellation_request()
            .map_or(deadline.is_some(), |(reason, _)| {
                reason == CancellationReason::Deadline
            });
        if deadline_won {
            if let Some(deadline) = deadline {
                runtime
                    .observe_invocation_deadline(id, deadline)
                    .map_err(TransportError::Runtime)?;
            }
        } else {
            runtime
                .request_invocation_cancel(id, now)
                .map_err(TransportError::Runtime)?;
        }
        let (_, grace) = runtime
            .invocation_lifecycle(id)
            .and_then(|call| call.cancellation_request())
            .ok_or(TransportError::Runtime(
                RuntimeFrameError::InvalidTransition,
            ))?;
        if let Some(grants) = &self.transfer_grants {
            grants.prune(&runtime);
        }
        drop(runtime);
        self.timing_changed.notify_one();
        if deadline_won {
            // The existing deadline cancellation owns delivery of Cancel.
            return Ok(None);
        }
        Ok(Some(grace))
    }

    // Use the active slot table as the bounded index. Core remains the sole
    // authority on timing, cancellation reason and the first terminal.
    pub(super) async fn run_invocation_timer(&self) {
        let mut deadline_cancel_sent = HashSet::new();
        loop {
            let changed = self.timing_changed.notified();
            let now = Instant::now();
            let mut wake = None;
            let mut expired = None;
            let mut cancel = None;
            {
                let mut runtime = self.runtime.lock().await;
                let active = self
                    .active_permits
                    .lock()
                    .expect("active permits lock poisoned");
                deadline_cancel_sent.retain(|id: &InvocationId| active.contains_key(id.as_str()));
                for id in active.keys() {
                    let id = InvocationId::new(id.clone()).expect("registered invocation ID");
                    let Some(call) = runtime.invocation_lifecycle(&id) else {
                        continue;
                    };
                    if call.terminal().is_some() {
                        continue;
                    }
                    let timing = call.timing();
                    let cancellation = call.cancellation_request().or_else(|| {
                        let deadline = Instant::from_std(timing?.deadline()?);
                        if deadline > now {
                            wake =
                                Some(wake.map_or(deadline, |other: Instant| other.min(deadline)));
                            return None;
                        }
                        // Anchor grace to the deadline, including if the driver
                        // was descheduled across both boundaries.
                        runtime
                            .observe_invocation_deadline(&id, deadline.into_std())
                            .ok()?;
                        runtime.invocation_lifecycle(&id)?.cancellation_request()
                    });
                    if let Some((reason, grace)) = cancellation {
                        let grace = Instant::from_std(grace);
                        if grace <= now {
                            expired = Some(id);
                            break;
                        }
                        wake = Some(wake.map_or(grace, |other: Instant| other.min(grace)));
                        if reason == CancellationReason::Deadline
                            && !deadline_cancel_sent.contains(&id)
                        {
                            cancel = Some(id);
                        }
                    }
                }
                if let Some(grants) = &self.transfer_grants {
                    grants.prune(&runtime);
                }
            }
            if let Some(id) = expired {
                // Keep any already-processed OperationEvent ahead of this
                // terminal in the same bounded Connect FIFO.
                let _order = self.events.invocation_order.lock().await;
                let update = {
                    let mut runtime = self.runtime.lock().await;
                    let update = runtime.observe_invocation_cancel_grace(&id, now.into_std());
                    if matches!(update, Ok(InvocationUpdate::Terminal { .. })) {
                        self.active_permits
                            .lock()
                            .expect("active permits lock poisoned")
                            .remove(id.as_str());
                    }
                    update
                };
                if let Ok(update @ InvocationUpdate::Terminal { .. }) = update {
                    self.events.route_changed.notify_waiters();
                    let _ = self.events.publish_invocation_update(update).await;
                }
                continue;
            }
            tokio::select! {
                biased;
                _ = changed => {},
                _ = async { sleep_until(wake.expect("timer wake")).await }, if wake.is_some() => {},
                () = async {
                    let id = cancel.as_ref().expect("deadline cancellation");
                    let _ = self.enqueue_body(ClientBody::Cancel(wire::Cancel {
                        invocation_id: Some(Id { value: id.to_string() }),
                        reason: "deadline".into(),
                     }), None, Some(id.clone()), None, true, None).await;
                    let id = id.clone();
                    deadline_cancel_sent.insert(id);
                }, if cancel.is_some() => {},
            }
        }
    }
}
