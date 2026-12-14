//! A single trusted local entrypoint, with no module or route dispatch.

use std::{future::Future, panic::AssertUnwindSafe, pin::Pin};

use futures_util::FutureExt;
use router_core::{
    CausalContext, GenerationId, GenerationSchemas, InvocationStage, PayloadRole, SchemaDocument,
    ValidatedJsonPayload,
};
use startup_config::PinnedModuleGeneration;

use super::*;

type ChildFuture = Pin<Box<dyn Future<Output = Result<JsonPayload, Cause>> + Send>>;
type Executor = dyn Fn(ChildContext, ValidatedJsonPayload) -> ChildFuture + Send + Sync;

/// The only child entrypoint this owner permits. Registered by the trusted host
/// at construction, with schema documents for that exact entrypoint.
pub struct ChildProfile {
    id: OpaqueId,
    entrypoint: OpaqueId,
    input: SchemaDocument,
    output: SchemaDocument,
    execute: Arc<Executor>,
}

impl ChildProfile {
    /// The executor must be asynchronous and safe to drop at any await on
    /// cancellation or deadline. Dropping it cannot undo external side effects.
    pub fn new<F, Fut>(
        id: OpaqueId,
        entrypoint: OpaqueId,
        input: SchemaDocument,
        output: SchemaDocument,
        execute: F,
    ) -> Self
    where
        F: Fn(ChildContext, ValidatedJsonPayload) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<JsonPayload, Cause>> + Send + 'static,
    {
        Self {
            id,
            entrypoint,
            input,
            output,
            execute: Arc::new(move |context, input| Box::pin(execute(context, input))),
        }
    }

    pub(super) fn pin(
        &self,
        snapshot: &ValidatedSnapshot,
        config_generation_id: ConfigGenerationId,
    ) -> Result<PinnedProfile, TransportError> {
        if self.input.role != PayloadRole::Input
            || self.output.role != PayloadRole::Output
            || self.input.operation_id != self.entrypoint.as_str()
            || self.output.operation_id != self.entrypoint.as_str()
        {
            return Err(TransportError::AdmissionRejected);
        }
        let schemas = GenerationSchemas::admit(
            GenerationId::new(config_generation_id.as_str()).expect("local config generation"),
            [self.input.clone(), self.output.clone()],
            snapshot
                .schema_limits()
                .map_err(|_| TransportError::InvalidLimits)?,
        )
        .map_err(|_| TransportError::AdmissionRejected)?;
        Ok(PinnedProfile {
            id: self.id.clone(),
            entrypoint: self.entrypoint.clone(),
            config_generation_id,
            schemas,
            max_json_bytes: snapshot.limits().inline_json_bytes,
            execute: self.execute.clone(),
        })
    }
}

pub(super) struct PinnedProfile {
    id: OpaqueId,
    pub(super) entrypoint: OpaqueId,
    config_generation_id: ConfigGenerationId,
    schemas: GenerationSchemas,
    max_json_bytes: u64,
    execute: Arc<Executor>,
}

impl PinnedProfile {
    fn validate(
        &self,
        role: PayloadRole,
        payload: &JsonPayload,
    ) -> Result<ValidatedJsonPayload, ()> {
        if payload.utf8_json.len() as u64 > self.max_json_bytes {
            return Err(());
        }
        self.schemas
            .validate_payload(self.entrypoint.as_str(), role, payload)
            .map_err(|_| ())
    }
}

/// The frozen selection passed to the executor. There is no inherited parent
/// data or caller-supplied config; the executor only gets this and typed input.
pub struct ChildContext {
    pub profile_id: OpaqueId,
    pub entrypoint: OpaqueId,
    pub config_generation_id: ConfigGenerationId,
    pub deadline: std::time::Instant,
}

/// Select the pinned profile and entrypoint. No endpoint, credential, route
/// override, caller idempotency key, or wire causal context is accepted.
pub struct ChildRequest<'a> {
    pub profile_id: &'a str,
    pub entrypoint: &'a str,
    pub input: &'a JsonPayload,
    pub timeout: Duration,
}

