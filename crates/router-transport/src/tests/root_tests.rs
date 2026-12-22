use super::*;
use crate::route_owner::{ChildError, ChildHandle, ChildProfile, ChildRequest};
use crate::route_owner::{RootError, RootHandle, RootRequest, RootState, RootStatus};
use router_core::{CauseCategory, ExecutionKnowledge, JsonPayload, PayloadDigest};
use router_core::{
    ChildDiagnostic, DiagnosticEvent, DiagnosticOverflowPolicy, OutcomeKind, PayloadRole,
    SchemaDocument,
};
use std::sync::Arc;

const CHILD_PROFILE: &str = "local-profile";
const CHILD_ENTRYPOINT: &str = "local-entrypoint";

fn limits() -> RouteOwnerLimits {
    RouteOwnerLimits {
        max_sessions: 3,
        max_scopes: 4,
        max_requests: 16,
        max_dispatches: 4,
        timeout: DISPATCH_TIMEOUT,
    }
}

async fn setup(
    capacity: usize,
    retention: u64,
) -> (RouteOwner, ConnectSender, Peer, Peer, Peer, RouteUpdates) {
    setup_inner(capacity, retention, None, None).await
}

async fn setup_inner(
    capacity: usize,
    retention: u64,
    profile: Option<ChildProfile>,
    diagnostics: Option<Arc<DiagnosticSink>>,
) -> (RouteOwner, ConnectSender, Peer, Peer, Peer, RouteUpdates) {
    let snapshot = snapshot_with_limits(Some(startup_config::Limits {
        cancellation_grace_seconds: 1,
        terminal_task_retention_seconds: retention,
        graceful_shutdown_seconds: 1,
        ..Default::default()
    }));
    let owner = match profile {
        Some(profile) => RouteOwner::new_with_child_profile_and_diagnostics(
            snapshot.clone(),
            limits(),
            profile,
            diagnostics,
        ),
        None => RouteOwner::new_with_root_capacity(snapshot.clone(), limits(), capacity),
    }
    .unwrap();
    let ((a_session, a), (b_session, b), (c_session, c)) = tokio::join!(
        Peer::ready_with_mode(&snapshot, "module-a", "generation-a", "unary"),
        Peer::ready(&snapshot, "module-b", "generation-b"),
        Peer::ready(&snapshot, "module-c", "generation-c"),
    );
    let source = a_session.sender.clone();
    let (_, updates) = owner
        .attach_with_updates(
            "module-a",
            a_session,
            RouteUpdateLimits::new(1, 4096).unwrap(),
        )
        .await
        .unwrap();
    owner.attach("module-b", b_session).await.unwrap();
    owner.attach("module-c", c_session).await.unwrap();
    (owner, source, a, b, c, updates)
}

async fn start(owner: &RouteOwner, name: &str, budget: Duration) -> Result<RootHandle, RootError> {
    owner
        .start_root(RootRequest {
            module_id: "module-a",
            capability_id: "lookup",
            operation_id: "lookup",
            input: &payload(name),
            timeout: budget,
        })
        .await
}

fn payload(name: &str) -> JsonPayload {
    let template = test_invocation(PARENT).invocation.input.unwrap();
    JsonPayload {
        utf8_json: serde_json::to_vec(&serde_json::json!({"name": name})).unwrap(),
        schema_id: template.schema_id,
        schema_profile: template.schema_profile,
        schema_digest: template.schema_digest.map(|d| PayloadDigest {
            algorithm: d.algorithm,
            value: d.value,
        }),
    }
}

