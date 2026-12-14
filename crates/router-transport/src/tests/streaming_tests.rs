use super::*;
use router_core::{CauseCategory, InvocationUpdate, OutcomeKind, RuntimeDiagnosticKind};

const WAIT: std::time::Duration = std::time::Duration::from_secs(5);

async fn within<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(WAIT, future)
        .await
        .expect("Connect timed out")
}

struct Script {
    session: ConnectSession,
    requests: mpsc::UnboundedReceiver<ClientFrame>,
    responses: mpsc::Sender<Result<ServerFrame, Status>>,
    message: usize,
}

impl Script {
    async fn open(limits: TransportLimits, stream_events: usize, stream_bytes: usize) -> Self {
        Self::open_with_media(limits, stream_events, stream_bytes, "events", vec![]).await
    }

    async fn open_with_media(
        limits: TransportLimits,
        stream_events: usize,
        stream_bytes: usize,
        mode: &str,
        media: Vec<wire::MediaCapability>,
    ) -> Self {
        let (client, requests, responses) = within(in_process_client()).await;
        let runtime = ConnectRuntime::with_stream_buffer_limits(
            test_runtime_pending().admission().clone(),
            stream_events,
            stream_bytes,
        )
        .unwrap();
        let session = ConnectTransport::new(limits).unwrap().open(
            client,
            test_handshake(),
            "generation-1",
            runtime,
        );
        let mut script = Self::new(session, requests, responses);
        assert_eq!(script.handshake().await, test_handshake());
        let mut ack = ready_ack();
        let operation = &mut ack.descriptor.as_mut().unwrap().operations[0];
        operation.output_modes = vec![mode.into()];
        operation.media = media;
        script.make_ready(ack).await;
        script
    }

    fn new(
        session: ConnectSession,
        requests: mpsc::UnboundedReceiver<ClientFrame>,
        responses: mpsc::Sender<Result<ServerFrame, Status>>,
    ) -> Self {
        Self {
            session,
            requests,
            responses,
            message: 0,
        }
    }

    async fn handshake(&mut self) -> Handshake {
        let Some(ClientBody::Handshake(handshake)) =
            within(self.requests.recv()).await.unwrap().body
        else {
            panic!("expected Handshake");
        };
        handshake
    }

    async fn make_ready(&mut self, ack: wire::HandshakeAck) {
        self.send(wire::server_frame::Body::HandshakeAck(ack)).await;
        self.send(ready_frames().into_iter().next().unwrap().body.unwrap())
            .await;
        for ready in [false, true] {
            let Some(SessionEvent::Runtime(update)) = within(self.session.events.recv()).await
            else {
                panic!("expected handshake update");
            };
            assert_eq!(*update, ConnectRuntimeUpdate::HandshakeProgress { ready });
        }
    }

    async fn dispatch(&mut self, id: &str) {
        self.dispatch_request(test_invocation(id)).await;
    }

    async fn dispatch_request(&mut self, request: InvocationRequest) {
        let expected = request.invocation.clone();
        within(self.session.sender.send(Command::Invoke(Box::new(request))))
            .await
            .unwrap();
        let Some(ClientBody::Invocation(invocation)) =
            within(self.requests.recv()).await.unwrap().body
        else {
            panic!("expected invocation");
        };
        assert_eq!(invocation, expected);
    }

    async fn send(&mut self, body: wire::server_frame::Body) {
        self.message += 1;
        within(
            self.responses
                .send(Ok(server_frame(body, &format!("script-{}", self.message)))),
        )
        .await
        .unwrap();
    }

    async fn update(&mut self) -> InvocationUpdate {
        let Some(SessionEvent::Runtime(update)) = within(self.session.events.recv()).await else {
            panic!("expected invocation update");
        };
        let ConnectRuntimeUpdate::Invocation(update) = *update else {
            panic!("expected invocation update, got {update:?}");
        };
        update
    }

    async fn expect_event(&mut self, id: &str, expected_sequence: u64) {
        let update = self.update().await;
        assert!(
            matches!(
                &update,
                InvocationUpdate::OperationEvent { invocation_id, sequence, event_kind, payload: Some(payload), .. }
                    if invocation_id.as_str() == id && *sequence == expected_sequence
                        && event_kind == "progress" && payload.utf8_json == br#"{"name":"x"}"#
            ),
            "unexpected update: {update:?}"
        );
    }

