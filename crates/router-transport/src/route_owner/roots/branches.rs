//! Trusted host BranchGroups attached to a live registry-backed root.

use super::*;
use crate::route_dispatch::{
    RouteCancellation, RouteScope, admission_cause, cancelled_before_dispatch,
    next_routed_invocation, rejected, terminal_or_closed,
};
use futures_util::stream::{FuturesUnordered, StreamExt};
use router_core::{
    BranchGroupDiagnostic as Phase, BranchGroupId, BranchId, DiagnosticEvent, DiagnosticJoin,
    DiagnosticJoinPolicy, DiagnosticSink,
};
use router_runtime::{BranchJoin, JoinPolicy};
use startup_config::TrustedRouteSource;
use std::collections::{HashSet, VecDeque};

#[derive(Clone, Debug)]
pub struct RoutedBranch<'a> {
    pub id: BranchId,
    pub route_id: &'a str,
    pub input: &'a JsonPayload,
    /// Optional tighter timeout, measured from the start of group admission.
    pub timeout: Option<Duration>,
}

#[derive(Clone, Debug)]
pub struct BranchGroupRequest<'a> {
    pub id: BranchGroupId,
    pub join: JoinPolicy,
    pub max_parallelism: usize,
    pub timeout: Duration,
    pub branches: &'a [RoutedBranch<'a>],
}

#[derive(Clone, Debug)]
pub struct BranchGroupHandle {
    parent: RootHandle,
    id: BranchGroupId,
}

impl BranchGroupHandle {
    pub fn group_id(&self) -> &BranchGroupId {
        &self.id
    }

