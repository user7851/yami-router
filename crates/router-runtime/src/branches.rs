use super::{Error, Owner, RuntimeRegistry, RuntimeState, State};
use router_core::{
    BranchGroupId, BranchId, CancellationReason, CauseCategory, DEFAULT_CANCELLATION_GRACE,
    ExecutionKnowledge, GenerationId, InvocationLifecycle, InvocationStage, InvocationTiming,
    InvocationTransitionError, JsonPayload, ModuleId, OpaqueId, OutcomeKind, RuntimeId,
    TerminalDisposition, TerminalOutcome,
};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BranchLimits {
    pub max_fan_out: usize,
    pub active_per_runtime: usize,
    /// Includes queued, draining, and retained groups, to bound stored branch records.
    pub groups_per_runtime: usize,
    pub cancellation_grace: Duration,
}

impl Default for BranchLimits {
    fn default() -> Self {
        Self {
            max_fan_out: 32,
            active_per_runtime: 128,
            groups_per_runtime: 128,
            cancellation_grace: DEFAULT_CANCELLATION_GRACE,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JoinPolicy {
    All,
    AnySuccess,
}

/// Route-selected target and validated input, supplied by the trusted caller.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchTarget {
    pub module_id: ModuleId,
    pub generation_id: GenerationId,
    pub operation_id: OpaqueId,
    pub input: JsonPayload,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchCall {
    pub id: BranchId,
    pub target: BranchTarget,
    /// An absolute deadline on the same monotonic timeline as registry calls.
    pub deadline: Option<Duration>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchGroupRequest {
    pub id: BranchGroupId,
    pub join: JoinPolicy,
    pub max_parallelism: usize,
    /// The caller must cap this at any enclosing invocation/runtime deadline.
    pub deadline: Duration,
    pub branches: Vec<BranchCall>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BranchGroupHandle {
    runtime: RuntimeId,
    id: BranchGroupId,
    serial: u64,
}

impl BranchGroupHandle {
    pub fn runtime_id(&self) -> &RuntimeId {
        &self.runtime
    }

    pub fn group_id(&self) -> &BranchGroupId {
        &self.id
    }

    pub fn branch(&self, id: BranchId) -> BranchRef {
        BranchRef {
            group: self.clone(),
            id,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BranchRef {
    pub group: BranchGroupHandle,
    pub id: BranchId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchDispatch {
    pub branch: BranchRef,
    pub target: BranchTarget,
    pub deadline: Duration,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchCancel {
    pub branch: BranchRef,
    pub reason: CancellationReason,
    pub grace_deadline: Duration,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BranchJoin {
    Pending,
    AllComplete,
    AnySucceeded(BranchId),
    AnyExhausted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchSnapshot {
    pub id: BranchId,
    pub stage: InvocationStage,
    pub deadline: Duration,
    pub outcome: Option<TerminalOutcome>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchGroupSnapshot {
    pub join: BranchJoin,
    pub completed: usize,
    /// In admission order, including branches for which no outcome is known yet.
    pub branches: Vec<BranchSnapshot>,
    /// Outstanding delivery intents; repeated polls may return the same requests.
    pub cancel_requests: Vec<BranchCancel>,
    pub next_wakeup: Option<Duration>,
}

impl BranchGroupSnapshot {
    pub fn is_partial(&self) -> bool {
        self.completed < self.branches.len()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BranchTerminalUpdate {
    pub applied: bool,
    pub join: BranchJoin,
    /// Outstanding requests when this update decides `any`. Poll to recover them.
    pub cancel_requests: Vec<BranchCancel>,
}

struct Branch {
    id: BranchId,
    target: Option<BranchTarget>,
    deadline: Duration,
    lifecycle: InvocationLifecycle,
}

impl Branch {
    fn apply_terminal(&mut self, outcome: TerminalOutcome) -> Result<bool, Error> {
        let applied = self
            .lifecycle
            .finish(outcome)
            .map_err(|error| match error {
                InvocationTransitionError::InvalidTerminalOutcome(_)
                | InvocationTransitionError::InvalidPreDispatchTerminal => Error::InvalidOutcome,
                _ => Error::InvalidTransition,
            })?
            == TerminalDisposition::Applied;
        if applied {
            self.target = None;
        }
        Ok(applied)
    }

    fn is_active(&self) -> bool {
        self.lifecycle.stage() == InvocationStage::Dispatched
    }

    fn advance(&mut self, now: Instant) {
        self.lifecycle
            .observe_deadline(now)
            .expect("registry checked the grace deadline");
        self.lifecycle
            .observe_cancel_grace(now)
            .expect("lifecycle constructs a valid terminal outcome");
        if self.lifecycle.terminal().is_some() {
            self.target = None;
        }
    }

    fn cancel(&mut self, now: Instant) {
        self.lifecycle
            .request_cancel(now)
            .expect("registry checked the grace deadline");
        if self.lifecycle.terminal().is_some() {
            self.target = None;
        }
    }

    fn cancel_request(&self, handle: &BranchGroupHandle, epoch: Instant) -> Option<BranchCancel> {
        if !self.is_active() {
            return None;
        }
        let (reason, grace_deadline) = self.lifecycle.cancellation_request()?;
        Some(BranchCancel {
            branch: handle.branch(self.id.clone()),
            reason,
            grace_deadline: grace_deadline.duration_since(epoch),
        })
    }
}

struct Group {
    handle: BranchGroupHandle,
    policy: JoinPolicy,
    max_parallelism: usize,
    branches: Vec<Branch>,
    join: BranchJoin,
    drained_at: Option<Duration>,
}

impl Group {
    fn active(&self) -> usize {
        self.branches.iter().filter(|b| b.is_active()).count()
    }

    fn settle(&mut self, time: Duration) {
        if self
            .branches
            .iter()
            .all(|b| b.lifecycle.terminal().is_some())
        {
            self.drained_at.get_or_insert(time);
            if self.join == BranchJoin::Pending {
                self.join = match self.policy {
                    JoinPolicy::All => BranchJoin::AllComplete,
                    JoinPolicy::AnySuccess => BranchJoin::AnyExhausted,
                };
            }
        }
    }

    fn advance(&mut self, time: Duration, now: Instant) {
        for branch in &mut self.branches {
            branch.advance(now);
        }
        self.settle(time);
    }

    fn cancel(&mut self, time: Duration, now: Instant) {
        for branch in &mut self.branches {
            branch.cancel(now);
        }
        self.settle(time);
    }

    fn snapshot(&self, epoch: Instant) -> BranchGroupSnapshot {
        let mut completed = 0;
        let mut cancel_requests = Vec::new();
        let mut next_wakeup = None;
        let branches = self
            .branches
            .iter()
            .map(|branch| {
                let outcome = branch.lifecycle.terminal().cloned();
                if outcome.is_some() {
                    completed += 1;
                } else {
                    let wakeup = match branch.cancel_request(&self.handle, epoch) {
                        Some(request) => {
                            let wakeup = request.grace_deadline;
                            cancel_requests.push(request);
                            wakeup
                        }
                        None => branch.deadline,
                    };
                    next_wakeup =
                        Some(next_wakeup.map_or(wakeup, |prior: Duration| prior.min(wakeup)));
                }
                BranchSnapshot {
                    id: branch.id.clone(),
                    stage: branch.lifecycle.stage(),
                    deadline: branch.deadline,
                    outcome,
                }
            })
            .collect();
        BranchGroupSnapshot {
            join: self.join.clone(),
            completed,
            branches,
            cancel_requests,
            next_wakeup,
        }
    }
}

#[derive(Default)]
pub(super) struct Groups {
    runtimes: HashMap<RuntimeId, HashMap<BranchGroupId, Group>>,
    serial: u64,
}

impl Groups {
    pub(super) fn has_work(&self) -> bool {
        self.runtimes
            .values()
            .any(|groups| groups.values().any(|g| g.drained_at.is_none()))
    }

    pub(super) fn advance(&mut self, time: Duration, now: Instant) {
        for group in self
            .runtimes
            .values_mut()
            .flat_map(|groups| groups.values_mut())
            .filter(|g| g.drained_at.is_none())
        {
            group.advance(time, now);
        }
    }

    pub(super) fn has_pending(&self, runtime: &RuntimeId) -> bool {
        self.runtimes
            .get(runtime)
            .is_some_and(|groups| groups.values().any(|g| g.drained_at.is_none()))
    }

    pub(super) fn last_drained(&self, runtime: &RuntimeId) -> Option<Duration> {
        self.runtimes
            .get(runtime)?
            .values()
            .filter_map(|g| g.drained_at)
            .max()
    }

    pub(super) fn prune(&mut self, time: Duration, retention: Duration) {
        self.runtimes.retain(|_, groups| {
            groups.retain(|_, g| {
                !g.drained_at
                    .is_some_and(|at| time.saturating_sub(at) >= retention)
            });
            !groups.is_empty()
        });
    }

    pub(super) fn cancel_runtime(&mut self, runtime: &RuntimeId, time: Duration, now: Instant) {
        if let Some(groups) = self.runtimes.get_mut(runtime) {
            for group in groups.values_mut().filter(|g| g.drained_at.is_none()) {
                group.cancel(time, now);
            }
        }
    }

    pub(super) fn shutdown(&mut self, time: Duration) {
        for group in self
            .runtimes
            .values_mut()
            .flat_map(|groups| groups.values_mut())
        {
            for branch in group
                .branches
                .iter_mut()
                .filter(|b| b.lifecycle.terminal().is_none())
            {
                let (outcome, execution) = if branch.is_active() {
                    (OutcomeKind::Unknown, ExecutionKnowledge::PossiblyStarted)
                } else {
                    (OutcomeKind::Failed, ExecutionKnowledge::NotStarted)
                };
                branch
                    .apply_terminal(TerminalOutcome {
                        outcome,
                        cause: Some(CauseCategory::RouterShutdown),
                        execution,
                        result: None,
                        safe_message: None,
                        diagnostic_id: None,
                        retry_hint: false,
                        target_code_namespace: None,
                        target_code: None,
                    })
                    .expect("shutdown outcome matches dispatch knowledge");
            }
            group.settle(time);
        }
    }

    fn get_mut(&mut self, handle: &BranchGroupHandle) -> Result<&mut Group, Error> {
        self.runtimes
            .get_mut(&handle.runtime)
            .and_then(|groups| groups.get_mut(&handle.id))
            .filter(|group| group.handle == *handle)
            .ok_or(Error::NotFound)
    }
}

impl RuntimeRegistry {
    pub(super) fn branch_clock(&self, time: Duration) -> Result<Instant, Error> {
        let now = self.epoch.checked_add(time).ok_or(Error::TimeOverflow)?;
        now.checked_add(self.branch_limits.cancellation_grace)
            .ok_or(Error::TimeOverflow)?;
        Ok(now)
    }

    fn branch_runtime(
        s: &State,
        owner: &Owner,
        runtime: &RuntimeId,
    ) -> Result<RuntimeState, Error> {
        let r = s.runtimes.get(runtime).ok_or(Error::NotFound)?;
        if r.owner != *owner {
            return Err(Error::Unauthorized);
        }
        Ok(r.state)
    }

    pub fn admit_branch_group(
        &self,
        owner: &Owner,
        runtime: &RuntimeId,
        request: BranchGroupRequest,
        time: Duration,
    ) -> Result<BranchGroupHandle, Error> {
        let mut s = self.lock()?;
        self.tick(&mut s, time)?;
        self.prune(&mut s, time)?;
        if Self::branch_runtime(&s, owner, runtime)? != RuntimeState::Running
            || s.runtimes[runtime].terminal_at.is_some()
            || s.shutdown
        {
            return Err(Error::InvalidTransition);
        }
        if request.branches.is_empty() || request.max_parallelism == 0 || request.deadline <= time {
            return Err(Error::InvalidInput);
        }
        if request.branches.len() > self.branch_limits.max_fan_out {
            return Err(Error::Capacity);
        }
        if let Some(groups) = s.branches.runtimes.get(runtime) {
            if groups.contains_key(&request.id) {
                return Err(Error::InvalidInput);
            }
            if groups.len() >= self.branch_limits.groups_per_runtime {
                return Err(Error::Capacity);
            }
        }
        self.branch_clock(request.deadline)?;
        let mut ids = HashSet::with_capacity(request.branches.len());
        let mut branches = Vec::with_capacity(request.branches.len());
        for call in request.branches {
            if !ids.insert(call.id.clone()) {
                return Err(Error::InvalidInput);
            }
            let deadline = call
                .deadline
                .map_or(request.deadline, |d| d.min(request.deadline));
            let mut lifecycle = InvocationLifecycle::with_timing(InvocationTiming::new(
                Some(
                    self.epoch
                        .checked_add(deadline)
                        .ok_or(Error::TimeOverflow)?,
                ),
                self.branch_limits.cancellation_grace,
            ));
            lifecycle.queue().expect("new invocation can be queued");
            branches.push(Branch {
                id: call.id,
                target: Some(call.target),
                deadline,
                lifecycle,
            });
        }
        let serial = s.branches.serial.checked_add(1).ok_or(Error::Capacity)?;
        let handle = BranchGroupHandle {
            runtime: runtime.clone(),
            id: request.id,
            serial,
        };
        let mut group = Group {
            handle: handle.clone(),
            policy: request.join,
            max_parallelism: request.max_parallelism,
            branches,
            join: BranchJoin::Pending,
            drained_at: None,
        };
        group.advance(time, self.branch_clock(time)?);
        s.branches.serial = serial;
        s.branches
            .runtimes
            .entry(runtime.clone())
            .or_default()
            .insert(handle.id.clone(), group);
        Ok(handle)
    }

    /// Claim the next queued branch and charge its slot before any possible send.
    /// `None` means no eligible branch now (including when all slots are in use).
    pub fn dispatch_branch(
        &self,
        owner: &Owner,
        handle: &BranchGroupHandle,
        time: Duration,
    ) -> Result<Option<BranchDispatch>, Error> {
        let mut s = self.lock()?;
        self.tick(&mut s, time)?;
        self.prune(&mut s, time)?;
        if Self::branch_runtime(&s, owner, &handle.runtime)? != RuntimeState::Running || s.shutdown
        {
            return Err(Error::InvalidTransition);
        }
        s.branches.get_mut(handle)?;
        let groups = s
            .branches
            .runtimes
            .get_mut(&handle.runtime)
            .expect("group was checked");
        let group = &groups[&handle.id];
        if group.join != BranchJoin::Pending || group.active() >= group.max_parallelism {
            return Ok(None);
        }
        let active = groups
            .values()
            .fold(0usize, |total, group| total.saturating_add(group.active()));
        if active >= self.branch_limits.active_per_runtime {
            return Ok(None);
        }
        let group = groups.get_mut(&handle.id).expect("group was checked");
        let Some(branch) = group
            .branches
            .iter_mut()
            .find(|b| b.lifecycle.stage() == InvocationStage::Queued)
        else {
            return Ok(None);
        };
        branch
            .lifecycle
            .dispatch()
            .expect("queued invocation can be dispatched");
        Ok(Some(BranchDispatch {
            branch: handle.branch(branch.id.clone()),
            target: branch.target.take().expect("queued branch has a target"),
            deadline: branch.deadline,
        }))
    }

    /// Record a validated terminal result (or a known pre-send dispatch rejection).
    pub fn complete_branch(
        &self,
        owner: &Owner,
        branch: &BranchRef,
        outcome: TerminalOutcome,
        time: Duration,
    ) -> Result<BranchTerminalUpdate, Error> {
        outcome.validate().map_err(|_| Error::InvalidOutcome)?;
        let mut s = self.lock()?;
        self.tick(&mut s, time)?;
        self.prune(&mut s, time)?;
        Self::branch_runtime(&s, owner, &branch.group.runtime)?;
        let now = self.branch_clock(time)?;
        let group = s.branches.get_mut(&branch.group)?;
        let index = group
            .branches
            .iter()
            .position(|b| b.id == branch.id)
            .ok_or(Error::NotFound)?;
        let success = outcome.outcome == OutcomeKind::Succeeded;
        let applied = group.branches[index].apply_terminal(outcome)?;
        let mut cancel_requests = Vec::new();
        if applied
            && success
            && group.policy == JoinPolicy::AnySuccess
            && group.join == BranchJoin::Pending
        {
            group.join = BranchJoin::AnySucceeded(branch.id.clone());
            for other in &mut group.branches {
                other.cancel(now);
                cancel_requests.extend(other.cancel_request(&group.handle, self.epoch));
            }
        }
        group.settle(time);
        Ok(BranchTerminalUpdate {
            applied,
            join: group.join.clone(),
            cancel_requests,
        })
    }

    /// Advance deadline/grace, and read results and outstanding cancellation intents.
    pub fn poll_branch_group(
        &self,
        owner: &Owner,
        handle: &BranchGroupHandle,
        time: Duration,
    ) -> Result<BranchGroupSnapshot, Error> {
        let mut s = self.lock()?;
        self.tick(&mut s, time)?;
        self.prune(&mut s, time)?;
        Self::branch_runtime(&s, owner, &handle.runtime)?;
        let group = s.branches.get_mut(handle)?;
        Ok(group.snapshot(self.epoch))
    }

    /// Request cancellation without changing existing outcomes or choosing an `any` winner.
    pub fn cancel_branch_group(
        &self,
        owner: &Owner,
        handle: &BranchGroupHandle,
        time: Duration,
    ) -> Result<BranchGroupSnapshot, Error> {
        let mut s = self.lock()?;
        self.tick(&mut s, time)?;
        self.prune(&mut s, time)?;
        Self::branch_runtime(&s, owner, &handle.runtime)?;
        let now = self.branch_clock(time)?;
        let group = s.branches.get_mut(handle)?;
        group.cancel(time, now);
        Ok(group.snapshot(self.epoch))
    }
}