    async fn expect_terminal(&mut self, id: &str, kind: OutcomeKind, cause: Option<CauseCategory>) {
        let update = self.update().await;
        assert!(
            matches!(
                &update,
                InvocationUpdate::Terminal { invocation_id, outcome, disposition: router_core::TerminalDisposition::Applied }
                    if invocation_id.as_str() == id && outcome.outcome == kind && outcome.cause == cause
            ),
            "unexpected update: {update:?}"
        );
    }

    async fn expect_late(&mut self, id: &str, expected_kind: RuntimeDiagnosticKind) {
        let update = self.update().await;
        assert!(
            matches!(
                &update,
                InvocationUpdate::Diagnostic(router_core::RuntimeDiagnostic { kind, invocation_id: Some(invocation_id) })
                    if invocation_id.as_str() == id && *kind == expected_kind
            ),
            "unexpected update: {update:?}"
        );
    }
}

fn event(id: &str, sequence: u64) -> wire::OperationEvent {
    let mut invocation = test_invocation(id).invocation;
    wire::OperationEvent {
        invocation_id: invocation.invocation_id.take(),
        sequence,
        event_kind: "progress".into(),
        payload: invocation.input.take(),
        data: vec![],
    }
}

fn terminal(id: &str) -> wire::server_frame::Body {
    wire::server_frame::Body::Terminal(wire::Terminal {
        invocation_id: Some(Id { value: id.into() }),
        outcome: Some(wire::TerminalOutcome {
            outcome: wire::OutcomeKind::Succeeded as i32,
            execution: wire::ExecutionKnowledge::Completed as i32,
            ..Default::default()
        }),
    })
}

fn inline_capability(
    kind: &str,
    media_type: &str,
    encoding: &str,
    limit: u64,
) -> wire::MediaCapability {
    wire::MediaCapability {
        media_kind: kind.into(),
        media_types: vec![media_type.into()],
        encodings: vec![encoding.into()],
        max_inline_bytes: limit,
        ..Default::default()
    }
}

fn inline_event(
    id: &str,
    sequence: u64,
    capability: &wire::MediaCapability,
    bytes: Vec<u8>,
) -> wire::OperationEvent {
    let mut frame = event(id, sequence);
    frame.payload = None;
    frame.data.push(wire::DataPart {
        media_kind: capability.media_kind.clone(),
        media_type: capability.media_types[0].clone(),
        encoding: capability.encodings[0].clone(),
        length: bytes.len() as u64,
        inline_data: bytes,
        ..Default::default()
    });
    frame
}

#[tokio::test]
async fn inline_parts_respect_advertised_and_configured_byte_limits() {
    use wire::server_frame::Body::OperationEvent;
    // Fixture labels are declared by this operation; they are not reserved wire values.
    let text = inline_capability("text", "text/plain", "utf-8", 16);
    let binary = inline_capability("binary", "application/octet-stream", "identity", 128);
    let config = startup_config::Limits {
        inline_binary_bytes: 32,
        ..Default::default()
    };
    let limits = TransportLimits::default()
        .with_config_message_limits(&config)
        .unwrap();
    let mut script = Script::open_with_media(
        limits,
        8,
        4096,
        "events",
        vec![text.clone(), binary.clone()],
    )
    .await;

    for (id, capability, bytes, more) in [
        ("text", &text, "é".repeat(8).into_bytes(), b'x'),
        ("binary", &binary, (224_u8..=255).collect::<Vec<_>>(), 0),
    ] {
        script.dispatch(id).await;
        let accepted = inline_event(id, 1, capability, bytes.clone());
        script.send(OperationEvent(accepted.clone())).await;
        let mut oversized = bytes;
        oversized.push(more);
        // One valid part must not leak through when another part in the event is rejected.
        let mut rejected = inline_event(id, 2, capability, oversized);
        rejected.data.insert(0, accepted.data[0].clone());
        script.send(OperationEvent(rejected)).await;
        script.send(terminal(id)).await;
        assert!(matches!(
            script.update().await,
            InvocationUpdate::OperationEvent { invocation_id, sequence: 1, data, .. }
                if invocation_id.as_str() == id && data == accepted.data
        ));
        script
            .expect_terminal(
                id,
                OutcomeKind::Failed,
                Some(CauseCategory::ResourceExhausted),
            )
            .await;
        script
            .expect_late(id, RuntimeDiagnosticKind::ConflictingLateTerminal)
            .await;
    }

    script.dispatch("json-only").await;
    script.send(OperationEvent(event("json-only", 1))).await;
    script.send(terminal("json-only")).await;
    script.expect_event("json-only", 1).await;
    script
        .expect_terminal("json-only", OutcomeKind::Succeeded, None)
        .await;
}

