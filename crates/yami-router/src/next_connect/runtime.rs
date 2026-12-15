use std::collections::VecDeque;

use super::*;
use crate::next_access::AdmissionError;
use wire::{CallOutcome, CallReason, ChangeStatus, ErrorCode};

const MAX_CALLS: usize = 1024;

pub(super) struct Pending {
    caller: Session,
    request_id: u64,
    executor: Session,
    executor_ref: wire::PeerRef,
    deadline: Instant,
}

impl Peer {
    pub(super) fn reference(&self) -> wire::PeerRef {
        wire::PeerRef {
            participant: self.session.participant().into(),
            generation: self.generation,
        }
    }

    pub(super) fn presence(&self) -> wire::Presence {
        let (phase, operations) = match &self.operations {
            Some(operations) => (wire::Phase::Active, operations.clone()),
            None => (wire::Phase::Connected, Vec::new()),
        };
        presence(self.reference(), phase, operations)
    }
}

fn presence(peer: wire::PeerRef, phase: wire::Phase, operations: Vec<String>) -> wire::Presence {
    wire::Presence {
        peer: Some(peer),
        phase: phase as i32,
        operations,
    }
}

impl Owner {
    pub(super) fn enqueue(&self, session: &Session, frame: Arc<wire::ServerFrame>) -> bool {
        let Some(peer) = self
            .peers
            .get(session.participant())
            .filter(|peer| peer.session.is_same(session))
        else {
            return false;
        };
        if peer.stop.borrow().is_some() {
            return false;
        }
        if peer.small.try_send(frame).is_ok() {
            return true;
        }
        peer.stop
            .send_replace(Some(Status::resource_exhausted("outbound queue full")));
        false
    }

    pub(super) fn send(&mut self, session: &Session, id: u64, body: Body) -> bool {
        if self.enqueue(session, Arc::new(frame(id, body))) {
            return true;
        }
        self.evict([session.clone()]);
        false
    }

    pub(super) fn broadcast(&self, body: Body, except: Option<&Session>) -> Vec<Session> {
        let message = Arc::new(frame(0, body));
        self.peers
            .values()
            .filter(|peer| !except.is_some_and(|session| peer.session.is_same(session)))
            .filter(|peer| !self.enqueue(&peer.session, Arc::clone(&message)))
            .map(|peer| peer.session.clone())
            .collect()
    }

    pub(super) fn disconnect(&mut self, session: &Session) {
        let mut failures = VecDeque::new();
        self.depart(session, &mut failures);
        self.evict(failures);
    }

    pub(super) fn evict(&mut self, failed: impl IntoIterator<Item = Session>) {
        let mut failures: VecDeque<_> = failed.into_iter().collect();
        while let Some(session) = failures.pop_front() {
            self.depart(&session, &mut failures);
        }
    }

    fn depart(&mut self, session: &Session, failures: &mut VecDeque<Session>) {
        let Some(peer) = self.remove(session) else {
            return;
        };
        // Publish the departure before any UNKNOWN terminal on surviving streams.
        failures.extend(self.broadcast(
            Body::PeerChanged(presence(
                peer.reference(),
                wire::Phase::Disconnected,
                Vec::new(),
            )),
            None,
        ));
        let now = Instant::now();
        self.calls
            .retain(|_, pending| !pending.caller.is_same(session));
        let interrupted: Vec<_> = self
            .calls
            .iter()
            .filter_map(|(&id, pending)| pending.executor.is_same(session).then_some(id))
            .collect();
        for id in interrupted {
            let pending = self.calls.remove(&id).unwrap();
            let reason = if pending.deadline <= now {
                CallReason::Deadline
            } else {
                CallReason::TargetDisconnected
            };
            if !self.enqueue(&pending.caller, unknown(&pending, reason)) {
                failures.push_back(pending.caller);
            }
        }
    }

    pub(super) fn activate(&mut self, session: &Session, id: u64, operations: Vec<String>) {
        if !self.active(session) {
            return;
        }
        let peer = &self.peers[session.participant()];
        let unrestricted = Access::owner();
        let policy = if peer.operations.is_some() {
            &unrestricted
        } else {
            &peer.access
        };
        let operations = match policy.check_provide(&operations) {
            Ok(names) => names.into_iter().map(str::to_owned).collect::<Vec<_>>(),
            Err(error) => return self.reject(session, id, admission_error(error)),
        };
        if let Some(current) = &peer.operations {
            if current == &operations {
                self.send(session, id, change_ack(ChangeStatus::NoChange));
            } else {
                self.reject(session, id, ErrorCode::InvalidCommand);
            }
            return;
        }
        if !self.send(session, id, change_ack(ChangeStatus::Ok)) {
            return;
        }
        let peer = self.peers.get_mut(session.participant()).unwrap();
        peer.operations = Some(operations);
        let presence = peer.presence();
        let failed = self.broadcast(Body::PeerChanged(presence), None);
        self.evict(failed);
    }

