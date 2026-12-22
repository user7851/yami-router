use super::*;
use crate::route_dispatch::{
    IncomingRouteRequest, RouteDispatchStatus, RouteDispatcher, RouteScope,
};
use router_core::OpaqueId;
use startup_config::*;
use std::{sync::Arc, time::Duration};

const WAIT: Duration = Duration::from_secs(5);
type PeerRequests = mpsc::UnboundedReceiver<ClientFrame>;
type PeerResponses = mpsc::Sender<Result<ServerFrame, Status>>;

fn id(value: &str) -> Id {
    Id {
        value: value.into(),
    }
}

async fn next_request(requests: &mut PeerRequests) -> ClientBody {
    tokio::time::timeout(WAIT, requests.recv())
        .await
        .unwrap()
        .unwrap()
        .body
        .unwrap()
}

async fn peer(module: &str, verified: bool) -> (ConnectSession, PeerRequests, PeerResponses) {
    peer_with_generation(module, verified, "generation-1", None).await
}

async fn peer_with_generation(
    module: &str,
    verified: bool,
    generation: &str,
    diagnostics: Option<Arc<DiagnosticSink>>,
) -> (ConnectSession, PeerRequests, PeerResponses) {
    peer_with_profile(module, verified, generation, diagnostics, false, false).await
}

async fn peer_with_profile(
    module: &str,
    verified: bool,
    generation: &str,
    diagnostics: Option<Arc<DiagnosticSink>>,
    offer: bool,
    select: bool,
) -> (ConnectSession, PeerRequests, PeerResponses) {
    let (client, mut requests, responses) = in_process_client().await;
    let (mut session, profile) = open_peer(client, module, diagnostics, offer);
    finish_peer(
        &mut session,
        &mut requests,
        &responses,
        module,
        generation,
        verified,
        select.then_some(profile),
    )
    .await;
    (session, requests, responses)
}

async fn finish_peer(
    session: &mut ConnectSession,
    requests: &mut PeerRequests,
    responses: &PeerResponses,
    module: &str,
    generation: &str,
    verified: bool,
    selected: Option<wire::ExtensionProfile>,
) {
    assert!(matches!(
        next_request(requests).await,
        ClientBody::Handshake(_)
    ));
    assert!(session.bind_verified_route_peer().await.is_err());
    let mut ack = ready_ack();
    if let Some(profile) = selected {
        ack.selected_extensions.push(profile);
    }
    ack.descriptor.as_mut().unwrap().module_id = module.into();
    ack.generation_id = Some(id(generation));
    for (body, message_id) in [
        (wire::server_frame::Body::HandshakeAck(ack), "ack"),
        (
            wire::server_frame::Body::Ready(wire::Ready {
                generation_id: Some(id(generation)),
            }),
            "ready",
        ),
    ] {
        let mut frame = server_frame(body, message_id);
        frame.connection_generation = Some(id(generation));
        responses.send(Ok(frame)).await.unwrap();
    }
    wait_ready(session).await;
    if verified {
        // Trusted fixture owns both loopback endpoints and attests their identity.
        session.bind_verified_route_peer().await.unwrap();
    }
}

fn open_peer(
    client: ModuleLinkClient<Channel>,
    module: &str,
    diagnostics: Option<Arc<DiagnosticSink>>,
    offer: bool,
) -> (ConnectSession, wire::ExtensionProfile) {
    open_peer_with_limits(
        client,
        module,
        diagnostics,
        offer,
        TransportLimits::default(),
    )
}

fn open_peer_with_limits(
    client: ModuleLinkClient<Channel>,
    module: &str,
    diagnostics: Option<Arc<DiagnosticSink>>,
    offer: bool,
    limits: TransportLimits,
) -> (ConnectSession, wire::ExtensionProfile) {
    let config = snapshot();
    let mut policy = config.descriptor_policy(module).unwrap();
    let profile_id = router_core::ROUTE_CANCEL_PROFILE_ID;
    let (major, minor) = router_core::ROUTE_CANCEL_PROFILE_VERSION;
    let profile = wire::ExtensionProfile {
        id: profile_id.into(),
        major,
        minor,
        required: false,
    };
    policy
        .supported_extensions
        .insert(profile_id.into(), (major, minor));
    let runtime = ConnectRuntime::new(router_core::ConnectAdmission::new(
        router_core::ProtocolVersionRange {
            major: 1,
            min_minor: 0,
            max_minor: 1,
        },
        policy,
        router_json_schema::Limits::default(),
    ));
    let mut handshake = test_handshake();
    handshake.configured_module_id = module.into();
    if offer {
        handshake.extensions.push(profile.clone());
    }
    let mut transport = ConnectTransport::new(limits).unwrap().with_route_requests();
    if let Some(sink) = diagnostics {
        transport = transport.with_diagnostics(sink);
    }
    (
        transport.open(client, handshake, "generation-1", runtime),
        profile,
    )
}