#[tokio::test]
async fn inline_encoding_must_match_the_same_capability() {
    use wire::server_frame::Body::OperationEvent;
    let text = inline_capability("text", "text/plain", "utf-8", 32);
    let other = inline_capability("text", "text/html", "identity", 32);
    let mut script = Script::open_with_media(
        TransportLimits::default(),
        8,
        4096,
        "events",
        vec![text.clone(), other],
    )
    .await;
    script.dispatch("bad-encoding").await;
    script.dispatch("neighbor").await;
    let mut invalid = inline_event("bad-encoding", 1, &text, b"x".to_vec());
    invalid.data[0].encoding = "identity".into();
    script.send(OperationEvent(invalid)).await;
    script.send(terminal("bad-encoding")).await;
    script.send(terminal("neighbor")).await;
    script
        .expect_terminal(
            "bad-encoding",
            OutcomeKind::Failed,
            Some(CauseCategory::ProtocolError),
        )
        .await;
    script
        .expect_late(
            "bad-encoding",
            RuntimeDiagnosticKind::ConflictingLateTerminal,
        )
        .await;
    script
        .expect_terminal("neighbor", OutcomeKind::Succeeded, None)
        .await;
}

#[tokio::test]
async fn inline_event_is_also_bounded_by_connect_decode_limit() {
    use wire::server_frame::Body::OperationEvent;
    let binary = inline_capability("binary", "application/octet-stream", "identity", 8192);
    let exact = inline_event("frame", 1, &binary, vec![0; 4096]);
    let larger = inline_event("frame", 2, &binary, vec![0; 4097]);
    let max_frame_bytes = server_frame(OperationEvent(exact.clone()), "script-3").encoded_len();
    assert_eq!(
        server_frame(OperationEvent(larger.clone()), "script-4").encoded_len(),
        max_frame_bytes + 1
    );
    let mut script = Script::open_with_media(
        TransportLimits {
            max_frame_bytes,
            ..Default::default()
        },
        8,
        8192,
        "events",
        vec![binary],
    )
    .await;
    script.dispatch("frame").await;
    script.send(OperationEvent(exact.clone())).await;
    assert!(matches!(
        script.update().await,
        InvocationUpdate::OperationEvent { sequence: 1, data, .. } if data == exact.data
    ));
    script.send(OperationEvent(larger)).await;
    script
        .expect_terminal(
            "frame",
            OutcomeKind::Unknown,
            Some(CauseCategory::TransportLost),
        )
        .await;
    assert_eq!(
        within(script.session.events.recv()).await,
        Some(SessionEvent::Failure(TransportFailure::Grpc(
            GrpcFailure::OutOfRange
        )))
    );
    assert_eq!(
        within(script.session.join()).await,
        Err(TransportError::GrpcStatus(GrpcFailure::OutOfRange))
    );
}

