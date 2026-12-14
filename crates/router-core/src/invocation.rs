use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::{
    CauseCategory, ExecutionKnowledge, OutcomeKind, TerminalOutcome, TerminalOutcomeError,
};

pub const DEFAULT_CANCELLATION_GRACE: Duration = Duration::from_secs(5);
pub const DEFAULT_STREAM_BUFFER_BYTES: usize = 4 * 1024 * 1024;
pub const DEFAULT_STREAM_BUFFER_EVENTS: usize = 10_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvocationTiming {
    deadline: Option<Instant>,
    cancellation_grace: Duration,
}

impl InvocationTiming {
    pub fn new(deadline: Option<Instant>, cancellation_grace: Duration) -> Self {
        Self {
            deadline,
            cancellation_grace,
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub fn cancellation_grace(&self) -> Duration {
        self.cancellation_grace
    }

    pub fn remaining_budget(&self, now: Instant) -> Option<Duration> {
        self.deadline
            .map(|deadline| deadline.saturating_duration_since(now))
    }

    pub fn is_expired(&self, now: Instant) -> bool {
        self.deadline.is_some_and(|deadline| now >= deadline)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CancellationReason {
    Requested,
    Deadline,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvocationAction {
    Applied,
    Noop,
    CancelPending { grace_deadline: Instant },
    TerminalApplied,
    LateTerminal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StreamBufferError {
    ZeroLimit,
    EventTooLarge,
    Full,
    InvalidSequence,
    Terminal,
    InvalidStage,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BufferedEvent<T> {
    pub sequence: u64,
    pub charged_bytes: usize,
    pub value: T,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BoundedEventBuffer<T> {
    events: VecDeque<BufferedEvent<T>>,
    buffered_bytes: usize,
    last_sequence: Option<u64>,
    max_events: usize,
    max_bytes: usize,
}

impl<T> BoundedEventBuffer<T> {
    pub fn new(max_events: usize, max_bytes: usize) -> Result<Self, StreamBufferError> {
        if max_events == 0 || max_bytes == 0 {
            return Err(StreamBufferError::ZeroLimit);
        }
        Ok(Self {
            events: VecDeque::new(),
            buffered_bytes: 0,
            last_sequence: None,
            max_events,
            max_bytes,
        })
    }

    pub fn push(
        &mut self,
        sequence: u64,
        charged_bytes: usize,
        value: T,
    ) -> Result<(), StreamBufferError> {
        if charged_bytes > self.max_bytes {
            return Err(StreamBufferError::EventTooLarge);
        }
        if self
            .last_sequence
            .is_some_and(|last| last.checked_add(1) != Some(sequence))
        {
            return Err(StreamBufferError::InvalidSequence);
        }
        let Some(next_bytes) = self.buffered_bytes.checked_add(charged_bytes) else {
            return Err(StreamBufferError::Full);
        };
        if self.events.len() >= self.max_events || next_bytes > self.max_bytes {
            return Err(StreamBufferError::Full);
        }
        self.buffered_bytes = next_bytes;
        self.last_sequence = Some(sequence);
        self.events.push_back(BufferedEvent {
            sequence,
            charged_bytes,
            value,
        });
        Ok(())
    }

    pub fn pop(&mut self) -> Option<BufferedEvent<T>> {
        let event = self.events.pop_front()?;
        self.buffered_bytes -= event.charged_bytes;
        Some(event)
    }

    pub fn clear(&mut self) {
        self.events.clear();
        self.buffered_bytes = 0;
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn buffered_bytes(&self) -> usize {
        self.buffered_bytes
    }

    pub fn last_sequence(&self) -> Option<u64> {
        self.last_sequence
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvocationStage {
    Created,
    Queued,
    Dispatched,
    Accepted,
    Running,
    Terminal,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalDisposition {
    Applied,
    Late,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvocationTransitionError {
    InvalidStage,
    InvalidPreDispatchTerminal,
    InvalidTerminalOutcome(TerminalOutcomeError),
    TimeOverflow,
}

impl std::fmt::Display for InvocationTransitionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidStage => {
                formatter.write_str("invocation transition is invalid for this stage")
            }
            Self::InvalidPreDispatchTerminal => {
                formatter.write_str("pre-dispatch terminal must be known and not_started")
            }
            Self::InvalidTerminalOutcome(error) => error.fmt(formatter),
            Self::TimeOverflow => {
                formatter.write_str("invocation timing exceeds monotonic clock range")
            }
        }
    }
}

impl std::error::Error for InvocationTransitionError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvocationLifecycle {
    stage: InvocationStage,
    terminal: Option<TerminalOutcome>,
    timing: Option<InvocationTiming>,
    cancellation: Option<(CancellationReason, Instant)>,
}

impl Default for InvocationLifecycle {
    fn default() -> Self {
        Self::new()
    }
}

impl InvocationLifecycle {
    pub fn new() -> Self {
        Self {
            stage: InvocationStage::Created,
            terminal: None,
            timing: None,
            cancellation: None,
        }
    }

    pub fn with_timing(timing: InvocationTiming) -> Self {
        Self {
            timing: Some(timing),
            ..Self::new()
        }
    }

    pub fn stage(&self) -> InvocationStage {
        self.stage
    }

    pub fn terminal(&self) -> Option<&TerminalOutcome> {
        self.terminal.as_ref()
    }

    pub fn timing(&self) -> Option<InvocationTiming> {
        self.timing
    }

    pub fn cancellation_request(&self) -> Option<(CancellationReason, Instant)> {
        self.cancellation
    }

    pub fn queue(&mut self) -> Result<(), InvocationTransitionError> {
        self.transition(InvocationStage::Created, InvocationStage::Queued)
    }

    pub fn dispatch(&mut self) -> Result<(), InvocationTransitionError> {
        self.transition(InvocationStage::Queued, InvocationStage::Dispatched)
    }

    pub fn accept(&mut self) -> Result<(), InvocationTransitionError> {
        self.transition(InvocationStage::Dispatched, InvocationStage::Accepted)
    }

    pub fn start(&mut self) -> Result<(), InvocationTransitionError> {
        if self.stage != InvocationStage::Dispatched && self.stage != InvocationStage::Accepted {
            return Err(InvocationTransitionError::InvalidStage);
        }
        self.stage = InvocationStage::Running;
        Ok(())
    }

    pub fn request_cancel(
        &mut self,
        now: Instant,
    ) -> Result<InvocationAction, InvocationTransitionError> {
        if self.terminal.is_some() {
            return Ok(InvocationAction::Noop);
        }
        if matches!(
            self.stage,
            InvocationStage::Created | InvocationStage::Queued
        ) {
            self.finish(pre_dispatch_outcome(
                OutcomeKind::Cancelled,
                CauseCategory::Cancelled,
            ))?;
            return Ok(InvocationAction::TerminalApplied);
        }
        if let Some((_, grace_deadline)) = self.cancellation {
            return Ok(InvocationAction::CancelPending { grace_deadline });
        }
        let grace = self
            .timing
            .unwrap_or(InvocationTiming::new(None, DEFAULT_CANCELLATION_GRACE))
            .cancellation_grace;
        let grace_deadline = now
            .checked_add(grace)
            .ok_or(InvocationTransitionError::TimeOverflow)?;
        self.cancellation = Some((CancellationReason::Requested, grace_deadline));
        Ok(InvocationAction::CancelPending { grace_deadline })
    }

    pub fn observe_deadline(
        &mut self,
        now: Instant,
    ) -> Result<InvocationAction, InvocationTransitionError> {
        if self.terminal.is_some()
            || !self
                .timing
                .is_some_and(|timing| timing.deadline.is_some_and(|deadline| now >= deadline))
        {
            return Ok(InvocationAction::Noop);
        }
        if matches!(
            self.stage,
            InvocationStage::Created | InvocationStage::Queued
        ) {
            self.finish(pre_dispatch_outcome(
                OutcomeKind::Failed,
                CauseCategory::Deadline,
            ))?;
            return Ok(InvocationAction::TerminalApplied);
        }
        if let Some((_, grace_deadline)) = self.cancellation {
            return Ok(InvocationAction::CancelPending { grace_deadline });
        }
        let grace = self
            .timing
            .unwrap_or(InvocationTiming::new(None, DEFAULT_CANCELLATION_GRACE))
            .cancellation_grace;
        let grace_deadline = now
            .checked_add(grace)
            .ok_or(InvocationTransitionError::TimeOverflow)?;
        self.cancellation = Some((CancellationReason::Deadline, grace_deadline));
        Ok(InvocationAction::CancelPending { grace_deadline })
    }

    pub fn observe_cancel_grace(
        &mut self,
        now: Instant,
    ) -> Result<InvocationAction, InvocationTransitionError> {
        if self.terminal.is_some() {
            return Ok(InvocationAction::Noop);
        }
        let Some((reason, grace_deadline)) = self.cancellation else {
            return Ok(InvocationAction::Noop);
        };
        if now < grace_deadline {
            return Ok(InvocationAction::CancelPending { grace_deadline });
        }
        let cause = match reason {
            CancellationReason::Requested => CauseCategory::Cancelled,
            CancellationReason::Deadline => CauseCategory::Deadline,
        };
        self.finish(terminal_outcome(
            OutcomeKind::Unknown,
            Some(cause),
            ExecutionKnowledge::PossiblyStarted,
        ))?;
        Ok(InvocationAction::TerminalApplied)
    }

    pub fn finish(
        &mut self,
        outcome: TerminalOutcome,
    ) -> Result<TerminalDisposition, InvocationTransitionError> {
        outcome
            .validate()
            .map_err(InvocationTransitionError::InvalidTerminalOutcome)?;

        if self.terminal.is_some() {
            return Ok(TerminalDisposition::Late);
        }

        if !matches!(
            self.stage,
            InvocationStage::Dispatched | InvocationStage::Accepted | InvocationStage::Running
        ) && !is_pre_dispatch_terminal(&outcome)
        {
            return Err(InvocationTransitionError::InvalidPreDispatchTerminal);
        }

        self.stage = InvocationStage::Terminal;
        self.terminal = Some(outcome);
        Ok(TerminalDisposition::Applied)
    }

    pub fn accept_stream_event<T>(
        &self,
        buffer: &mut BoundedEventBuffer<T>,
        sequence: u64,
        charged_bytes: usize,
        value: T,
    ) -> Result<(), StreamBufferError> {
        if self.terminal.is_some() || self.stage == InvocationStage::Terminal {
            return Err(StreamBufferError::Terminal);
        }
        if !matches!(
            self.stage,
            InvocationStage::Dispatched | InvocationStage::Accepted | InvocationStage::Running
        ) {
            return Err(StreamBufferError::InvalidStage);
        }
        buffer.push(sequence, charged_bytes, value)
    }

    fn transition(
        &mut self,
        expected: InvocationStage,
        next: InvocationStage,
    ) -> Result<(), InvocationTransitionError> {
        if self.stage != expected {
            return Err(InvocationTransitionError::InvalidStage);
        }
        self.stage = next;
        Ok(())
    }
}

fn pre_dispatch_outcome(kind: OutcomeKind, cause: CauseCategory) -> TerminalOutcome {
    terminal_outcome(kind, Some(cause), ExecutionKnowledge::NotStarted)
}

fn terminal_outcome(
    outcome: OutcomeKind,
    cause: Option<CauseCategory>,
    execution: ExecutionKnowledge,
) -> TerminalOutcome {
    TerminalOutcome {
        outcome,
        cause,
        execution,
        result: None,
        safe_message: None,
        diagnostic_id: None,
        retry_hint: false,
        target_code_namespace: None,
        target_code: None,
    }
}

fn is_pre_dispatch_terminal(outcome: &TerminalOutcome) -> bool {
    matches!(
        outcome.outcome,
        OutcomeKind::Failed | OutcomeKind::Cancelled
    ) && outcome.execution == ExecutionKnowledge::NotStarted
}

#[cfg(test)]
mod tests {
    use super::{
        BoundedEventBuffer, DEFAULT_CANCELLATION_GRACE, InvocationAction, InvocationLifecycle,
        InvocationStage, InvocationTiming, InvocationTransitionError, StreamBufferError,
        TerminalDisposition,
    };
    use crate::{CauseCategory, ExecutionKnowledge, OutcomeKind, TerminalOutcome};

    fn outcome(
        kind: OutcomeKind,
        cause: Option<CauseCategory>,
        execution: ExecutionKnowledge,
    ) -> TerminalOutcome {
        TerminalOutcome {
            outcome: kind,
            cause,
            execution,
            result: None,
            safe_message: None,
            diagnostic_id: None,
            retry_hint: false,
            target_code_namespace: None,
            target_code: None,
        }
    }

    #[test]
    fn lifecycle_requires_queue_before_single_dispatch_and_progresses_to_terminal() {
        let mut lifecycle = InvocationLifecycle::new();
        assert_eq!(lifecycle.stage(), InvocationStage::Created);
        assert_eq!(
            lifecycle.dispatch(),
            Err(InvocationTransitionError::InvalidStage)
        );
        lifecycle.queue().unwrap();
        lifecycle.dispatch().unwrap();
        assert_eq!(
            lifecycle.dispatch(),
            Err(InvocationTransitionError::InvalidStage)
        );
        lifecycle.accept().unwrap();
        lifecycle.start().unwrap();
        let terminal = outcome(OutcomeKind::Succeeded, None, ExecutionKnowledge::Completed);
        assert_eq!(
            lifecycle.finish(terminal.clone()),
            Ok(TerminalDisposition::Applied)
        );
        assert_eq!(lifecycle.stage(), InvocationStage::Terminal);
        assert_eq!(lifecycle.terminal(), Some(&terminal));
    }

    #[test]
    fn pre_dispatch_terminal_requires_known_not_started_outcome() {
        let mut lifecycle = InvocationLifecycle::new();
        let before_dispatch = outcome(
            OutcomeKind::Cancelled,
            Some(CauseCategory::Cancelled),
            ExecutionKnowledge::NotStarted,
        );
        assert_eq!(
            lifecycle.finish(before_dispatch),
            Ok(TerminalDisposition::Applied)
        );

        let mut lifecycle = InvocationLifecycle::new();
        let invalid = outcome(
            OutcomeKind::Unknown,
            Some(CauseCategory::Deadline),
            ExecutionKnowledge::PossiblyStarted,
        );
        assert_eq!(
            lifecycle.finish(invalid),
            Err(InvocationTransitionError::InvalidPreDispatchTerminal)
        );
        assert_eq!(lifecycle.stage(), InvocationStage::Created);
    }

    #[test]
    fn deadline_and_cancellation_obey_dispatch_boundary_and_grace() {
        use std::time::{Duration, Instant};

        let now = Instant::now();
        let deadline = now + Duration::from_secs(2);
        let mut before_dispatch = InvocationLifecycle::with_timing(InvocationTiming::new(
            Some(deadline),
            Duration::from_secs(5),
        ));
        assert_eq!(
            before_dispatch.observe_deadline(deadline),
            Ok(InvocationAction::TerminalApplied)
        );
        assert_eq!(
            before_dispatch.terminal().unwrap().execution,
            ExecutionKnowledge::NotStarted
        );
        assert_eq!(
            before_dispatch.terminal().unwrap().cause,
            Some(CauseCategory::Deadline)
        );

        let mut after_dispatch = InvocationLifecycle::with_timing(InvocationTiming::new(
            Some(deadline),
            Duration::from_secs(5),
        ));
        after_dispatch.queue().unwrap();
        after_dispatch.dispatch().unwrap();
        assert_eq!(
            after_dispatch.observe_deadline(deadline),
            Ok(InvocationAction::CancelPending {
                grace_deadline: deadline + Duration::from_secs(5),
            })
        );
        assert_eq!(
            after_dispatch.observe_cancel_grace(deadline + Duration::from_secs(4)),
            Ok(InvocationAction::CancelPending {
                grace_deadline: deadline + Duration::from_secs(5),
            })
        );
        assert_eq!(
            after_dispatch.observe_cancel_grace(deadline + Duration::from_secs(5)),
            Ok(InvocationAction::TerminalApplied)
        );
        assert_eq!(
            after_dispatch.terminal().unwrap().outcome,
            OutcomeKind::Unknown
        );
        assert_eq!(
            after_dispatch.terminal().unwrap().execution,
            ExecutionKnowledge::PossiblyStarted
        );
        assert_eq!(
            after_dispatch.terminal().unwrap().cause,
            Some(CauseCategory::Deadline)
        );
        assert_eq!(
            after_dispatch.observe_cancel_grace(deadline + Duration::from_secs(6)),
            Ok(InvocationAction::Noop)
        );

        let mut cancelled = InvocationLifecycle::new();
        cancelled.queue().unwrap();
        cancelled.dispatch().unwrap();
        let cancel_at = now + Duration::from_secs(10);
        let grace_deadline = cancel_at + DEFAULT_CANCELLATION_GRACE;
        assert_eq!(
            cancelled.request_cancel(cancel_at),
            Ok(InvocationAction::CancelPending { grace_deadline })
        );
        assert_eq!(
            cancelled.observe_cancel_grace(grace_deadline),
            Ok(InvocationAction::TerminalApplied)
        );
        assert_eq!(cancelled.terminal().unwrap().outcome, OutcomeKind::Unknown);
        assert_eq!(
            cancelled.terminal().unwrap().cause,
            Some(CauseCategory::Cancelled)
        );
    }

    #[test]
    fn stream_buffer_enforces_sequence_and_byte_and_event_limits_atomically() {
        let mut lifecycle = InvocationLifecycle::new();
        lifecycle.queue().unwrap();
        lifecycle.dispatch().unwrap();
        let mut buffer = BoundedEventBuffer::new(2, 8).unwrap();

        lifecycle
            .accept_stream_event(&mut buffer, 10, 4, "first")
            .unwrap();
        assert_eq!(buffer.buffered_bytes(), 4);
        assert_eq!(buffer.last_sequence(), Some(10));
        assert_eq!(
            lifecycle.accept_stream_event(&mut buffer, 9, 1, "out of order"),
            Err(StreamBufferError::InvalidSequence)
        );
        assert_eq!(
            lifecycle.accept_stream_event(&mut buffer, 11, 5, "too many bytes"),
            Err(StreamBufferError::Full)
        );
        assert_eq!(buffer.buffered_bytes(), 4);
        assert_eq!(buffer.last_sequence(), Some(10));
        assert_eq!(
            lifecycle.accept_stream_event(&mut buffer, 12, 1, "gap"),
            Err(StreamBufferError::InvalidSequence)
        );
        lifecycle
            .accept_stream_event(&mut buffer, 11, 4, "next")
            .unwrap();
        assert_eq!(buffer.len(), 2);
        assert_eq!(
            lifecycle.accept_stream_event(&mut buffer, 12, 0, "too many events"),
            Err(StreamBufferError::Full)
        );
        assert_eq!(buffer.pop().unwrap().value, "first");
        assert_eq!(buffer.buffered_bytes(), 4);
        lifecycle
            .accept_stream_event(&mut buffer, 12, 4, "released capacity")
            .unwrap();
        lifecycle
            .finish(outcome(
                OutcomeKind::Succeeded,
                None,
                ExecutionKnowledge::Completed,
            ))
            .unwrap();
        assert_eq!(
            lifecycle.accept_stream_event(&mut buffer, 13, 1, "after terminal"),
            Err(StreamBufferError::Terminal)
        );
        assert_eq!(buffer.len(), 2);
        buffer.clear();
        assert!(buffer.is_empty());
        assert_eq!(buffer.buffered_bytes(), 0);
    }

    #[test]
    fn timing_race_matrix_preserves_first_signal_and_terminal() {
        use std::time::{Duration, Instant};

        let now = Instant::now();
        let deadline = now + Duration::from_secs(10);
        let timing = InvocationTiming::new(Some(deadline), Duration::from_secs(3));
        assert_eq!(timing.remaining_budget(now), Some(Duration::from_secs(10)));
        assert!(!timing.is_expired(deadline - Duration::from_nanos(1)));
        assert!(timing.is_expired(deadline));
        assert_eq!(timing.remaining_budget(deadline), Some(Duration::ZERO));
        assert_eq!(
            timing.remaining_budget(deadline + Duration::from_secs(1)),
            Some(Duration::ZERO)
        );

        let mut lifecycle = InvocationLifecycle::with_timing(timing);
        lifecycle.queue().unwrap();
        lifecycle.dispatch().unwrap();
        let cancel_at = now + Duration::from_secs(2);
        let cancel_grace = cancel_at + Duration::from_secs(3);
        assert_eq!(
            lifecycle.request_cancel(cancel_at),
            Ok(InvocationAction::CancelPending {
                grace_deadline: cancel_grace
            })
        );
        assert_eq!(
            lifecycle.request_cancel(cancel_at + Duration::from_secs(1)),
            Ok(InvocationAction::CancelPending {
                grace_deadline: cancel_grace
            })
        );
        assert_eq!(
            lifecycle.observe_deadline(deadline),
            Ok(InvocationAction::CancelPending {
                grace_deadline: cancel_grace
            })
        );
        assert_eq!(
            lifecycle.cancellation_request(),
            Some((super::CancellationReason::Requested, cancel_grace))
        );

        let target_terminal = outcome(
            OutcomeKind::Failed,
            Some(CauseCategory::ModuleError),
            ExecutionKnowledge::Completed,
        );
        assert_eq!(
            lifecycle.finish(target_terminal.clone()),
            Ok(TerminalDisposition::Applied)
        );
        assert_eq!(
            lifecycle.observe_cancel_grace(cancel_grace),
            Ok(InvocationAction::Noop)
        );
        assert_eq!(
            lifecycle.observe_deadline(deadline),
            Ok(InvocationAction::Noop)
        );
        assert_eq!(
            lifecycle.request_cancel(deadline),
            Ok(InvocationAction::Noop)
        );
        assert_eq!(lifecycle.terminal(), Some(&target_terminal));
    }

    #[test]
    fn pre_dispatch_cancel_is_known_and_instant_overflow_is_atomic() {
        use std::time::{Duration, Instant};

        let now = Instant::now();
        let mut lifecycle = InvocationLifecycle::new();
        assert_eq!(
            lifecycle.request_cancel(now),
            Ok(InvocationAction::TerminalApplied)
        );
        let terminal = lifecycle.terminal().unwrap().clone();
        assert_eq!(terminal.outcome, OutcomeKind::Cancelled);
        assert_eq!(terminal.execution, ExecutionKnowledge::NotStarted);
        assert_eq!(lifecycle.request_cancel(now), Ok(InvocationAction::Noop));
        assert_eq!(lifecycle.terminal(), Some(&terminal));

        let mut overflow =
            InvocationLifecycle::with_timing(InvocationTiming::new(None, Duration::MAX));
        overflow.queue().unwrap();
        overflow.dispatch().unwrap();
        assert_eq!(
            overflow.request_cancel(now),
            Err(InvocationTransitionError::TimeOverflow)
        );
        assert_eq!(overflow.cancellation_request(), None);
        assert_eq!(overflow.terminal(), None);
    }

    #[test]
    fn stream_buffer_accepts_exact_byte_limit_and_releases_capacity() {
        let mut buffer = BoundedEventBuffer::new(2, 8).unwrap();
        buffer.push(1, 8, "exact limit").unwrap();
        assert_eq!(buffer.buffered_bytes(), 8);
        assert_eq!(buffer.push(2, 1, "one over"), Err(StreamBufferError::Full));
        assert_eq!(buffer.buffered_bytes(), 8);
        assert_eq!(buffer.last_sequence(), Some(1));
        assert_eq!(buffer.pop().unwrap().value, "exact limit");
        assert_eq!(buffer.buffered_bytes(), 0);
        buffer.push(2, 8, "capacity reused").unwrap();
        assert_eq!(buffer.buffered_bytes(), 8);
    }

    #[test]
    fn first_terminal_is_immutable_and_late_results_do_not_replace_it() {
        let mut lifecycle = InvocationLifecycle::new();
        lifecycle.queue().unwrap();
        lifecycle.dispatch().unwrap();
        let first = outcome(
            OutcomeKind::Unknown,
            Some(CauseCategory::TransportLost),
            ExecutionKnowledge::PossiblyStarted,
        );
        let late = outcome(OutcomeKind::Succeeded, None, ExecutionKnowledge::Completed);
        assert_eq!(
            lifecycle.finish(first.clone()),
            Ok(TerminalDisposition::Applied)
        );
        assert_eq!(lifecycle.finish(late), Ok(TerminalDisposition::Late));
        assert_eq!(lifecycle.terminal(), Some(&first));
    }
}
