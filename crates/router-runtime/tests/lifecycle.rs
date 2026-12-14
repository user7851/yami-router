use router_core::{
    CausalContext, CauseCategory, ExecutionKnowledge, OutcomeKind, RuntimeId, TaskId,
    TerminalOutcome,
};
use router_runtime::{
    Accepted, CreateResult, Error, IdempotencyKey, Limits, Owner, RuntimeRegistry, RuntimeState,
};
use std::time::Duration;

fn rid(value: &str) -> RuntimeId {
    RuntimeId::new(value).unwrap()
}
fn tid(value: &str) -> TaskId {
    TaskId::new(value).unwrap()
}
fn registry() -> RuntimeRegistry {
    RuntimeRegistry::new(Limits {
        active_root_runtimes: 20,
        max_child_depth: 2,
        children_per_parent: 2,
        active_runtimes: 20,
        active_tasks: 4,
        idempotency_keys: 8,
        terminal_retention: Duration::from_secs(10),
        dedup_window: Duration::from_secs(5),
    })
    .unwrap()
}
fn success() -> TerminalOutcome {
    TerminalOutcome {
        outcome: OutcomeKind::Succeeded,
        cause: None,
        execution: ExecutionKnowledge::Completed,
        result: None,
        safe_message: None,
        diagnostic_id: None,
        retry_hint: false,
        target_code_namespace: None,
        target_code: None,
    }
}
fn create_root(r: &RuntimeRegistry) -> Accepted {
    match r
        .create_root(
            Owner::new("host").unwrap(),
            IdempotencyKey::new("root").unwrap(),
            rid("root-runtime"),
            tid("root-task"),
            Duration::ZERO,
        )
        .unwrap()
    {
        CreateResult::Created(value) => value,
        other => panic!("unexpected create result: {other:?}"),
    }
}

#[test]
fn idempotency_returns_same_handles_then_expired_never_recreates() {
    let r = registry();
    let owner = Owner::new("host").unwrap();
    let key = IdempotencyKey::new("same").unwrap();
    let first = r
        .create_root(
            owner.clone(),
            key.clone(),
            rid("r1"),
            tid("t1"),
            Duration::ZERO,
        )
        .unwrap();
    assert_eq!(
        r.create_root(
            owner.clone(),
            key.clone(),
            rid("r2"),
            tid("t2"),
            Duration::from_secs(1)
        )
        .unwrap(),
        CreateResult::Existing(match first {
            CreateResult::Created(a) => a,
            _ => unreachable!(),
        })
    );
    assert_eq!(
        r.create_root(
            owner.clone(),
            key.clone(),
            rid("r3"),
            tid("t3"),
            Duration::from_secs(5)
        )
        .unwrap(),
        CreateResult::Expired
    );
    assert_eq!(
        r.get(
            &Owner::new("host").unwrap(),
            &rid("r3"),
            Duration::from_secs(5)
        ),
        Err(Error::NotFound)
    );
    assert_eq!(
        r.get(
            &Owner::new("other").unwrap(),
            &rid("r1"),
            Duration::from_secs(5)
        ),
        Err(Error::Unauthorized)
    );
    let child_context = CausalContext {
        parent_task_id: Some(tid("t1")),
        ..Default::default()
    };
    r.create_child(
        Owner::new("host").unwrap(),
        &rid("r1"),
        IdempotencyKey::new("owned-child").unwrap(),
        rid("owned-child-runtime"),
        tid("owned-child-task"),
        child_context,
        Duration::from_secs(5),
    )
    .unwrap();
    let invalid_context = CausalContext {
        parent_task_id: Some(tid("not-parent-task")),
        ..Default::default()
    };
    assert_eq!(
        r.create_child(
            Owner::new("host").unwrap(),
            &rid("r1"),
            IdempotencyKey::new("bad-child").unwrap(),
            rid("bad-child-runtime"),
            tid("bad-child-task"),
            invalid_context,
            Duration::from_secs(5)
        ),
        Err(Error::NotFound)
    );
    assert_eq!(
        r.create_root(
            owner.clone(),
            key.clone(),
            rid("r4"),
            tid("t4"),
            Duration::from_secs(15)
        )
        .unwrap(),
        CreateResult::Created(Accepted {
            runtime_id: rid("r4"),
            task_id: tid("t4")
        })
    );
    assert_eq!(
        r.create_root(
            owner.clone(),
            key.clone(),
            rid("r5"),
            tid("t5"),
            Duration::from_secs(20)
        )
        .unwrap(),
        CreateResult::Expired
    );
    assert!(matches!(
        r.create_root(owner, key, rid("r6"), tid("t6"), Duration::from_secs(30))
            .unwrap(),
        CreateResult::Created(_)
    ));
}

