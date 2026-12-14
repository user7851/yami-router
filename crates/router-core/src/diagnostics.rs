use std::collections::VecDeque;
use std::fmt;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::RuntimeId;
use crate::{CauseCategory, ExecutionKnowledge, GenerationId, InvocationId, OutcomeKind};

mod owner;
pub use owner::{BranchGroupDiagnostic, ChildDiagnostic, DiagnosticJoin, DiagnosticJoinPolicy};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagnosticCategory {
    LifecycleTransition,
    RejectedFrame,
    InvocationAnomaly,
    RoutedInvocation,
    OwnerWork,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagnosticKind {
    GenerationAdmitted,
    GenerationReady,
    GenerationStopped,
    ConnectRejected,
    ConnectClosed,
    InvalidFrame,
    UnsupportedFrame,
    DuplicateInvocation,
    UnknownInvocation,
    RouteEnqueued,
    RoutedInvocationTerminal,
    BranchGroup,
    ChildRuntime,
}

impl DiagnosticKind {
    const fn category(self) -> DiagnosticCategory {
        match self {
            Self::GenerationAdmitted
            | Self::GenerationReady
            | Self::GenerationStopped
            | Self::ConnectRejected
            | Self::ConnectClosed => DiagnosticCategory::LifecycleTransition,
            Self::InvalidFrame | Self::UnsupportedFrame => DiagnosticCategory::RejectedFrame,
            Self::DuplicateInvocation | Self::UnknownInvocation => {
                DiagnosticCategory::InvocationAnomaly
            }
            Self::RouteEnqueued | Self::RoutedInvocationTerminal => {
                DiagnosticCategory::RoutedInvocation
            }
            Self::BranchGroup | Self::ChildRuntime => DiagnosticCategory::OwnerWork,
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::GenerationAdmitted => "generation_admitted",
            Self::GenerationReady => "generation_ready",
            Self::GenerationStopped => "generation_stopped",
            Self::ConnectRejected => "connect_rejected",
            Self::ConnectClosed => "connect_closed",
            Self::InvalidFrame => "invalid_frame",
            Self::UnsupportedFrame => "unsupported_frame",
            Self::DuplicateInvocation => "duplicate_invocation",
            Self::UnknownInvocation => "unknown_invocation",
            Self::RouteEnqueued => "route_enqueued",
            Self::RoutedInvocationTerminal => "routed_invocation_terminal",
            Self::BranchGroup => "branch_group",
            Self::ChildRuntime => "child_runtime",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiagnosticEvent {
    kind: DiagnosticKind,
    connection_id: Option<u64>,
    generation_id: Option<GenerationId>,
    invocation_id: Option<InvocationId>,
    parent_invocation_id: Option<InvocationId>,
    terminal: Option<DiagnosticTerminal>,
    group_correlation_id: Option<u64>,
    branch_group: Option<BranchGroupDiagnostic>,
    child_runtime_id: Option<RuntimeId>,
    child: Option<ChildDiagnostic>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
struct DiagnosticTerminal {
    outcome: OutcomeKind,
    cause: Option<CauseCategory>,
    execution: ExecutionKnowledge,
}

impl DiagnosticEvent {
    pub fn new(
        kind: DiagnosticKind,
        generation_id: Option<GenerationId>,
        invocation_id: Option<InvocationId>,
    ) -> Self {
        Self {
            kind,
            connection_id: None,
            generation_id: match kind.category() {
                // Routed records correlate through router-owned IDs only.
                DiagnosticCategory::RoutedInvocation | DiagnosticCategory::OwnerWork => None,
                _ => generation_id,
            },
            invocation_id,
            parent_invocation_id: None,
            terminal: None,
            group_correlation_id: None,
            branch_group: None,
            child_runtime_id: None,
            child: None,
        }
    }

    /// Record an enqueue, without implying delivery or execution at the target.
    /// Both invocation IDs must come from router-owned state.
    pub fn route_enqueued(
        connection_id: Option<u64>,
        invocation_id: InvocationId,
        parent_invocation_id: InvocationId,
    ) -> Self {
        let mut event = Self::new(DiagnosticKind::RouteEnqueued, None, Some(invocation_id));
        event.connection_id = connection_id;
        event.parent_invocation_id = Some(parent_invocation_id);
        event
    }

    /// Record only typed terminal facts, without result or peer diagnostics.
    pub fn routed_invocation_terminal(
        connection_id: Option<u64>,
        invocation_id: InvocationId,
        outcome: OutcomeKind,
        cause: Option<CauseCategory>,
        execution: ExecutionKnowledge,
    ) -> Self {
        let mut event = Self::new(
            DiagnosticKind::RoutedInvocationTerminal,
            None,
            Some(invocation_id),
        );
        event.connection_id = connection_id;
        event.terminal = Some(DiagnosticTerminal {
            outcome,
            cause,
            execution,
        });
        event
    }

    /// Attach a process-local identifier for a Connect attempt, never a wire identifier.
    pub fn with_connection_id(mut self, connection_id: u64) -> Self {
        self.connection_id = Some(connection_id);
        self
    }

    pub const fn category(&self) -> DiagnosticCategory {
        self.kind.category()
    }

    pub const fn kind(&self) -> DiagnosticKind {
        self.kind
    }

    pub fn generation_id(&self) -> Option<&GenerationId> {
        self.generation_id.as_ref()
    }

    pub fn invocation_id(&self) -> Option<&InvocationId> {
        self.invocation_id.as_ref()
    }
}

impl DiagnosticEvent {
    pub fn safe_projection(&self) -> SafeDiagnosticEvent<'_> {
        SafeDiagnosticEvent {
            category: self.category().into(),
            kind: self.kind.into(),
            connection_id: self.connection_id,
            generation_id: self.generation_id.as_ref(),
            invocation_id: self.invocation_id.as_ref(),
            parent_invocation_id: self.parent_invocation_id.as_ref(),
            terminal: self.terminal,
            group_correlation_id: self.group_correlation_id,
            branch_group: self.branch_group,
            child_runtime_id: self.child_runtime_id.as_ref(),
            child: self.child,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SafeDiagnosticCategory {
    LifecycleTransition,
    RejectedFrame,
    InvocationAnomaly,
    RoutedInvocation,
    OwnerWork,
}

impl From<DiagnosticCategory> for SafeDiagnosticCategory {
    fn from(category: DiagnosticCategory) -> Self {
        match category {
            DiagnosticCategory::LifecycleTransition => Self::LifecycleTransition,
            DiagnosticCategory::RejectedFrame => Self::RejectedFrame,
            DiagnosticCategory::InvocationAnomaly => Self::InvocationAnomaly,
            DiagnosticCategory::RoutedInvocation => Self::RoutedInvocation,
            DiagnosticCategory::OwnerWork => Self::OwnerWork,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SafeDiagnosticKind {
    GenerationAdmitted,
    GenerationReady,
    GenerationStopped,
    ConnectRejected,
    ConnectClosed,
    InvalidFrame,
    UnsupportedFrame,
    DuplicateInvocation,
    UnknownInvocation,
    RouteEnqueued,
    RoutedInvocationTerminal,
    BranchGroup,
    ChildRuntime,
}

impl From<DiagnosticKind> for SafeDiagnosticKind {
    fn from(kind: DiagnosticKind) -> Self {
        match kind {
            DiagnosticKind::GenerationAdmitted => Self::GenerationAdmitted,
            DiagnosticKind::GenerationReady => Self::GenerationReady,
            DiagnosticKind::GenerationStopped => Self::GenerationStopped,
            DiagnosticKind::ConnectRejected => Self::ConnectRejected,
            DiagnosticKind::ConnectClosed => Self::ConnectClosed,
            DiagnosticKind::InvalidFrame => Self::InvalidFrame,
            DiagnosticKind::UnsupportedFrame => Self::UnsupportedFrame,
            DiagnosticKind::DuplicateInvocation => Self::DuplicateInvocation,
            DiagnosticKind::UnknownInvocation => Self::UnknownInvocation,
            DiagnosticKind::RouteEnqueued => Self::RouteEnqueued,
            DiagnosticKind::RoutedInvocationTerminal => Self::RoutedInvocationTerminal,
            DiagnosticKind::BranchGroup => Self::BranchGroup,
            DiagnosticKind::ChildRuntime => Self::ChildRuntime,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct SafeDiagnosticEvent<'a> {
    pub category: SafeDiagnosticCategory,
    pub kind: SafeDiagnosticKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_id: Option<&'a GenerationId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<&'a InvocationId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_invocation_id: Option<&'a InvocationId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    terminal: Option<DiagnosticTerminal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_correlation_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch_group: Option<BranchGroupDiagnostic>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child_runtime_id: Option<&'a RuntimeId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child: Option<ChildDiagnostic>,
}

impl fmt::Display for DiagnosticEvent {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.kind.as_str())?;
        if let Some(connection_id) = self.connection_id {
            write!(formatter, " connection={connection_id}")?;
        }
        if let Some(generation_id) = &self.generation_id {
            write!(formatter, " generation={generation_id}")?;
        }
        if let Some(invocation_id) = &self.invocation_id {
            write!(formatter, " invocation={invocation_id}")?;
        }
        if let Some(parent_invocation_id) = &self.parent_invocation_id {
            write!(formatter, " parent_invocation={parent_invocation_id}")?;
        }
        if let Some(terminal) = &self.terminal {
            write!(
                formatter,
                " {:?}/{:?}/{:?}",
                terminal.outcome, terminal.cause, terminal.execution
            )?;
        }
        if let Some(group) = self.group_correlation_id {
            write!(formatter, " group_correlation={group}")?;
        }
        if let Some(phase) = self.branch_group {
            write!(formatter, " {phase:?}")?;
        }
        if let (Some(runtime), Some(phase)) = (&self.child_runtime_id, self.child) {
            write!(formatter, " child_runtime={runtime} {phase:?}")?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DiagnosticCounters {
    pub accepted: u64,
    pub evicted: u64,
    pub rejected: u64,
    pub rate_limited: u64,
    pub unavailable: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DiagnosticSnapshot {
    pub events: Vec<DiagnosticEvent>,
    pub counters: DiagnosticCounters,
}

pub const DEFAULT_DIAGNOSTIC_BUFFER_CAPACITY: usize = 10_000;
pub const MAX_DIAGNOSTIC_BUFFER_CAPACITY: usize = 10_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagnosticBufferError {
    InvalidCapacity,
    Poisoned,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagnosticOverflowPolicy {
    DropOldest,
    RejectNewest,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagnosticPush {
    Accepted,
    EvictedOldest,
    RejectedNewest,
}

impl fmt::Display for DiagnosticBufferError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCapacity => {
                formatter.write_str("diagnostic buffer capacity must be between 1 and 10000 events")
            }
            Self::Poisoned => formatter.write_str("diagnostic buffer lock is poisoned"),
        }
    }
}

impl std::error::Error for DiagnosticBufferError {}

struct BufferState {
    events: VecDeque<DiagnosticEvent>,
    counters: DiagnosticCounters,
    rate_window: Option<(Instant, usize)>,
}

pub struct DiagnosticBuffer {
    capacity: usize,
    overflow_policy: DiagnosticOverflowPolicy,
    state: Mutex<BufferState>,
}

impl DiagnosticBuffer {
    pub fn new(capacity: usize) -> Result<Self, DiagnosticBufferError> {
        Self::with_overflow_policy(capacity, DiagnosticOverflowPolicy::DropOldest)
    }

    pub fn with_overflow_policy(
        capacity: usize,
        overflow_policy: DiagnosticOverflowPolicy,
    ) -> Result<Self, DiagnosticBufferError> {
        if !(1..=MAX_DIAGNOSTIC_BUFFER_CAPACITY).contains(&capacity) {
            return Err(DiagnosticBufferError::InvalidCapacity);
        }
        Ok(Self {
            capacity,
            overflow_policy,
            state: Mutex::new(BufferState {
                events: VecDeque::with_capacity(capacity),
                counters: DiagnosticCounters::default(),
                rate_window: None,
            }),
        })
    }

    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    pub const fn overflow_policy(&self) -> DiagnosticOverflowPolicy {
        self.overflow_policy
    }

    pub fn counters(&self) -> Result<DiagnosticCounters, DiagnosticBufferError> {
        Ok(self.lock()?.counters)
    }

    pub fn push(&self, event: DiagnosticEvent) -> Result<DiagnosticPush, DiagnosticBufferError> {
        Ok(self.push_locked(&mut *self.lock()?, event))
    }

    fn push_locked(&self, state: &mut BufferState, event: DiagnosticEvent) -> DiagnosticPush {
        if state.events.len() == self.capacity {
            match self.overflow_policy {
                DiagnosticOverflowPolicy::DropOldest => {
                    state.events.pop_front();
                    state.counters.accepted = state.counters.accepted.saturating_add(1);
                    state.counters.evicted = state.counters.evicted.saturating_add(1);
                    state.events.push_back(event);
                    return DiagnosticPush::EvictedOldest;
                }
                DiagnosticOverflowPolicy::RejectNewest => {
                    state.counters.rejected = state.counters.rejected.saturating_add(1);
                    return DiagnosticPush::RejectedNewest;
                }
            }
        }
        state.events.push_back(event);
        state.counters.accepted = state.counters.accepted.saturating_add(1);
        DiagnosticPush::Accepted
    }

    pub fn snapshot(&self) -> Result<DiagnosticSnapshot, DiagnosticBufferError> {
        let state = self.lock()?;
        Ok(DiagnosticSnapshot {
            events: state.events.iter().cloned().collect(),
            counters: state.counters,
        })
    }

    pub fn drain(&self) -> Result<DiagnosticSnapshot, DiagnosticBufferError> {
        let mut state = self.lock()?;
        Ok(DiagnosticSnapshot {
            events: state.events.drain(..).collect(),
            counters: state.counters,
        })
    }

    fn lock(&self) -> Result<MutexGuard<'_, BufferState>, DiagnosticBufferError> {
        self.state
            .lock()
            .map_err(|_| DiagnosticBufferError::Poisoned)
    }
}

/// Shared, best-effort producer for a bounded diagnostics buffer. Recording never waits
/// for a reader or performs I/O. The owner can drain the buffer and export safe projections.
pub struct DiagnosticSink {
    buffer: DiagnosticBuffer,
    max_per_second: NonZeroUsize,
    unavailable: AtomicU64,
}

impl DiagnosticSink {
    pub fn new(
        capacity: usize,
        overflow_policy: DiagnosticOverflowPolicy,
        max_per_second: NonZeroUsize,
    ) -> Result<Self, DiagnosticBufferError> {
        Ok(Self {
            buffer: DiagnosticBuffer::with_overflow_policy(capacity, overflow_policy)?,
            max_per_second,
            unavailable: AtomicU64::new(0),
        })
    }

    /// Drop on lock contention or poison, then enforce a shared one-second window.
    /// Attempts reaching the buffer consume rate budget even if it rejects the newest event.
    pub fn record(&self, event: DiagnosticEvent) {
        self.record_at(event, Instant::now());
    }

    fn record_at(&self, event: DiagnosticEvent, now: Instant) {
        let Ok(mut state) = self.buffer.state.try_lock() else {
            self.unavailable.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let (start, used) = state.rate_window.get_or_insert((now, 0));
        if now.saturating_duration_since(*start) >= Duration::from_secs(1) {
            (*start, *used) = (now, 0);
        }
        if *used == self.max_per_second.get() {
            state.counters.rate_limited = state.counters.rate_limited.saturating_add(1);
            return;
        }
        *used += 1;
        self.buffer.push_locked(&mut state, event);
    }

    pub fn snapshot(&self) -> Result<DiagnosticSnapshot, DiagnosticBufferError> {
        let mut snapshot = self.buffer.snapshot()?;
        snapshot.counters.unavailable = self.unavailable.load(Ordering::Relaxed);
        Ok(snapshot)
    }

    pub fn drain(&self) -> Result<DiagnosticSnapshot, DiagnosticBufferError> {
        let mut snapshot = self.buffer.drain()?;
        snapshot.counters.unavailable = self.unavailable.load(Ordering::Relaxed);
        Ok(snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        DiagnosticBuffer, DiagnosticBufferError, DiagnosticCategory, DiagnosticEvent,
        DiagnosticKind, DiagnosticOverflowPolicy, DiagnosticPush, DiagnosticSink, Duration,
        Instant,
    };
    use crate::{GenerationId, InvocationId};

    #[test]
    fn event_has_stable_category_and_only_correlation_ids() {
        let event = DiagnosticEvent::new(
            DiagnosticKind::DuplicateInvocation,
            Some(GenerationId::new("gen-7").unwrap()),
            Some(InvocationId::new("invoke-9").unwrap()),
        );

        assert_eq!(event.category(), DiagnosticCategory::InvocationAnomaly);
        assert_eq!(
            event.to_string(),
            "duplicate_invocation generation=gen-7 invocation=invoke-9"
        );
    }

    #[test]
    fn rejected_frame_event_cannot_carry_payload_or_secret_text() {
        let event = DiagnosticEvent::new(DiagnosticKind::InvalidFrame, None, None);

        assert_eq!(event.category(), DiagnosticCategory::RejectedFrame);
        assert_eq!(event.to_string(), "invalid_frame");
        assert!(!format!("{event:?}").contains("payload"));
        assert!(!format!("{event:?}").contains("secret"));
        assert_eq!(
            serde_json::to_string(&event.safe_projection()).unwrap(),
            r#"{"category":"rejected_frame","kind":"invalid_frame"}"#
        );
    }

    #[test]
    fn buffer_evicts_oldest_and_accounts_for_all_accepted_events() {
        let buffer = DiagnosticBuffer::new(2).unwrap();
        assert_eq!(
            buffer.overflow_policy(),
            DiagnosticOverflowPolicy::DropOldest
        );
        for kind in [
            DiagnosticKind::GenerationReady,
            DiagnosticKind::DuplicateInvocation,
            DiagnosticKind::UnknownInvocation,
        ] {
            assert_ne!(
                buffer.push(DiagnosticEvent::new(kind, None, None)).unwrap(),
                DiagnosticPush::RejectedNewest
            );
        }

        let snapshot = buffer.snapshot().unwrap();
        assert_eq!(snapshot.events.len(), 2);
        assert_eq!(
            snapshot.events[0].kind(),
            DiagnosticKind::DuplicateInvocation
        );
        assert_eq!(snapshot.events[1].kind(), DiagnosticKind::UnknownInvocation);
        assert_eq!(snapshot.counters.accepted, 3);
        assert_eq!(snapshot.counters.evicted, 1);
        assert_eq!(snapshot.counters.rejected, 0);
    }

    #[test]
    fn reject_newest_policy_preserves_buffer_and_accounts_rejection() {
        let buffer =
            DiagnosticBuffer::with_overflow_policy(1, DiagnosticOverflowPolicy::RejectNewest)
                .unwrap();
        assert_eq!(
            buffer
                .push(DiagnosticEvent::new(
                    DiagnosticKind::GenerationReady,
                    None,
                    None
                ))
                .unwrap(),
            DiagnosticPush::Accepted
        );
        assert_eq!(
            buffer
                .push(DiagnosticEvent::new(
                    DiagnosticKind::InvalidFrame,
                    None,
                    None
                ))
                .unwrap(),
            DiagnosticPush::RejectedNewest
        );
        let snapshot = buffer.snapshot().unwrap();
        assert_eq!(snapshot.events[0].kind(), DiagnosticKind::GenerationReady);
        assert_eq!(snapshot.counters.accepted, 1);
        assert_eq!(snapshot.counters.evicted, 0);
        assert_eq!(snapshot.counters.rejected, 1);
    }

    #[test]
    fn drain_returns_owned_batch_and_clears_buffer_only() {
        let buffer = DiagnosticBuffer::new(2).unwrap();
        buffer
            .push(DiagnosticEvent::new(
                DiagnosticKind::GenerationReady,
                None,
                None,
            ))
            .unwrap();

        let drained = buffer.drain().unwrap();
        assert_eq!(drained.events.len(), 1);
        assert!(buffer.drain().unwrap().events.is_empty());
        assert_eq!(buffer.counters().unwrap().accepted, 1);
        assert_eq!(buffer.capacity(), 2);
    }

    #[test]
    fn buffer_enforces_finite_capacity() {
        assert_eq!(
            DiagnosticBuffer::new(0).err().unwrap(),
            DiagnosticBufferError::InvalidCapacity
        );
        assert_eq!(
            DiagnosticBuffer::new(10_001).err().unwrap(),
            DiagnosticBufferError::InvalidCapacity
        );
        assert_eq!(DiagnosticBuffer::new(10_000).unwrap().capacity(), 10_000);
    }

    #[test]
    fn sink_drops_on_contention_and_limits_rate_across_drains() {
        let sink = DiagnosticSink::new(
            1,
            DiagnosticOverflowPolicy::DropOldest,
            1.try_into().unwrap(),
        )
        .unwrap();
        let now = Instant::now();
        let event = || DiagnosticEvent::new(DiagnosticKind::ConnectClosed, None, None);
        let reader = sink.buffer.lock().unwrap();
        sink.record_at(event(), now);
        drop(reader);

        sink.record_at(event(), now);
        assert_eq!(sink.drain().unwrap().events.len(), 1);
        sink.record_at(event(), now);
        sink.record_at(event(), now + Duration::from_secs(1));
        let snapshot = sink.snapshot().unwrap();
        assert_eq!(snapshot.events.len(), 1);
        assert_eq!(snapshot.counters.accepted, 2);
        assert_eq!(snapshot.counters.rate_limited, 1);
        assert_eq!(snapshot.counters.unavailable, 1);
    }
}