    pub(super) fn call(&mut self, session: &Session, id: u64, call: wire::Call) {
        if !self.active(session) {
            return;
        }
        if let Err(error) = self.peers[session.participant()]
            .access
            .check_call(&call.operation)
        {
            return self.reject(session, id, admission_error(error));
        }
        let mut candidates = self.peers.values().filter(|peer| {
            call.target.as_ref().is_none_or(|target| {
                target.participant == peer.session.participant()
                    && target.generation == peer.generation
            }) && peer
                .operations
                .as_ref()
                .is_some_and(|operations| operations.binary_search(&call.operation).is_ok())
        });
        let Some(executor) = candidates.next() else {
            self.send(
                session,
                id,
                call_result(
                    CallOutcome::Unavailable,
                    CallReason::NoExecutor,
                    None,
                    Vec::new(),
                ),
            );
            return;
        };
        if candidates.next().is_some() {
            self.send(
                session,
                id,
                call_result(
                    CallOutcome::Ambiguous,
                    CallReason::MultipleExecutors,
                    None,
                    Vec::new(),
                ),
            );
            return;
        }
        let Some(invocation_id) = self
            .invocation_id
            .checked_add(1)
            .filter(|_| self.calls.len() < MAX_CALLS)
        else {
            self.send(
                session,
                id,
                call_result(
                    CallOutcome::ResourceExhausted,
                    CallReason::PendingCapacity,
                    None,
                    Vec::new(),
                ),
            );
            return;
        };
        let executor_ref = executor.reference();
        let executor = executor.session.clone();
        let invoke = frame(
            0,
            Body::Invoke(wire::Invoke {
                invocation_id,
                caller: Some(self.peers[session.participant()].reference()),
                operation: call.operation,
                json: call.json,
                timeout_ms: call.timeout_ms,
            }),
        );
        if invoke.encoded_len() > FRAME_LIMIT {
            self.reject(session, id, ErrorCode::FrameTooLarge);
            return;
        }
        if !self.enqueue(&executor, Arc::new(invoke)) {
            self.evict([executor]);
            self.send(
                session,
                id,
                call_result(
                    CallOutcome::Unavailable,
                    CallReason::TargetQueueClosed,
                    None,
                    Vec::new(),
                ),
            );
            return;
        }
        let deadline = Instant::now() + Duration::from_millis(call.timeout_ms.into());
        self.invocation_id = invocation_id;
        self.calls.insert(
            invocation_id,
            Pending {
                caller: session.clone(),
                request_id: id,
                executor,
                executor_ref,
                deadline,
            },
        );
    }

    pub(super) fn complete_call(&mut self, session: &Session, id: u64, complete: wire::Complete) {
        if !self.active(session) {
            return;
        }
        let Some(pending) = self
            .calls
            .get(&complete.invocation_id)
            .filter(|pending| pending.executor.is_same(session))
        else {
            self.send(session, id, change_ack(ChangeStatus::NotFound));
            return;
        };
        let body = call_result(
            if complete.succeeded {
                CallOutcome::Succeeded
            } else {
                CallOutcome::Failed
            },
            CallReason::None,
            Some(pending.executor_ref.clone()),
            complete.json,
        );
        let result = frame(pending.request_id, body);
        let size = result.encoded_len();
        if pending.deadline <= Instant::now() {
            self.finish_unknown(complete.invocation_id, CallReason::Deadline);
            self.send(session, id, change_ack(ChangeStatus::NotFound));
            return;
        }
        if size > FRAME_LIMIT {
            self.reject(session, id, ErrorCode::FrameTooLarge);
            return;
        }
        let pending = self.calls.remove(&complete.invocation_id).unwrap();
        if !self.enqueue(&pending.caller, Arc::new(result)) {
            self.evict([pending.caller]);
        }
        self.send(session, id, change_ack(ChangeStatus::Ok));
    }

    pub(super) fn call_deadline(&self, session: &Session) -> Option<Instant> {
        self.calls
            .values()
            .filter(|pending| pending.caller.is_same(session))
            .map(|pending| pending.deadline)
            .min()
    }

    pub(super) fn expire_calls(&mut self, session: &Session, now: Instant) {
        let expired: Vec<_> = self
            .calls
            .iter()
            .filter_map(|(&id, pending)| {
                (pending.caller.is_same(session) && pending.deadline <= now).then_some(id)
            })
            .collect();
        for id in expired {
            self.finish_unknown(id, CallReason::Deadline);
        }
    }

    pub(super) fn has_call(&self, session: &Session, request_id: u64) -> bool {
        self.calls
            .values()
            .any(|pending| pending.request_id == request_id && pending.caller.is_same(session))
    }

    fn finish_unknown(&mut self, invocation_id: u64, reason: CallReason) {
        if let Some(pending) = self.calls.remove(&invocation_id)
            && !self.enqueue(&pending.caller, unknown(&pending, reason))
        {
            self.evict([pending.caller]);
        }
    }

    fn reject(&mut self, session: &Session, id: u64, code: ErrorCode) {
        self.send(
            session,
            id,
            Body::RequestError(wire::RequestError { code: code as i32 }),
        );
    }
}

fn admission_error(error: AdmissionError) -> ErrorCode {
    match error {
        AdmissionError::InvalidCommand => ErrorCode::InvalidCommand,
        AdmissionError::PermissionDenied => ErrorCode::PermissionDenied,
    }
}

fn unknown(pending: &Pending, reason: CallReason) -> Arc<wire::ServerFrame> {
    Arc::new(frame(
        pending.request_id,
        call_result(
            CallOutcome::Unknown,
            reason,
            Some(pending.executor_ref.clone()),
            Vec::new(),
        ),
    ))
}

fn change_ack(status: ChangeStatus) -> Body {
    Body::ChangeAck(wire::ChangeAck {
        status: status as i32,
    })
}

fn call_result(
    outcome: CallOutcome,
    reason: CallReason,
    executor: Option<wire::PeerRef>,
    json: Vec<u8>,
) -> Body {
    Body::CallResult(wire::CallResult {
        outcome: outcome as i32,
        reason: reason as i32,
        executor,
        json,
    })
}