#[tokio::test]
async fn d09_route_cancel_tracker_saturation_preserves_existing_intent() {
    let (client, mut a_rx, a_tx) = in_process_client().await;
    let (mut a, profile) = open_peer_with_limits(
        client,
        "module-a",
        None,
        true,
        TransportLimits {
            inbound_updates: 1,
            active_invocations: 1,
            ..TransportLimits::default()
        },
    );
    finish_peer(
        &mut a,
        &mut a_rx,
        &a_tx,
        "module-a",
        "generation-1",
        true,
        Some(profile),
    )
    .await;
    let (b, mut b_rx, _b_tx) = peer("module-b", true).await;
    parent(&a, &mut a_rx).await;
    let scope = scope(&a, &a, &b).await;
    let target = Some(&b.sender);
    let dispatcher = RouteDispatcher::new(10, WAIT).unwrap();

    // Reading the envelopes is the receive barrier. Retain two distinct IDs
    // without dispatching, so the configured tracker is full (1 + 1).
    let first = incoming(&mut a, &a_tx, "first", request("first")).await;
    let _second = incoming(&mut a, &a_tx, "second", request("second")).await;
    let retry = incoming(&mut a, &a_tx, "retry", request("first")).await;
    let full = incoming(&mut a, &a_tx, "full", request("full")).await;
    assert_eq!(
        dispatcher.dispatch(&full, Some(&scope), target).await,
        RouteDispatchStatus::Responded
    );
    let rejected = response(&mut a_rx, "full").await;
    assert_eq!(rejected.outcome, wire::OutcomeKind::Failed as i32);
    assert_eq!(
        rejected.cause,
        wire::CauseCategory::ResourceExhausted as i32
    );
    assert_eq!(
        rejected.execution,
        wire::ExecutionKnowledge::NotStarted as i32
    );

    wire_cancel(&mut a, &a_tx, "generation-1", "first").await;
    assert_eq!(
        dispatcher.dispatch(&retry, Some(&scope), target).await,
        RouteDispatchStatus::Responded
    );
    let cancelled = response(&mut a_rx, "first").await;
    assert_eq!(cancelled.cause, wire::CauseCategory::CancelledCause as i32);
    assert_eq!(
        cancelled.execution,
        wire::ExecutionKnowledge::NotStarted as i32
    );
    // Finishing the retry releases tracking even while the original envelope
    // is alive. Neither the old envelope nor the overload tombstone replays.
    assert_eq!(
        dispatcher.dispatch(&first, Some(&scope), target).await,
        RouteDispatchStatus::Duplicate
    );
    let full_retry = incoming(&mut a, &a_tx, "full-retry", request("full")).await;
    assert_eq!(
        dispatcher.dispatch(&full_retry, Some(&scope), target).await,
        RouteDispatchStatus::Duplicate
    );
    drop(full_retry);
    let fresh = incoming(&mut a, &a_tx, "fresh", request("fresh")).await;
    wire_cancel(&mut a, &a_tx, "generation-1", "fresh").await;
    assert_eq!(
        dispatcher.dispatch(&fresh, Some(&scope), target).await,
        RouteDispatchStatus::Responded
    );
    let reclaimed = response(&mut a_rx, "fresh").await;
    assert_eq!(reclaimed.cause, wire::CauseCategory::CancelledCause as i32);
    assert_eq!(
        reclaimed.execution,
        wire::ExecutionKnowledge::NotStarted as i32
    );
    // Inspect the target runtime after all dispatch futures have completed;
    // a late writer cannot turn any of these rejects into an invocation.
    assert_eq!(
        b.sender.invocation_slots.available_permits(),
        TransportLimits::default().active_invocations
    );
    assert!(b_rx.try_recv().is_err());
    a.join().await.unwrap();
    b.join().await.unwrap();
}

async fn wait_ready(session: &mut ConnectSession) {
    for ready in [false, true] {
        assert!(
            matches!(tokio::time::timeout(WAIT, session.events.recv()).await.unwrap(),
            Some(SessionEvent::Runtime(update)) if *update == ConnectRuntimeUpdate::HandshakeProgress { ready })
        );
    }
}

fn snapshot() -> ValidatedSnapshot {
    let modules = ["module-a", "module-b"]
        .into_iter()
        .map(|module| {
            ModuleChange::Add(ModuleDefinition {
                id: module.into(),
                connection: ModuleConnection::Local {
                    program: "fixture".into(),
                    argv: vec![],
                    working_directory: None,
                },
                allowed_capabilities: ["lookup".into()].into_iter().collect(),
            })
        })
        .collect();
    resolve_startup(
        vec![RawSource {
            provenance: SourceProvenance::file("/cfg/router.json", "/cfg/router.json"),
            config: RawConfig {
                modules,
                routes: vec![RouteChange::Add(RouteDefinition {
                    id: "route".into(),
                    source_module: "module-a".into(),
                    source_operation: "lookup".into(),
                    target_module: "module-b".into(),
                    target_capability: "lookup".into(),
                    target_operation: "lookup".into(),
                })],
                model: None,
                limits: Some(Limits::default()),
            },
        }],
        CliOverrides::default(),
        SourceProvenance::cli("fixture", None),
        vec![],
        SourceProvenance::environment("fixture", None),
    )
    .unwrap()
}

const PARENT: &str = "router-parent";
const RUNTIME: &str = "router-runtime";

async fn scope(source: &ConnectSession, a: &ConnectSession, b: &ConnectSession) -> RouteScope {
    let pins = snapshot()
        .admit_startup(
            ConfigGenerationId::new("config").unwrap(),
            [
                (
                    "module-a".into(),
                    a.sender.admitted_generation().await.unwrap(),
                ),
                (
                    "module-b".into(),
                    b.sender.admitted_generation().await.unwrap(),
                ),
            ]
            .into_iter()
            .collect(),
        )
        .unwrap();
    RouteScope::bind(
        &source.sender,
        pins.pin_invocation(InvocationId::new(PARENT).unwrap()),
        OpaqueId::new(RUNTIME).unwrap(),
    )
    .await
    .unwrap()
}

fn request(request_id: &str) -> wire::RouteRequest {
    wire::RouteRequest {
        request_id: Some(id(request_id)),
        route_id: "route".into(),
        payload: test_invocation(PARENT).invocation.input,
        causal: Some(wire::CausalContext {
            runtime_id: Some(id(RUNTIME)),
            parent_invocation_id: Some(id(PARENT)),
            remaining_budget_ms: 1,
            traceparent: "untrusted".into(),
            ..Default::default()
        }),
        idempotency_key: String::new(),
    }
}

async fn incoming(
    session: &mut ConnectSession,
    responses: &PeerResponses,
    message: &str,
    request: wire::RouteRequest,
) -> IncomingRouteRequest {
    responses
        .send(Ok(server_frame(
            wire::server_frame::Body::RouteRequest(request),
            message,
        )))
        .await
        .unwrap();
    let Some(SessionEvent::RouteRequest(request)) =
        tokio::time::timeout(WAIT, session.events.recv())
            .await
            .unwrap()
    else {
        panic!("expected RouteRequest");
    };
    *request
}

async fn parent(session: &ConnectSession, requests: &mut PeerRequests) {
    parent_with_grace(session, requests, WAIT).await;
}

