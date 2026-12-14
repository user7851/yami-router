use super::*;
use crate::route_owner::{ChildProfile, RootHandle, RootRequest, RootState};
use router_core::{JsonPayload, PayloadRole, SchemaDocument};
use std::future::{Future, pending};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[path = "causal_work_grpc_tests.rs"]
mod grpc;

async fn peer(
    snapshot: &ValidatedSnapshot,
    module: &str,
    generation: &'static str,
    select: bool,
) -> (ConnectSession, Peer) {
    let (mut session, mut peer) =
        Peer::open_with_profiles(snapshot, module, generation, None, false, true).await;
    peer.select_causal_work = select;
    peer.send_ready_with_mode(module, &mut session, true, "unary")
        .await;
    (session, peer)
}

fn input() -> wire::JsonPayload {
    test_invocation(PARENT).invocation.input.unwrap()
}

fn causal(root: &RootHandle) -> wire::CausalContext {
    wire::CausalContext {
        runtime_id: Some(id(root.runtime_id().as_str())),
        parent_invocation_id: Some(id(root.invocation_id().as_str())),
        parent_task_id: Some(id(root.task_id().as_str())),
        remaining_budget_ms: 4_000,
        ..Default::default()
    }
}

fn group(root: &RootHandle) -> wire::BranchGroupRequest {
    wire::BranchGroupRequest {
        group_id: Some(id("group")),
        causal: Some(causal(root)),
        join: wire::JoinPolicy::JoinAll as i32,
        branches: vec![wire::BranchCall {
            branch_id: Some(id("branch")),
            route_id: ROUTE.into(),
            payload: Some(input()),
            ..Default::default()
        }],
        max_parallelism: 1,
    }
}

async fn group_reply(peer: &mut Peer, message: &str) -> wire::BranchGroupResult {
    let ClientBody::BranchGroupResult(result) = peer.next().await else {
        panic!("expected group result")
    };
    assert_eq!(result.group_id, Some(id("group")));
    assert_eq!(result.request_message_id, Some(id(message)));
    result
}

async fn root(owner: &RouteOwner, a: &mut Peer) -> (RootHandle, wire::Invocation) {
    let handle = owner
        .start_root(RootRequest {
            module_id: "module-a",
            capability_id: "lookup",
            operation_id: "lookup",
            input: &JsonPayload::from(&input()),
            timeout: DISPATCH_TIMEOUT,
        })
        .await
        .unwrap();
    let invocation = a.invocation().await;
    assert_eq!(
        invocation.invocation_id,
        Some(id(handle.invocation_id().as_str()))
    );
    (handle, invocation)
}

fn limits() -> RouteOwnerLimits {
    RouteOwnerLimits {
        max_sessions: 3,
        max_scopes: 4,
        max_requests: 1,
        max_dispatches: 4,
        timeout: DISPATCH_TIMEOUT,
    }
}

async fn attach_targets(owner: &RouteOwner, snapshot: &ValidatedSnapshot) -> (Peer, Peer) {
    let (b_session, b) = peer(snapshot, "module-b", "generation-b", true).await;
    let (c_session, c) = Peer::ready_with_mode(snapshot, "module-c", "generation-c", "unary").await;
    owner.attach("module-b", b_session).await.unwrap();
    owner.attach("module-c", c_session).await.unwrap();
    (b, c)
}

