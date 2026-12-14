//! Host-owned root admission and retention. Connect owns invocation timing
//! and execution knowledge; the registry owns the result read by the host.

use std::{
    collections::HashMap,
    fmt,
    sync::{
        Arc, Mutex, MutexGuard, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use prost::Message;
use router_core::{
    CauseCategory as Cause, ConnectRuntime, ExecutionKnowledge, InvocationId, InvocationOutputMode,
    InvocationTiming, JsonPayload, OpaqueId, OutcomeKind, RuntimeId, TaskId, TerminalOutcome,
};
use router_runtime::{
    CreateResult, Error as RegistryError, IdempotencyKey, Owner, RuntimeRegistry, TaskState,
};
use startup_config::{ConfigGenerationId, PinnedRouteExecution, ValidatedSnapshot};
use tokio::{
    sync::{Notify, Semaphore, watch},
    time::{Instant, sleep, sleep_until, timeout_at},
};

use super::{RouteOwner, RouteOwnerLimits, State};
use crate::{
    ClientBody, ClientFrame, Command, ConnectSender, Id, InvocationRequest, TransportError,
    route_dispatch::terminal_or_closed, wire,
};

pub use router_runtime::RuntimeState as RootState;
mod branches;
mod children;
mod wire_work;

pub(super) use branches::BranchGroups;
pub use branches::{
    BranchGroupError, BranchGroupHandle, BranchGroupRequest, BranchGroupStatus, BranchStatus,
    RoutedBranch,
};
pub use children::{ChildContext, ChildError, ChildHandle, ChildProfile, ChildRequest};
pub(super) use wire_work::WireWork;

/// A local capability tied to one RouteOwner epoch. Dropping it does not cancel work.
#[derive(Clone, Debug)]
pub struct RootHandle {
    epoch: Arc<()>,
    runtime: RuntimeId,
    task: TaskId,
    invocation: InvocationId,
}

impl RootHandle {
    pub fn runtime_id(&self) -> &RuntimeId {
        &self.runtime
    }

    pub fn task_id(&self) -> &TaskId {
        &self.task
    }

    pub fn invocation_id(&self) -> &InvocationId {
        &self.invocation
    }
}

/// Select a configured unary operation with admitted JSON input. Timeout must
/// be positive and no greater than the owner timeout, and includes admission.
pub struct RootRequest<'a> {
    pub module_id: &'a str,
    pub capability_id: &'a str,
    pub operation_id: &'a str,
    pub input: &'a JsonPayload,
    pub timeout: Duration,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RootStatus {
    pub state: RootState,
    pub outcome: Option<TerminalOutcome>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RootError {
    InvalidRequest,
    AdmissionRejected,
    Deadline,
    Capacity,
    Closed,
    ForeignHandle,
    NotFound,
    ResultExpired,
}

impl fmt::Display for RootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidRequest => "invalid host root request",
            Self::AdmissionRejected => "host root operation was not admitted",
            Self::Deadline => "host root deadline elapsed before acceptance",
            Self::Capacity => "host root capacity exhausted",
            Self::Closed => "host root owner is closed",
            Self::ForeignHandle => "root handle belongs to another owner",
            Self::NotFound => "root handle is no longer retained",
            Self::ResultExpired => "root result has expired",
        })
    }
}
impl std::error::Error for RootError {}

static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);
const ROOT_ID_PREFIX: &str = "host-root-";

pub(super) fn is_root_id(id: &str) -> bool {
    id.starts_with(ROOT_ID_PREFIX)
}

struct Book {
    closed: bool,
    sweep_started: bool,
    live: HashMap<RuntimeId, Live>,
    children: HashMap<RuntimeId, children::LiveChild>,
    wire_tasks: HashMap<TaskId, WireTask>,
    // Only the registry retains outcomes. This index reserves the record quota
    // through both retention windows, even under rapid terminal turnover.
    retired: HashMap<RuntimeId, Duration>,
}

struct WireTask {
    runtime: RuntimeId,
    session: Weak<std::sync::OnceLock<router_core::AdmittedGeneration>>,
}