async fn wire_cancel(
    session: &mut ConnectSession,
    responses: &PeerResponses,
    generation: &str,
    request: &str,
) {
    use wire::server_frame::Body;
    // The heartbeat is a receive barrier, so assertions do not depend on sleeps.
    for (body, message) in [
        (
            Body::RouteCancel(wire::RouteCancel {
                request_id: Some(id(request)),
            }),
            "cancel",
        ),
        (Body::Heartbeat(wire::Heartbeat::default()), "barrier"),
    ] {
        let mut frame = server_frame(body, message);
        frame.connection_generation = Some(id(generation));
        responses.send(Ok(frame)).await.unwrap();
    }
    loop {
        let event = tokio::time::timeout(WAIT, session.events.recv())
            .await
            .unwrap();
        match event {
            Some(SessionEvent::Runtime(update)) => {
                if matches!(
                    *update,
                    ConnectRuntimeUpdate::Server(router_core::RuntimeServerEvent::Heartbeat(_))
                ) {
                    break;
                }
            }
            other => panic!("expected heartbeat barrier, got {other:?}"),
        }
    }
}

#[tokio::test]
#[ignore = "requires the independent Python/gRPC fixture"]
async fn d09_python_grpc_peer() {
    let port: u16 = std::env::var("ROUTER_D09_PEER_PORT")
        .unwrap()
        .parse()
        .unwrap();
    tokio::time::timeout(WAIT * 2, async {
        let channel = Channel::from_shared(format!("http://127.0.0.1:{port}"))
            .unwrap()
            .connect()
            .await
            .unwrap();
        let (mut a, _) = open_peer(
            ModuleLinkClient::new(channel.clone()),
            "module-a",
            None,
            true,
        );
        let (mut b, _) = open_peer(ModuleLinkClient::new(channel), "module-b", None, false);
        for session in [&mut a, &mut b] {
            wait_ready(session).await;
            // The runner owns this test-only endpoint and both named peers.
            session.bind_verified_route_peer().await.unwrap();
        }
        let mut parent = test_invocation(PARENT);
        parent.invocation.causal = Some(wire::CausalContext {
            runtime_id: Some(id(RUNTIME)),
            remaining_budget_ms: WAIT.as_millis() as u32,
            ..Default::default()
        });
        parent.timing = InvocationTiming::new(None, Duration::from_secs(1));
        a.sender
            .send(Command::Invoke(Box::new(parent)))
            .await
            .unwrap();
        let scope = scope(&a, &a, &b).await;
        let Some(SessionEvent::RouteRequest(request)) = a.events.recv().await else {
            panic!("expected Python RouteRequest");
        };
        assert_eq!(
            RouteDispatcher::new(1, WAIT)
                .unwrap()
                .dispatch(&request, Some(&scope), Some(&b.sender))
                .await,
            RouteDispatchStatus::Responded
        );
        let parent_id = InvocationId::new(PARENT).unwrap();
        let terminal = crate::route_dispatch::terminal_or_closed(&a.sender, &parent_id).await;
        assert_eq!(terminal.outcome, router_core::OutcomeKind::Succeeded);
        a.join().await.unwrap();
        b.join().await.unwrap();
    })
    .await
    .expect("Python/gRPC D-09 fixture timed out");
}

#[tokio::test]
async fn d09_wire_cancel_before_enqueue_responds_once_and_does_not_replay() {
    let (mut a, mut a_rx, a_tx) =
        peer_with_profile("module-a", true, "generation-1", None, true, true).await;
    let (b, mut b_rx, _b_tx) = peer("module-b", true).await;
    parent(&a, &mut a_rx).await;
    let scope = scope(&a, &a, &b).await;
    let dispatcher = RouteDispatcher::new(10, WAIT).unwrap();
    wire_cancel(&mut a, &a_tx, "generation-1", "request-1").await;
    let first = incoming(&mut a, &a_tx, "first", request("request-1")).await;
    let blocked = b.sender.outbound_open.lock().await;
    let dispatch = dispatcher.dispatch(&first, Some(&scope), Some(&b.sender));
    tokio::pin!(dispatch);
    assert!(futures_util::poll!(&mut dispatch).is_pending());
    wire_cancel(&mut a, &a_tx, "generation-1", "request-1").await;
    assert_eq!(
        tokio::time::timeout(WAIT, dispatch).await.unwrap(),
        RouteDispatchStatus::Responded
    );
    drop(blocked);
    let outcome = response(&mut a_rx, "request-1").await;
    assert_eq!(outcome.outcome, wire::OutcomeKind::Cancelled as i32);
    assert_eq!(outcome.cause, wire::CauseCategory::CancelledCause as i32);
    assert_eq!(
        outcome.execution,
        wire::ExecutionKnowledge::NotStarted as i32
    );
    wire_cancel(&mut a, &a_tx, "generation-1", "request-1").await;
    let retry = incoming(&mut a, &a_tx, "retry", request("request-1")).await;
    assert_eq!(
        dispatcher
            .dispatch(&retry, Some(&scope), Some(&b.sender))
            .await,
        RouteDispatchStatus::Duplicate
    );
    quiet(&mut a_rx).await;
    quiet(&mut b_rx).await;
}