#[test]
fn parent_cancel_cascades_and_child_completion_is_local() {
    let r = registry();
    create_root(&r);
    r.transition(
        &Owner::new("host").unwrap(),
        &rid("root-runtime"),
        RuntimeState::Starting,
        Duration::ZERO,
    )
    .unwrap();
    r.transition(
        &Owner::new("host").unwrap(),
        &rid("root-runtime"),
        RuntimeState::Running,
        Duration::ZERO,
    )
    .unwrap();
    r.create_child(
        Owner::new("host").unwrap(),
        &rid("root-runtime"),
        IdempotencyKey::new("child").unwrap(),
        rid("child-runtime"),
        tid("child-task"),
        CausalContext::default(),
        Duration::from_secs(1),
    )
    .unwrap();
    r.complete_task(
        &Owner::new("host").unwrap(),
        &rid("child-runtime"),
        &tid("child-task"),
        success(),
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(
        r.get(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            Duration::from_secs(2)
        )
        .unwrap()
        .state,
        RuntimeState::Running
    );
    let affected = r
        .request_cancel(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            Duration::from_secs(3),
        )
        .unwrap();
    assert!(affected.contains(&rid("root-runtime")) && affected.contains(&rid("child-runtime")));
    assert_eq!(
        r.get(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            Duration::from_secs(3)
        )
        .unwrap()
        .state,
        RuntimeState::Cancelling
    );
    let repeated = r
        .request_cancel(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            Duration::from_secs(4),
        )
        .unwrap();
    assert!(repeated.contains(&rid("root-runtime")));
    assert!(repeated.contains(&rid("child-runtime")));
    assert_eq!(
        r.transition(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            RuntimeState::Succeeded,
            Duration::from_secs(5),
        ),
        Ok(()),
    );
    assert_eq!(
        r.transition(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            RuntimeState::Failed,
            Duration::from_secs(6),
        ),
        Err(Error::InvalidTransition),
    );
}

#[test]
fn first_terminal_task_result_is_immutable_and_retention_expires() {
    let r = registry();
    create_root(&r);
    assert!(
        r.complete_task(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            &tid("root-task"),
            success(),
            Duration::from_secs(1)
        )
        .unwrap()
    );
    let mut late = success();
    late.outcome = OutcomeKind::Failed;
    late.cause = Some(CauseCategory::ModuleError);
    assert!(
        !r.complete_task(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            &tid("root-task"),
            late,
            Duration::from_secs(2)
        )
        .unwrap()
    );
    assert_eq!(
        r.get(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            Duration::from_secs(11)
        ),
        Err(Error::ResultExpired)
    );
}

#[test]
fn expired_result_is_reported_only_to_owner_then_tombstone_expires() {
    let r = registry();
    create_root(&r);
    r.complete_task(
        &Owner::new("host").unwrap(),
        &rid("root-runtime"),
        &tid("root-task"),
        success(),
        Duration::from_secs(1),
    )
    .unwrap();

    assert_eq!(
        r.get(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            Duration::from_secs(11),
        ),
        Err(Error::ResultExpired),
    );
    assert_eq!(
        r.get(
            &Owner::new("other").unwrap(),
            &rid("root-runtime"),
            Duration::from_secs(11),
        ),
        Err(Error::Unauthorized),
    );
    assert_eq!(
        r.get(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            Duration::from_secs(21),
        ),
        Err(Error::NotFound),
    );
}

#[test]
fn concurrent_duplicate_create_has_one_winner_and_one_handle_pair() {
    let r = std::sync::Arc::new(registry());
    let mut threads = Vec::new();
    for index in 0..8 {
        let registry = r.clone();
        threads.push(std::thread::spawn(move || {
            registry
                .create_root(
                    Owner::new("shared-owner").unwrap(),
                    IdempotencyKey::new("shared-key").unwrap(),
                    rid(&format!("runtime-{index}")),
                    tid(&format!("task-{index}")),
                    Duration::ZERO,
                )
                .unwrap()
        }));
    }
    let results = threads
        .into_iter()
        .map(|t| t.join().unwrap())
        .collect::<Vec<_>>();
    let created = results
        .iter()
        .filter(|r| matches!(r, CreateResult::Created(_)))
        .count();
    assert_eq!(created, 1);
    let accepted = results
        .into_iter()
        .filter_map(|r| match r {
            CreateResult::Created(a) | CreateResult::Existing(a) => Some(a),
            CreateResult::Expired => None,
        })
        .collect::<Vec<_>>();
    assert!(accepted.iter().all(|a| a == &accepted[0]));
}

#[test]
fn quota_failures_are_atomic_and_child_limits_are_enforced() {
    let r = RuntimeRegistry::new(Limits {
        active_root_runtimes: 1,
        max_child_depth: 1,
        children_per_parent: 1,
        active_runtimes: 2,
        active_tasks: 2,
        idempotency_keys: 4,
        terminal_retention: Duration::from_secs(10),
        dedup_window: Duration::from_secs(5),
    })
    .unwrap();
    create_root(&r);
    assert_eq!(
        r.create_root(
            Owner::new("host").unwrap(),
            IdempotencyKey::new("too-many").unwrap(),
            rid("blocked"),
            tid("blocked-task"),
            Duration::from_secs(1)
        ),
        Err(Error::Capacity)
    );
    assert_eq!(
        r.get(
            &Owner::new("host").unwrap(),
            &rid("blocked"),
            Duration::from_secs(1)
        ),
        Err(Error::NotFound)
    );
    r.create_child(
        Owner::new("host").unwrap(),
        &rid("root-runtime"),
        IdempotencyKey::new("child").unwrap(),
        rid("child-runtime"),
        tid("child-task"),
        CausalContext::default(),
        Duration::from_secs(1),
    )
    .unwrap();
    assert_eq!(
        r.create_child(
            Owner::new("host").unwrap(),
            &rid("root-runtime"),
            IdempotencyKey::new("child-2").unwrap(),
            rid("child-2"),
            tid("child-task-2"),
            CausalContext::default(),
            Duration::from_secs(2)
        ),
        Err(Error::Capacity)
    );
    assert_eq!(
        r.get(
            &Owner::new("host").unwrap(),
            &rid("child-2"),
            Duration::from_secs(2)
        ),
        Err(Error::NotFound)
    );
}

#[test]
fn cancel_and_task_completion_race_preserves_both_facts() {
    let r = std::sync::Arc::new(registry());
    create_root(&r);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));

    let cancel_registry = r.clone();
    let cancel_barrier = barrier.clone();
    let cancel = std::thread::spawn(move || {
        cancel_barrier.wait();
        cancel_registry.request_cancel(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            Duration::from_secs(1),
        )
    });

    let complete_registry = r.clone();
    let complete_barrier = barrier.clone();
    let complete = std::thread::spawn(move || {
        complete_barrier.wait();
        complete_registry.complete_task(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            &tid("root-task"),
            success(),
            Duration::from_secs(1),
        )
    });

    barrier.wait();
    assert!(cancel.join().unwrap().is_ok());
    assert_eq!(complete.join().unwrap(), Ok(true));
    let snapshot = r
        .get(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            Duration::from_secs(1),
        )
        .unwrap();
    assert!(snapshot.cancel_requested);
    assert_eq!(snapshot.state, RuntimeState::Cancelling);
    assert!(matches!(
        snapshot.tasks.get(&tid("root-task")),
        Some(router_runtime::TaskState::Terminal(_))
    ));
}