    pub fn runtime_id(&self) -> &RuntimeId {
        self.parent.runtime_id()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchStatus {
    pub id: BranchId,
    /// Router-assigned correlation ID. Allocation does not imply enqueue.
    pub invocation_id: InvocationId,
    pub outcome: Option<TerminalOutcome>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchGroupStatus {
    pub join: BranchJoin,
    /// Admission order, including queued branches and sent branches still draining.
    pub branches: Vec<BranchStatus>,
}

impl BranchGroupStatus {
    pub fn is_partial(&self) -> bool {
        self.branches.iter().any(|branch| branch.outcome.is_none())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BranchGroupError {
    ForeignHandle,
    ParentNotLive,
    InvalidRequest,
    Capacity,
    Deadline,
    Closed,
    Duplicate,
    BranchRejected { branch: BranchId, cause: Cause },
    NotFound,
    ResultExpired,
}

impl fmt::Display for BranchGroupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "branch group: {self:?}")
    }
}

impl std::error::Error for BranchGroupError {}

type Key = (RuntimeId, BranchGroupId);
static NEXT_GROUP_CORRELATION: AtomicU64 = AtomicU64::new(1);

struct GroupTrace {
    correlation: u64,
    parent: InvocationId,
}

impl GroupTrace {
    fn event(&self, phase: Phase, invocation: Option<InvocationId>) -> DiagnosticEvent {
        DiagnosticEvent::branch_group(
            self.parent.clone(),
            Some(self.correlation),
            phase,
            invocation,
        )
    }
}

struct Record {
    parent: watch::Receiver<Control>,
    live: Option<(usize, Arc<RouteCancellation>)>,
    status: Option<BranchGroupStatus>,
    remaining: usize,
    drained_at: Option<Instant>,
    trace: Option<GroupTrace>,
}

pub(in crate::route_owner) struct BranchGroups {
    records: Mutex<HashMap<Key, Record>>,
    admission: Semaphore,
    changed: Notify,
    capacity: usize,
    fanout: usize,
    per_runtime: usize,
    router_slots: Semaphore,
    module_slots: HashMap<String, Semaphore>,
    retention: Duration,
    diagnostics: Option<Arc<DiagnosticSink>>,
}

impl BranchGroups {
    pub(in crate::route_owner) fn new(
        snapshot: &ValidatedSnapshot,
        limits: &RouteOwnerLimits,
        diagnostics: Option<Arc<DiagnosticSink>>,
    ) -> Self {
        let config = snapshot.limits();
        let size = |value| usize::try_from(value).unwrap_or(usize::MAX);
        let slots = |value| Semaphore::new(size(value).min(Semaphore::MAX_PERMITS));
        Self {
            records: Mutex::new(HashMap::new()),
            admission: Semaphore::new(limits.max_dispatches),
            changed: Notify::new(),
            capacity: limits.max_requests,
            fanout: size(config.branch_fanout),
            per_runtime: size(config.active_branches_per_runtime),
            router_slots: slots(config.active_invocations_per_router),
            module_slots: snapshot
                .config()
                .modules()
                .keys()
                .map(|id| (id.clone(), slots(config.active_invocations_per_module)))
                .collect(),
            retention: Duration::from_secs(config.terminal_task_retention_seconds),
            diagnostics,
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<Key, Record>> {
        self.records.lock().expect("branch groups lock poisoned")
    }

    fn prune_records(&self, records: &mut HashMap<Key, Record>) {
        let now = Instant::now();
        records.retain(|_, record| {
            let Some(at) = record.drained_at else {
                return true;
            };
            let age = now.duration_since(at);
            if age >= self.retention {
                record.status = None;
            }
            // Even after expiry a still-live parent cannot reuse an accepted ID.
            age < self.retention * 2 || record.parent.has_changed().is_ok()
        });
    }

    pub(in crate::route_owner) fn prune(&self) {
        self.prune_records(&mut self.lock());
    }

    pub(in crate::route_owner) async fn begin_close(&self) {
        let live: Vec<_> = self
            .lock()
            .values()
            .filter_map(|record| record.live.as_ref().map(|(_, cancel)| cancel.clone()))
            .collect();
        for cancel in live {
            cancel.request().await;
        }
    }

    pub(in crate::route_owner) async fn drained(&self) {
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            if self.lock().values().all(|record| record.live.is_none()) {
                return;
            }
            changed.await;
        }
    }

    fn record_outcome(
        &self,
        key: &Key,
        index: usize,
        outcome: TerminalOutcome,
        policy: JoinPolicy,
        reply: &mut Option<tokio::sync::oneshot::Sender<BranchGroupStatus>>,
    ) -> bool {
        let mut records = self.lock();
        let record = records.get_mut(key).expect("accepted group");
        let status = record.status.as_mut().expect("live group status");
        let branch = &mut status.branches[index];
        debug_assert!(branch.outcome.is_none());
        let won = outcome.outcome == OutcomeKind::Succeeded
            && policy == JoinPolicy::AnySuccess
            && status.join == BranchJoin::Pending;
        let trace = self.diagnostics.as_deref().zip(record.trace.as_ref());
        if let Some((sink, trace)) = trace {
            sink.record(
                trace
                    .event(Phase::BranchSettled, Some(branch.invocation_id.clone()))
                    .with_terminal_facts(&outcome),
            );
        }
        let mut decision = None;
        if won {
            status.join = BranchJoin::AnySucceeded(branch.id.clone());
            decision = Some((
                DiagnosticJoin::AnySucceeded,
                Some(branch.invocation_id.clone()),
            ));
        }
        branch.outcome = Some(outcome);
        record.remaining -= 1;
        if record.remaining == 0 {
            if status.join == BranchJoin::Pending {
                status.join = match policy {
                    JoinPolicy::All => BranchJoin::AllComplete,
                    JoinPolicy::AnySuccess => BranchJoin::AnyExhausted,
                };
                decision = Some((
                    match policy {
                        JoinPolicy::All => DiagnosticJoin::AllComplete,
                        JoinPolicy::AnySuccess => DiagnosticJoin::AnyExhausted,
                    },
                    None,
                ));
            }
            record.live = None;
            record.drained_at = Some(Instant::now());
            self.changed.notify_waiters();
        }
        if let Some((sink, trace)) = trace {
            if let Some((decision, winner)) = decision {
                sink.record(trace.event(
                    Phase::Joined {
                        decision,
                        remaining: record.remaining,
                    },
                    winner,
                ));
            }
            if record.remaining == 0 {
                sink.record(trace.event(Phase::Drained, None));
            }
        }
        if status.join != BranchJoin::Pending
            && let Some(reply) = reply.take()
        {
            let _ = reply.send(status.clone());
        }
        won
    }
}

struct PreparedBranch {
    index: usize,
    pin: PinnedRouteExecution,
    invocation: InvocationRequest,
    target: ConnectSender,
}

impl RouteOwner {
    /// Preflight the entire group and accept it atomically under a live root.
    /// A rejected submission receives no handle and dispatches no branches.
    pub async fn start_branch_group(
        &self,
        parent: &RootHandle,
        request: BranchGroupRequest<'_>,
    ) -> Result<BranchGroupHandle, BranchGroupError> {
        self.state
            .admit_branch_group(parent, request, self.close.subscribe(), None)
            .await
    }
}

impl State {
    pub(in crate::route_owner) async fn admit_branch_group(
        self: &Arc<Self>,
        parent: &RootHandle,
        request: BranchGroupRequest<'_>,
        close: watch::Receiver<bool>,
        reply: Option<tokio::sync::oneshot::Sender<BranchGroupStatus>>,
    ) -> Result<BranchGroupHandle, BranchGroupError> {
        self.roots
            .verify(parent)
            .map_err(|_| BranchGroupError::ForeignHandle)?;
        let result = self
            .commit_branch_group(parent, request, close, reply)
            .await;
        if let (Some(sink), Err(error)) = (&self.groups.diagnostics, &result) {
            let cause = match error {
                BranchGroupError::InvalidRequest | BranchGroupError::Duplicate => {
                    Cause::InvalidInput
                }
                BranchGroupError::Capacity => Cause::ResourceExhausted,
                BranchGroupError::Deadline => Cause::Deadline,
                BranchGroupError::Closed => Cause::RouterShutdown,
                BranchGroupError::BranchRejected { cause, .. } => *cause,
                _ => Cause::Unavailable,
            };
            sink.record(DiagnosticEvent::branch_group(
                parent.invocation.clone(),
                None,
                Phase::Rejected { cause },
                None,
            ));
        }
        result
    }

    async fn commit_branch_group(
        self: &Arc<Self>,
        parent: &RootHandle,
        request: BranchGroupRequest<'_>,
        close: watch::Receiver<bool>,
        reply: Option<tokio::sync::oneshot::Sender<BranchGroupStatus>>,
    ) -> Result<BranchGroupHandle, BranchGroupError> {
        use BranchGroupError as Error;
        let roots = &self.roots;
        let groups = &self.groups;
        if request.branches.is_empty()
            || request.max_parallelism == 0
            || request.max_parallelism > request.branches.len()
            || request.timeout.is_zero()
            || request.timeout > self.timeout
        {
            return Err(Error::InvalidRequest);
        }
        if request.branches.len() > groups.fanout || request.max_parallelism > groups.per_runtime {
            return Err(Error::Capacity);
        }
        let _admission = groups
            .admission
            .try_acquire()
            .map_err(|_| Error::Capacity)?;
        let mut ids = HashSet::with_capacity(request.branches.len());
        if request.branches.iter().any(|branch| {
            !ids.insert(&branch.id) || branch.timeout.is_some_and(|timeout| timeout.is_zero())
        }) {
            return Err(Error::InvalidRequest);
        }
        let start = Instant::now();
        let deadline = start
            .checked_add(request.timeout)
            .ok_or(Error::InvalidRequest)?;
        let (source, control) = {
            let book = roots.lock();
            if book.closed {
                return Err(Error::Closed);
            }
            let live = book.live.get(&parent.runtime).ok_or(Error::ParentNotLive)?;
            (live.source.clone(), live.control.subscribe())
        };
        let key = (parent.runtime.clone(), request.id.clone());
        {
            let mut records = groups.lock();
            groups.prune_records(&mut records);
            if records.contains_key(&key) {
                return Err(Error::Duplicate);
            }
        }
        let (scope, deadline, prepared, branches) = timeout_at(deadline, async {
            let scope = self
                .scopes
                .parent_scope(&source, &parent.invocation)
                .await
                .ok_or(Error::ParentNotLive)?;
            let (timing, generation, operation) = {
                let core = source.runtime.lock().await;
                let (generation, operation) =
                    scope.live_parent(&core).await.map_err(parent_error)?;
                let timing = core
                    .invocation_lifecycle(&parent.invocation)
                    .unwrap()
                    .timing()
                    .unwrap();
                (timing, generation.clone(), operation.to_owned())
            };
            let deadline = timing
                .deadline()
                .map_or(deadline, |parent| deadline.min(parent.into()));
            let mut pins = Vec::with_capacity(request.branches.len());
            for branch in request.branches {
                let reject = |cause| Error::BranchRejected {
                    branch: branch.id.clone(),
                    cause,
                };
                let id = next_routed_invocation().map_err(reject)?;
                let execution = scope.execution().for_invocation(id.clone());
                let admitted = execution
                    .admit_route_request(
                        TrustedRouteSource::new(&generation, &operation),
                        branch.route_id,
                        branch.input,
                    )
                    .map_err(admission_cause)
                    .map_err(reject)?;
                let branch_deadline = branch.timeout.map_or(deadline, |timeout| {
                    deadline.min(start + timeout.min(request.timeout))
                });
                let timing = InvocationTiming::new(
                    Some(branch_deadline.into_std()),
                    timing.cancellation_grace(),
                );
                let mut invocation = InvocationRequest::from_validated_route(
                    admitted.route(),
                    admitted.input(),
                    timing,
                )
                .map_err(|_| reject(Cause::Unsupported))?;
                if invocation.output_mode != InvocationOutputMode::Unary {
                    return Err(reject(Cause::Unsupported));
                }
                invocation.invocation.causal = Some(wire::CausalContext {
                    runtime_id: Some(Id {
                        value: parent.runtime.to_string(),
                    }),
                    parent_invocation_id: Some(Id {
                        value: parent.invocation.to_string(),
                    }),
                    remaining_budget_ms: u32::MAX,
                    ..Default::default()
                });
                let status = BranchStatus {
                    id: branch.id.clone(),
                    invocation_id: id,
                    outcome: None,
                };
                pins.push((status, admitted.route().clone(), invocation));
            }
            let (prepared, branches) = timeout_at(deadline, async {
                let sessions = self.sessions.lock().await;
                let mut prepared = VecDeque::with_capacity(pins.len());
                let mut branches = Vec::with_capacity(pins.len());
                for (index, (status, pin, invocation)) in pins.into_iter().enumerate() {
                    let reject = |cause| Error::BranchRejected {
                        branch: status.id.clone(),
                        cause,
                    };
                    let target = sessions
                        .sender_for_pin(&pin)
                        .await
                        .ok_or_else(|| reject(Cause::Unavailable))?;
                    check_frame_size(&target, &invocation)
                        .map_err(|_| reject(Cause::ResourceExhausted))?;
                    prepared.push_back(PreparedBranch {
                        index,
                        pin,
                        invocation,
                        target,
                    });
                    branches.push(status);
                }
                Ok((prepared, branches))
            })
            .await
            .map_err(|_| Error::Deadline)??;
            Ok((scope, deadline, prepared, branches))
        })
        .await
        .map_err(|_| Error::Deadline)??;

        // Core, scope, and root state are held through commit. Destinations
        // can subsequently disconnect; their original admissions are rechecked
        // at each enqueue and never resolved to a replacement.
        let (_open, core, live) = timeout_at(deadline, async {
            let open = source.outbound_open.lock().await;
            let core = source.runtime.lock().await;
            scope.live_parent(&core).await.map_err(parent_error)?;
            let live = scope.lock_live().await;
            if !*open || !*live {
                return Err(Error::ParentNotLive);
            }
            Ok((open, core, live))
        })
        .await
        .map_err(|_| Error::Deadline)??;
        let book = roots.lock();
        if book.closed {
            return Err(Error::Closed);
        }
        if !book.live.contains_key(&parent.runtime) || control.borrow().stop.is_some() {
            return Err(Error::ParentNotLive);
        }
        let now = Instant::now().into_std();
        if prepared
            .iter()
            .any(|branch| branch.invocation.timing.is_expired(now))
        {
            return Err(Error::Deadline);
        }
        let mut records = groups.lock();
        groups.prune_records(&mut records);
        if records.contains_key(&key) {
            return Err(Error::Duplicate);
        }
        let reserved: usize = records
            .iter()
            .filter_map(|((runtime, _), record)| {
                (runtime == &parent.runtime).then_some(record.live.as_ref()?.0)
            })
            .sum();
        if records.len() >= groups.capacity
            || request.max_parallelism > groups.per_runtime - reserved
        {
            return Err(Error::Capacity);
        }
        let cancel = Arc::new(RouteCancellation::default());
        // Exhaustion can suppress telemetry but cannot reject or otherwise change work.
        let trace = groups.diagnostics.as_ref().and_then(|_| {
            Some(GroupTrace {
                correlation: next_id(&NEXT_GROUP_CORRELATION)?,
                parent: parent.invocation.clone(),
            })
        });
        let admitted = groups
            .diagnostics
            .as_deref()
            .zip(trace.as_ref())
            .map(|(sink, trace)| {
                (
                    sink,
                    trace.event(
                        Phase::Admitted {
                            policy: match request.join {
                                JoinPolicy::All => DiagnosticJoinPolicy::All,
                                JoinPolicy::AnySuccess => DiagnosticJoinPolicy::AnySuccess,
                            },
                            branches: branches.len(),
                        },
                        None,
                    ),
                )
            });
        records.insert(
            key.clone(),
            Record {
                parent: control.clone(),
                live: Some((request.max_parallelism, cancel.clone())),
                status: Some(BranchGroupStatus {
                    join: BranchJoin::Pending,
                    branches,
                }),
                remaining: prepared.len(),
                drained_at: None,
                trace,
            },
        );
        if let Some((sink, event)) = admitted {
            sink.record(event);
        }
        drop(records);
        drop(book);
        drop(live);
        drop(core);
        drop(_open);
        let work = GroupWork {
            key,
            scope,
            source,
            parent_id: parent.invocation.clone(),
            control,
            close,
            reply,
            cancel,
            prepared,
            parallelism: request.max_parallelism,
            policy: request.join,
        };
        tokio::spawn(work.run(self.clone()));
        Ok(BranchGroupHandle {
            parent: parent.clone(),
            id: request.id,
        })
    }
}

impl RouteOwner {
    pub fn branch_group_status(
        &self,
        handle: &BranchGroupHandle,
    ) -> Result<BranchGroupStatus, BranchGroupError> {
        let key = self.group_key(handle)?;
        let groups = &self.state.groups;
        let mut records = groups.lock();
        groups.prune_records(&mut records);
        records
            .get(&key)
            .ok_or(BranchGroupError::NotFound)?
            .status
            .clone()
            .ok_or(BranchGroupError::ResultExpired)
    }

    /// Stop further enqueue and request best-effort cancellation of sent work.
    pub async fn cancel_branch_group(
        &self,
        handle: &BranchGroupHandle,
    ) -> Result<(), BranchGroupError> {
        let key = self.group_key(handle)?;
        let groups = &self.state.groups;
        let cancel = {
            let mut records = groups.lock();
            groups.prune_records(&mut records);
            let record = records.get(&key).ok_or(BranchGroupError::NotFound)?;
            if record.status.is_none() {
                return Err(BranchGroupError::ResultExpired);
            }
            record.live.as_ref().map(|(_, cancel)| cancel.clone())
        };
        if let Some(cancel) = cancel {
            cancel.request().await;
        }
        Ok(())
    }

    fn group_key(&self, handle: &BranchGroupHandle) -> Result<Key, BranchGroupError> {
        self.state
            .roots
            .verify(&handle.parent)
            .map_err(|_| BranchGroupError::ForeignHandle)?;
        Ok((handle.parent.runtime.clone(), handle.id.clone()))
    }
}

fn parent_error(cause: Cause) -> BranchGroupError {
    if cause == Cause::Deadline {
        BranchGroupError::Deadline
    } else {
        BranchGroupError::ParentNotLive
    }
}

struct GroupWork {
    key: Key,
    scope: Arc<RouteScope>,
    source: ConnectSender,
    parent_id: InvocationId,
    control: watch::Receiver<Control>,
    close: watch::Receiver<bool>,
    cancel: Arc<RouteCancellation>,
    prepared: VecDeque<PreparedBranch>,
    parallelism: usize,
    policy: JoinPolicy,
    reply: Option<tokio::sync::oneshot::Sender<BranchGroupStatus>>,
}

impl GroupWork {
    async fn run(mut self, state: Arc<State>) {
        let groups = &state.groups;
        let mut running = FuturesUnordered::new();
        let mut stopped = false;
        loop {
            let now = Instant::now().into_std();
            self.prepared.retain(|branch| {
                let expired = branch.invocation.timing.is_expired(now);
                if !stopped && !expired {
                    return true;
                }
                let outcome = if expired {
                    rejected(Cause::Deadline)
                } else {
                    cancelled_before_dispatch()
                };
                groups.record_outcome(
                    &self.key,
                    branch.index,
                    outcome,
                    self.policy,
                    &mut self.reply,
                );
                false
            });
            while running.len() < self.parallelism {
                let Some(branch) = self.prepared.pop_front() else {
                    break;
                };
                running.push(run_branch(&state, &self.scope, &self.cancel, branch));
            }
            if running.is_empty() {
                break;
            }
            let queued_deadline = self
                .prepared
                .iter()
                .filter_map(|branch| branch.invocation.timing.deadline())
                .min();
            tokio::select! {
                biased;
                _ = self.cancel.wait(), if !stopped => { stopped = true; }
                _ = async { let _ = self.close.wait_for(|closed| *closed).await; }, if !stopped => { self.cancel.request().await; stopped = true; }
                _ = async { let _ = self.control.wait_for(|control| control.stop.is_some()).await; }, if !stopped => { self.cancel.request().await; stopped = true; }
                _ = self.scope.wait_revoked(), if !stopped => { self.cancel.request().await; stopped = true; }
                _ = terminal_or_closed(&self.source, &self.parent_id), if !stopped => { self.cancel.request().await; stopped = true; }
                _ = async { sleep_until(queued_deadline.expect("queued deadline").into()).await }, if queued_deadline.is_some() => {},
                Some((index, outcome)) = running.next() => {
                    if groups.record_outcome(&self.key, index, outcome, self.policy, &mut self.reply) {
                        self.cancel.request().await;
                        stopped = true;
                    }
                }
            }
        }
    }
}

async fn run_branch(
    state: &State,
    scope: &RouteScope,
    cancel: &RouteCancellation,
    branch: PreparedBranch,
) -> (usize, TerminalOutcome) {
    let index = branch.index;
    let deadline = branch
        .invocation
        .timing
        .deadline()
        .expect("branch deadline");
    let reserve = async {
        let module = state.groups.module_slots[branch.pin.target_module()]
            .acquire()
            .await
            .unwrap();
        let router = state.groups.router_slots.acquire().await.unwrap();
        let dispatch = state.dispatch_slots.acquire().await.unwrap();
        (module, router, dispatch)
    };
    let permits = tokio::select! {
        biased;
        _ = sleep_until(deadline.into()) => return (index, rejected(Cause::Deadline)),
        _ = cancel.wait() => return (index, cancelled_before_dispatch()),
        permits = reserve => permits,
    };
    let outcome = state
        .dispatcher
        .execute_prepared(
            scope,
            &branch.target,
            &branch.pin,
            branch.invocation,
            cancel,
            true,
        )
        .await;
    drop(permits);
    (index, outcome)
}