struct Live {
    handle: RootHandle,
    wire_children: HashMap<IdempotencyKey, ([u8; 32], ChildHandle)>,
    module: String,
    source: ConnectSender,
    control: watch::Sender<Control>,
    origin: Option<children::ParentOrigin>,
}

#[derive(Clone, Copy)]
enum Stop {
    Cancel,
    Close,
}

#[derive(Clone, Copy, Default)]
struct Control {
    stop: Option<(Stop, Instant)>,
    revoked: bool,
}

impl Live {
    fn stop(&self, reason: Stop) {
        self.control.send_if_modified(|control| {
            if control.stop.is_some() || control.revoked {
                return false;
            }
            control.stop = Some((reason, Instant::now()));
            true
        });
    }
}

pub(super) struct Roots {
    epoch: Arc<()>,
    serial: u64,
    clock: Instant,
    owner: Owner,
    config: ConfigGenerationId,
    next: AtomicU64,
    registry: RuntimeRegistry,
    child_profile: Option<children::PinnedProfile>,
    book: Mutex<Book>,
    admission: Semaphore,
    max_active: usize,
    max_active_total: usize,
    max_per_module: usize,
    capacity: usize,
    retention: Duration,
    grace: Duration,
    shutdown_budget: Duration,
    changed: Notify,
}

impl Roots {
    pub(super) fn has_child_profile(&self) -> bool {
        self.child_profile.is_some()
    }

    pub(super) fn wire_parent(
        &self,
        source: &ConnectSender,
        causal: Option<&wire::CausalContext>,
    ) -> Option<RootHandle> {
        let causal = causal?;
        let runtime = RuntimeId::new(&causal.runtime_id.as_ref()?.value).ok()?;
        let book = self.lock();
        let live = book.live.get(&runtime)?;
        let handle = &live.handle;
        if book.closed
            || !Arc::ptr_eq(&source.route_peer, &live.source.route_peer)
            || causal.parent_invocation_id.as_ref()?.value != handle.invocation.as_str()
            || causal
                .parent_task_id
                .as_ref()
                .is_some_and(|task| task.value != handle.task.as_str())
        {
            return None;
        }
        Some(handle.clone())
    }