async fn settled_child(owner: &RouteOwner, child: &ChildHandle) -> router_core::TerminalOutcome {
    timeout(WAIT, async {
        loop {
            if let Some(outcome) = owner.child_status(child).unwrap().outcome {
                return outcome;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("child settled")
}

#[tokio::test]
async fn local_children_admit_pinned_input_retain_outcomes_and_cancel_only_the_parent_tree() {
    let document = |role| {
        let template = payload("template");
        SchemaDocument {
            operation_id: CHILD_ENTRYPOINT.into(),
            role,
            schema_id: template.schema_id,
            profile: template.schema_profile,
            declared_digest: template.schema_digest.unwrap().value,
            utf8_json: TEST_SCHEMA.to_vec(),
        }
    };
    let (started_tx, mut started) = mpsc::unbounded_channel();
    let release = Arc::new(tokio::sync::Notify::new());
    let profile = ChildProfile::new(
        OpaqueId::new(CHILD_PROFILE).unwrap(),
        OpaqueId::new(CHILD_ENTRYPOINT).unwrap(),
        document(PayloadRole::Input),
        document(PayloadRole::Output),
        {
            let release = release.clone();
            move |context, input| {
                let started_tx = started_tx.clone();
                let release = release.clone();
                async move {
                    assert_eq!(context.profile_id.as_str(), CHILD_PROFILE);
                    assert_eq!(context.entrypoint.as_str(), CHILD_ENTRYPOINT);
                    assert_eq!(
                        context.config_generation_id.as_str(),
                        input.generation_id().as_str()
                    );
                    let name = input.value()["name"].as_str().unwrap();
                    started_tx.send(name.to_owned()).unwrap();
                    if name == "cancelled" {
                        std::future::pending().await
                    } else {
                        release.notified().await;
                        Ok(payload("child-result-canary"))
                    }
                }
            }
        },
    );
    let sink = Arc::new(
        DiagnosticSink::new(
            6,
            DiagnosticOverflowPolicy::DropOldest,
            100.try_into().unwrap(),
        )
        .unwrap(),
    );
    let (mut owner, source, mut a, _b, _c, updates) =
        setup_inner(256, 1, Some(profile), Some(sink.clone())).await;
    drop(updates);
    let first = start(&owner, "first-root", DISPATCH_TIMEOUT).await.unwrap();
    let _first_frame = a.invocation().await;
    let second = start(&owner, "second-root", DISPATCH_TIMEOUT)
        .await
        .unwrap();
    let second_frame = a.invocation().await;
    let cancelled = payload("cancelled");
    let independent = payload("independent-canary");
    let request = |input| ChildRequest {
        profile_id: CHILD_PROFILE,
        entrypoint: CHILD_ENTRYPOINT,
        input,
        timeout: WAIT,
    };
    let mut wrong_digest = payload("wrong-digest");
    wrong_digest.schema_digest.as_mut().unwrap().value[0] ^= 1;
    let mut wrong_shape = payload("wrong-shape");
    wrong_shape.utf8_json = br#"{"endpoint":"override"}"#.to_vec();
    for bad in [
        ChildRequest {
            profile_id: "other-profile",
            ..request(&independent)
        },
        ChildRequest {
            entrypoint: "unlisted",
            ..request(&independent)
        },
        request(&wrong_digest),
        request(&wrong_shape),
    ] {
        assert_eq!(
            owner.start_child(&first, bad).await.unwrap_err(),
            ChildError::AdmissionRejected
        );
    }
    assert!(started.try_recv().is_err());
    assert!(sink.snapshot().unwrap().events.is_empty());
    let other = RouteOwner::new(snapshot(), limits()).unwrap();
    assert_eq!(
        other
            .start_child(&first, request(&independent))
            .await
            .unwrap_err(),
        ChildError::ForeignHandle
    );

    let first_child = owner
        .start_child(&first, request(&cancelled))
        .await
        .unwrap();
    assert_eq!(
        timeout(WAIT, started.recv()).await.unwrap().unwrap(),
        "cancelled"
    );
    let second_child = owner
        .start_child(&second, request(&independent))
        .await
        .unwrap();
    assert_eq!(
        timeout(WAIT, started.recv()).await.unwrap().unwrap(),
        "independent-canary"
    );
    assert_ne!(first_child.runtime_id(), second_child.runtime_id());
    assert_ne!(first_child.task_id(), first.task_id());
    assert_eq!(
        other.child_status(&second_child),
        Err(ChildError::ForeignHandle)
    );

    owner.cancel_root(&first).await.unwrap();
    let ClientBody::Cancel(cancel) = a.next().await else {
        panic!("expected root cancel")
    };
    assert_eq!(
        cancel.invocation_id,
        Some(id(first.invocation_id().as_str()))
    );
    let cancelled = settled_child(&owner, &first_child).await;
    assert_eq!(cancelled.outcome, OutcomeKind::Cancelled);
    assert_eq!(cancelled.execution, ExecutionKnowledge::PossiblyStarted);
    assert_eq!(
        owner.child_status(&second_child).unwrap().state,
        RootState::Running
    );
    assert_eq!(
        owner
            .start_child(&first, request(&independent))
            .await
            .unwrap_err(),
        ChildError::ParentNotLive
    );

    // Observe Core terminal while holding the outbound gate so the root owner
    // cannot yet retire it. The admission gate must still reject a late create.
    let open = source.outbound_open.lock().await;
    a.finish_with_name(second_frame, "root-result").await;
    timeout(WAIT, async {
        loop {
            let core = source.runtime.lock().await;
            if core
                .invocation_lifecycle(second.invocation_id())
                .unwrap()
                .terminal()
                .is_some()
            {
                break;
            }
            drop(core);
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        owner.root_status(&second).unwrap().state,
        RootState::Running
    );
    {
        let late = owner.start_child(&second, request(&independent));
        tokio::pin!(late);
        assert!(futures_util::poll!(&mut late).is_pending());
        drop(open);
        assert_eq!(late.await.unwrap_err(), ChildError::ParentNotLive);
    }
    assert_eq!(
        settled(&owner, &second).await.outcome.unwrap().result,
        Some(payload("root-result"))
    );
    release.notify_one();
    let successful = settled_child(&owner, &second_child).await;
    assert_eq!(successful.result, Some(payload("child-result-canary")));
    assert!(started.try_recv().is_err());
    assert_eq!(
        owner.child_status(&second_child).unwrap().state,
        RootState::Succeeded
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        owner.child_status(&second_child),
        Err(ChildError::ResultExpired)
    );
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(owner.child_status(&second_child), Err(ChildError::NotFound));
    owner.close().await;
    let diagnostics = sink.drain().unwrap();
    assert_eq!(diagnostics.counters.accepted, 6);
    assert_eq!(diagnostics.counters.evicted, 0);
    for (parent, child, outcome) in [
        (&first, &first_child, &cancelled),
        (&second, &second_child, &successful),
    ] {
        let events = diagnostics
            .events
            .iter()
            .filter(|event| event.safe_projection().child_runtime_id == Some(child.runtime_id()))
            .cloned()
            .collect::<Vec<_>>();
        let event = |phase| {
            DiagnosticEvent::child_runtime(
                parent.invocation_id().clone(),
                child.runtime_id().clone(),
                phase,
            )
        };
        assert_eq!(
            events,
            [
                event(ChildDiagnostic::Admitted),
                event(ChildDiagnostic::Started),
                event(ChildDiagnostic::Terminal).with_terminal_facts(outcome)
            ]
        );
        for event in events {
            let projection = event.safe_projection();
            let json = serde_json::to_string(&projection).unwrap();
            assert!(projection.generation_id.is_none());
            for output in [json, event.to_string(), format!("{event:?}")] {
                assert!(!output.contains("canary"), "{output}");
                assert!(
                    !output.contains(CHILD_PROFILE) && !output.contains(CHILD_ENTRYPOINT),
                    "{output}"
                );
            }
        }
    }
}

async fn settled(owner: &RouteOwner, handle: &RootHandle) -> RootStatus {
    timeout(WAIT, async {
        loop {
            let status = owner.root_status(handle).unwrap();
            if status.state.is_terminal() {
                assert!(status.outcome.is_some());
                return status;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("root settled")
}

#[tokio::test]
async fn retained_unary_roots_finish_independently_and_route_only_while_live() {
    let (mut owner, source, mut a, mut b, _c, updates) = setup(2, 10).await;
    drop(updates);
    let config = ConfigGenerationId::new("g".repeat(128)).unwrap();
    let startup = owner.admit_startup(config.clone()).await.unwrap();
    assert_eq!(startup.config_generation_id(), &config);
    let first = start(&owner, "first", WAIT).await.unwrap();
    let first_frame = a.invocation().await;
    let second = start(&owner, "second", WAIT).await.unwrap();
    let second_frame = a.invocation().await;
    assert_ne!(first.runtime_id(), second.runtime_id());
    assert_ne!(first.task_id(), second.task_id());
    for handle in [&first, &second] {
        let runtime = handle.runtime_id().as_str();
        let task = handle.task_id().as_str();
        let invocation = handle.invocation_id().as_str();
        assert!(runtime.starts_with("host-root-runtime-"));
        assert!(task.starts_with("host-root-task-"));
        assert!(invocation.starts_with("host-root-invocation-"));
        assert!([runtime, task, invocation].iter().all(|id| id.len() <= 128));
    }
    let legacy = startup
        .admit_host_invocation(
            InvocationId::new(PARENT).unwrap(),
            "module-a",
            "lookup",
            "lookup",
        )
        .unwrap();
    assert_eq!(
        owner
            .start_parent(
                &source,
                &legacy,
                test_invocation(PARENT),
                OpaqueId::new(first.runtime_id().as_str()).unwrap()
            )
            .await,
        Err(TransportError::AdmissionRejected),
    );
    for (handle, frame, name) in [
        (&first, &first_frame, "first"),
        (&second, &second_frame, "second"),
    ] {
        assert_eq!(
            frame.invocation_id,
            Some(id(handle.invocation_id().as_str()))
        );
        assert_eq!(
            frame.causal.as_ref().unwrap().runtime_id,
            Some(id(handle.runtime_id().as_str()))
        );
        assert_eq!(
            frame.input.as_ref().unwrap().utf8_json,
            format!(r#"{{"name":"{name}"}}"#).as_bytes()
        );
    }
    let mut route = request("root-route", ROUTE, first.runtime_id().as_str());
    route.causal.as_mut().unwrap().parent_invocation_id = first_frame.invocation_id.clone();
    a.send("root-route", Body::RouteRequest(route.clone()))
        .await;
    let target = b.invocation().await;
    assert_eq!(b.finish(target).await, a.outcome("root-route").await);
    let second_expected = a.finish_with_name(second_frame, "second-result").await;
    let second_status = settled(&owner, &second).await;
    assert_eq!(second_status.state, RootState::Succeeded);
    assert_eq!(
        second_status.outcome.unwrap().result.unwrap().utf8_json,
        second_expected.result.unwrap().utf8_json
    );
    assert_eq!(owner.root_status(&first).unwrap().state, RootState::Running);
    let first_expected = a.finish_with_name(first_frame, "first-result").await;
    let first_status = settled(&owner, &first).await;
    assert_eq!(first_status.state, RootState::Succeeded);
    assert_eq!(
        first_status.outcome.unwrap().result.unwrap().utf8_json,
        first_expected.result.unwrap().utf8_json
    );
    assert!(
        source
            .runtime
            .lock()
            .await
            .invocation_lifecycle(first.invocation_id())
            .is_none()
    );
    route.request_id = Some(id("retired-route"));
    a.send("retired-route", Body::RouteRequest(route)).await;
    assert_eq!(
        a.outcome("retired-route").await.cause,
        wire::CauseCategory::PermissionDenied as i32
    );
    assert_eq!(
        start(&owner, "full", WAIT).await.unwrap_err(),
        RootError::Capacity
    );
    let other = RouteOwner::new(snapshot(), limits()).unwrap();
    assert_eq!(other.root_status(&first), Err(RootError::ForeignHandle));
    assert_eq!(
        other.cancel_root(&first).await,
        Err(RootError::ForeignHandle)
    );
    owner.close().await;
    assert_eq!(
        start(&owner, "closed", WAIT).await.unwrap_err(),
        RootError::Closed
    );
}

#[tokio::test]
async fn cancellation_before_enqueue_sends_nothing_and_after_enqueue_targets_one_call() {
    let (mut owner, source, mut a, _b, _c, _) = setup(4, 10).await;
    let lane = source
        .data_frame_slots
        .clone()
        .acquire_many_owned(source.data_frame_slots.available_permits() as u32)
        .await
        .unwrap();
    let pending = start(&owner, "pending", WAIT).await.unwrap();
    assert_eq!(
        owner.root_status(&pending).unwrap().state,
        RootState::Starting
    );
    owner.cancel_root(&pending).await.unwrap();
    let outcome = settled(&owner, &pending).await.outcome.unwrap();
    assert_eq!(outcome.execution, ExecutionKnowledge::NotStarted);
    assert_eq!(outcome.cause, Some(CauseCategory::Cancelled));
    let deadline = start(&owner, "deadline", Duration::from_millis(150))
        .await
        .unwrap();
    let outcome = settled(&owner, &deadline).await.outcome.unwrap();
    assert_eq!(outcome.execution, ExecutionKnowledge::NotStarted);
    assert_eq!(outcome.cause, Some(CauseCategory::Deadline));
    drop(lane);
    a.assert_quiet().await;
    let first = start(&owner, "first", WAIT).await.unwrap();
    let first_frame = a.invocation().await;
    let neighbor = start(&owner, "neighbor", WAIT).await.unwrap();
    let neighbor_frame = a.invocation().await;
    owner.cancel_root(&first).await.unwrap();
    let ClientBody::Cancel(cancel) = a.next().await else {
        panic!("expected root cancel");
    };
    assert_eq!(cancel.invocation_id, first_frame.invocation_id);
    a.finish(first_frame).await;
    let terminal = settled(&owner, &first).await;
    owner.cancel_root(&first).await.unwrap();
    assert_eq!(owner.root_status(&first).unwrap(), terminal);
    assert_eq!(
        owner.root_status(&neighbor).unwrap().state,
        RootState::Running
    );
    a.finish(neighbor_frame).await;
    assert_eq!(settled(&owner, &neighbor).await.state, RootState::Succeeded);
    owner.close().await;
}

#[tokio::test]
async fn cloned_root_handle_is_a_query_capability_not_a_lifetime_guard() {
    let (mut owner, _source, mut a, _b, _c, _) = setup(2, 10).await;
    let original = start(&owner, "cloned handle", WAIT).await.unwrap();
    let frame = a.invocation().await;
    let observer = original.clone();
    drop(original);

    // Owner execution continues after all caller-side handle values disappear;
    // a clone can still query and cancel this exact root.
    assert_eq!(
        owner.root_status(&observer).unwrap().state,
        RootState::Running
    );
    tokio::time::pause();
    owner.cancel_root(&observer).await.unwrap();
    let ClientBody::Cancel(cancel) = a.next().await else {
        panic!("expected cancellation for cloned root handle");
    };
    assert_eq!(cancel.invocation_id, frame.invocation_id);
    tokio::time::advance(Duration::from_secs(1)).await;
    let status = settled(&owner, &observer).await;
    assert_eq!(status.state, RootState::Unknown);
    assert_eq!(
        status.outcome.as_ref().unwrap().cause,
        Some(CauseCategory::Cancelled)
    );
    assert_eq!(owner.root_status(&observer).unwrap(), status);
    owner.close().await;
}

#[tokio::test]
async fn grace_releases_connect_slot_and_retention_expires_without_eviction() {
    let (mut owner, source, mut a, _b, _c, _updates) = setup(1, 1).await;
    // Keep exactly one invocation permit available to the owner.
    let held = source
        .invocation_slots
        .clone()
        .acquire_many_owned((source.invocation_slots.available_permits() - 1) as u32)
        .await
        .unwrap();
    let handle = start(&owner, "grace", WAIT).await.unwrap();
    let invocation = a.invocation().await;
    tokio::time::pause();
    assert_eq!(source.invocation_slots.available_permits(), 0);
    owner.cancel_root(&handle).await.unwrap();
    let ClientBody::Cancel(cancel) = a.next().await else {
        panic!("expected root cancel");
    };
    assert_eq!(cancel.invocation_id, invocation.invocation_id);
    tokio::time::advance(Duration::from_secs(1)).await;
    let terminal = settled(&owner, &handle).await;
    assert_eq!(terminal.state, RootState::Unknown);
    assert_eq!(
        terminal.outcome.as_ref().unwrap().execution,
        ExecutionKnowledge::PossiblyStarted
    );
    assert_eq!(
        terminal.outcome.as_ref().unwrap().cause,
        Some(CauseCategory::Cancelled)
    );
    assert_eq!(source.invocation_slots.available_permits(), 1);
    a.finish(invocation).await;
    assert_eq!(owner.root_status(&handle).unwrap(), terminal);
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(owner.root_status(&handle), Err(RootError::ResultExpired));
    assert_eq!(
        start(&owner, "full", WAIT).await.unwrap_err(),
        RootError::Capacity
    );
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(owner.root_status(&handle), Err(RootError::NotFound));
    drop(held);
    // Repeatedly reclaim the only record on the same connection.
    for _ in 0..3 {
        let fresh = start(&owner, "fresh", WAIT).await.unwrap();
        assert_ne!(fresh.invocation_id(), handle.invocation_id());
        let frame = a.invocation().await;
        a.finish(frame).await;
        assert_eq!(settled(&owner, &fresh).await.state, RootState::Succeeded);
        assert!(
            source
                .runtime
                .lock()
                .await
                .invocation_lifecycle(fresh.invocation_id())
                .is_none()
        );
        tokio::time::advance(Duration::from_secs(2)).await;
        assert_eq!(owner.root_status(&fresh), Err(RootError::NotFound));
    }
    owner.close().await;
}

#[tokio::test]
async fn disconnection_preserves_old_root_and_close_settles_without_replay() {
    let (mut owner, source, mut a, _b, _c, _updates) = setup(8, 10).await;
    let old = start(&owner, "old", WAIT).await.unwrap();
    a.invocation().await;
    let mut closed = source.cancellation.subscribe();
    a.responses
        .send(Err(Status::unavailable("gone")))
        .await
        .unwrap();
    let outcome = settled(&owner, &old).await.outcome.unwrap();
    assert_eq!(outcome.cause, Some(CauseCategory::TransportLost));
    assert_eq!(outcome.execution, ExecutionKnowledge::PossiblyStarted);
    timeout(WAIT, closed.wait_for(|closed| *closed))
        .await
        .unwrap()
        .unwrap();

    let (replacement, mut peer) =
        Peer::ready_with_mode(&snapshot(), "module-a", "generation-a", "unary").await;
    let sender = replacement.sender.clone();
    owner.attach("module-a", replacement).await.unwrap();
    peer.assert_quiet().await;
    let sent = start(&owner, "new", WAIT).await.unwrap();
    assert_eq!(
        peer.invocation().await.invocation_id,
        Some(id(sent.invocation_id().as_str()))
    );
    let _lane = sender
        .data_frame_slots
        .clone()
        .acquire_many_owned(sender.data_frame_slots.available_permits() as u32)
        .await
        .unwrap();
    let pending = start(&owner, "pending close", WAIT).await.unwrap();
    timeout(WAIT, owner.close()).await.unwrap();
    let outcome = owner.root_status(&pending).unwrap().outcome.unwrap();
    assert_eq!(outcome.cause, Some(CauseCategory::RouterShutdown));
    assert_eq!(outcome.execution, ExecutionKnowledge::NotStarted);
    assert_eq!(
        owner.root_status(&sent).unwrap().outcome.unwrap().execution,
        ExecutionKnowledge::PossiblyStarted
    );
    assert_eq!(
        owner.root_status(&old).unwrap().outcome.unwrap().cause,
        Some(CauseCategory::TransportLost)
    );
}
