//! Admission and reply delivery on the original authenticated Connect.

use super::*;
use crate::causal_work::{Incoming, Request};
use router_core::{BranchGroupId, BranchId};
use router_runtime::{BranchJoin, JoinPolicy};
use sha2::{Digest, Sha256};
use tokio::sync::{SemaphorePermit, oneshot};
use wire::{
    RuntimeLookupFailure as LookupFailure, RuntimePhase, runtime_status::Result as StatusResult,
};

pub(in crate::route_owner) struct WireWork<'a> {
    source: &'a ConnectSender,
    incoming: Incoming,
    close: watch::Receiver<bool>,
}

impl<'a> WireWork<'a> {
    pub(in crate::route_owner) fn new(
        source: &'a ConnectSender,
        incoming: Incoming,
        close: watch::Receiver<bool>,
    ) -> Self {
        Self {
            source,
            incoming,
            close,
        }
    }

    pub(in crate::route_owner) async fn run(
        self,
        state: &Arc<State>,
        permit: Option<SemaphorePermit<'_>>,
    ) {
        if let Request::Status { cancel } = self.incoming.request {
            let result = if permit.is_some() {
                self.status(&state.roots, cancel).await
            } else {
                Err(LookupFailure::ResourceExhausted)
            };
            self.send(
                state,
                Command::RuntimeStatus(wire::RuntimeStatus {
                    task_id: Some(self.incoming.request_id.clone()),
                    request_message_id: Some(self.incoming.message_id.clone()),
                    result: Some(match result {
                        Ok(snapshot) => StatusResult::Snapshot(snapshot),
                        Err(failure) => StatusResult::Failure(failure.into()),
                    }),
                }),
            )
            .await;
            return;
        }
        let result = if permit.is_none() {
            Err(Cause::ResourceExhausted)
        } else {
            match &self.incoming.request {
                Request::Child(request) => self.child(state, request).await,
                Request::Branches(request) => self.branches(state, request).await,
                Request::Status { .. } => unreachable!("handled above"),
            }
        };
        if let Err(cause) = result {
            let reply = match self.incoming.request {
                Request::Child(_) => Command::RuntimeRejected(wire::RuntimeRejected {
                    request_id: Some(self.incoming.request_id.clone()),
                    request_message_id: Some(self.incoming.message_id.clone()),
                    cause: wire_cause(cause),
                }),
                Request::Branches(_) => Command::BranchGroupResult(wire::BranchGroupResult {
                    group_id: Some(self.incoming.request_id.clone()),
                    request_message_id: Some(self.incoming.message_id.clone()),
                    rejection_cause: wire_cause(cause),
                    ..Default::default()
                }),
                Request::Status { .. } => unreachable!("handled above"),
            };
            self.send(state, reply).await;
        }
    }

    async fn status(
        &self,
        roots: &Roots,
        cancel: bool,
    ) -> Result<wire::RuntimeSnapshot, LookupFailure> {
        let task = TaskId::new(&self.incoming.request_id.value).expect("validated task ID");
        let open = self.source.outbound_open.lock().await;
        let core = self.source.runtime.lock().await;
        let mut book = roots.lock();
        if book.closed
            || !*open
            || !self
                .source
                .verified(&core)
                .is_some_and(|ready| ready.causal_work_status_negotiated())
        {
            return Err(LookupFailure::Unavailable);
        }
        let now = roots.clock.elapsed();
        roots.prune(&mut book, now);
        let record = book
            .wire_tasks
            .get(&task)
            .filter(|record| {
                record
                    .session
                    .ptr_eq(&Arc::downgrade(&self.source.route_peer))
            })
            .ok_or(LookupFailure::NotFound)?;
        let runtime = &record.runtime;
        let mut status = roots
            .status_at(runtime, &task, now)
            .map_err(|error| match error {
                RootError::ResultExpired => LookupFailure::ResultExpired,
                _ => LookupFailure::NotFound,
            })?;
        if cancel
            && let Some(child) = book.children.get(runtime)
            && child.stop(Stop::Cancel)
        {
            roots.transition(runtime, RootState::Cancelling, now);
            status.state = RootState::Cancelling;
        }
        let terminal = status
            .outcome
            .as_ref()
            .map(wire::TerminalOutcome::try_from)
            .transpose()
            .map_err(|_| LookupFailure::Unavailable)?;
        Ok(wire::RuntimeSnapshot {
            runtime_id: Some(Id {
                value: runtime.to_string(),
            }),
            phase: match status.state {
                RootState::Accepted => RuntimePhase::Accepted,
                RootState::Starting => RuntimePhase::Starting,
                RootState::Running => RuntimePhase::Running,
                RootState::Cancelling => RuntimePhase::Cancelling,
                RootState::Succeeded => RuntimePhase::Succeeded,
                RootState::Failed => RuntimePhase::Failed,
                RootState::Cancelled => RuntimePhase::Cancelled,
                RootState::Unknown => RuntimePhase::Unknown,
            }
            .into(),
            terminal,
        })
    }