#[tokio::test]
async fn d09_wire_cancel_is_session_scoped_and_preserves_first_terminal() {
    let (mut a, mut a_rx, a_tx) =
        peer_with_profile("module-a", true, "generation-1", None, true, true).await;
    let (mut replacement, mut replacement_rx, replacement_tx) =
        peer_with_profile("module-a", true, "generation-1", None, true, true).await;
    let (mut foreign, mut b_rx, b_tx) =
        peer_with_profile("module-b", true, "generation-1", None, true, true).await;
    parent(&a, &mut a_rx).await;
    let scope = scope(&a, &a, &foreign).await;
    let dispatcher = RouteDispatcher::new(10, WAIT).unwrap();
    let first = incoming(&mut a, &a_tx, "first", request("request-1")).await;
    let target = foreign.sender.clone();
    let dispatch = dispatcher.dispatch(&first, Some(&scope), Some(&target));
    tokio::pin!(dispatch);
    let ClientBody::Invocation(invocation) = (tokio::select! {
        next = next_request(&mut b_rx) => next,
        result = &mut dispatch => panic!("premature outcome: {result:?}"),
    }) else {
        panic!("expected target invocation")
    };
    wire_cancel(
        &mut replacement,
        &replacement_tx,
        "generation-1",
        "request-1",
    )
    .await;
    wire_cancel(&mut foreign, &b_tx, "generation-1", "request-1").await;
    assert!(futures_util::poll!(&mut dispatch).is_pending());
    let target_id = InvocationId::new(&invocation.invocation_id.as_ref().unwrap().value).unwrap();
    assert!(
        foreign
            .sender
            .runtime
            .lock()
            .await
            .invocation_lifecycle(&target_id)
            .unwrap()
            .cancellation_request()
            .is_none()
    );
    wire_cancel(&mut a, &a_tx, "generation-1", "request-1").await;
    let ClientBody::Cancel(cancel) = (tokio::select! {
        next = next_request(&mut b_rx) => next,
        result = &mut dispatch => panic!("premature outcome: {result:?}"),
    }) else {
        panic!("expected target Cancel")
    };
    assert_eq!(cancel.invocation_id, invocation.invocation_id);
    wire_cancel(&mut a, &a_tx, "generation-1", "request-1").await;
    let success = wire::TerminalOutcome {
        outcome: wire::OutcomeKind::Succeeded as i32,
        execution: wire::ExecutionKnowledge::Completed as i32,
        result: invocation.input,
        ..Default::default()
    };
    b_tx.send(Ok(server_frame(
        wire::server_frame::Body::Terminal(wire::Terminal {
            invocation_id: invocation.invocation_id,
            outcome: Some(success.clone()),
        }),
        "success",
    )))
    .await
    .unwrap();
    assert_eq!(dispatch.await, RouteDispatchStatus::Responded);
    assert_eq!(response(&mut a_rx, "request-1").await, success);
    quiet(&mut a_rx).await;
    quiet(&mut b_rx).await;
    quiet(&mut replacement_rx).await;
}

#[tokio::test]
async fn d09_wire_cancel_grace_expires_once_and_late_terminal_cannot_replace_it() {
    let (mut a, mut a_rx, a_tx) =
        peer_with_profile("module-a", true, "generation-1", None, true, true).await;
    let (mut b, mut b_rx, b_tx) = peer("module-b", true).await;
    let grace = Duration::from_secs(1);
    parent_with_grace(&a, &mut a_rx, grace).await;
    let scope = scope(&a, &a, &b).await;
    let dispatcher = RouteDispatcher::new(10, WAIT).unwrap();
    let first = incoming(&mut a, &a_tx, "first", request("request-1")).await;
    let dispatch = dispatcher.dispatch(&first, Some(&scope), Some(&b.sender));
    tokio::pin!(dispatch);
    let ClientBody::Invocation(invocation) = (tokio::select! {
        next = next_request(&mut b_rx) => next,
        result = &mut dispatch => panic!("premature outcome: {result:?}"),
    }) else {
        panic!("expected invocation");
    };
    let target_id = InvocationId::new(&invocation.invocation_id.as_ref().unwrap().value).unwrap();
    wire_cancel(&mut a, &a_tx, "generation-1", "request-1").await;
    let ClientBody::Cancel(cancel) = (tokio::select! {
        next = next_request(&mut b_rx) => next,
        result = &mut dispatch => panic!("premature outcome: {result:?}"),
    }) else {
        panic!("expected Cancel");
    };
    assert_eq!(cancel.invocation_id, invocation.invocation_id);
    let read_intent = || async {
        b.sender
            .runtime
            .lock()
            .await
            .invocation_lifecycle(&target_id)
            .unwrap()
            .cancellation_request()
            .unwrap()
    };
    let intent = read_intent().await;
    wire_cancel(&mut a, &a_tx, "generation-1", "request-1").await;
    assert!(futures_util::poll!(&mut dispatch).is_pending());
    assert_eq!(read_intent().await, intent);
    tokio::time::pause();
    tokio::time::advance(grace).await;
    assert_eq!(dispatch.await, RouteDispatchStatus::Responded);
    tokio::time::resume();
    let outcome = response(&mut a_rx, "request-1").await;
    assert_eq!(outcome.outcome, wire::OutcomeKind::Unknown as i32);
    assert_eq!(outcome.cause, wire::CauseCategory::CancelledCause as i32);
    assert_eq!(
        outcome.execution,
        wire::ExecutionKnowledge::PossiblyStarted as i32
    );
    b_tx.send(Ok(server_frame(
        wire::server_frame::Body::Terminal(wire::Terminal {
            invocation_id: invocation.invocation_id,
            outcome: Some(wire::TerminalOutcome {
                outcome: wire::OutcomeKind::Succeeded as i32,
                execution: wire::ExecutionKnowledge::Completed as i32,
                ..Default::default()
            }),
        }),
        "late-success",
    )))
    .await
    .unwrap();
    loop {
        let Some(SessionEvent::Runtime(update)) =
            tokio::time::timeout(WAIT, b.events.recv()).await.unwrap()
        else {
            panic!("expected target update");
        };
        if matches!(
            *update,
            ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::Diagnostic(
                router_core::RuntimeDiagnostic {
                    kind: router_core::RuntimeDiagnosticKind::ConflictingLateTerminal,
                    ..
                }
            ))
        ) {
            break;
        }
    }
    assert_eq!(
        b.sender
            .runtime
            .lock()
            .await
            .invocation_lifecycle(&target_id)
            .unwrap()
            .terminal()
            .unwrap()
            .outcome,
        router_core::OutcomeKind::Unknown
    );
    quiet(&mut a_rx).await;
    quiet(&mut b_rx).await;
}