#[tokio::test]
async fn ordered_events_from_interleaved_calls_precede_their_terminals() {
    use wire::server_frame::Body::OperationEvent;
    let mut script = Script::open(
        TransportLimits {
            inbound_updates: 1,
            ..Default::default()
        },
        8,
        4096,
    )
    .await;
    script.dispatch("a").await;
    script.dispatch("b").await;
    for frame in [
        OperationEvent(event("a", 40)),
        OperationEvent(event("b", 0)),
        OperationEvent(event("a", 41)),
        terminal("a"),
        OperationEvent(event("a", 42)),
        OperationEvent(event("b", 1)),
        terminal("b"),
    ] {
        script.send(frame).await;
    }
    script.expect_event("a", 40).await;
    script.expect_event("b", 0).await;
    script.expect_event("a", 41).await;
    script
        .expect_terminal("a", OutcomeKind::Succeeded, None)
        .await;
    script
        .expect_late("a", RuntimeDiagnosticKind::EventAfterTerminal)
        .await;
    script.expect_event("b", 1).await;
    script
        .expect_terminal("b", OutcomeKind::Succeeded, None)
        .await;
}

#[tokio::test]
async fn invalid_sequence_and_pinned_schema_fail_only_the_correlated_call() {
    use wire::server_frame::Body::OperationEvent;
    let mut script = Script::open(
        TransportLimits {
            active_invocations: 2,
            ..Default::default()
        },
        8,
        4096,
    )
    .await;
    script.dispatch("sequence").await;
    script.dispatch("schema").await;
    script.send(OperationEvent(event("sequence", 10))).await;
    let mut wrong_schema = event("schema", 1);
    wrong_schema
        .payload
        .as_mut()
        .unwrap()
        .schema_digest
        .as_mut()
        .unwrap()
        .value[0] ^= 1;
    script.send(OperationEvent(wrong_schema)).await;
    script.send(OperationEvent(event("sequence", 12))).await;
    script.send(OperationEvent(event("sequence", 11))).await;
    script.send(terminal("schema")).await;
    script.expect_event("sequence", 10).await;
    script
        .expect_terminal(
            "schema",
            OutcomeKind::Failed,
            Some(CauseCategory::ProtocolError),
        )
        .await;
    script
        .expect_terminal(
            "sequence",
            OutcomeKind::Failed,
            Some(CauseCategory::ProtocolError),
        )
        .await;
    script
        .expect_late("sequence", RuntimeDiagnosticKind::EventAfterTerminal)
        .await;
    script
        .expect_late("schema", RuntimeDiagnosticKind::ConflictingLateTerminal)
        .await;
    script.dispatch("survivor").await;
    script.dispatch("another").await;
    script.send(terminal("survivor")).await;
    script
        .expect_terminal("survivor", OutcomeKind::Succeeded, None)
        .await;
}

#[tokio::test]
async fn pending_event_quota_is_per_call_and_released_on_receive() {
    use wire::server_frame::Body::OperationEvent;
    let mut script = Script::open(TransportLimits::default(), 1, 4096).await;
    script.dispatch("full").await;
    script.dispatch("other").await;
    for frame in [
        OperationEvent(event("full", 1)),
        OperationEvent(event("other", 1)),
        OperationEvent(event("full", 2)),
    ] {
        script.send(frame).await;
    }
    // Keep the consumer idle until the driver processes the overflow.
    session_terminal(&script.session, "full").await;
    script.expect_event("full", 1).await;
    script.expect_event("other", 1).await;
    script
        .expect_terminal(
            "full",
            OutcomeKind::Failed,
            Some(CauseCategory::ResourceExhausted),
        )
        .await;
    script.send(OperationEvent(event("other", 2))).await;
    script.send(terminal("other")).await;
    script.expect_event("other", 2).await;
    script
        .expect_terminal("other", OutcomeKind::Succeeded, None)
        .await;
}

#[tokio::test]
async fn pending_event_bytes_are_charged_until_receive() {
    use wire::server_frame::Body::OperationEvent;
    // Each event separately fits, but not two pending events of the same call.
    let mut script = Script::open(TransportLimits::default(), 8, 512).await;
    script.dispatch("byte-limit").await;
    for sequence in [1, 2, 3] {
        let mut frame = event("byte-limit", sequence);
        frame.event_kind = "x".repeat(256);
        script.send(OperationEvent(frame)).await;
        if sequence == 1 {
            assert!(matches!(
                script.update().await,
                InvocationUpdate::OperationEvent { sequence: 1, .. }
            ));
        }
    }
    session_terminal(&script.session, "byte-limit").await;
    assert!(matches!(
        script.update().await,
        InvocationUpdate::OperationEvent { sequence: 2, .. }
    ));
    script
        .expect_terminal(
            "byte-limit",
            OutcomeKind::Failed,
            Some(CauseCategory::ResourceExhausted),
        )
        .await;
}

