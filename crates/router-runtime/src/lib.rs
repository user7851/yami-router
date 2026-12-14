use router_core::{
    CausalContext, CauseCategory, ExecutionKnowledge, OutcomeKind, RuntimeId, TaskId,
    TerminalOutcome,
};
use std::{
    collections::HashMap,
    fmt,
    sync::Mutex,
    time::{Duration, Instant},
};

mod branches;
pub use branches::{
    BranchCall, BranchCancel, BranchDispatch, BranchGroupHandle, BranchGroupRequest,
    BranchGroupSnapshot, BranchJoin, BranchLimits, BranchRef, BranchSnapshot, BranchTarget,
    BranchTerminalUpdate, JoinPolicy,
};

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Owner(String);
impl Owner {
    pub fn new(v: impl Into<String>) -> Result<Self, Error> {
        let v = v.into();
        if v.is_empty() || v.trim() != v || v.len() > 128 || v.chars().any(char::is_control) {
            Err(Error::InvalidInput)
        } else {
            Ok(Self(v))
        }
    }
}
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct IdempotencyKey(String);
impl IdempotencyKey {
    pub fn new(v: impl Into<String>) -> Result<Self, Error> {
        let v = v.into();
        if v.is_empty() || v.trim() != v || v.len() > 128 || v.chars().any(char::is_control) {
            Err(Error::InvalidInput)
        } else {
            Ok(Self(v))
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub active_root_runtimes: usize,
    pub max_child_depth: usize,
    pub children_per_parent: usize,
    pub active_runtimes: usize,
    pub active_tasks: usize,
    pub idempotency_keys: usize,
    pub terminal_retention: Duration,
    pub dedup_window: Duration,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeState {
    Accepted,
    Starting,
    Running,
    Cancelling,
    Succeeded,
    Failed,
    Cancelled,
    Unknown,
}
impl RuntimeState {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Succeeded | Self::Failed | Self::Cancelled | Self::Unknown
        )
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
#[allow(clippy::large_enum_variant)] // Preserve the public, unboxed terminal variant.
pub enum TaskState {
    Accepted,
    Terminal(TerminalOutcome),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeSnapshot {
    pub id: RuntimeId,
    pub owner: Owner,
    pub parent: Option<RuntimeId>,
    pub parent_task_id: Option<TaskId>,
    pub depth: usize,
    pub causal_context: CausalContext,
    pub state: RuntimeState,
    pub cancel_requested: bool,
    pub terminal_at: Option<Duration>,
    pub tasks: HashMap<TaskId, TaskState>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Accepted {
    pub runtime_id: RuntimeId,
    pub task_id: TaskId,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CreateResult {
    Created(Accepted),
    Existing(Accepted),
    Expired,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidInput,
    Unauthorized,
    Capacity,
    NotFound,
    ResultExpired,
    InvalidTransition,
    InvalidOutcome,
    TimeWentBackwards,
    TimeOverflow,
    Poisoned,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Key {
    Root(Owner, IdempotencyKey),
    Child(Owner, RuntimeId, IdempotencyKey),
}
struct Entry {
    accepted: Accepted,
    until: Duration,
}
#[derive(Default)]
struct State {
    runtimes: HashMap<RuntimeId, RuntimeSnapshot>,
    branches: branches::Groups,
    keys: HashMap<Key, Entry>,
    expired: HashMap<Key, Duration>,
    result_expired: HashMap<RuntimeId, (Owner, Duration)>,
    now: Option<Duration>,
    shutdown: bool,
}
pub struct RuntimeRegistry {
    limits: Limits,
    branch_limits: BranchLimits,
    epoch: Instant,
    state: Mutex<State>,
}
impl RuntimeRegistry {
    pub fn new(limits: Limits) -> Result<Self, Error> {
        Self::with_branch_limits(limits, BranchLimits::default())
    }
    pub fn with_branch_limits(limits: Limits, branch_limits: BranchLimits) -> Result<Self, Error> {
        if limits.active_root_runtimes == 0
            || limits.max_child_depth == 0
            || limits.children_per_parent == 0
            || limits.active_runtimes == 0
            || limits.active_tasks == 0
            || limits.idempotency_keys == 0
            || limits.terminal_retention.is_zero()
            || limits.dedup_window.is_zero()
            || branch_limits.max_fan_out == 0
            || branch_limits.active_per_runtime == 0
            || branch_limits.groups_per_runtime == 0
        {
            return Err(Error::InvalidInput);
        }
        let epoch = Instant::now();
        epoch
            .checked_add(branch_limits.cancellation_grace)
            .ok_or(Error::TimeOverflow)?;
        Ok(Self {
            limits,
            branch_limits,
            epoch,
            state: Mutex::new(State::default()),
        })
    }
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, State>, Error> {
        self.state.lock().map_err(|_| Error::Poisoned)
    }
    fn tick(&self, s: &mut State, n: Duration) -> Result<(), Error> {
        if s.now.is_some_and(|p| n < p) {
            return Err(Error::TimeWentBackwards);
        }
        if s.branches.has_work() {
            self.branch_clock(n)?;
        }
        s.now = Some(n);
        Ok(())
    }
    fn prune(&self, s: &mut State, n: Duration) -> Result<(), Error> {
        if s.branches.has_work() {
            s.branches.advance(n, self.branch_clock(n)?);
        }
        let expired_runtimes = s
            .runtimes
            .iter()
            .filter_map(|(id, runtime)| {
                let at = runtime.terminal_at?;
                if s.branches.has_pending(id) {
                    return None;
                }
                let at = s
                    .branches
                    .last_drained(id)
                    .map_or(at, |drained| at.max(drained));
                (n.saturating_sub(at) >= self.limits.terminal_retention).then_some((
                    id,
                    &runtime.owner,
                    at,
                ))
            })
            .map(|(id, owner, at)| {
                at.checked_add(self.limits.terminal_retention)
                    .and_then(|expired_at| expired_at.checked_add(self.limits.terminal_retention))
                    .map(|until| (id.clone(), owner.clone(), until))
                    .ok_or(Error::TimeOverflow)
            })
            .collect::<Result<Vec<_>, _>>()?;
        s.branches.prune(n, self.limits.terminal_retention);
        for (id, owner, until) in expired_runtimes {
            s.runtimes.remove(&id);
            s.result_expired.insert(id, (owner, until));
        }
        s.result_expired.retain(|_, (_, until)| n < *until);
        let expired = s
            .keys
            .iter()
            .filter(|(_, e)| n >= e.until)
            .map(|(k, _)| k.clone())
            .collect::<Vec<_>>();
        for k in expired {
            if let Some(e) = s.keys.remove(&k) {
                let until = e
                    .until
                    .checked_add(self.limits.terminal_retention)
                    .ok_or(Error::TimeOverflow)?;
                if n < until {
                    s.expired.insert(k, until);
                }
            }
        }
        s.expired.retain(|_, until| n < *until);
        Ok(())
    }
    fn duplicate(s: &State, k: &Key, n: Duration) -> Option<CreateResult> {
        if s.expired.get(k).is_some_and(|until| n < *until) {
            return Some(CreateResult::Expired);
        }
        s.keys.get(k).map(|e| {
            if n < e.until && s.runtimes.contains_key(&e.accepted.runtime_id) {
                CreateResult::Existing(e.accepted.clone())
            } else {
                CreateResult::Expired
            }
        })
    }
    pub fn create_root(
        &self,
        o: Owner,
        k: IdempotencyKey,
        r: RuntimeId,
        t: TaskId,
        n: Duration,
    ) -> Result<CreateResult, Error> {
        self.create(
            Key::Root(o.clone(), k),
            r,
            t,
            None,
            None,
            0,
            CausalContext::default(),
            n,
            o,
        )
    }
    #[allow(clippy::too_many_arguments)] // Preserve the public child creation signature.
    pub fn create_child(
        &self,
        o: Owner,
        p: &RuntimeId,
        k: IdempotencyKey,
        r: RuntimeId,
        t: TaskId,
        mut c: CausalContext,
        n: Duration,
    ) -> Result<CreateResult, Error> {
        let key = Key::Child(o.clone(), p.clone(), k);
        let mut s = self.lock()?;
        self.tick(&mut s, n)?;
        self.prune(&mut s, n)?;
        if let Some(d) = Self::duplicate(&s, &key, n) {
            return Ok(d);
        }
        let parent = s.runtimes.get(p).ok_or(Error::NotFound)?;
        if parent.owner != o {
            return Err(Error::Unauthorized);
        }
        if parent.state.is_terminal() || parent.cancel_requested {
            return Err(Error::InvalidTransition);
        }
        let depth = parent.depth.checked_add(1).ok_or(Error::Capacity)?;
        let count = s
            .runtimes
            .values()
            .filter(|x| x.parent.as_ref() == Some(p))
            .count();
        if depth > self.limits.max_child_depth || count >= self.limits.children_per_parent {
            return Err(Error::Capacity);
        }
        if let Some(parent_task) = c.parent_task_id.as_ref() {
            if !parent.tasks.contains_key(parent_task) {
                return Err(Error::NotFound);
            }
        }
        c.runtime_id = Some(r.clone());
        self.insert(
            &mut s,
            key,
            r,
            t,
            Some(p.clone()),
            c.parent_task_id.clone(),
            depth,
            c,
            n,
            o,
        )
    }
    #[allow(clippy::too_many_arguments)] // Keep the existing creation path unchanged.
    fn create(
        &self,
        k: Key,
        r: RuntimeId,
        t: TaskId,
        p: Option<RuntimeId>,
        parent_task: Option<TaskId>,
        d: usize,
        c: CausalContext,
        n: Duration,
        owner: Owner,
    ) -> Result<CreateResult, Error> {
        let mut s = self.lock()?;
        self.tick(&mut s, n)?;
        self.prune(&mut s, n)?;
        if let Some(v) = Self::duplicate(&s, &k, n) {
            return Ok(v);
        }
        self.insert(&mut s, k, r, t, p, parent_task, d, c, n, owner)
    }
    #[allow(clippy::too_many_arguments)] // Keep the shared root/child insertion path unchanged.
    fn insert(
        &self,
        s: &mut State,
        k: Key,
        r: RuntimeId,
        t: TaskId,
        p: Option<RuntimeId>,
        parent_task: Option<TaskId>,
        d: usize,
        c: CausalContext,
        n: Duration,
        owner: Owner,
    ) -> Result<CreateResult, Error> {
        if s.shutdown {
            return Err(Error::InvalidTransition);
        }
        if s.runtimes.contains_key(&r)
            || s.result_expired.contains_key(&r)
            || s.runtimes
                .values()
                .any(|runtime| runtime.tasks.contains_key(&t))
        {
            return Err(Error::InvalidInput);
        }
        let active = s
            .runtimes
            .values()
            .filter(|x| !x.state.is_terminal() || s.branches.has_pending(&x.id))
            .count();
        let roots = s
            .runtimes
            .values()
            .filter(|x| {
                x.parent.is_none() && (!x.state.is_terminal() || s.branches.has_pending(&x.id))
            })
            .count();
        let tasks = s.runtimes.values().try_fold(0usize, |total, runtime| {
            let active = runtime
                .tasks
                .values()
                .filter(|task| matches!(task, TaskState::Accepted))
                .count();
            total.checked_add(active).ok_or(Error::Capacity)
        })?;
        if active >= self.limits.active_runtimes
            || tasks >= self.limits.active_tasks
            || s.keys
                .len()
                .checked_add(s.expired.len())
                .ok_or(Error::Capacity)?
                >= self.limits.idempotency_keys
            || (p.is_none() && roots >= self.limits.active_root_runtimes)
        {
            return Err(Error::Capacity);
        }
        let until = n
            .checked_add(self.limits.dedup_window)
            .ok_or(Error::TimeOverflow)?;
        until
            .checked_add(self.limits.terminal_retention)
            .ok_or(Error::TimeOverflow)?;
        let a = Accepted {
            runtime_id: r.clone(),
            task_id: t.clone(),
        };
        s.runtimes.insert(
            r.clone(),
            RuntimeSnapshot {
                id: r,
                owner,
                parent: p,
                parent_task_id: parent_task,
                depth: d,
                causal_context: c,
                state: RuntimeState::Accepted,
                cancel_requested: false,
                terminal_at: None,
                tasks: HashMap::from([(t, TaskState::Accepted)]),
            },
        );
        s.keys.insert(
            k,
            Entry {
                accepted: a.clone(),
                until,
            },
        );
        Ok(CreateResult::Created(a))
    }
    /// Advance caller-supplied monotonic time and prune expired records.
    pub fn prune_expired(&self, now: Duration) -> Result<(), Error> {
        let mut state = self.lock()?;
        self.tick(&mut state, now)?;
        self.prune(&mut state, now)
    }

    pub fn get(
        &self,
        owner: &Owner,
        id: &RuntimeId,
        n: Duration,
    ) -> Result<RuntimeSnapshot, Error> {
        let mut s = self.lock()?;
        self.tick(&mut s, n)?;
        self.prune(&mut s, n)?;
        if let Some((expired_owner, _)) = s.result_expired.get(id) {
            return if expired_owner == owner {
                Err(Error::ResultExpired)
            } else {
                Err(Error::Unauthorized)
            };
        }
        let runtime = s.runtimes.get(id).ok_or(Error::NotFound)?;
        if runtime.owner != *owner {
            return Err(Error::Unauthorized);
        }
        Ok(runtime.clone())
    }
    pub fn transition(
        &self,
        owner: &Owner,
        id: &RuntimeId,
        to: RuntimeState,
        n: Duration,
    ) -> Result<(), Error> {
        let mut s = self.lock()?;
        self.tick(&mut s, n)?;
        self.prune(&mut s, n)?;
        if s.shutdown {
            return Err(Error::InvalidTransition);
        }
        let r = s.runtimes.get_mut(id).ok_or(Error::NotFound)?;
        if r.owner != *owner {
            return Err(Error::Unauthorized);
        }
        let ok = matches!(
            (r.state, to),
            (
                RuntimeState::Accepted,
                RuntimeState::Starting
                    | RuntimeState::Cancelling
                    | RuntimeState::Failed
                    | RuntimeState::Cancelled
                    | RuntimeState::Unknown
            ) | (
                RuntimeState::Starting,
                RuntimeState::Running
                    | RuntimeState::Cancelling
                    | RuntimeState::Failed
                    | RuntimeState::Cancelled
                    | RuntimeState::Unknown
            ) | (
                RuntimeState::Running,
                RuntimeState::Cancelling
                    | RuntimeState::Succeeded
                    | RuntimeState::Failed
                    | RuntimeState::Cancelled
                    | RuntimeState::Unknown
            ) | (
                RuntimeState::Cancelling,
                RuntimeState::Succeeded
                    | RuntimeState::Failed
                    | RuntimeState::Cancelled
                    | RuntimeState::Unknown
            )
        );
        if !ok {
            return Err(Error::InvalidTransition);
        }
        if (to.is_terminal() || to == RuntimeState::Cancelling) && s.branches.has_pending(id) {
            let now = self.branch_clock(n)?;
            s.branches.cancel_runtime(id, n, now);
        }
        let r = s.runtimes.get_mut(id).expect("runtime was checked above");
        r.state = to;
        if to.is_terminal() {
            r.terminal_at = Some(n)
        }
        Ok(())
    }
    pub fn complete_task(
        &self,
        owner: &Owner,
        id: &RuntimeId,
        t: &TaskId,
        o: TerminalOutcome,
        n: Duration,
    ) -> Result<bool, Error> {
        o.validate().map_err(|_| Error::InvalidOutcome)?;
        let mut s = self.lock()?;
        self.tick(&mut s, n)?;
        self.prune(&mut s, n)?;
        if s.shutdown {
            return Err(Error::InvalidTransition);
        }
        let r = s.runtimes.get_mut(id).ok_or(Error::NotFound)?;
        if r.owner != *owner {
            return Err(Error::Unauthorized);
        }
        let task = r.tasks.get_mut(t).ok_or(Error::NotFound)?;
        if matches!(task, TaskState::Terminal(_)) {
            return Ok(false);
        }
        *task = TaskState::Terminal(o);
        if r.tasks
            .values()
            .all(|x| matches!(x, TaskState::Terminal(_)))
        {
            r.terminal_at = Some(n)
        }
        Ok(true)
    }
    pub fn request_cancel(
        &self,
        owner: &Owner,
        id: &RuntimeId,
        n: Duration,
    ) -> Result<Vec<RuntimeId>, Error> {
        let mut s = self.lock()?;
        self.tick(&mut s, n)?;
        self.prune(&mut s, n)?;
        if s.shutdown {
            return Err(Error::InvalidTransition);
        }
        let runtime = s.runtimes.get(id).ok_or(Error::NotFound)?;
        if runtime.owner != *owner {
            return Err(Error::Unauthorized);
        }
        let mut todo = vec![id.clone()];
        let mut done = Vec::new();
        while let Some(cur) = todo.pop() {
            let kids = s
                .runtimes
                .values()
                .filter(|x| x.parent.as_ref() == Some(&cur))
                .map(|x| x.id.clone())
                .collect::<Vec<_>>();
            if let Some(r) = s.runtimes.get(&cur) {
                if r.state.is_terminal() {
                    continue;
                }
                done.push(cur);
                todo.extend(kids)
            }
        }
        let branch_now = done
            .iter()
            .any(|id| s.branches.has_pending(id))
            .then(|| self.branch_clock(n))
            .transpose()?;
        for id in &done {
            let r = s.runtimes.get_mut(id).expect("runtime from cascade");
            r.cancel_requested = true;
            r.state = RuntimeState::Cancelling;
            if let Some(now) = branch_now {
                s.branches.cancel_runtime(id, n, now);
            }
        }
        Ok(done)
    }
    pub fn shutdown(&self, n: Duration) -> Result<(), Error> {
        let mut s = self.lock()?;
        self.tick(&mut s, n)?;
        if s.shutdown {
            return Ok(());
        }
        s.shutdown = true;
        s.branches.shutdown(n);
        for r in s.runtimes.values_mut().filter(|x| !x.state.is_terminal()) {
            r.state = RuntimeState::Unknown;
            r.terminal_at = Some(n);
            for t in r.tasks.values_mut() {
                if matches!(t, TaskState::Accepted) {
                    *t = TaskState::Terminal(TerminalOutcome {
                        outcome: OutcomeKind::Unknown,
                        cause: Some(CauseCategory::RouterShutdown),
                        execution: ExecutionKnowledge::PossiblyStarted,
                        result: None,
                        safe_message: None,
                        diagnostic_id: None,
                        retry_hint: false,
                        target_code_namespace: None,
                        target_code: None,
                    })
                }
            }
        }
        Ok(())
    }
}