    pub(super) fn new(
        snapshot: &ValidatedSnapshot,
        owner_limits: &RouteOwnerLimits,
        capacity: usize,
        child_profile: Option<&ChildProfile>,
    ) -> Result<Self, TransportError> {
        let config = snapshot.limits();
        let max_active = usize::try_from(
            config
                .active_root_runtimes
                .min(config.active_invocations_per_router),
        )
        .unwrap_or(usize::MAX)
        .min(capacity)
        .min(owner_limits.max_scopes);
        if !(1..=Semaphore::MAX_PERMITS).contains(&max_active) {
            return Err(TransportError::InvalidLimits);
        }
        let clock = Instant::now();
        let retention = Duration::from_secs(config.terminal_task_retention_seconds);
        let grace =
            Duration::from_secs(config.cancellation_grace_seconds).min(owner_limits.timeout);
        let shutdown_budget =
            Duration::from_secs(config.graceful_shutdown_seconds).min(owner_limits.timeout);
        retention
            .checked_mul(2)
            .and_then(|span| clock.checked_add(span))
            .ok_or(TransportError::InvalidLimits)?;
        let epoch = next_id(&NEXT_EPOCH).ok_or(TransportError::InvalidLimits)?;
        let config_generation =
            ConfigGenerationId::new(format!("host-root-config-{epoch}")).expect("local config ID");
        let child_profile = child_profile
            .map(|profile| profile.pin(snapshot, config_generation.clone()))
            .transpose()?;
        let max_active_total = if child_profile.is_some() {
            usize::try_from(config.active_invocations_per_router)
                .unwrap_or(usize::MAX)
                .min(capacity)
        } else {
            max_active
        };
        let registry = RuntimeRegistry::new(router_runtime::Limits {
            active_root_runtimes: max_active,
            max_child_depth: 1,
            children_per_parent: usize::try_from(config.children_per_parent).unwrap_or(usize::MAX),
            active_runtimes: max_active_total,
            active_tasks: max_active_total,
            idempotency_keys: capacity,
            terminal_retention: retention,
            // Internal keys are never reused. Their metadata must expire no
            // later than the associated result-expired marker.
            dedup_window: retention,
        })
        .map_err(|_| TransportError::InvalidLimits)?;
        Ok(Self {
            epoch: Arc::new(()),
            serial: epoch,
            clock,
            owner: Owner::new(format!("host-root-{epoch}")).expect("local owner ID"),
            config: config_generation,
            next: AtomicU64::new(1),
            registry,
            child_profile,
            book: Mutex::new(Book {
                closed: false,
                sweep_started: false,
                live: HashMap::new(),
                children: HashMap::new(),
                wire_tasks: HashMap::new(),
                retired: HashMap::new(),
            }),
            admission: Semaphore::new(max_active),
            max_active,
            max_active_total,
            max_per_module: usize::try_from(config.active_invocations_per_module)
                .unwrap_or(usize::MAX),
            capacity,
            retention,
            grace,
            shutdown_budget,
            changed: Notify::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Book> {
        self.book.lock().expect("root owner lock poisoned")
    }

    fn prune(&self, book: &mut Book, now: Duration) {
        book.retired.retain(|_, until| now < *until);
        book.wire_tasks.retain(|_, task| {
            task.session.strong_count() != 0
                && (book.children.contains_key(&task.runtime)
                    || book.retired.contains_key(&task.runtime))
        });
        self.registry
            .prune_expired(now)
            .expect("serialized root clock");
    }

    fn check_capacity(&self, book: &Book, module: &str) -> Result<(), RootError> {
        self.check_record_capacity(book)?;
        if book.live.len() >= self.max_active
            || book
                .live
                .values()
                .filter(|live| live.module == module)
                .count()
                >= self.max_per_module
        {
            return Err(RootError::Capacity);
        }
        Ok(())
    }

    fn check_record_capacity(&self, book: &Book) -> Result<(), RootError> {
        if book.closed {
            return Err(RootError::Closed);
        }
        let active = book.live.len() + book.children.len();
        if active + book.retired.len() >= self.capacity || active >= self.max_active_total {
            return Err(RootError::Capacity);
        }
        Ok(())
    }

    fn verify(&self, handle: &RootHandle) -> Result<(), RootError> {
        if Arc::ptr_eq(&self.epoch, &handle.epoch) {
            Ok(())
        } else {
            Err(RootError::ForeignHandle)
        }
    }

    fn transition(&self, runtime: &RuntimeId, state: RootState, now: Duration) {
        self.registry
            .transition(&self.owner, runtime, state, now)
            .expect("valid host runtime transition");
    }

    fn settle(&self, handle: &RootHandle, outcome: TerminalOutcome) {
        let mut book = self.lock();
        let now = self.clock.elapsed();
        self.record_outcome(&mut book, &handle.runtime, &handle.task, outcome, now);
        book.live.remove(&handle.runtime);
    }

    fn record_outcome(
        &self,
        book: &mut Book,
        runtime: &RuntimeId,
        task: &TaskId,
        outcome: TerminalOutcome,
        now: Duration,
    ) {
        let state = match outcome.outcome {
            OutcomeKind::Succeeded => RootState::Succeeded,
            OutcomeKind::Failed => RootState::Failed,
            OutcomeKind::Cancelled => RootState::Cancelled,
            OutcomeKind::Unknown => RootState::Unknown,
        };
        self.registry
            .complete_task(&self.owner, runtime, task, outcome, now)
            .expect("valid host runtime outcome");
        self.transition(runtime, state, now);
        book.retired
            .insert(runtime.clone(), now + self.retention * 2);
        self.changed.notify_waiters();
    }

    pub(super) fn begin_close(&self) {
        let mut book = self.lock();
        book.closed = true;
        for live in book.live.values() {
            live.stop(Stop::Close);
        }
        for child in book.children.values() {
            child.stop(Stop::Close);
        }
    }

    pub(super) fn shutdown_budget(&self) -> Duration {
        self.shutdown_budget
    }

    pub(super) async fn drained(&self) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let empty = {
                let book = self.lock();
                book.live.is_empty() && book.children.is_empty()
            };
            if empty {
                break;
            }
            changed.await;
        }
    }

    pub(super) fn shutdown(&self) {
        let _book = self.lock();
        self.registry
            .shutdown(self.clock.elapsed())
            .expect("all roots settled");
    }
}

impl RouteOwner {
    /// Accept one configured unary root. Once accepted, the owner drives it to
    /// terminal independently of host updates and the lifetime of the handle.
    /// Queue/connection failure after acceptance is an outcome on that handle.
    pub async fn start_root(&self, request: RootRequest<'_>) -> Result<RootHandle, RootError> {
        let roots = &self.state.roots;
        if request.timeout.is_zero() || request.timeout > self.state.timeout {
            return Err(RootError::InvalidRequest);
        }
        let deadline = Instant::now()
            .checked_add(request.timeout)
            .ok_or(RootError::InvalidRequest)?;
        deadline
            .checked_add(roots.grace)
            .ok_or(RootError::InvalidRequest)?;
        let _admission = roots
            .admission
            .try_acquire()
            .map_err(|_| RootError::Capacity)?;
        {
            let mut book = roots.lock();
            roots.prune(&mut book, roots.clock.elapsed());
            roots.check_capacity(&book, request.module_id)?;
        }
        let n = next_id(&roots.next).ok_or(RootError::Capacity)?;
        // The owner serial and root sequence are bounded, nonwrapping counters.
        // Configuration generation IDs are independent and may fill all 128 bytes.
        let suffix = format!("{}-{n}", roots.serial);
        let handle = RootHandle {
            epoch: roots.epoch.clone(),
            runtime: RuntimeId::new(format!("{ROOT_ID_PREFIX}runtime-{suffix}"))
                .expect("local runtime ID"),
            task: TaskId::new(format!("{ROOT_ID_PREFIX}task-{suffix}")).expect("local task ID"),
            invocation: InvocationId::new(format!("{ROOT_ID_PREFIX}invocation-{suffix}"))
                .expect("local invocation ID"),
        };
        let (pin, source) = timeout_at(deadline, async {
            let sessions = self.state.sessions.lock().await;
            let startup = sessions
                .admit_startup(roots.config.clone())
                .await
                .map_err(|_| RootError::AdmissionRejected)?;
            let pin = startup
                .admit_host_invocation(
                    handle.invocation.clone(),
                    request.module_id,
                    request.capability_id,
                    request.operation_id,
                )
                .map_err(|_| RootError::AdmissionRejected)?;
            let source = sessions
                .sender_for_pin(&pin)
                .await
                .ok_or(RootError::AdmissionRejected)?;
            Ok((pin, source))
        })
        .await
        .map_err(|_| RootError::Deadline)??;
        let timing = InvocationTiming::new(Some(deadline.into_std()), roots.grace);
        let mut parent = InvocationRequest::from_pinned_route(&pin, request.input, timing)
            .map_err(|_| RootError::AdmissionRejected)?;
        if parent.output_mode != InvocationOutputMode::Unary {
            return Err(RootError::AdmissionRejected);
        }
        parent.invocation.causal = Some(wire::CausalContext {
            runtime_id: Some(Id {
                value: handle.runtime.to_string(),
            }),
            // Reserve enough space to rewrite the remaining budget at enqueue.
            remaining_budget_ms: u32::MAX,
            ..Default::default()
        });
        check_frame_size(&source, &parent)?;

        let (control, receiver) = watch::channel(Control::default());
        let mut book = roots.lock();
        let now = Instant::now();
        if now >= deadline {
            return Err(RootError::Deadline);
        }
        let elapsed = now.duration_since(roots.clock);
        roots.prune(&mut book, elapsed);
        roots.check_capacity(&book, request.module_id)?;
        let created = roots
            .registry
            .create_root(
                roots.owner.clone(),
                IdempotencyKey::new(format!("root-{n}")).expect("local key"),
                handle.runtime.clone(),
                handle.task.clone(),
                elapsed,
            )
            .expect("reserved capacity and unique root IDs");
        debug_assert!(matches!(created, CreateResult::Created(_)));
        roots.transition(&handle.runtime, RootState::Starting, elapsed);
        book.live.insert(
            handle.runtime.clone(),
            Live {
                handle: handle.clone(),
                wire_children: HashMap::new(),
                module: request.module_id.to_owned(),
                source: source.clone(),
                control,
                origin: roots
                    .child_profile
                    .as_ref()
                    .map(|_| children::ParentOrigin {
                        source: source.clone(),
                        pin: pin.target_generation().clone(),
                        deadline,
                    }),
            },
        );
        if !book.sweep_started {
            book.sweep_started = true;
            let state = Arc::downgrade(&self.state);
            tokio::spawn(async move {
                loop {
                    sleep(Duration::from_secs(1)).await;
                    let Some(state) = state.upgrade() else { break };
                    let roots = &state.roots;
                    let mut book = roots.lock();
                    roots.prune(&mut book, roots.clock.elapsed());
                    state.groups.prune();
                }
            });
        }
        // No await between registry acceptance and transferring execution to the owner.
        tokio::spawn(run(
            self.state.clone(),
            handle.clone(),
            source,
            pin,
            parent,
            deadline,
            receiver,
        ));
        Ok(handle)
    }

