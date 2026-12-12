use crate::{ExecutionKnowledge, OutcomeKind, TerminalOutcome, TerminalOutcomeError};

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
        }
    }
}

impl std::error::Error for InvocationTransitionError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InvocationLifecycle {
    stage: InvocationStage,
    terminal: Option<TerminalOutcome>,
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
        }
    }

    pub fn stage(&self) -> InvocationStage {
        self.stage
    }

    pub fn terminal(&self) -> Option<&TerminalOutcome> {
        self.terminal.as_ref()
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

fn is_pre_dispatch_terminal(outcome: &TerminalOutcome) -> bool {
    matches!(
        outcome.outcome,
        OutcomeKind::Failed | OutcomeKind::Cancelled
    ) && outcome.execution == ExecutionKnowledge::NotStarted
}

#[cfg(test)]
mod tests {
    use super::{
        InvocationLifecycle, InvocationStage, InvocationTransitionError, TerminalDisposition,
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