#[tokio::test]
async fn d09_legacy_or_half_negotiated_source_cannot_cancel_or_emit_new_cause() {
    for (offer, select) in [(false, false), (true, false), (false, true)] {
        let (mut a, mut a_rx, a_tx) =
            peer_with_profile("module-a", true, "generation-1", None, offer, select).await;
        let (b, mut b_rx, b_tx) = peer("module-b", true).await;
        parent(&a, &mut a_rx).await;
        let scope = scope(&a, &a, &b).await;
        let dispatcher = RouteDispatcher::new(10, WAIT).unwrap();
        let first = incoming(&mut a, &a_tx, "first", request("request-1")).await;
        wire_cancel(&mut a, &a_tx, "generation-1", "request-1").await;
        let send = a.sender.send(Command::RouteResponse(wire::RouteResponse {
            request_id: Some(id("request-1")),
            outcome: Some(wire::TerminalOutcome {
                cause: wire::CauseCategory::CancelledCause as i32,
                ..Default::default()
            }),
        }));
        assert_eq!(send.await, Err(TransportError::AdmissionRejected));
        let dispatch = dispatcher.dispatch(&first, Some(&scope), Some(&b.sender));
        tokio::pin!(dispatch);
        let ClientBody::Invocation(invocation) = (tokio::select! {
            next = next_request(&mut b_rx) => next,
            result = &mut dispatch => panic!("premature outcome: {result:?}"),
        }) else {
            panic!("expected target invocation")
        };
        let success = wire::TerminalOutcome {
            outcome: wire::OutcomeKind::Succeeded as i32,
            execution: wire::ExecutionKnowledge::Completed as i32,
            ..Default::default()
        };
        b_tx.send(Ok(server_frame(
            wire::server_frame::Body::Terminal(wire::Terminal {
                invocation_id: invocation.invocation_id,
                outcome: Some(success.clone()),
            }),
            "success",
        )))
        .await
        .unwrap();
        assert_eq!(dispatch.await, RouteDispatchStatus::Responded);
        assert_eq!(response(&mut a_rx, "request-1").await, success);
    }
}

async fn parent_with_grace(session: &ConnectSession, requests: &mut PeerRequests, grace: Duration) {
    let mut parent = test_invocation(PARENT);
    parent.timing = InvocationTiming::new(None, grace);
    session
        .sender
        .send(Command::Invoke(Box::new(parent)))
        .await
        .unwrap();
    assert!(matches!(
        next_request(requests).await,
        ClientBody::Invocation(_)
    ));
}

async fn response(requests: &mut PeerRequests, request_id: &str) -> wire::TerminalOutcome {
    let ClientBody::RouteResponse(response) = next_request(requests).await else {
        panic!("expected RouteResponse");
    };
    assert_eq!(response.request_id, Some(id(request_id)));
    response.outcome.unwrap()
}

async fn quiet(requests: &mut PeerRequests) {
    assert!(
        tokio::time::timeout(Duration::from_millis(50), requests.recv())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn route_dispatch_success_preserves_events_and_suppresses_duplicates() {
    let (mut a, mut a_rx, a_tx) = peer("module-a", true).await;
    let (mut b, mut b_rx, b_tx) = peer("module-b", true).await;
    parent(&a, &mut a_rx).await;
    let scope = scope(&a, &a, &b).await;
    let dispatcher = RouteDispatcher::new(10, WAIT).unwrap();
    let first = incoming(&mut a, &a_tx, "first", request("request-1")).await;
    let dispatch = dispatcher.dispatch(&first, Some(&scope), Some(&b.sender));
    tokio::pin!(dispatch);
    let invocation = tokio::select! {
        request = next_request(&mut b_rx) => match request { ClientBody::Invocation(value) => value, _ => panic!("expected invocation") },
        result = &mut dispatch => panic!("premature route outcome: {result:?}"),
    };
    let duplicate = incoming(&mut a, &a_tx, "duplicate", request("request-1")).await;
    assert_eq!(
        dispatcher
            .dispatch(&duplicate, Some(&scope), Some(&b.sender))
            .await,
        RouteDispatchStatus::Duplicate
    );
    assert_ne!(invocation.invocation_id, Some(id("request-1")));
    let causal = invocation.causal.unwrap();
    assert_eq!(causal.runtime_id, Some(id(RUNTIME)));
    assert_eq!(causal.parent_invocation_id, Some(id(PARENT)));
    assert!(causal.traceparent.is_empty());
    assert!(
        causal.remaining_budget_ms > 1 && causal.remaining_budget_ms <= WAIT.as_millis() as u32
    );
    b_tx.send(Ok(server_frame(
        wire::server_frame::Body::Started(wire::Started {
            invocation_id: invocation.invocation_id.clone(),
        }),
        "started",
    )))
    .await
    .unwrap();
    b_tx.send(Ok(server_frame(
        wire::server_frame::Body::OperationEvent(wire::OperationEvent {
            invocation_id: invocation.invocation_id.clone(),
            sequence: 1,
            event_kind: "progress".into(),
            payload: invocation.input.clone(),
            data: vec![],
        }),
        "event",
    )))
    .await
    .unwrap();
    let outcome = wire::TerminalOutcome {
        outcome: wire::OutcomeKind::Succeeded as i32,
        execution: wire::ExecutionKnowledge::Completed as i32,
        result: invocation.input,
        ..Default::default()
    };
    b_tx.send(Ok(server_frame(
        wire::server_frame::Body::Terminal(wire::Terminal {
            invocation_id: invocation.invocation_id,
            outcome: Some(outcome.clone()),
        }),
        "complete",
    )))
    .await
    .unwrap();
    // Target delivery proceeds through its regular runtime/stream pipeline.
    let mut saw_event = false;
    loop {
        let Some(SessionEvent::Runtime(update)) =
            tokio::time::timeout(WAIT, b.events.recv()).await.unwrap()
        else {
            panic!("expected invocation update");
        };
        match *update {
            ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::OperationEvent {
                ..
            }) => saw_event = true,
            ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::EventBuffered {
                invocation_id,
                ..
            }) => {
                assert!(matches!(
                    b.sender
                        .runtime
                        .lock()
                        .await
                        .pop_buffered_event(&invocation_id),
                    Some(router_core::InvocationUpdate::OperationEvent { .. })
                ));
                saw_event = true;
            }
            ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::Terminal {
                ..
            }) => break,
            _ => {}
        }
    }
    assert!(saw_event);
    assert_eq!(dispatch.await, RouteDispatchStatus::Responded);
    assert_eq!(response(&mut a_rx, "request-1").await, outcome);
    assert_eq!(
        dispatcher
            .dispatch(&duplicate, Some(&scope), Some(&b.sender))
            .await,
        RouteDispatchStatus::Duplicate
    );
    quiet(&mut a_rx).await;
    quiet(&mut b_rx).await;
}