    /// Read this owner's retained state. ResultExpired lasts one additional
    /// retention window, after which the handle is no longer found.
    pub fn root_status(&self, handle: &RootHandle) -> Result<RootStatus, RootError> {
        let roots = &self.state.roots;
        roots.verify(handle)?;
        roots.status(&handle.runtime, &handle.task)
    }

    /// Request cancellation of this root and its live local children, and wait
    /// for logical route revocation, not remote acknowledgement. Already
    /// dispatched routes keep their ordinary lifetime.
    pub async fn cancel_root(&self, handle: &RootHandle) -> Result<(), RootError> {
        let roots = &self.state.roots;
        roots.verify(handle)?;
        let receiver = {
            let book = roots.lock();
            // Also reach a still-running child if the root has already settled.
            // Match the opaque, never-reused root ID, not a wire causal ID.
            let children_signalled = book.cancel_children(&handle.runtime);
            if let Some(live) = book.live.get(&handle.runtime) {
                live.stop(Stop::Cancel);
                Ok(Some(live.control.subscribe()))
            } else if children_signalled {
                Ok(None)
            } else {
                roots
                    .registry
                    .get(&roots.owner, &handle.runtime, roots.clock.elapsed())
                    .map(|_| None)
                    .map_err(query_error)
            }
        };
        let result = match receiver {
            Ok(Some(mut receiver)) => {
                let _ = receiver.wait_for(|control| control.revoked).await;
                Ok(())
            }
            rest => rest.map(|_| ()),
        };
        // A concurrent success (or an already settled root) may have retired
        // invocation tracking while leaving a live, independently timed lease.
        self.revoke_runtime_transfers(&handle.runtime).await;
        result
    }
}

impl Roots {
    fn status(&self, runtime: &RuntimeId, task: &TaskId) -> Result<RootStatus, RootError> {
        let _book = self.lock();
        self.status_at(runtime, task, self.clock.elapsed())
    }