#[test]
fn runtime_task_key_and_depth_limits_are_enforced_atomically() {
    let limits = |active_runtimes, active_tasks, idempotency_keys| Limits {
        active_root_runtimes: 4,
        max_child_depth: 1,
        children_per_parent: 4,
        active_runtimes,
        active_tasks,
        idempotency_keys,
        terminal_retention: Duration::from_secs(10),
        dedup_window: Duration::from_secs(5),
    };

    let runtimes = RuntimeRegistry::new(limits(1, 4, 8)).unwrap();
    create_root(&runtimes);
    assert_eq!(
        runtimes.create_root(
            Owner::new("host").unwrap(),
            IdempotencyKey::new("second-root").unwrap(),
            rid("second-root"),
            tid("second-root-task"),
            Duration::from_secs(1),
        ),
        Err(Error::Capacity),
    );

    let tasks = RuntimeRegistry::new(limits(4, 1, 8)).unwrap();
    create_root(&tasks);
    assert_eq!(
        tasks.create_child(
            Owner::new("host").unwrap(),
            &rid("root-runtime"),
            IdempotencyKey::new("child").unwrap(),
            rid("child-runtime"),
            tid("child-task"),
            CausalContext::default(),
            Duration::from_secs(1),
        ),
        Err(Error::Capacity),
    );
    assert_eq!(
        tasks.get(
            &Owner::new("host").unwrap(),
            &rid("child-runtime"),
            Duration::from_secs(1),
        ),
        Err(Error::NotFound),
    );

    let keys = RuntimeRegistry::new(limits(4, 4, 1)).unwrap();
    create_root(&keys);
    assert_eq!(
        keys.create_root(
            Owner::new("host").unwrap(),
            IdempotencyKey::new("second-key").unwrap(),
            rid("second-key-runtime"),
            tid("second-key-task"),
            Duration::from_secs(1),
        ),
        Err(Error::Capacity),
    );

    let depth = RuntimeRegistry::new(limits(4, 4, 8)).unwrap();
    depth
        .create_root(
            Owner::new("host").unwrap(),
            IdempotencyKey::new("root").unwrap(),
            rid("depth-root"),
            tid("depth-root-task"),
            Duration::ZERO,
        )
        .unwrap();
    depth
        .create_child(
            Owner::new("host").unwrap(),
            &rid("depth-root"),
            IdempotencyKey::new("child").unwrap(),
            rid("depth-child"),
            tid("depth-child-task"),
            CausalContext::default(),
            Duration::from_secs(1),
        )
        .unwrap();
    assert_eq!(
        depth.create_child(
            Owner::new("host").unwrap(),
            &rid("depth-child"),
            IdempotencyKey::new("grandchild").unwrap(),
            rid("depth-grandchild"),
            tid("depth-grandchild-task"),
            CausalContext::default(),
            Duration::from_secs(2),
        ),
        Err(Error::Capacity),
    );
    assert_eq!(
        depth.get(
            &Owner::new("host").unwrap(),
            &rid("depth-grandchild"),
            Duration::from_secs(2),
        ),
        Err(Error::NotFound),
    );
}

