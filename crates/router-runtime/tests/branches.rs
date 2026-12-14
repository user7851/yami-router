use router_core::{
    BranchGroupId, BranchId, CancellationReason, CausalContext, CauseCategory, ExecutionKnowledge,
    GenerationId, JsonPayload, ModuleId, OpaqueId, OutcomeKind, RuntimeId, TaskId, TerminalOutcome,
};
use router_runtime::{
    BranchCall, BranchGroupHandle, BranchGroupRequest, BranchJoin, BranchLimits, BranchTarget,
    Error, IdempotencyKey, JoinPolicy, Limits, Owner, RuntimeRegistry, RuntimeState,
};
use std::time::Duration;

fn sec(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn owner() -> Owner {
    Owner::new("host").unwrap()
}

fn registry() -> RuntimeRegistry {
    RuntimeRegistry::with_branch_limits(
        Limits {
            active_root_runtimes: 4,
            active_runtimes: 4,
            active_tasks: 4,
            max_child_depth: 2,
            children_per_parent: 2,
            idempotency_keys: 8,
            terminal_retention: sec(10),
            dedup_window: sec(5),
        },
        BranchLimits {
            max_fan_out: 4,
            active_per_runtime: 2,
            groups_per_runtime: 2,
            cancellation_grace: sec(3),
        },
    )
    .unwrap()
}

fn running(registry: &RuntimeRegistry, name: &str, parent: Option<&RuntimeId>) -> RuntimeId {
    let id = RuntimeId::new(name).unwrap();
    let key = IdempotencyKey::new(name).unwrap();
    let task = TaskId::new(name).unwrap();
    if let Some(parent) = parent {
        registry
            .create_child(
                owner(),
                parent,
                key,
                id.clone(),
                task,
                CausalContext::default(),
                sec(0),
            )
            .unwrap();
    } else {
        registry
            .create_root(owner(), key, id.clone(), task, sec(0))
            .unwrap();
    }
    for state in [RuntimeState::Starting, RuntimeState::Running] {
        registry.transition(&owner(), &id, state, sec(0)).unwrap();
    }
    id
}

fn bid(name: &str) -> BranchId {
    BranchId::new(name).unwrap()
}

fn payload() -> JsonPayload {
    JsonPayload {
        utf8_json: b"42".to_vec(),
        schema_id: "answer-v1".into(),
        schema_profile: "router-json-schema-1".into(),
        schema_digest: None,
    }
}

fn request(id: &str, join: JoinPolicy, names: &[&str]) -> BranchGroupRequest {
    BranchGroupRequest {
        id: BranchGroupId::new(id).unwrap(),
        join,
        max_parallelism: 2,
        deadline: sec(40),
        branches: names
            .iter()
            .map(|name| BranchCall {
                id: bid(name),
                target: BranchTarget {
                    module_id: ModuleId::new("module").unwrap(),
                    generation_id: GenerationId::new("generation").unwrap(),
                    operation_id: OpaqueId::new(*name).unwrap(),
                    input: payload(),
                },
                deadline: None,
            })
            .collect(),
    }
}

fn admit(
    registry: &RuntimeRegistry,
    runtime: &RuntimeId,
    id: &str,
    join: JoinPolicy,
    names: &[&str],
) -> BranchGroupHandle {
    registry
        .admit_branch_group(&owner(), runtime, request(id, join, names), sec(0))
        .unwrap()
}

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

fn success() -> TerminalOutcome {
    TerminalOutcome {
        result: Some(payload()),
        ..outcome(OutcomeKind::Succeeded, None, ExecutionKnowledge::Completed)
    }
}

fn failure() -> TerminalOutcome {
    outcome(
        OutcomeKind::Failed,
        Some(CauseCategory::ModuleError),
        ExecutionKnowledge::Completed,
    )
}

#[test]
fn all_collects_in_admission_order_without_counting_duplicates() {
    let r = registry();
    let runtime = running(&r, "root", None);
    let group = admit(&r, &runtime, "all", JoinPolicy::All, &["a", "b", "c"]);
    let blocked = r.complete_branch(&owner(), &group.branch(bid("a")), success(), sec(0));
    assert_eq!(blocked, Err(Error::InvalidOutcome));
    let a = r
        .dispatch_branch(&owner(), &group, sec(0))
        .unwrap()
        .unwrap();
    let b = r
        .dispatch_branch(&owner(), &group, sec(0))
        .unwrap()
        .unwrap();
    assert_eq!(a.target.input, payload());
    assert_eq!(a.branch, group.branch(bid("a")));
    assert!(
        r.dispatch_branch(&owner(), &group, sec(0))
            .unwrap()
            .is_none()
    );

    assert!(
        r.complete_branch(&owner(), &b.branch, failure(), sec(1))
            .unwrap()
            .applied
    );
    assert!(
        !r.complete_branch(&owner(), &b.branch, success(), sec(1))
            .unwrap()
            .applied
    );
    let partial = r.poll_branch_group(&owner(), &group, sec(1)).unwrap();
    assert_eq!(partial.join, BranchJoin::Pending);
    assert_eq!(partial.completed, 1);
    assert!(partial.is_partial());
    let c = r
        .dispatch_branch(&owner(), &group, sec(1))
        .unwrap()
        .unwrap();
    r.complete_branch(&owner(), &c.branch, success(), sec(2))
        .unwrap();
    r.complete_branch(&owner(), &a.branch, success(), sec(2))
        .unwrap();

    let done = r.poll_branch_group(&owner(), &group, sec(2)).unwrap();
    assert_eq!(done.join, BranchJoin::AllComplete);
    assert!(!done.is_partial());
    assert_eq!(done.completed, 3);
    assert_eq!(
        done.branches
            .into_iter()
            .map(|b| (b.id, b.outcome.unwrap()))
            .collect::<Vec<_>>(),
        vec![
            (bid("a"), success()),
            (bid("b"), failure()),
            (bid("c"), success())
        ]
    );
    assert_eq!(
        r.get(&owner(), &runtime, sec(2)).unwrap().state,
        RuntimeState::Running
    );
}

#[test]
fn any_latches_winner_and_keeps_dispatched_remainder_until_grace() {
    let r = registry();
    let runtime = running(&r, "root", None);
    let group = admit(
        &r,
        &runtime,
        "any",
        JoinPolicy::AnySuccess,
        &["a", "b", "c", "d"],
    );
    let a = r
        .dispatch_branch(&owner(), &group, sec(0))
        .unwrap()
        .unwrap();
    let b = r
        .dispatch_branch(&owner(), &group, sec(0))
        .unwrap()
        .unwrap();
    let invalid = outcome(
        OutcomeKind::Succeeded,
        None,
        ExecutionKnowledge::PossiblyStarted,
    );
    assert_eq!(
        r.complete_branch(&owner(), &a.branch, invalid, sec(0)),
        Err(Error::InvalidOutcome)
    );
    r.complete_branch(&owner(), &a.branch, failure(), sec(1))
        .unwrap();
    let c = r
        .dispatch_branch(&owner(), &group, sec(1))
        .unwrap()
        .unwrap();
    let update = r
        .complete_branch(&owner(), &c.branch, success(), sec(2))
        .unwrap();
    assert_eq!(update.join, BranchJoin::AnySucceeded(bid("c")));
    assert_eq!(update.cancel_requests.len(), 1);
    assert_eq!(update.cancel_requests[0].branch, b.branch);
    assert_eq!(
        update.cancel_requests[0].reason,
        CancellationReason::Requested
    );
    assert_eq!(update.cancel_requests[0].grace_deadline, sec(5));
    let partial = r.poll_branch_group(&owner(), &group, sec(2)).unwrap();
    assert!(partial.is_partial());
    assert_eq!(partial.completed, 3);
    assert_eq!(partial.branches[0].outcome, Some(failure()));
    assert_eq!(partial.branches[1].outcome, None);
    assert_eq!(
        partial.branches[3].outcome.as_ref().unwrap().execution,
        ExecutionKnowledge::NotStarted
    );
    assert_eq!(
        partial.branches[3].outcome.as_ref().unwrap().outcome,
        OutcomeKind::Cancelled
    );
    assert_eq!(partial.cancel_requests, update.cancel_requests);
    assert_eq!(partial.next_wakeup, Some(sec(5)));
    assert!(
        r.dispatch_branch(&owner(), &group, sec(2))
            .unwrap()
            .is_none()
    );

    let drained = r.poll_branch_group(&owner(), &group, sec(5)).unwrap();
    assert!(!drained.is_partial());
    assert!(drained.cancel_requests.is_empty());
    assert_eq!(
        drained.branches[1].outcome,
        Some(outcome(
            OutcomeKind::Unknown,
            Some(CauseCategory::Cancelled),
            ExecutionKnowledge::PossiblyStarted
        ))
    );
    let late = r
        .complete_branch(&owner(), &b.branch, success(), sec(5))
        .unwrap();
    assert!(!late.applied);
    assert_eq!(late.join, update.join);
}

#[test]
fn deadlines_use_earlier_budget_and_any_exhaustion_preserves_all_failures() {
    let r = registry();
    let runtime = running(&r, "root", None);
    let mut group_request = request("any", JoinPolicy::AnySuccess, &["a", "b", "c"]);
    group_request.deadline = sec(4);
    group_request.max_parallelism = 1;
    group_request.branches[0].deadline = Some(sec(3));
    group_request.branches[1].deadline = Some(sec(10));
    let group = r
        .admit_branch_group(&owner(), &runtime, group_request, sec(0))
        .unwrap();
    let a = r
        .dispatch_branch(&owner(), &group, sec(0))
        .unwrap()
        .unwrap();
    assert_eq!(a.deadline, sec(3));
    let deadline = r.poll_branch_group(&owner(), &group, sec(3)).unwrap();
    assert_eq!(
        deadline.cancel_requests[0].reason,
        CancellationReason::Deadline
    );
    assert_eq!(deadline.cancel_requests[0].grace_deadline, sec(6));
    assert_eq!(deadline.branches[1].deadline, sec(4));
    assert!(
        r.dispatch_branch(&owner(), &group, sec(3))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        r.poll_branch_group(&owner(), &group, sec(4))
            .unwrap()
            .completed,
        2
    );
    assert!(
        r.complete_branch(&owner(), &a.branch, failure(), sec(5))
            .unwrap()
            .applied
    );
    let exhausted = r.poll_branch_group(&owner(), &group, sec(5)).unwrap();
    assert_eq!(exhausted.join, BranchJoin::AnyExhausted);
    assert_eq!(exhausted.branches[0].outcome, Some(failure()));
    for branch in &exhausted.branches[1..] {
        assert_eq!(
            branch.outcome,
            Some(outcome(
                OutcomeKind::Failed,
                Some(CauseCategory::Deadline),
                ExecutionKnowledge::NotStarted
            ))
        );
    }
}

#[test]
fn scoped_ids_limits_and_retention_prevent_stale_callbacks() {
    let r = registry();
    let runtime = running(&r, "root", None);
    let other_runtime = running(&r, "other-root", None);
    let invalid = |names: &[&str]| {
        r.admit_branch_group(
            &owner(),
            &runtime,
            request("same", JoinPolicy::All, names),
            sec(0),
        )
    };
    assert_eq!(invalid(&["a", "a"]), Err(Error::InvalidInput));
    assert_eq!(invalid(&["a", "b", "c", "d", "e"]), Err(Error::Capacity));
    let a = admit(&r, &runtime, "same", JoinPolicy::All, &["a", "b"]);
    assert_eq!(invalid(&["a"]), Err(Error::InvalidInput));
    let b = admit(&r, &runtime, "next", JoinPolicy::All, &["a"]);
    let other = admit(&r, &other_runtime, "same", JoinPolicy::All, &["a"]);
    assert_eq!(
        r.admit_branch_group(
            &owner(),
            &runtime,
            request("third", JoinPolicy::All, &["a"]),
            sec(0)
        ),
        Err(Error::Capacity)
    );
    assert_eq!(
        r.poll_branch_group(&Owner::new("intruder").unwrap(), &a, sec(0)),
        Err(Error::Unauthorized)
    );

    let a1 = r.dispatch_branch(&owner(), &a, sec(0)).unwrap().unwrap();
    let a2 = r.dispatch_branch(&owner(), &a, sec(0)).unwrap().unwrap();
    assert!(r.dispatch_branch(&owner(), &b, sec(0)).unwrap().is_none());
    assert!(
        r.dispatch_branch(&owner(), &other, sec(0))
            .unwrap()
            .is_some()
    );
    let cancel = r.cancel_branch_group(&owner(), &a, sec(1)).unwrap();
    assert_eq!(cancel.completed, 0);
    assert_eq!(cancel.cancel_requests.len(), 2);
    assert_eq!(
        r.cancel_branch_group(&owner(), &a, sec(2))
            .unwrap()
            .cancel_requests,
        cancel.cancel_requests
    );
    assert!(r.dispatch_branch(&owner(), &b, sec(2)).unwrap().is_none());
    r.complete_branch(&owner(), &a1.branch, failure(), sec(2))
        .unwrap();
    assert!(r.dispatch_branch(&owner(), &b, sec(2)).unwrap().is_some());
    r.poll_branch_group(&owner(), &a, sec(4)).unwrap();
    assert_eq!(
        r.poll_branch_group(&owner(), &a, sec(14)),
        Err(Error::NotFound)
    );
    let reused = r
        .admit_branch_group(
            &owner(),
            &runtime,
            request("same", JoinPolicy::All, &["a", "b"]),
            sec(14),
        )
        .unwrap();
    assert_ne!(reused, a);
    assert_eq!(
        r.complete_branch(&owner(), &a2.branch, success(), sec(14)),
        Err(Error::NotFound)
    );
    assert_eq!(
        r.poll_branch_group(&owner(), &reused, sec(14))
            .unwrap()
            .completed,
        0
    );
}

#[test]
fn runtime_cascade_and_shutdown_preserve_dispatch_knowledge() {
    let r = registry();
    let root = running(&r, "root", None);
    let child = running(&r, "child", Some(&root));
    let sibling = running(&r, "separate", None);
    let group = admit(&r, &child, "child-work", JoinPolicy::All, &["a", "b"]);
    let untouched = admit(&r, &sibling, "separate-work", JoinPolicy::All, &["a", "b"]);
    r.dispatch_branch(&owner(), &group, sec(0))
        .unwrap()
        .unwrap();
    r.dispatch_branch(&owner(), &untouched, sec(0))
        .unwrap()
        .unwrap();
    r.request_cancel(&owner(), &root, sec(1)).unwrap();
    let cancelling = r.poll_branch_group(&owner(), &group, sec(1)).unwrap();
    assert_eq!(cancelling.cancel_requests.len(), 1);
    assert_eq!(cancelling.completed, 1);
    assert!(
        r.poll_branch_group(&owner(), &untouched, sec(1))
            .unwrap()
            .cancel_requests
            .is_empty()
    );
    assert_eq!(
        r.dispatch_branch(&owner(), &group, sec(1)),
        Err(Error::InvalidTransition)
    );
    r.shutdown(sec(2)).unwrap();
    let stopped = r.poll_branch_group(&owner(), &group, sec(2)).unwrap();
    let separate = r.poll_branch_group(&owner(), &untouched, sec(2)).unwrap();
    assert_eq!(stopped.join, BranchJoin::AllComplete);
    assert_eq!(stopped.branches[1].outcome, cancelling.branches[1].outcome);
    assert_eq!(stopped.branches[0].outcome, separate.branches[0].outcome);
    assert_eq!(
        separate.branches[0].outcome,
        Some(outcome(
            OutcomeKind::Unknown,
            Some(CauseCategory::RouterShutdown),
            ExecutionKnowledge::PossiblyStarted
        ))
    );
    assert_eq!(
        separate.branches[1].outcome,
        Some(outcome(
            OutcomeKind::Failed,
            Some(CauseCategory::RouterShutdown),
            ExecutionKnowledge::NotStarted
        ))
    );
}

#[test]
fn overflow_does_not_strand_an_active_group() {
    let r = registry();
    let runtime = running(&r, "root", None);
    let g = admit(&r, &runtime, "live", JoinPolicy::All, &["a"]);
    let a = r.dispatch_branch(&owner(), &g, sec(0)).unwrap().unwrap();
    assert_eq!(
        r.cancel_branch_group(&owner(), &g, Duration::MAX),
        Err(Error::TimeOverflow)
    );
    assert!(
        r.complete_branch(&owner(), &a.branch, success(), sec(1))
            .unwrap()
            .applied
    );
}

#[test]
fn runtime_terminal_does_not_discard_draining_groups() {
    let r = registry();
    let runtime = running(&r, "root", None);
    let g = admit(&r, &runtime, "draining", JoinPolicy::All, &["a"]);
    r.dispatch_branch(&owner(), &g, sec(0)).unwrap().unwrap();
    r.transition(&owner(), &runtime, RuntimeState::Succeeded, sec(1))
        .unwrap();
    let group = r.poll_branch_group(&owner(), &g, sec(4)).unwrap();
    assert_eq!(group.join, BranchJoin::AllComplete);
    assert_eq!(
        group.branches[0].outcome.as_ref().unwrap().outcome,
        OutcomeKind::Unknown
    );
    assert!(r.poll_branch_group(&owner(), &g, sec(13)).is_ok());
    assert_eq!(
        r.get(&owner(), &runtime, sec(14)),
        Err(Error::ResultExpired)
    );
    assert_eq!(
        r.poll_branch_group(&owner(), &g, sec(14)),
        Err(Error::NotFound)
    );
}