    fn status_at(
        &self,
        runtime: &RuntimeId,
        task: &TaskId,
        now: Duration,
    ) -> Result<RootStatus, RootError> {
        let mut snapshot = self
            .registry
            .get(&self.owner, runtime, now)
            .map_err(query_error)?;
        let outcome = match snapshot.tasks.remove(task).expect("owner task") {
            TaskState::Accepted => None,
            TaskState::Terminal(outcome) => Some(outcome),
        };
        Ok(RootStatus {
            state: snapshot.state,
            outcome,
        })
    }
}

fn next_id(counter: &AtomicU64) -> Option<u64> {
    let mut current = counter.load(Ordering::Relaxed);
    loop {
        match counter.compare_exchange_weak(
            current,
            current.checked_add(1)?,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => return Some(current),
            Err(actual) => current = actual,
        }
    }
}

fn query_error(error: RegistryError) -> RootError {
    match error {
        RegistryError::ResultExpired => RootError::ResultExpired,
        RegistryError::NotFound => RootError::NotFound,
        other => unreachable!("root owner query failed: {other}"),
    }
}

fn check_frame_size(source: &ConnectSender, request: &InvocationRequest) -> Result<(), RootError> {
    let protocol = *source.protocol.read().expect("protocol lock poisoned");
    let size = ClientFrame {
        protocol: Some(wire::ProtocolVersion {
            major: protocol.major,
            minor: protocol.minor,
        }),
        connection_generation: Some(Id {
            value: source
                .generation_id
                .read()
                .expect("generation lock poisoned")
                .clone(),
        }),
        message_id: Some(Id {
            value: format!("router-{}", u64::MAX),
        }),
        body: Some(ClientBody::Invocation(request.invocation.clone())),
    }
    .encoded_len();
    let data_limit = source.max_outbound_bytes / 4 * 3 + source.max_outbound_bytes % 4 * 3 / 4;
    if size > source.max_frame_bytes.min(data_limit) {
        return Err(RootError::InvalidRequest);
    }
    Ok(())
}

pub(crate) struct DispatchGate<'a> {
    roots: &'a Roots,
    handle: &'a RootHandle,
}