#[test]
fn monotonic_time_and_overflow_reject_without_partial_create() {
    let r = registry();
    create_root(&r);
    r.transition(
        &Owner::new("host").unwrap(),
        &rid("root-runtime"),
        RuntimeState::Starting,
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(
        r.transition(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            RuntimeState::Running,
            Duration::from_secs(1)
        ),
        Err(Error::TimeWentBackwards)
    );
    let r = registry();
    assert_eq!(
        r.create_root(
            Owner::new("host").unwrap(),
            IdempotencyKey::new("overflow").unwrap(),
            rid("overflow-runtime"),
            tid("overflow-task"),
            Duration::MAX
        ),
        Err(Error::TimeOverflow)
    );
    assert_eq!(
        r.get(
            &Owner::new("host").unwrap(),
            &rid("overflow-runtime"),
            Duration::MAX
        ),
        Err(Error::NotFound)
    );
}

#[test]
fn shutdown_stops_admission_and_marks_volatile_work_unknown() {
    let r = registry();
    create_root(&r);
    r.shutdown(Duration::from_secs(1)).unwrap();
    r.shutdown(Duration::from_secs(1)).unwrap();
    assert_eq!(
        r.get(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            Duration::from_secs(1)
        )
        .unwrap()
        .state,
        RuntimeState::Unknown
    );
    assert_eq!(
        r.create_root(
            Owner::new("host").unwrap(),
            IdempotencyKey::new("after").unwrap(),
            rid("other"),
            tid("other-task"),
            Duration::from_secs(2)
        ),
        Err(Error::InvalidTransition)
    );
    assert_eq!(
        r.complete_task(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            &tid("root-task"),
            success(),
            Duration::from_secs(2)
        ),
        Err(Error::InvalidTransition)
    );
    assert_eq!(
        r.request_cancel(
            &Owner::new("host").unwrap(),
            &rid("root-runtime"),
            Duration::from_secs(2),
        ),
        Err(Error::InvalidTransition),
    );
}