#[derive(Clone, Debug)]
pub struct ChildHandle {
    epoch: Arc<()>,
    runtime: RuntimeId,
    task: TaskId,
}

impl ChildHandle {
    pub fn runtime_id(&self) -> &RuntimeId {
        &self.runtime
    }

    pub fn task_id(&self) -> &TaskId {
        &self.task
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChildError {
    InvalidRequest,
    IdempotencyConflict,
    AdmissionRejected,
    ParentNotLive,
    Deadline,
    Capacity,
    Closed,
    ForeignHandle,
    NotFound,
    ResultExpired,
}

impl fmt::Display for ChildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidRequest => "invalid host child request",
            Self::IdempotencyConflict => "child idempotency key already names a different request",
            Self::AdmissionRejected => "host child profile, entrypoint or input was not admitted",
            Self::ParentNotLive => "host child parent is not live",
            Self::Deadline => "host child deadline elapsed before acceptance",
            Self::Capacity => "host child capacity exhausted",
            Self::Closed => "host child owner is closed",
            Self::ForeignHandle => "runtime handle belongs to another owner",
            Self::NotFound => "child handle is no longer retained",
            Self::ResultExpired => "child result has expired",
        })
    }
}
impl std::error::Error for ChildError {}

impl From<RootError> for ChildError {
    fn from(error: RootError) -> Self {
        match error {
            RootError::InvalidRequest => Self::InvalidRequest,
            RootError::AdmissionRejected => Self::AdmissionRejected,
            RootError::Deadline => Self::Deadline,
            RootError::Capacity => Self::Capacity,
            RootError::Closed => Self::Closed,
            RootError::ForeignHandle => Self::ForeignHandle,
            RootError::NotFound => Self::NotFound,
            RootError::ResultExpired => Self::ResultExpired,
        }
    }
}

#[derive(Clone)]
pub(super) struct ParentOrigin {
    pub(super) source: ConnectSender,
    pub(super) pin: PinnedModuleGeneration,
    pub(super) deadline: Instant,
}

pub(super) struct LiveChild {
    parent: RuntimeId,
    stop: watch::Sender<Option<(Stop, Instant)>>,
}

impl LiveChild {
    pub(super) fn stop(&self, reason: Stop) -> bool {
        self.stop.send_if_modified(|stop| {
            if stop.is_some() {
                return false;
            }
            *stop = Some((reason, Instant::now()));
            true
        })
    }
}

impl Book {
    pub(super) fn cancel_children(&self, parent: &RuntimeId) -> bool {
        let mut found = false;
        for child in self
            .children
            .values()
            .filter(|child| child.parent == *parent)
        {
            child.stop(Stop::Cancel);
            found = true;
        }
        found
    }
}

impl RouteOwner {
    /// Accept a local child of a dispatched, still-live root on its original
    /// Connect stream. Once accepted, the owner drives it to a retained outcome.
    /// Parent settlement alone does not cancel an accepted child; an explicit
    /// root cancel, owner close or the inherited deadline stops its future.
    pub async fn start_child(
        &self,
        parent: &RootHandle,
        request: ChildRequest<'_>,
    ) -> Result<ChildHandle, ChildError> {
        self.state
            .admit_child(parent, request, None)
            .await
            .map(|(handle, _)| handle)
    }
}

pub(super) struct WireChild {
    pub key: IdempotencyKey,
    pub digest: [u8; 32],
    pub start: tokio::sync::oneshot::Receiver<()>,
    pub terminal: tokio::sync::oneshot::Sender<TerminalOutcome>,
}