pub(crate) struct EnqueueGuard<'a> {
    gate: &'a DispatchGate<'a>,
    _book: MutexGuard<'a, Book>,
}

impl DispatchGate<'_> {
    pub(crate) fn check<'a>(
        &'a self,
        source: &ConnectSender,
        runtime: &ConnectRuntime,
        pin: &PinnedRouteExecution,
        frame: &mut ClientFrame,
        timing: InvocationTiming,
    ) -> Result<EnqueueGuard<'a>, TransportError> {
        let book = self.roots.lock();
        let live = &book.live[&self.handle.runtime];
        if book.closed || live.control.borrow().stop.is_some() {
            return Err(TransportError::AdmissionRejected);
        }
        let ready = runtime.admission().ready_generation().filter(|ready| {
            !*source.cancellation.borrow()
                && !source.sender.is_closed()
                && source
                    .route_peer
                    .get()
                    .is_some_and(|peer| ready.same_admission(peer))
                && ready.same_admission(pin.target_generation().admitted())
        });
        if ready.is_none() {
            return Err(TransportError::NotReady);
        }
        let now = Instant::now().into_std();
        if timing.is_expired(now) {
            return Err(TransportError::InvocationDeadline);
        }
        let Some(ClientBody::Invocation(invocation)) = &mut frame.body else {
            unreachable!("root invocation frame");
        };
        invocation
            .causal
            .as_mut()
            .expect("root causal context")
            .remaining_budget_ms = timing
            .remaining_budget(now)
            .expect("root deadline")
            .as_millis()
            .clamp(1, u32::MAX.into()) as u32;
        Ok(EnqueueGuard {
            gate: self,
            _book: book,
        })
    }
}

impl EnqueueGuard<'_> {
    pub(crate) fn dispatched(self) {
        self.gate.roots.transition(
            &self.gate.handle.runtime,
            RootState::Running,
            self.gate.roots.clock.elapsed(),
        );
    }
}