    async fn child(&self, state: &Arc<State>, request: &wire::CreateRuntime) -> Result<(), Cause> {
        let parent = state
            .roots
            .wire_parent(self.source, request.parent.as_ref())
            .ok_or(Cause::PermissionDenied)?;
        if request.max_parallelism > 1 || !request.model_selection.is_empty() {
            return Err(Cause::Unsupported);
        }
        let timeout = budget(
            request.parent.as_ref(),
            request.max_runtime_ms,
            state.timeout,
        )?;
        let key = IdempotencyKey::new(request.idempotency_key.clone())
            .map_err(|_| Cause::InvalidInput)?;
        let input = JsonPayload::from(request.input.as_ref().ok_or(Cause::InvalidInput)?);
        let profile = state
            .roots
            .child_profile
            .as_ref()
            .ok_or(Cause::PermissionDenied)?;
        let (start, start_rx) = oneshot::channel();
        let (terminal, terminal_rx) = oneshot::channel();
        let (handle, fresh) = state
            .admit_child(
                &parent,
                ChildRequest {
                    profile_id: &request.allowed_profile_id,
                    entrypoint: profile.entrypoint.as_str(),
                    input: &input,
                    timeout,
                },
                Some(children::WireChild {
                    key,
                    digest: child_digest(request),
                    start: start_rx,
                    terminal,
                }),
            )
            .await
            .map_err(child_cause)?;
        let task_id = Id {
            value: handle.task_id().to_string(),
        };
        let runtime_id = Id {
            value: handle.runtime_id().to_string(),
        };
        let sent = self
            .send(
                state,
                Command::RuntimeAccepted(wire::RuntimeAccepted {
                    request_id: Some(self.incoming.request_id.clone()),
                    request_message_id: Some(self.incoming.message_id.clone()),
                    task_id: Some(task_id.clone()),
                    runtime_id: Some(runtime_id.clone()),
                }),
            )
            .await;
        let _ = start.send(());
        if fresh
            && sent
            && let Ok(outcome) = terminal_rx.await
        {
            if let Ok(terminal) = wire::TerminalOutcome::try_from(&outcome) {
                self.send(
                    state,
                    Command::RuntimeNotice(wire::RuntimeNotice {
                        task_id: Some(task_id),
                        runtime_id: Some(runtime_id),
                        sequence: 1,
                        state: terminal_state(outcome.outcome).into(),
                        terminal: Some(terminal),
                        ..Default::default()
                    }),
                )
                .await;
            } else {
                let _ = self.source.cancellation.send(true);
            }
        }
        Ok(())
    }