impl State {
    pub(super) async fn admit_child(
        self: &Arc<Self>,
        parent: &RootHandle,
        request: ChildRequest<'_>,
        wire: Option<WireChild>,
    ) -> Result<(ChildHandle, bool), ChildError> {
        let roots = &self.roots;
        roots.verify(parent)?;
        if request.timeout.is_zero() || request.timeout > self.timeout {
            return Err(ChildError::InvalidRequest);
        }
        let requested_deadline = Instant::now()
            .checked_add(request.timeout)
            .ok_or(ChildError::InvalidRequest)?;
        let profile = roots
            .child_profile
            .as_ref()
            .filter(|profile| {
                profile.id.as_str() == request.profile_id
                    && profile.entrypoint.as_str() == request.entrypoint
            })
            .ok_or(ChildError::AdmissionRejected)?;
        // Bound the validated inputs that can wait for the Core gate.
        let _admission = roots
            .admission
            .try_acquire()
            .map_err(|_| ChildError::Capacity)?;
        let origin = {
            let mut book = roots.lock();
            roots.prune(&mut book, roots.clock.elapsed());
            book.live
                .get(&parent.runtime)
                .and_then(|live| live.origin.clone())
                .ok_or(ChildError::ParentNotLive)?
        };
        let deadline = origin.deadline.min(requested_deadline);
        let input = profile
            .validate(PayloadRole::Input, request.input)
            .map_err(|_| ChildError::AdmissionRejected)?;

        let scope = if wire.is_some() {
            Some(
                timeout_at(
                    deadline,
                    self.scopes.parent_scope(&origin.source, &parent.invocation),
                )
                .await
                .map_err(|_| ChildError::Deadline)?
                .ok_or(ChildError::ParentNotLive)?,
            )
        } else {
            None
        };

        // Match the enqueue/Core observation lock order. Holding Core across
        // the registry commit prevents a terminal accepted by Connect (even if
        // its owner task hasn't woken up yet) from racing a successful create.
        let (open, core, scope_live) = timeout_at(deadline, async {
            let open = origin.source.outbound_open.lock().await;
            let core = origin.source.runtime.lock().await;
            let scope_live = match &scope {
                Some(scope) => Some(scope.lock_live().await),
                None => None,
            };
            (open, core, scope_live)
        })
        .await
        .map_err(|_| ChildError::Deadline)?;
        let mut book = roots.lock();
        let now = Instant::now();
        if now >= deadline {
            return Err(ChildError::Deadline);
        }
        let elapsed = now.duration_since(roots.clock);
        roots.prune(&mut book, elapsed);
        if book.closed {
            return Err(ChildError::Closed);
        }
        if !book.live.get(&parent.runtime).is_some_and(|live| {
            let control = live.control.borrow();
            control.stop.is_none() && !control.revoked
        }) || scope_live.as_ref().is_some_and(|live| !**live)
            || !*open
            || *origin.source.cancellation.borrow()
            || origin.source.sender.is_closed()
            || !core.admission().ready_generation().is_some_and(|ready| {
                ready.same_admission(origin.pin.admitted())
                    && origin
                        .source
                        .route_peer
                        .get()
                        .is_some_and(|peer| ready.same_admission(peer))
            })
            || !core
                .invocation_lifecycle(&parent.invocation)
                .is_some_and(|call| {
                    matches!(
                        call.stage(),
                        InvocationStage::Dispatched
                            | InvocationStage::Accepted
                            | InvocationStage::Running
                    ) && call.cancellation_request().is_none()
                })
        {
            return Err(ChildError::ParentNotLive);
        }
        if let Some(wire) = &wire {
            if let Some((digest, handle)) = book.live[&parent.runtime].wire_children.get(&wire.key)
            {
                if *digest != wire.digest {
                    return Err(ChildError::IdempotencyConflict);
                }
                return Ok((handle.clone(), false));
            }
            if book
                .live
                .values()
                .map(|live| live.wire_children.len())
                .sum::<usize>()
                >= roots.capacity
            {
                return Err(ChildError::Capacity);
            }
        }
        roots.check_record_capacity(&book)?;
        let n = next_id(&roots.next).ok_or(ChildError::Capacity)?;
        let suffix = format!("{}-{n}", roots.serial);
        let handle = ChildHandle {
            epoch: roots.epoch.clone(),
            runtime: RuntimeId::new(format!("{ROOT_ID_PREFIX}child-runtime-{suffix}"))
                .expect("local child runtime ID"),
            task: TaskId::new(format!("{ROOT_ID_PREFIX}child-task-{suffix}"))
                .expect("local child task ID"),
        };
        let snapshot = roots
            .registry
            .get(&roots.owner, &parent.runtime, elapsed)
            .map_err(|_| ChildError::ParentNotLive)?;
        if snapshot.state != RootState::Running
            || snapshot.cancel_requested
            || !matches!(snapshot.tasks.get(&parent.task), Some(TaskState::Accepted))
        {
            return Err(ChildError::ParentNotLive);
        }
        let created = roots
            .registry
            .create_child(
                roots.owner.clone(),
                &parent.runtime,
                IdempotencyKey::new(format!("child-{n}")).expect("local child key"),
                handle.runtime.clone(),
                handle.task.clone(),
                CausalContext {
                    parent_invocation_id: Some(parent.invocation.clone()),
                    parent_task_id: Some(parent.task.clone()),
                    ..Default::default()
                },
                elapsed,
            )
            .map_err(|error| match error {
                RegistryError::Capacity => ChildError::Capacity,
                other => unreachable!("validated live parent and unique IDs: {other}"),
            })?;
        assert!(
            matches!(created, CreateResult::Created(_)),
            "unique local child key"
        );
        roots.transition(&handle.runtime, RootState::Starting, elapsed);
        let (stop, receiver) = watch::channel(None);
        book.children.insert(
            handle.runtime.clone(),
            LiveChild {
                parent: parent.runtime.clone(),
                stop,
            },
        );
        if let Some(wire) = &wire {
            book.live
                .get_mut(&parent.runtime)
                .expect("live parent at commit")
                .wire_children
                .insert(wire.key.clone(), (wire.digest, handle.clone()));
            book.wire_tasks.insert(
                handle.task.clone(),
                WireTask {
                    runtime: handle.runtime.clone(),
                    session: Arc::downgrade(&origin.source.route_peer),
                },
            );
        }
        let diagnostic_parent =
            (wire.is_none() && self.diagnostics.is_some()).then(|| parent.invocation.clone());
        if let Some((sink, parent)) = self.diagnostics.as_deref().zip(diagnostic_parent.as_ref()) {
            sink.record(router_core::DiagnosticEvent::child_runtime(
                parent.clone(),
                handle.runtime.clone(),
                router_core::ChildDiagnostic::Admitted,
            ));
        }
        tokio::spawn(run_child(
            self.clone(),
            handle.clone(),
            input,
            deadline,
            receiver,
            wire,
            diagnostic_parent,
        ));
        Ok((handle, true))
    }
}