async fn run(
    state: Arc<State>,
    handle: RootHandle,
    source: ConnectSender,
    pin: PinnedRouteExecution,
    parent: InvocationRequest,
    deadline: Instant,
    mut control: watch::Receiver<Control>,
) {
    let roots = &state.roots;
    let runtime_id = OpaqueId::new(handle.runtime.as_str()).expect("local runtime ID");
    let gate = DispatchGate {
        roots,
        handle: &handle,
    };
    let sent = state.scopes.publish_parent(&source, pin.execution().clone(), runtime_id.clone(), async {
        // Only race the send, not post-enqueue scope binding. There is no
        // suspension between the guarded enqueue and a successful send result.
        tokio::select! {
            biased;
            _ = control.wait_for(|state| state.stop.is_some()) => Err(TransportError::AdmissionRejected),
            result = timeout_at(deadline, source.send_admitted_inner(&pin, parent, Some(&gate))) => {
                result.unwrap_or(Err(TransportError::InvocationDeadline))
            }
        }
    }).await;
    drop(pin);

    let outcome = match &sent {
        Ok(()) => {
            wait_for_outcome(
                &state,
                &handle,
                &source,
                &runtime_id,
                deadline,
                &mut control,
            )
            .await
        }
        Err(error) => before_enqueue(error, control.borrow().stop, deadline),
    };
    state.scopes.revoke_runtime(&runtime_id).await;
    let outcome = if sent.is_ok() {
        if control.borrow().stop.is_some() {
            source.revoke_transfer_runtime(&handle.runtime).await;
        }
        // Preserve any Core terminal accepted before disconnect (or during
        // revocation). Retire the Core entry atomically with the final read.
        let mut runtime = source.runtime.lock().await;
        let terminal =
            source.retire_transfer_invocation(&mut runtime, &handle.runtime, &handle.invocation);
        source
            .active_permits
            .lock()
            .expect("active permits lock poisoned")
            .remove(handle.invocation.as_str());
        terminal.unwrap_or(outcome)
    } else {
        outcome
    };
    roots.settle(&handle, outcome);
}

async fn wait_for_outcome(
    state: &State,
    handle: &RootHandle,
    source: &ConnectSender,
    runtime: &OpaqueId,
    deadline: Instant,
    control: &mut watch::Receiver<Control>,
) -> TerminalOutcome {
    let terminal = terminal_or_closed(source, &handle.invocation);
    tokio::pin!(terminal);
    let stop = tokio::select! {
        biased;
        outcome = &mut terminal => return outcome,
        result = control.wait_for(|state| state.stop.is_some()) => result.expect("live root control").stop,
        _ = sleep_until(deadline) => None,
    };
    state.scopes.revoke_runtime(runtime).await;
    source.revoke_transfer_runtime(&handle.runtime).await;
    {
        let roots = &state.roots;
        let book = roots.lock();
        let now = roots.clock.elapsed();
        if stop.is_some() {
            roots
                .registry
                .request_cancel(&roots.owner, &handle.runtime, now)
                .expect("live root");
        } else {
            roots.transition(&handle.runtime, RootState::Cancelling, now);
        }
        book.live[&handle.runtime]
            .control
            .send_modify(|control| control.revoked = true);
    }
    if stop.is_some_and(|(_, at)| at < deadline) {
        // Connect records intent even if the control lane is full, then drives
        // grace and releases the invocation permit. Deadline cancellation is
        // already owned by the same timer.
        tokio::select! {
            biased;
            outcome = &mut terminal => return outcome,
            _ = source.send(Command::Cancel { invocation_id: handle.invocation.clone(), reason: "root cancelled".into() }) => {},
        }
    }
    terminal.await
}

fn before_enqueue(
    error: &TransportError,
    stop: Option<(Stop, Instant)>,
    deadline: Instant,
) -> TerminalOutcome {
    let (outcome, cause) = match stop {
        Some((Stop::Cancel, at)) if at < deadline => (OutcomeKind::Cancelled, Cause::Cancelled),
        Some((Stop::Close, at)) if at < deadline => (OutcomeKind::Failed, Cause::RouterShutdown),
        Some(_) => (OutcomeKind::Failed, Cause::Deadline),
        None => (
            OutcomeKind::Failed,
            match error {
                TransportError::InvocationDeadline => Cause::Deadline,
                TransportError::InvocationCapacity | TransportError::QueueFull => {
                    Cause::ResourceExhausted
                }
                TransportError::NotReady | TransportError::QueueClosed => Cause::TransportLost,
                TransportError::AdmissionRejected => Cause::Unavailable,
                _ => Cause::InternalError,
            },
        ),
    };
    TerminalOutcome {
        outcome,
        cause: Some(cause),
        execution: ExecutionKnowledge::NotStarted,
        result: None,
        safe_message: None,
        diagnostic_id: None,
        retry_hint: false,
        target_code_namespace: None,
        target_code: None,
    }
}