#[tokio::test]
async fn route_dispatch_refuses_unverified_revoked_and_cross_session_scopes() {
    let (mut a, mut a_rx, a_tx) = peer("module-a", false).await;
    let (mut b, mut b_rx, b_tx) = peer("module-b", true).await;
    parent(&a, &mut a_rx).await;
    parent(&b, &mut b_rx).await;
    let dispatcher = RouteDispatcher::new(10, WAIT).unwrap();
    let unverified = incoming(&mut a, &a_tx, "unverified", request("unverified")).await;
    a.bind_verified_route_peer().await.unwrap();
    let a_scope = scope(&a, &a, &b).await;
    let foreign = incoming(&mut b, &b_tx, "foreign", request("foreign")).await;
    let revoked = incoming(&mut a, &a_tx, "revoked", request("revoked")).await;
    for (incoming, source_rx, request_id) in [
        (&unverified, &mut a_rx, "unverified"),
        (&foreign, &mut b_rx, "foreign"),
    ] {
        assert_eq!(
            dispatcher
                .dispatch(incoming, Some(&a_scope), Some(&b.sender))
                .await,
            RouteDispatchStatus::Responded
        );
        let denied = response(source_rx, request_id).await;
        assert_eq!(denied.cause, wire::CauseCategory::PermissionDenied as i32);
        assert_eq!(
            denied.execution,
            wire::ExecutionKnowledge::NotStarted as i32
        );
    }
    a_scope.revoke().await;
    dispatcher
        .dispatch(&revoked, Some(&a_scope), Some(&b.sender))
        .await;
    assert_eq!(
        response(&mut a_rx, "revoked").await.cause,
        wire::CauseCategory::PermissionDenied as i32
    );
    quiet(&mut b_rx).await;
}

#[tokio::test]
async fn route_dispatch_target_disconnect_is_unknown_and_reconnect_does_not_replay() {
    let (mut a, mut a_rx, a_tx) = peer("module-a", true).await;
    let (b, mut b_rx, b_tx) = peer("module-b", true).await;
    parent(&a, &mut a_rx).await;
    let old_scope = scope(&a, &a, &b).await;
    let dispatcher = RouteDispatcher::new(10, WAIT).unwrap();
    let first = incoming(&mut a, &a_tx, "first", request("request-1")).await;
    // The peer receive below is the deterministic dispatch-observation barrier:
    // only after it fires do we inject disconnect, proving the old dispatch
    // crossed the wire exactly once before replacement Connect is available.
    let mut old_invocations = 0;
    {
        let dispatch = dispatcher.dispatch(&first, Some(&old_scope), Some(&b.sender));
        tokio::pin!(dispatch);
        tokio::select! {
            next = next_request(&mut b_rx) => {
                assert!(matches!(next, ClientBody::Invocation(_)));
                old_invocations += 1;
            },
            result = &mut dispatch => panic!("premature route response {result:?}"),
        }
        b_tx.send(Err(Status::unavailable("fixture disconnected")))
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(WAIT, dispatch).await.unwrap(),
            RouteDispatchStatus::Responded
        );
    }
    let unknown = response(&mut a_rx, "request-1").await;
    assert_eq!(unknown.cause, wire::CauseCategory::TransportLost as i32);
    assert_eq!(
        unknown.execution,
        wire::ExecutionKnowledge::PossiblyStarted as i32
    );
    let (b_new, mut b_new_rx, _b_new_tx) = peer("module-b", true).await;
    let stale = incoming(&mut a, &a_tx, "stale-target", request("request-2")).await;
    assert_eq!(
        dispatcher
            .dispatch(&stale, Some(&old_scope), Some(&b_new.sender))
            .await,
        RouteDispatchStatus::Responded
    );
    assert_eq!(
        response(&mut a_rx, "request-2").await.execution,
        wire::ExecutionKnowledge::NotStarted as i32
    );
    let (mut a_new, mut a_new_rx, a_new_tx) = peer("module-a", true).await;
    parent(&a_new, &mut a_new_rx).await;
    let new_scope = scope(&a_new, &a_new, &b_new).await;
    let replay = incoming(&mut a_new, &a_new_tx, "replay", request("request-1")).await;
    assert_eq!(
        dispatcher
            .dispatch(&replay, Some(&new_scope), Some(&b_new.sender))
            .await,
        RouteDispatchStatus::Responded
    );
    let expired = response(&mut a_new_rx, "request-1").await;
    assert_eq!(expired.cause, wire::CauseCategory::ResultExpired as i32);
    assert_eq!(
        expired.execution,
        wire::ExecutionKnowledge::PossiblyStarted as i32
    );
    assert_eq!(old_invocations, 1);
    quiet(&mut b_new_rx).await;
}

fn assert_unrepresentable_cancel(
    status: RouteDispatchStatus,
    kind: router_core::OutcomeKind,
    execution: router_core::ExecutionKnowledge,
) {
    let RouteDispatchStatus::OutcomeNotRepresentable(outcome) = status else {
        panic!("expected owner outcome: {status:?}");
    };
    assert_eq!(outcome.outcome, kind);
    assert_eq!(outcome.execution, execution);
    assert_eq!(outcome.cause, Some(router_core::CauseCategory::Cancelled));
}

