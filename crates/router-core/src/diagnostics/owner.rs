use super::*;
use crate::RuntimeId;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticJoinPolicy {
    All,
    AnySuccess,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticJoin {
    AllComplete,
    AnySucceeded,
    AnyExhausted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "phase")]
pub enum BranchGroupDiagnostic {
    Admitted {
        policy: DiagnosticJoinPolicy,
        branches: usize,
    },
    Rejected {
        cause: CauseCategory,
    },
    BranchSettled,
    Joined {
        decision: DiagnosticJoin,
        remaining: usize,
    },
    Drained,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChildDiagnostic {
    Admitted,
    Started,
    Terminal,
}

impl DiagnosticEvent {
    /// IDs come exclusively from committed owner state (or a verified parent for rejection).
    /// The optional invocation identifies a settled branch or the winning branch of a join.
    pub fn branch_group(
        parent: InvocationId,
        group: Option<u64>,
        phase: BranchGroupDiagnostic,
        invocation: Option<InvocationId>,
    ) -> Self {
        let mut event = Self::new(DiagnosticKind::BranchGroup, None, invocation);
        event.parent_invocation_id = Some(parent);
        event.group_correlation_id = group;
        event.branch_group = Some(phase);
        event
    }

    /// The child and parent IDs must be router-generated. No profile or request data is retained.
    pub fn child_runtime(parent: InvocationId, runtime: RuntimeId, phase: ChildDiagnostic) -> Self {
        let mut event = Self::new(DiagnosticKind::ChildRuntime, None, None);
        event.parent_invocation_id = Some(parent);
        event.child_runtime_id = Some(runtime);
        event.child = Some(phase);
        event
    }

    /// Copy only the bounded, typed facts from a terminal.
    pub fn with_terminal_facts(mut self, outcome: &crate::TerminalOutcome) -> Self {
        self.terminal = Some(DiagnosticTerminal {
            outcome: outcome.outcome,
            cause: outcome.cause,
            execution: outcome.execution,
        });
        self
    }
}