    async fn branches(
        &self,
        state: &Arc<State>,
        request: &wire::BranchGroupRequest,
    ) -> Result<(), Cause> {
        let parent = state
            .roots
            .wire_parent(self.source, request.causal.as_ref())
            .ok_or(Cause::PermissionDenied)?;
        let timeout = budget(request.causal.as_ref(), 0, state.timeout)?;
        let id =
            BranchGroupId::new(&self.incoming.request_id.value).map_err(|_| Cause::InvalidInput)?;
        let join = match wire::JoinPolicy::try_from(request.join) {
            Ok(wire::JoinPolicy::JoinAll) => JoinPolicy::All,
            Ok(wire::JoinPolicy::JoinAnySuccess) => JoinPolicy::AnySuccess,
            _ => return Err(Cause::InvalidInput),
        };
        let inputs = request
            .branches
            .iter()
            .map(|branch| {
                branch
                    .payload
                    .as_ref()
                    .map(JsonPayload::from)
                    .ok_or(Cause::InvalidInput)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let branches = request
            .branches
            .iter()
            .zip(&inputs)
            .map(|(branch, input)| {
                let id =
                    BranchId::new(&branch.branch_id.as_ref().ok_or(Cause::InvalidInput)?.value)
                        .map_err(|_| Cause::InvalidInput)?;
                Ok(RoutedBranch {
                    id,
                    route_id: &branch.route_id,
                    input,
                    timeout: (branch.branch_deadline_ms != 0)
                        .then(|| Duration::from_millis(branch.branch_deadline_ms.into())),
                })
            })
            .collect::<Result<Vec<_>, Cause>>()?;
        let (reply, result) = oneshot::channel();
        state
            .admit_branch_group(
                &parent,
                BranchGroupRequest {
                    id,
                    join,
                    max_parallelism: request.max_parallelism as usize,
                    timeout,
                    branches: &branches,
                },
                self.close.clone(),
                Some(reply),
            )
            .await
            .map_err(group_cause)?;
        if let Ok(status) = result.await {
            let outcomes = status
                .branches
                .iter()
                .filter_map(|branch| {
                    branch.outcome.as_ref().map(|outcome| {
                        Ok(wire::BranchOutcome {
                            branch_id: Some(Id {
                                value: branch.id.to_string(),
                            }),
                            outcome: Some(wire::TerminalOutcome::try_from(outcome)?),
                        })
                    })
                })
                .collect::<Result<Vec<_>, router_core::WireMappingError>>();
            if let Ok(outcomes) = outcomes {
                self.send(
                    state,
                    Command::BranchGroupResult(wire::BranchGroupResult {
                        group_id: Some(self.incoming.request_id.clone()),
                        request_message_id: Some(self.incoming.message_id.clone()),
                        join_satisfied: matches!(
                            status.join,
                            BranchJoin::AllComplete | BranchJoin::AnySucceeded(_)
                        ),
                        partial: status.is_partial(),
                        outcomes,
                        rejection_cause: 0,
                    }),
                )
                .await;
            } else {
                let _ = self.source.cancellation.send(true);
            }
        }
        Ok(())
    }

    async fn send(&self, state: &State, command: Command) -> bool {
        if matches!(
            tokio::time::timeout(state.timeout, self.source.send(command)).await,
            Ok(Ok(()))
        ) {
            true
        } else {
            // Do not silently leave an open stream waiting for a reply that
            // cannot fit or could not be sent within the bounded wait.
            let _ = self.source.cancellation.send(true);
            false
        }
    }
}

fn budget(
    causal: Option<&wire::CausalContext>,
    requested_ms: u32,
    limit: Duration,
) -> Result<Duration, Cause> {
    let remaining = causal.ok_or(Cause::InvalidInput)?.remaining_budget_ms;
    if remaining == 0 {
        return Err(Cause::Deadline);
    }
    let mut timeout = limit.min(Duration::from_millis(remaining.into()));
    if requested_ms != 0 {
        timeout = timeout.min(Duration::from_millis(requested_ms.into()));
    }
    Ok(timeout)
}

fn wire_cause(cause: Cause) -> i32 {
    wire::CauseCategory::try_from(cause).unwrap_or(wire::CauseCategory::InternalError) as i32
}

fn terminal_state(outcome: OutcomeKind) -> &'static str {
    match outcome {
        OutcomeKind::Succeeded => "succeeded",
        OutcomeKind::Failed => "failed",
        OutcomeKind::Cancelled => "cancelled",
        OutcomeKind::Unknown => "unknown",
    }
}

fn child_cause(error: ChildError) -> Cause {
    match error {
        ChildError::InvalidRequest => Cause::InvalidInput,
        ChildError::IdempotencyConflict => Cause::ProtocolError,
        ChildError::Deadline => Cause::Deadline,
        ChildError::Capacity => Cause::ResourceExhausted,
        ChildError::Closed => Cause::RouterShutdown,
        _ => Cause::PermissionDenied,
    }
}

fn child_digest(request: &wire::CreateRuntime) -> [u8; 32] {
    // Correlation and decreasing remaining budget can change on retries;
    // the parent is already part of the key namespace.
    let mut admission = request.clone();
    admission.request_id = None;
    admission.parent = None;
    Sha256::digest(admission.encode_to_vec()).into()
}

fn group_cause(error: BranchGroupError) -> Cause {
    match error {
        BranchGroupError::InvalidRequest => Cause::InvalidInput,
        BranchGroupError::Deadline => Cause::Deadline,
        BranchGroupError::Capacity => Cause::ResourceExhausted,
        BranchGroupError::Closed => Cause::RouterShutdown,
        BranchGroupError::Duplicate => Cause::ProtocolError,
        BranchGroupError::BranchRejected { cause, .. } => cause,
        _ => Cause::PermissionDenied,
    }
}