#[tokio::test]
async fn route_dispatch_deadline_resolves_the_exact_target() {
    const PEER_CANARY: &str = "private-peer-generation-canary";
    let connect_sink = Arc::new(
        DiagnosticSink::new(
            8,
            router_core::DiagnosticOverflowPolicy::DropOldest,
            100.try_into().unwrap(),
        )
        .unwrap(),
    );
    let (mut a, mut a_rx, a_tx) = peer("module-a", true).await;
    let (b, mut b_rx, _b_tx) =
        peer_with_generation("module-b", true, PEER_CANARY, Some(connect_sink.clone())).await;
    let lifecycle = connect_sink.snapshot().unwrap();
    let legacy = lifecycle
        .events
        .iter()
        .find(|event| event.kind() == router_core::DiagnosticKind::GenerationAdmitted)
        .unwrap()
        .safe_projection();
    assert_eq!(legacy.generation_id.unwrap().as_str(), PEER_CANARY);
    let connection_id = Some(legacy.connection_id.unwrap());
    parent(&a, &mut a_rx).await;
    let scope = scope(&a, &a, &b).await;
    let sink = Arc::new(
        DiagnosticSink::new(
            2,
            router_core::DiagnosticOverflowPolicy::DropOldest,
            100.try_into().unwrap(),
        )
        .unwrap(),
    );
    let dispatcher = RouteDispatcher::new(10, WAIT)
        .unwrap()
        .with_diagnostics(Some(sink.clone()));
    let first = incoming(&mut a, &a_tx, "first", request("request-1")).await;

    let blocked = b.sender.outbound_open.lock().await;
    tokio::time::pause();
    let dispatch = dispatcher.dispatch(&first, Some(&scope), Some(&b.sender));
    tokio::pin!(dispatch);
    assert!(futures_util::poll!(&mut dispatch).is_pending());
    tokio::time::advance(WAIT).await;
    assert_eq!(dispatch.await, RouteDispatchStatus::Responded);
    drop(blocked);
    tokio::time::resume();
    let before = response(&mut a_rx, "request-1").await;
    assert_eq!(before.cause, wire::CauseCategory::Deadline as i32);
    assert_eq!(
        before.execution,
        wire::ExecutionKnowledge::NotStarted as i32
    );
    assert!(sink.snapshot().unwrap().events.is_empty());

    let second = incoming(&mut a, &a_tx, "second", request("request-2")).await;
    let dispatch = dispatcher.dispatch(&second, Some(&scope), Some(&b.sender));
    tokio::pin!(dispatch);
    let ClientBody::Invocation(invocation) = (tokio::select! {
        next = next_request(&mut b_rx) => next,
        result = &mut dispatch => panic!("premature outcome: {result:?}"),
    }) else {
        panic!("expected target invocation");
    };
    tokio::time::pause();
    tokio::time::advance(WAIT).await;
    tokio::time::resume();
    let ClientBody::Cancel(cancel) = next_request(&mut b_rx).await else {
        panic!("expected deadline Cancel");
    };
    assert_eq!(cancel.invocation_id, invocation.invocation_id);
    tokio::time::pause();
    tokio::time::advance(WAIT).await;
    assert_eq!(dispatch.await, RouteDispatchStatus::Responded);
    tokio::time::resume();
    let after = response(&mut a_rx, "request-2").await;
    assert_eq!(after.outcome, wire::OutcomeKind::Unknown as i32);
    assert_eq!(after.cause, wire::CauseCategory::Deadline as i32);
    assert_eq!(
        after.execution,
        wire::ExecutionKnowledge::PossiblyStarted as i32
    );
    let id = InvocationId::new(invocation.invocation_id.unwrap().value).unwrap();
    let events = sink.drain().unwrap().events;
    for event in &events {
        let projection = event.safe_projection();
        assert_eq!(projection.connection_id, connection_id);
        assert!(projection.generation_id.is_none());
        assert!(
            !serde_json::to_string(&projection)
                .unwrap()
                .contains(PEER_CANARY)
        );
        assert!(!event.to_string().contains(PEER_CANARY));
    }
    assert_eq!(
        events,
        [
            router_core::DiagnosticEvent::route_enqueued(
                connection_id,
                id.clone(),
                InvocationId::new(PARENT).unwrap(),
            ),
            router_core::DiagnosticEvent::routed_invocation_terminal(
                connection_id,
                id,
                router_core::OutcomeKind::Unknown,
                Some(router_core::CauseCategory::Deadline),
                router_core::ExecutionKnowledge::PossiblyStarted,
            ),
        ]
    );
}

#[tokio::test]
async fn route_dispatch_owner_cancel_before_enqueue_releases_queue_wait_and_does_not_replay() {
    let (mut a, mut a_rx, a_tx) = peer("module-a", true).await;
    let (b, mut b_rx, _b_tx) = peer("module-b", true).await;
    parent(&a, &mut a_rx).await;
    let scope = scope(&a, &a, &b).await;
    let dispatcher = RouteDispatcher::new(10, WAIT).unwrap();
    let first = incoming(&mut a, &a_tx, "first", request("request-1")).await;

    // Keep target enqueue blocked while the owner requests cancellation.
    let blocked = b.sender.outbound_open.lock().await;
    let dispatch = dispatcher.dispatch(&first, Some(&scope), Some(&b.sender));
    tokio::pin!(dispatch);
    assert!(futures_util::poll!(&mut dispatch).is_pending());
    first.clone().request_cancel().await;
    let status = tokio::time::timeout(WAIT / 2, dispatch).await.unwrap();
    drop(blocked);
    assert_unrepresentable_cancel(
        status,
        router_core::OutcomeKind::Cancelled,
        router_core::ExecutionKnowledge::NotStarted,
    );
    let duplicate = incoming(&mut a, &a_tx, "duplicate", request("request-1")).await;
    assert_eq!(
        dispatcher
            .dispatch(&duplicate, Some(&scope), Some(&b.sender))
            .await,
        RouteDispatchStatus::Duplicate
    );
    quiet(&mut b_rx).await;
    quiet(&mut a_rx).await;
}