async fn session_terminal(session: &ConnectSession, id: &str) {
    let id = InvocationId::new(id).unwrap();
    within(async {
        loop {
            if session
                .sender
                .runtime
                .lock()
                .await
                .invocation_lifecycle(&id)
                .is_some_and(|lifecycle| lifecycle.terminal().is_some())
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
}

#[tokio::test]
async fn event_too_large_for_connect_fifo_fails_call_without_closing_connection() {
    use wire::server_frame::Body::OperationEvent;
    let mut script = Script::open(
        TransportLimits {
            inbound_bytes: 4096,
            ..Default::default()
        },
        8,
        8192,
    )
    .await;
    script.dispatch("large").await;
    let mut large = event("large", 1);
    large.event_kind = "x".repeat(2100);
    script.send(OperationEvent(large)).await;
    script
        .expect_terminal(
            "large",
            OutcomeKind::Failed,
            Some(CauseCategory::ResourceExhausted),
        )
        .await;
    script.dispatch("small").await;
    script.send(OperationEvent(event("small", 1))).await;
    script.send(terminal("small")).await;
    script.expect_event("small", 1).await;
    script
        .expect_terminal("small", OutcomeKind::Succeeded, None)
        .await;
}

#[tokio::test]
async fn dispatch_rejects_a_mode_mismatch_before_send() {
    let mut script = Script::open(TransportLimits::default(), 8, 4096).await;
    let mut request = test_invocation("pinned");
    request.invocation.output_mode = "unary".into();
    assert_eq!(
        within(
            script
                .session
                .sender
                .send(Command::Invoke(Box::new(request.clone())))
        )
        .await,
        Err(TransportError::InvalidInvocation)
    );
    request.output_mode = InvocationOutputMode::Unary;
    assert_eq!(
        within(
            script
                .session
                .sender
                .send(Command::Invoke(Box::new(request)))
        )
        .await,
        Err(TransportError::AdmissionRejected)
    );
    script.dispatch("pinned").await;
}

fn items_profile() -> wire::ExtensionProfile {
    let (major, minor) = router_core::OPERATION_ITEMS_PROFILE_VERSION;
    wire::ExtensionProfile {
        id: router_core::OPERATION_ITEMS_PROFILE_ID.into(),
        major,
        minor,
        required: false,
    }
}

fn item_schema() -> wire::SchemaDocument {
    let schema = br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"integer"}"#;
    let compiled = router_json_schema::CompiledSchema::compile(
        "item",
        schema,
        &router_json_schema::Limits::default(),
    )
    .unwrap();
    wire::SchemaDocument {
        utf8_json: schema.to_vec(),
        schema_id: "item".into(),
        schema_profile: router_json_schema::PROFILE_ID.into(),
        canonical_schema_digest: Some(wire::Digest {
            algorithm: "sha-256".into(),
            value: compiled.digest.to_vec(),
        }),
    }
}

fn items_ack() -> wire::HandshakeAck {
    let mut ack = ready_ack();
    let operations = &mut ack.descriptor.as_mut().unwrap().operations;
    let mut items = operations[0].clone();
    items.operation_id = "list".into();
    items.output_modes = vec!["items".into()];
    items.item_schema = Some(item_schema());
    operations.push(items);
    ack.selected_extensions = vec![items_profile()];
    ack
}

async fn items_script(
    transport: ConnectTransport,
    offer: bool,
    prior_offer: bool,
    count: usize,
    bytes: usize,
) -> Script {
    let (client, requests, responses) = within(in_process_client()).await;
    let profile = items_profile();
    let mut handshake = test_handshake();
    if offer {
        handshake.extensions.push(profile.clone());
    }
    let admission = router_core::ConnectAdmission::new(
        router_core::ProtocolVersionRange {
            major: 1,
            min_minor: 0,
            max_minor: 1,
        },
        router_core::DescriptorPolicy {
            configured_module_id: "module-a".into(),
            allowed_capabilities: ["lookup".into()].into(),
            required_capabilities: ["lookup".into()].into(),
            supported_extensions: [(profile.id.clone(), (profile.major, profile.minor))].into(),
            required_extensions: Default::default(),
        },
        router_json_schema::Limits::default(),
    );
    let admission = if prior_offer {
        admission.with_offered_extensions(&[profile])
    } else {
        admission
    };
    let runtime = ConnectRuntime::with_stream_buffer_limits(admission, count, bytes).unwrap();
    let mut script = Script::new(
        transport.open(client, handshake.clone(), "generation-1", runtime),
        requests,
        responses,
    );
    assert_eq!(script.handshake().await, handshake);
    script
}

fn items_request(id: &str) -> InvocationRequest {
    let mut request = test_invocation(id);
    request.operation_id = "list".into();
    request.invocation.operation_id = "list".into();
    request.output_mode = InvocationOutputMode::Items;
    request.invocation.output_mode = "items".into();
    request
}

fn item(id: &str, sequence: u64, leading_spaces: usize) -> wire::server_frame::Body {
    let schema = item_schema();
    let mut utf8_json = vec![b' '; leading_spaces];
    utf8_json.push(b'7');
    wire::server_frame::Body::OperationItem(wire::OperationItem {
        invocation_id: Some(Id { value: id.into() }),
        sequence,
        payload: Some(wire::JsonPayload {
            utf8_json,
            schema_id: schema.schema_id,
            schema_profile: schema.schema_profile,
            schema_digest: schema.canonical_schema_digest,
        }),
    })
}

fn items_terminal(id: &str) -> wire::server_frame::Body {
    let wire::server_frame::Body::Terminal(mut terminal) = terminal(id) else {
        unreachable!()
    };
    terminal.outcome.as_mut().unwrap().result = test_invocation(id).invocation.input;
    wire::server_frame::Body::Terminal(terminal)
}

async fn expect_item(script: &mut Script, id: &str, expected_sequence: u64, leading_spaces: usize) {
    let update = script.update().await;
    assert!(
        matches!(&update,
            InvocationUpdate::OperationItem { invocation_id, sequence, payload }
            if invocation_id.as_str() == id && *sequence == expected_sequence
                && payload.utf8_json.len() == leading_spaces + 1 && payload.utf8_json.last() == Some(&b'7')
        ),
        "unexpected update: {update:?}"
    );
}

#[tokio::test]
async fn negotiated_items_multiplex_with_legacy_events_and_empty_streams() {
    let transport = ConnectTransport::new(TransportLimits {
        inbound_updates: 1,
        ..Default::default()
    })
    .unwrap();
    let mut script = items_script(transport, true, false, 8, 4096).await;
    script.make_ready(items_ack()).await;
    assert_eq!(
        within(script.session.bind_verified_route_peer()).await,
        Err(TransportError::AdmissionRejected)
    );
    script.dispatch_request(items_request("items")).await;
    script.dispatch_request(items_request("empty")).await;
    script.dispatch("events").await;
    for frame in [
        item("items", 40, 0),
        wire::server_frame::Body::OperationEvent(event("events", 0)),
        items_terminal("empty"),
        item("items", 41, 0),
        items_terminal("items"),
        item("items", 42, 0),
        terminal("events"),
    ] {
        script.send(frame).await;
    }
    expect_item(&mut script, "items", 40, 0).await;
    script.expect_event("events", 0).await;
    script
        .expect_terminal("empty", OutcomeKind::Succeeded, None)
        .await;
    expect_item(&mut script, "items", 41, 0).await;
    script
        .expect_terminal("items", OutcomeKind::Succeeded, None)
        .await;
    script
        .expect_late("items", RuntimeDiagnosticKind::EventAfterTerminal)
        .await;
    script
        .expect_terminal("events", OutcomeKind::Succeeded, None)
        .await;
}

#[tokio::test]
async fn item_fifo_overflow_keeps_prefix_and_isolates_other_calls() {
    for (count, bytes, spaces) in [(1, 4096, 0), (8, 512, 256)] {
        let transport = ConnectTransport::new(TransportLimits::default()).unwrap();
        let mut script = items_script(transport, true, false, count, bytes).await;
        script.make_ready(items_ack()).await;
        script.dispatch_request(items_request("full")).await;
        script.dispatch_request(items_request("other")).await;
        script.send(item("full", 1, spaces)).await;
        script.send(item("other", 1, spaces)).await;
        script.send(item("full", 2, spaces)).await;
        script.send(items_terminal("full")).await;
        session_terminal(&script.session, "full").await;
        expect_item(&mut script, "full", 1, spaces).await;
        expect_item(&mut script, "other", 1, spaces).await;
        script
            .expect_terminal(
                "full",
                OutcomeKind::Failed,
                Some(CauseCategory::ResourceExhausted),
            )
            .await;
        script
            .expect_late("full", RuntimeDiagnosticKind::ConflictingLateTerminal)
            .await;
        script.send(item("other", 2, spaces)).await;
        script.send(items_terminal("other")).await;
        expect_item(&mut script, "other", 2, spaces).await;
        script
            .expect_terminal("other", OutcomeKind::Succeeded, None)
            .await;
    }
}

#[tokio::test]
async fn item_larger_than_connect_byte_budget_fails_only_its_call() {
    let transport = ConnectTransport::new(TransportLimits {
        inbound_bytes: 4096,
        ..Default::default()
    })
    .unwrap();
    let mut script = items_script(transport, true, false, 8, 8192).await;
    script.make_ready(items_ack()).await;
    script.dispatch_request(items_request("large")).await;
    script.send(item("large", 0, 4096)).await;
    script
        .expect_terminal(
            "large",
            OutcomeKind::Failed,
            Some(CauseCategory::ResourceExhausted),
        )
        .await;
    script.dispatch("legacy").await;
    script.send(terminal("legacy")).await;
    script
        .expect_terminal("legacy", OutcomeKind::Succeeded, None)
        .await;
}

#[tokio::test]
async fn items_require_negotiation_on_the_actual_stream() {
    for (offer, select, routed) in [
        (false, true, false),
        (true, false, false),
        (true, true, true),
    ] {
        let transport = ConnectTransport::new(TransportLimits::default()).unwrap();
        let transport = if routed {
            transport.with_route_requests()
        } else {
            transport
        };
        // A caller's stale preloaded offer cannot substitute for the real Handshake.
        let mut script = items_script(transport, offer, true, 8, 4096).await;
        let mut ack = items_ack();
        if !select {
            ack.selected_extensions.clear();
        }
        script
            .send(wire::server_frame::Body::HandshakeAck(ack))
            .await;
        assert!(matches!(
            within(script.session.events.recv()).await,
            Some(SessionEvent::Failure(TransportFailure::MalformedFrame))
        ));
        assert!(script.session.sender.admitted_generation().await.is_none());
        assert!(script.requests.try_recv().is_err());
        let expected = if routed {
            TransportError::AdmissionRejected
        } else {
            TransportError::Runtime(RuntimeFrameError::Admission(
                router_core::ConnectAdmissionError::Handshake(
                    router_core::SchemaAdmissionError::ItemsProfileNotNegotiated,
                ),
            ))
        };
        assert_eq!(within(script.session.join()).await, Err(expected));
    }
}

#[tokio::test]
async fn legacy_ack_can_ignore_items_offer_and_items_cannot_dispatch() {
    let transport = ConnectTransport::new(TransportLimits::default()).unwrap();
    let mut script = items_script(transport, true, false, 8, 4096).await;
    script.make_ready(ready_ack()).await;
    let mut request = items_request("no-items");
    request.operation_id = "lookup".into();
    request.invocation.operation_id = "lookup".into();
    assert_eq!(
        within(
            script
                .session
                .sender
                .send(Command::Invoke(Box::new(request)))
        )
        .await,
        Err(TransportError::AdmissionRejected)
    );
    assert!(script.requests.try_recv().is_err());
    script.dispatch("legacy").await;
    script
        .send(wire::server_frame::Body::OperationEvent(event("legacy", 1)))
        .await;
    script.expect_event("legacy", 1).await;
    script.send(terminal("legacy")).await;
    script
        .expect_terminal("legacy", OutcomeKind::Succeeded, None)
        .await;
}