#[tokio::test]
async fn causal_work_groups_bind_exact_parent_and_reject_atomically_without_replay() {
    let snapshot = snapshot();
    let mut owner = RouteOwner::new(snapshot.clone(), limits()).unwrap();
    let (a_session, mut a) = peer(&snapshot, "module-a", "generation-a", true).await;
    owner.attach("module-a", a_session).await.unwrap();
    let (mut b, _c) = attach_targets(&owner, &snapshot).await;
    let (root, parent) = root(&owner, &mut a).await;
    let good = group(&root);
    b.send("foreign", Body::BranchGroupRequest(good.clone()))
        .await;
    let result = group_reply(&mut b, "foreign").await;
    assert_eq!(
        result.rejection_cause,
        wire::CauseCategory::PermissionDenied as i32
    );
    assert!(result.outcomes.is_empty());

    let mut invalid = good.clone();
    invalid.branches.push(wire::BranchCall {
        branch_id: Some(id("invalid")),
        payload: Some(input()),
        route_id: "missing-route".into(),
        ..Default::default()
    });
    a.send("invalid", Body::BranchGroupRequest(invalid)).await;
    let result = group_reply(&mut a, "invalid").await;
    assert_ne!(result.rejection_cause, 0);
    assert!(result.outcomes.is_empty());
    b.assert_quiet().await;
    a.send("first", Body::BranchGroupRequest(good.clone()))
        .await;
    let sent = b.invocation().await;
    b.finish(sent).await;
    let result = group_reply(&mut a, "first").await;
    assert!(result.join_satisfied && !result.partial);
    assert_eq!(result.rejection_cause, 0);
    assert_eq!(result.outcomes[0].branch_id, Some(id("branch")));
    assert_eq!(
        result.outcomes[0].outcome.as_ref().unwrap().outcome,
        wire::OutcomeKind::Succeeded as i32
    );

    a.send("duplicate", Body::BranchGroupRequest(good.clone()))
        .await;
    assert_eq!(
        group_reply(&mut a, "duplicate").await.rejection_cause,
        wire::CauseCategory::ProtocolError as i32
    );
    a.finish(parent).await;
    timeout(WAIT, async {
        while owner.root_status(&root).unwrap().state != RootState::Succeeded {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    a.send("stale", Body::BranchGroupRequest(good.clone()))
        .await;
    assert_eq!(
        group_reply(&mut a, "stale").await.rejection_cause,
        wire::CauseCategory::PermissionDenied as i32
    );
    drop(a);
    timeout(WAIT, owner.wait_for_retired_pump(2)).await.unwrap();
    let (replacement, mut a) = peer(&snapshot, "module-a", "generation-a", true).await;
    owner.attach("module-a", replacement).await.unwrap();
    a.assert_quiet().await;
    a.send("replacement", Body::BranchGroupRequest(good)).await;
    assert_eq!(
        group_reply(&mut a, "replacement").await.rejection_cause,
        wire::CauseCategory::PermissionDenied as i32
    );
    b.assert_quiet().await;
    timeout(WAIT, owner.close()).await.unwrap();
}

#[tokio::test]
async fn causal_work_any_success_publishes_one_partial_snapshot() {
    let snapshot = snapshot();
    let mut owner = RouteOwner::new(snapshot.clone(), limits()).unwrap();
    let (session, mut a) = peer(&snapshot, "module-a", "generation-a", true).await;
    owner.attach("module-a", session).await.unwrap();
    let (mut b, mut c) = attach_targets(&owner, &snapshot).await;
    let (root, parent) = root(&owner, &mut a).await;
    let mut request = group(&root);
    request.join = wire::JoinPolicy::JoinAnySuccess as i32;
    request.branches.push(wire::BranchCall {
        branch_id: Some(id("queued-loser")),
        route_id: INDEPENDENT.into(),
        payload: Some(input()),
        ..Default::default()
    });
    a.send("any", Body::BranchGroupRequest(request)).await;
    let winner = b.invocation().await;
    b.finish(winner).await;
    let result = group_reply(&mut a, "any").await;
    assert_eq!(result.rejection_cause, 0);
    assert!(result.join_satisfied && result.partial);
    assert_eq!(result.outcomes.len(), 1);
    assert_eq!(result.outcomes[0].branch_id, Some(id("branch")));
    a.assert_quiet().await;
    c.assert_quiet().await;
    a.finish(parent).await;
    timeout(WAIT, owner.close()).await.unwrap();
}

#[tokio::test]
async fn causal_work_result_waits_for_control_capacity_without_blocking_parent_settlement() {
    let snapshot = snapshot();
    let mut owner = RouteOwner::new(snapshot.clone(), limits()).unwrap();
    let (session, mut a) = peer(&snapshot, "module-a", "generation-a", true).await;
    let control_slot = session.sender.control_frame_slot.clone();
    owner.attach("module-a", session).await.unwrap();
    let (mut b, _c) = attach_targets(&owner, &snapshot).await;
    let (root, parent) = root(&owner, &mut a).await;

    let slot = control_slot.try_acquire_owned().unwrap();
    a.send("blocked", Body::BranchGroupRequest(group(&root)))
        .await;
    let branch = b.invocation().await;
    b.finish(branch).await;
    a.assert_quiet().await;
    a.finish(parent).await;
    timeout(WAIT, async {
        while owner.root_status(&root).unwrap().state != RootState::Succeeded {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    drop(slot);

    let result = group_reply(&mut a, "blocked").await;
    assert!(result.join_satisfied && !result.partial);
    assert_eq!(result.rejection_cause, 0);
    assert_eq!(result.outcomes.len(), 1);
    a.assert_quiet().await;
    timeout(WAIT, owner.close()).await.unwrap();
}

fn child_profile<F, Fut>(execute: F) -> ChildProfile
where
    F: Fn(crate::route_owner::ChildContext, router_core::ValidatedJsonPayload) -> Fut
        + Send
        + Sync
        + 'static,
    Fut: Future<Output = Result<JsonPayload, router_core::CauseCategory>> + Send + 'static,
{
    let document = |role| {
        let template = input();
        SchemaDocument {
            operation_id: "entry".into(),
            role,
            schema_id: template.schema_id,
            profile: template.schema_profile,
            declared_digest: template.schema_digest.unwrap().value,
            utf8_json: TEST_SCHEMA.to_vec(),
        }
    };
    ChildProfile::new(
        OpaqueId::new("profile").unwrap(),
        OpaqueId::new("entry").unwrap(),
        document(PayloadRole::Input),
        document(PayloadRole::Output),
        execute,
    )
}

#[tokio::test]
async fn causal_work_child_correlates_accept_reject_terminal_and_deduplicates() {
    let snapshot = snapshot();
    let executions = Arc::new(AtomicUsize::new(0));
    let profile = child_profile({
        let executions = executions.clone();
        move |_, _| {
            executions.fetch_add(1, Ordering::SeqCst);
            async { Ok(JsonPayload::from(&input())) }
        }
    });
    let mut owner =
        RouteOwner::new_with_child_profile(snapshot.clone(), limits(), profile).unwrap();
    let (session, mut a) = peer(&snapshot, "module-a", "generation-a", true).await;
    owner.attach("module-a", session).await.unwrap();
    let (_b, _c) = attach_targets(&owner, &snapshot).await;
    let (root, parent) = root(&owner, &mut a).await;
    let request = wire::CreateRuntime {
        request_id: Some(id("create")),
        parent: Some(causal(&root)),
        input: Some(input()),
        allowed_profile_id: "profile".into(),
        idempotency_key: "child-key".into(),
        ..Default::default()
    };
    let mut invalid = request.clone();
    invalid.parent.as_mut().unwrap().parent_task_id = Some(id("wrong-task"));
    a.send("invalid", Body::CreateRuntime(invalid)).await;
    let ClientBody::RuntimeRejected(rejected) = a.next().await else {
        panic!("expected rejection")
    };
    assert_eq!(rejected.request_id, request.request_id);
    assert_eq!(rejected.request_message_id, Some(id("invalid")));
    assert_eq!(rejected.cause, wire::CauseCategory::PermissionDenied as i32);
    assert_eq!(executions.load(Ordering::SeqCst), 0);

    a.send("original", Body::CreateRuntime(request.clone()))
        .await;
    let ClientBody::RuntimeAccepted(accepted) = a.next().await else {
        panic!("expected acceptance")
    };
    assert_eq!(accepted.request_id, request.request_id);
    assert_eq!(accepted.request_message_id, Some(id("original")));
    let ClientBody::RuntimeNotice(notice) = a.next().await else {
        panic!("expected terminal notice")
    };
    assert_eq!(notice.task_id, accepted.task_id);
    assert_eq!(notice.runtime_id, accepted.runtime_id);
    assert_eq!(notice.sequence, 1);
    assert_eq!(
        notice.terminal.unwrap().outcome,
        wire::OutcomeKind::Succeeded as i32
    );

    let mut changed = request.clone();
    changed.max_runtime_ms = 1_000;
    a.send("conflict", Body::CreateRuntime(changed)).await;
    let ClientBody::RuntimeRejected(conflict) = a.next().await else {
        panic!("expected idempotency conflict");
    };
    assert_eq!(conflict.request_message_id, Some(id("conflict")));
    assert_eq!(conflict.cause, wire::CauseCategory::ProtocolError as i32);

    let mut forbidden = request.clone();
    forbidden.model_selection = "module-chosen-model".into();
    a.send("override", Body::CreateRuntime(forbidden)).await;
    let ClientBody::RuntimeRejected(forbidden) = a.next().await else {
        panic!("expected unsupported override");
    };
    assert_eq!(forbidden.request_message_id, Some(id("override")));
    assert_eq!(forbidden.cause, wire::CauseCategory::Unsupported as i32);

    a.send("retry", Body::CreateRuntime(request)).await;
    let ClientBody::RuntimeAccepted(retry) = a.next().await else {
        panic!("expected retry acceptance")
    };
    assert_eq!(retry.request_message_id, Some(id("retry")));
    assert_eq!(retry.runtime_id, accepted.runtime_id);
    assert_eq!(retry.task_id, accepted.task_id);
    a.assert_quiet().await;
    assert_eq!(executions.load(Ordering::SeqCst), 1);
    a.finish(parent).await;
    timeout(WAIT, owner.close()).await.unwrap();
}

#[tokio::test]
async fn causal_work_unselected_profile_preserves_legacy_invocations_and_rejects_new_frames() {
    let snapshot = snapshot();
    let mut owner = RouteOwner::new(snapshot.clone(), limits()).unwrap();
    let (session, mut a) = peer(&snapshot, "module-a", "generation-a", false).await;
    let (_, mut updates) = owner
        .attach_with_updates(
            "module-a",
            session,
            RouteUpdateLimits::new(4, 4096).unwrap(),
        )
        .await
        .unwrap();
    let (_b, _c) = attach_targets(&owner, &snapshot).await;
    let (root, first) = root(&owner, &mut a).await;
    a.finish(first).await;
    timeout(WAIT, async {
        while owner.root_status(&root).unwrap().state != RootState::Succeeded {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    a.send("unnegotiated", Body::BranchGroupRequest(group(&root)))
        .await;
    let failure = timeout(WAIT, async {
        loop {
            if let Err(failure) = updates.recv().await {
                break failure;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(
        failure,
        RouteUpdateError::SessionFailed(TransportFailure::MalformedFrame)
    );
    assert!(a.requests.try_recv().is_err());
    timeout(WAIT, owner.close()).await.unwrap();
}

async fn status_peer(
    snapshot: &ValidatedSnapshot,
    module: &str,
    generation: &'static str,
) -> (ConnectSession, Peer) {
    let (mut session, mut peer) =
        Peer::open_with_profiles(snapshot, module, generation, None, false, true).await;
    peer.select_causal_work_status = true;
    peer.send_ready_with_mode(module, &mut session, true, "unary")
        .await;
    (session, peer)
}

#[tokio::test]
async fn causal_work_base_only_peer_keeps_branching_without_status() {
    let snapshot = snapshot();
    let mut owner = RouteOwner::new(snapshot.clone(), limits()).unwrap();
    let (session, mut a) = peer(&snapshot, "module-a", "generation-a", true).await;
    let (_, mut updates) = owner
        .attach_with_updates(
            "module-a",
            session,
            RouteUpdateLimits::new(4, 4096).unwrap(),
        )
        .await
        .unwrap();
    let (mut b, _c) = attach_targets(&owner, &snapshot).await;
    let (root, _parent) = root(&owner, &mut a).await;
    a.send("group", Body::BranchGroupRequest(group(&root)))
        .await;
    let branch = b.invocation().await;
    b.finish(branch).await;
    assert!(group_reply(&mut a, "group").await.join_satisfied);
    a.send(
        "unselected-query",
        Body::RuntimeQuery(wire::RuntimeQuery {
            task_id: Some(id("fixture-task")),
        }),
    )
    .await;
    let failure = timeout(WAIT, async {
        loop {
            if let Err(failure) = updates.recv().await {
                break failure;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(
        failure,
        RouteUpdateError::SessionFailed(TransportFailure::MalformedFrame)
    );
    timeout(WAIT, owner.close()).await.unwrap();
}

async fn status(
    peer: &mut Peer,
    message: &str,
    task: &Id,
    cancel: bool,
) -> wire::runtime_status::Result {
    let body = if cancel {
        Body::RuntimeCancel(wire::RuntimeCancel {
            task_id: Some(task.clone()),
            reason: "fixture stop".into(),
        })
    } else {
        Body::RuntimeQuery(wire::RuntimeQuery {
            task_id: Some(task.clone()),
        })
    };
    peer.send(message, body).await;
    let ClientBody::RuntimeStatus(reply) = peer.next().await else {
        panic!("expected correlated status")
    };
    assert_eq!(reply.task_id.as_ref(), Some(task));
    assert_eq!(reply.request_message_id, Some(id(message)));
    reply.result.unwrap()
}

async fn start_wire_child(peer: &mut Peer, root: &RootHandle, key: &str) -> Id {
    peer.send(
        key,
        Body::CreateRuntime(wire::CreateRuntime {
            request_id: Some(id(key)),
            parent: Some(causal(root)),
            input: Some(input()),
            allowed_profile_id: "profile".into(),
            idempotency_key: key.into(),
            ..Default::default()
        }),
    )
    .await;
    let ClientBody::RuntimeAccepted(reply) = peer.next().await else {
        panic!("expected child acceptance")
    };
    reply.task_id.unwrap()
}

#[tokio::test]
async fn causal_work_status_targets_one_child_and_retains_then_expires_result() {
    use wire::{RuntimeLookupFailure as Failure, RuntimePhase, runtime_status::Result};

    let snapshot = snapshot_with_limits(Some(startup_config::Limits {
        terminal_task_retention_seconds: 1,
        ..Default::default()
    }));
    let started = Arc::new(Semaphore::new(0));
    let profile = child_profile({
        let started = started.clone();
        move |_, _| {
            started.add_permits(1);
            pending()
        }
    });
    let mut owner = RouteOwner::new_with_child_profile(
        snapshot.clone(),
        RouteOwnerLimits {
            max_dispatches: 2,
            ..limits()
        },
        profile,
    )
    .unwrap();
    let (session, mut a) = status_peer(&snapshot, "module-a", "generation-a").await;
    owner.attach("module-a", session).await.unwrap();
    let (session, mut b) = status_peer(&snapshot, "module-b", "generation-b").await;
    owner.attach("module-b", session).await.unwrap();
    let (session, _c) = Peer::ready_with_mode(&snapshot, "module-c", "generation-c", "unary").await;
    owner.attach("module-c", session).await.unwrap();
    let (root, parent) = root(&owner, &mut a).await;
    let first = start_wire_child(&mut a, &root, "first").await;
    let second = start_wire_child(&mut a, &root, "second").await;
    timeout(WAIT, started.acquire_many(2))
        .await
        .unwrap()
        .unwrap()
        .forget();

    let missing = Result::Failure(Failure::NotFound.into());
    assert_eq!(
        status(&mut a, "missing", &id("absent-task"), false).await,
        missing
    );
    assert_eq!(
        status(&mut b, "foreign-cancel", &first, true).await,
        missing
    );
    assert_eq!(
        status(&mut a, "root-task", &id(root.task_id().as_str()), true).await,
        missing
    );
    let Result::Snapshot(running) = status(&mut a, "running", &first, false).await else {
        panic!("expected running child")
    };
    assert_eq!(running.phase, RuntimePhase::Running as i32);
    assert!(running.terminal.is_none());

    let Result::Snapshot(cancelling) = status(&mut a, "cancel", &first, true).await else {
        panic!("expected cancel snapshot")
    };
    assert_eq!(cancelling.phase, RuntimePhase::Cancelling as i32);
    let ClientBody::RuntimeNotice(notice) = a.next().await else {
        panic!("expected terminal notice")
    };
    assert_eq!(notice.task_id.as_ref(), Some(&first));
    assert_eq!(owner.root_status(&root).unwrap().state, RootState::Running);
    a.finish(parent).await;
    timeout(WAIT, async {
        while owner.root_status(&root).unwrap().state != RootState::Succeeded {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let Result::Snapshot(retained) = status(&mut a, "retained", &first, false).await else {
        panic!("expected retained result")
    };
    assert_eq!(retained.phase, RuntimePhase::Cancelled as i32);
    assert_eq!(retained.runtime_id, running.runtime_id);
    assert_eq!(retained.terminal, notice.terminal);
    assert_eq!(
        status(&mut a, "terminal-cancel", &first, true).await,
        Result::Snapshot(retained)
    );
    let Result::Snapshot(sibling) = status(&mut a, "sibling", &second, false).await else {
        panic!("expected running sibling")
    };
    assert_eq!(sibling.phase, RuntimePhase::Running as i32);

    // Begin using paused time only after real Connect I/O and terminal delivery.
    tokio::time::pause();
    tokio::time::advance(Duration::from_millis(1100)).await;
    tokio::time::resume();
    let expired = Result::Failure(Failure::ResultExpired.into());
    assert_eq!(status(&mut a, "expired", &first, false).await, expired);
    assert_eq!(
        status(&mut a, "expired-cancel", &first, true).await,
        expired
    );
    assert_eq!(
        status(&mut b, "foreign-expired", &first, false).await,
        missing
    );
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(1)).await;
    tokio::time::resume();
    assert_eq!(status(&mut a, "forgotten", &first, false).await, missing);

    drop(a);
    timeout(WAIT, owner.wait_for_retired_pump(2)).await.unwrap();
    let (replacement, mut a) = status_peer(&snapshot, "module-a", "generation-a").await;
    owner.attach("module-a", replacement).await.unwrap();
    assert_eq!(status(&mut a, "replacement", &second, true).await, missing);
    timeout(WAIT, owner.close()).await.unwrap();
}