#[tokio::test]
async fn route_dispatch_owner_cancel_after_enqueue_targets_exact_invocation_and_preserves_result() {
    let (mut a, mut a_rx, a_tx) = peer("module-a", true).await;
    let (b, mut b_rx, b_tx) = peer("module-b", true).await;
    parent(&a, &mut a_rx).await;
    let scope = scope(&a, &a, &b).await;
    let dispatcher = RouteDispatcher::new(10, WAIT).unwrap();
    let first = incoming(&mut a, &a_tx, "first", request("request-1")).await;
    let dispatch = dispatcher.dispatch(&first, Some(&scope), Some(&b.sender));
    tokio::pin!(dispatch);
    let invocation = tokio::select! {
        next = next_request(&mut b_rx) => match next { ClientBody::Invocation(value) => value, _ => panic!("expected invocation") },
        result = &mut dispatch => panic!("premature route outcome: {result:?}"),
    };
    let duplicate = incoming(&mut a, &a_tx, "duplicate", request("request-1")).await;
    duplicate.request_cancel().await;
    assert_eq!(
        dispatcher
            .dispatch(&duplicate, Some(&scope), Some(&b.sender))
            .await,
        RouteDispatchStatus::Duplicate
    );
    tokio::select! {
        _ = quiet(&mut b_rx) => {},
        result = &mut dispatch => panic!("premature route outcome: {result:?}"),
    }
    first.request_cancel().await;
    first.request_cancel().await;
    let cancel = tokio::select! {
        next = next_request(&mut b_rx) => match next { ClientBody::Cancel(value) => value, _ => panic!("expected cancel") },
        result = &mut dispatch => panic!("premature route outcome: {result:?}"),
    };
    assert_eq!(cancel.invocation_id, invocation.invocation_id);
    let outcome = wire::TerminalOutcome {
        outcome: wire::OutcomeKind::Succeeded as i32,
        execution: wire::ExecutionKnowledge::Completed as i32,
        result: invocation.input,
        ..Default::default()
    };
    b_tx.send(Ok(server_frame(
        wire::server_frame::Body::Terminal(wire::Terminal {
            invocation_id: invocation.invocation_id,
            outcome: Some(outcome.clone()),
        }),
        "success-in-grace",
    )))
    .await
    .unwrap();
    assert_eq!(dispatch.await, RouteDispatchStatus::Responded);
    assert_eq!(response(&mut a_rx, "request-1").await, outcome);
    quiet(&mut b_rx).await;
}

#[tokio::test]
async fn route_dispatch_owner_cancel_grace_is_unknown_and_releases_target_permit() {
    let (mut a, mut a_rx, a_tx) = peer("module-a", true).await;
    let (mut b, mut b_rx, b_tx) = peer("module-b", true).await;
    parent_with_grace(&a, &mut a_rx, Duration::from_millis(250)).await;
    let scope = scope(&a, &a, &b).await;
    let dispatcher = RouteDispatcher::new(10, WAIT).unwrap();
    let first = incoming(&mut a, &a_tx, "first", request("request-1")).await;
    let dispatch = dispatcher.dispatch(&first, Some(&scope), Some(&b.sender));
    tokio::pin!(dispatch);
    let invocation = tokio::select! {
        next = next_request(&mut b_rx) => match next { ClientBody::Invocation(value) => value, _ => panic!("expected invocation") },
        result = &mut dispatch => panic!("premature route outcome: {result:?}"),
    };
    let target_id = invocation.invocation_id.as_ref().unwrap().value.clone();
    let blocked_control = b.sender.control_frame_slot.acquire().await.unwrap();
    first.request_cancel().await;
    assert_unrepresentable_cancel(
        tokio::time::timeout(WAIT / 2, dispatch).await.unwrap(),
        router_core::OutcomeKind::Unknown,
        router_core::ExecutionKnowledge::PossiblyStarted,
    );
    drop(blocked_control);
    quiet(&mut b_rx).await;
    assert!(
        !b.sender
            .active_permits
            .lock()
            .unwrap()
            .contains_key(&target_id)
    );
    b_tx.send(Ok(server_frame(
        wire::server_frame::Body::Terminal(wire::Terminal {
            invocation_id: invocation.invocation_id,
            outcome: Some(wire::TerminalOutcome {
                outcome: wire::OutcomeKind::Succeeded as i32,
                execution: wire::ExecutionKnowledge::Completed as i32,
                result: invocation.input,
                ..Default::default()
            }),
        }),
        "late-success",
    )))
    .await
    .unwrap();
    loop {
        let Some(SessionEvent::Runtime(update)) =
            tokio::time::timeout(WAIT, b.events.recv()).await.unwrap()
        else {
            panic!("expected invocation update");
        };
        if matches!(
            *update,
            ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::Diagnostic(
                router_core::RuntimeDiagnostic {
                    kind: router_core::RuntimeDiagnosticKind::ConflictingLateTerminal,
                    ..
                }
            ))
        ) {
            break;
        }
    }
    let runtime = b.sender.runtime.lock().await;
    let terminal = runtime
        .invocation_lifecycle(&InvocationId::new(target_id).unwrap())
        .unwrap()
        .terminal()
        .unwrap();
    assert_eq!(terminal.outcome, router_core::OutcomeKind::Unknown);
    assert_eq!(terminal.cause, Some(router_core::CauseCategory::Cancelled));
    quiet(&mut a_rx).await;
}

#[tokio::test]
async fn route_dispatch_overload_tombstones_new_id() {
    let (mut a, mut a_rx, a_tx) = peer("module-a", true).await;
    let (b, mut b_rx, _b_tx) = peer("module-b", true).await;
    parent(&a, &mut a_rx).await;
    let scope = scope(&a, &a, &b).await;
    let dispatcher = RouteDispatcher::new(10, WAIT).unwrap();
    let first = incoming(&mut a, &a_tx, "first", request("request-1")).await;
    assert_eq!(
        dispatcher
            .dispatch_with_capacity(&first, None, None, false)
            .await,
        RouteDispatchStatus::Responded
    );
    let overloaded = response(&mut a_rx, "request-1").await;
    assert_eq!(
        overloaded.cause,
        wire::CauseCategory::ResourceExhausted as i32
    );
    assert_eq!(
        overloaded.execution,
        wire::ExecutionKnowledge::NotStarted as i32
    );
    let duplicate = incoming(&mut a, &a_tx, "duplicate", request("request-1")).await;
    assert_eq!(
        dispatcher
            .dispatch(&duplicate, Some(&scope), Some(&b.sender))
            .await,
        RouteDispatchStatus::Duplicate
    );
    quiet(&mut b_rx).await;
    quiet(&mut a_rx).await;
}