impl RouteOwner {
    /// Query this owner's retained child outcome, with the same expiry as roots.
    pub fn child_status(&self, handle: &ChildHandle) -> Result<RootStatus, ChildError> {
        let roots = &self.state.roots;
        if !Arc::ptr_eq(&roots.epoch, &handle.epoch) {
            return Err(ChildError::ForeignHandle);
        }
        roots
            .status(&handle.runtime, &handle.task)
            .map_err(Into::into)
    }
}

async fn run_child(
    state: Arc<State>,
    handle: ChildHandle,
    input: ValidatedJsonPayload,
    deadline: Instant,
    mut stop: watch::Receiver<Option<(Stop, Instant)>>,
    wire: Option<WireChild>,
    diagnostic_parent: Option<InvocationId>,
) {
    let roots = &state.roots;
    let profile = roots
        .child_profile
        .as_ref()
        .expect("accepted child profile");
    let start_control = stop.clone();
    let mut started = false;
    let diagnostics = state.diagnostics.as_deref().zip(diagnostic_parent.as_ref());
    let (start, terminal) = match wire {
        Some(wire) => (Some(wire.start), Some(wire.terminal)),
        None => (None, None),
    };
    let executor = async {
        if let Some(start) = start {
            // Once accepted, loss of the original stream does not revoke the child.
            let _ = start.await;
        }
        {
            let _book = roots.lock();
            let now = Instant::now();
            if interrupted(*start_control.borrow(), deadline, now, false).is_some() {
                return None;
            }
            roots.transition(
                &handle.runtime,
                RootState::Running,
                now.duration_since(roots.clock),
            );
            started = true;
            if let Some((sink, parent)) = diagnostics {
                sink.record(router_core::DiagnosticEvent::child_runtime(
                    parent.clone(),
                    handle.runtime.clone(),
                    router_core::ChildDiagnostic::Started,
                ));
            }
        }
        let context = ChildContext {
            profile_id: profile.id.clone(),
            entrypoint: profile.entrypoint.clone(),
            config_generation_id: profile.config_generation_id.clone(),
            deadline: deadline.into_std(),
        };
        Some((profile.execute)(context, input).await)
    };
    let completed = tokio::select! {
        biased;
        _ = stop.wait_for(Option::is_some) => Ok(None),
        _ = sleep_until(deadline) => Ok(None),
        result = AssertUnwindSafe(executor).catch_unwind() => result,
    };
    let outcome = match completed {
        Ok(None) => None,
        Ok(Some(Ok(payload))) if profile.validate(PayloadRole::Output, &payload).is_ok() => {
            Some(outcome(
                OutcomeKind::Succeeded,
                None,
                ExecutionKnowledge::Completed,
                Some(payload),
            ))
        }
        Ok(Some(Err(cause))) => Some(outcome(
            OutcomeKind::Failed,
            Some(cause),
            ExecutionKnowledge::Completed,
            None,
        )),
        _ => Some(outcome(
            OutcomeKind::Failed,
            Some(Cause::InternalError),
            ExecutionKnowledge::Completed,
            None,
        )),
    };
    let mut book = roots.lock();
    let now = Instant::now();
    let outcome = interrupted(*stop.borrow(), deadline, now, started)
        .or(outcome)
        .expect("child either completed or was stopped");
    let wire_outcome = terminal.as_ref().map(|_| outcome.clone());
    let diagnostic = diagnostics.map(|(sink, parent)| {
        (
            sink,
            router_core::DiagnosticEvent::child_runtime(
                parent.clone(),
                handle.runtime.clone(),
                router_core::ChildDiagnostic::Terminal,
            )
            .with_terminal_facts(&outcome),
        )
    });
    roots.record_outcome(
        &mut book,
        &handle.runtime,
        &handle.task,
        outcome,
        now.duration_since(roots.clock),
    );
    book.children.remove(&handle.runtime);
    if let Some((sink, event)) = diagnostic {
        sink.record(event);
    }
    if let Some((terminal, outcome)) = terminal.zip(wire_outcome) {
        let _ = terminal.send(outcome);
    }
}

fn interrupted(
    stop: Option<(Stop, Instant)>,
    deadline: Instant,
    now: Instant,
    started: bool,
) -> Option<TerminalOutcome> {
    let (kind, cause) = match stop {
        Some((Stop::Cancel, at)) if at < deadline => (OutcomeKind::Cancelled, Cause::Cancelled),
        Some((Stop::Close, at)) if at < deadline => (OutcomeKind::Failed, Cause::RouterShutdown),
        _ if now >= deadline => (OutcomeKind::Failed, Cause::Deadline),
        _ => return None,
    };
    let execution = if started {
        ExecutionKnowledge::PossiblyStarted
    } else {
        ExecutionKnowledge::NotStarted
    };
    Some(outcome(kind, Some(cause), execution, None))
}

fn outcome(
    outcome: OutcomeKind,
    cause: Option<Cause>,
    execution: ExecutionKnowledge,
    result: Option<JsonPayload>,
) -> TerminalOutcome {
    TerminalOutcome {
        outcome,
        cause,
        execution,
        result,
        safe_message: None,
        diagnostic_id: None,
        retry_hint: false,
        target_code_namespace: None,
        target_code: None,
    }
}
