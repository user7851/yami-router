use std::time::{Duration, Instant};

use super::*;
use crate::{
    CauseCategory, ConnectAdmissionError, InvocationAction, InvocationTiming,
    OPERATION_ITEMS_PROFILE_ID, OPERATION_ITEMS_PROFILE_VERSION, OutcomeKind, PayloadRole,
    SchemaAdmissionError,
};

const ITEM_SCHEMA: &[u8] =
    br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"integer"}"#;

fn profile() -> wire::ExtensionProfile {
    let (major, minor) = OPERATION_ITEMS_PROFILE_VERSION;
    wire::ExtensionProfile {
        id: OPERATION_ITEMS_PROFILE_ID.into(),
        major,
        minor,
        required: false,
    }
}

fn items_ack() -> wire::HandshakeAck {
    let mut ack = ack();
    let operation = &mut ack.descriptor.as_mut().unwrap().operations[0];
    operation.output_modes = vec!["items".into()];
    let compiled = router_json_schema::CompiledSchema::compile(
        "item",
        ITEM_SCHEMA,
        &router_json_schema::Limits::default(),
    )
    .unwrap();
    operation.item_schema = Some(wire::SchemaDocument {
        utf8_json: ITEM_SCHEMA.to_vec(),
        schema_id: "item".into(),
        schema_profile: router_json_schema::PROFILE_ID.into(),
        canonical_schema_digest: Some(wire::Digest {
            algorithm: "sha-256".into(),
            value: compiled.digest.to_vec(),
        }),
    });
    ack.selected_extensions = vec![profile()];
    ack
}

fn admission(offer: &[wire::ExtensionProfile]) -> ConnectAdmission {
    ConnectAdmission::new(
        ProtocolVersionRange {
            major: 1,
            min_minor: 0,
            max_minor: 1,
        },
        DescriptorPolicy {
            configured_module_id: "module-a".into(),
            allowed_capabilities: ["lookup".into()].into_iter().collect(),
            required_capabilities: Default::default(),
            supported_extensions: [(
                OPERATION_ITEMS_PROFILE_ID.into(),
                OPERATION_ITEMS_PROFILE_VERSION,
            )]
            .into(),
            required_extensions: Default::default(),
        },
        router_json_schema::Limits::default(),
    )
    .with_offered_extensions(offer)
}

fn ready_with_limits(max_items: usize, max_bytes: usize) -> ConnectRuntime {
    let mut runtime =
        ConnectRuntime::with_stream_buffer_limits(admission(&[profile()]), max_items, max_bytes)
            .unwrap();
    make_ready_with_ack(&mut runtime, items_ack());
    runtime
}

fn ready() -> ConnectRuntime {
    ready_with_limits(8, 4096)
}

fn dispatch(runtime: &mut ConnectRuntime, id: &str) -> InvocationId {
    let id = InvocationId::new(id).unwrap();
    runtime
        .register_dispatched_invocation(id.clone(), "lookup", InvocationOutputMode::Items)
        .unwrap();
    id
}

fn wire_id(id: &InvocationId) -> Option<wire::Id> {
    Some(wire::Id {
        value: id.to_string(),
    })
}

fn item_payload(runtime: &ConnectRuntime) -> wire::JsonPayload {
    let (id, profile, digest) = runtime
        .admission()
        .ready_generation()
        .unwrap()
        .schemas()
        .schema_identity("lookup", PayloadRole::Item)
        .unwrap();
    wire::JsonPayload {
        utf8_json: b"7".to_vec(),
        schema_id: id.to_owned(),
        schema_profile: profile.into(),
        schema_digest: Some(wire::Digest {
            algorithm: "sha-256".into(),
            value: digest.to_vec(),
        }),
    }
}

fn item(
    id: &InvocationId,
    sequence: u64,
    payload: Option<wire::JsonPayload>,
) -> server_frame::Body {
    server_frame::Body::OperationItem(wire::OperationItem {
        invocation_id: wire_id(id),
        sequence,
        payload,
    })
}

fn terminal(id: &InvocationId, result: Option<wire::JsonPayload>) -> server_frame::Body {
    server_frame::Body::Terminal(wire::Terminal {
        invocation_id: wire_id(id),
        outcome: Some(wire::TerminalOutcome {
            outcome: wire::OutcomeKind::Succeeded as i32,
            execution: wire::ExecutionKnowledge::Completed as i32,
            result,
            ..Default::default()
        }),
    })
}

fn process(runtime: &mut ConnectRuntime, body: server_frame::Body) -> InvocationUpdate {
    let ConnectRuntimeUpdate::Invocation(update) = runtime
        .process_server_frame(server(body, "update"))
        .unwrap()
    else {
        panic!("expected invocation update");
    };
    update
}

fn buffer(runtime: &mut ConnectRuntime, id: &InvocationId, sequence: u64) {
    let body = item(id, sequence, Some(item_payload(runtime)));
    assert_eq!(
        process(runtime, body),
        InvocationUpdate::EventBuffered {
            invocation_id: id.clone(),
            sequence
        }
    );
    assert!(
        runtime
            .invocation_lifecycle(id)
            .unwrap()
            .terminal()
            .is_none()
    );
}

fn pop(runtime: &mut ConnectRuntime, id: &InvocationId, expected: u64) {
    assert!(
        matches!(runtime.pop_buffered_event(id), Some(InvocationUpdate::OperationItem {
        invocation_id, sequence, payload,
    }) if invocation_id == *id && sequence == expected && payload.utf8_json == b"7")
    );
}

fn assert_terminal(
    update: InvocationUpdate,
    id: &InvocationId,
    kind: OutcomeKind,
    cause: Option<CauseCategory>,
) {
    assert!(
        matches!(update, InvocationUpdate::Terminal { invocation_id, outcome, disposition: TerminalDisposition::Applied }
        if invocation_id == *id && outcome.outcome == kind && outcome.cause == cause)
    );
}

fn assert_late_frames(runtime: &mut ConnectRuntime, id: &InvocationId) {
    let first = runtime
        .invocation_lifecycle(id)
        .unwrap()
        .terminal()
        .cloned()
        .unwrap();
    for (body, expected) in [
        (
            item(id, 999, None),
            RuntimeDiagnosticKind::EventAfterTerminal,
        ),
        (
            terminal(id, Some(json_payload(true))),
            RuntimeDiagnosticKind::ConflictingLateTerminal,
        ),
    ] {
        assert!(
            matches!(process(runtime, body), InvocationUpdate::Diagnostic(ref diagnostic)
            if diagnostic.kind == expected && diagnostic.invocation_id.as_ref() == Some(id))
        );
    }
    assert_eq!(
        runtime.invocation_lifecycle(id).unwrap().terminal(),
        Some(&first)
    );
}

#[test]
fn items_require_exact_offer_selection_and_item_schema() {
    let mut no_selection = items_ack();
    no_selection.selected_extensions.clear();
    // Advertising support in the descriptor is not an ACK selection.
    no_selection.descriptor.as_mut().unwrap().extensions = vec![profile()];
    let mut wrong_version = items_ack();
    wrong_version.selected_extensions[0].minor += 1;
    let mut duplicate_selection = items_ack();
    duplicate_selection.selected_extensions.push(profile());
    let mut missing_schema = items_ack();
    missing_schema.descriptor.as_mut().unwrap().operations[0].item_schema = None;
    let mut bad_schema = items_ack();
    bad_schema.descriptor.as_mut().unwrap().operations[0]
        .item_schema
        .as_mut()
        .unwrap()
        .canonical_schema_digest
        .as_mut()
        .unwrap()
        .value[0] ^= 1;
    use SchemaAdmissionError::{DigestMismatch, ItemsProfileNotNegotiated, MissingItemSchema};
    for (offer, ack, error) in [
        (vec![], items_ack(), ItemsProfileNotNegotiated),
        (vec![profile()], no_selection, ItemsProfileNotNegotiated),
        (vec![profile()], wrong_version, ItemsProfileNotNegotiated),
        (
            vec![profile()],
            duplicate_selection,
            ItemsProfileNotNegotiated,
        ),
        (vec![profile()], missing_schema, MissingItemSchema),
        (vec![profile()], bad_schema, DigestMismatch),
    ] {
        let mut admission = admission(&offer);
        assert_eq!(
            admission.accept_handshake_ack(ack),
            Err(ConnectAdmissionError::Handshake(error))
        );
        assert!(admission.admitted_generation().is_none());
    }
}

#[test]
fn binding_a_new_wire_offer_invalidates_pre_admitted_items() {
    let mut admission = admission(&[profile()]);
    admission.accept_handshake_ack(items_ack()).unwrap();
    assert!(admission.admitted_generation().is_some());

    admission.set_offered_extensions(&[profile()]);
    assert!(admission.admitted_generation().is_none());
    assert_eq!(
        admission.accept_handshake_ack(items_ack()),
        Err(ConnectAdmissionError::UnexpectedHandshakeAck)
    );
}

#[test]
fn empty_stream_and_multiplexed_items_have_independent_terminals() {
    let mut runtime = ready();
    let a = dispatch(&mut runtime, "a");
    let b = dispatch(&mut runtime, "b");
    let empty = dispatch(&mut runtime, "empty");
    buffer(&mut runtime, &a, 42);
    buffer(&mut runtime, &b, 0);
    assert_terminal(
        process(&mut runtime, terminal(&empty, Some(json_payload(true)))),
        &empty,
        OutcomeKind::Succeeded,
        None,
    );
    assert!(runtime.pop_buffered_event(&empty).is_none());
    buffer(&mut runtime, &a, 43);
    buffer(&mut runtime, &b, 1);
    for (id, first) in [(&a, 42), (&b, 0)] {
        assert_terminal(
            process(&mut runtime, terminal(id, Some(json_payload(true)))),
            id,
            OutcomeKind::Succeeded,
            None,
        );
        pop(&mut runtime, id, first);
        pop(&mut runtime, id, first + 1);
        assert!(runtime.pop_buffered_event(id).is_none());
    }
}

#[test]
fn sequence_errors_keep_the_prefix_and_terminal_even_after_draining() {
    for (first, invalid) in [(10, 12), (10, 10), (10, 9), (u64::MAX, 0)] {
        let mut runtime = ready();
        let id = dispatch(&mut runtime, "sequence");
        buffer(&mut runtime, &id, first);
        pop(&mut runtime, &id, first);
        let rejected = item(&id, invalid, Some(item_payload(&runtime)));
        assert_terminal(
            process(&mut runtime, rejected),
            &id,
            OutcomeKind::Failed,
            Some(CauseCategory::ProtocolError),
        );
        assert!(runtime.pop_buffered_event(&id).is_none());
        assert_late_frames(&mut runtime, &id);
    }
}

#[test]
fn item_and_terminal_use_distinct_schemas_and_reject_missing_payloads() {
    let mut runtime = ready();
    let mut invalid_json = item_payload(&runtime);
    invalid_json.utf8_json = br#""not an integer""#.to_vec();
    let wrong_terminal_schema = item_payload(&runtime);
    for (n, body) in [
        (Some(json_payload(true)), false),
        (Some(invalid_json), false),
        (None, false),
        (Some(wrong_terminal_schema), true),
        (Some(json_payload(false)), true),
        (None, true),
    ]
    .into_iter()
    .enumerate()
    {
        let id = dispatch(&mut runtime, &format!("schema-{n}"));
        buffer(&mut runtime, &id, 1);
        let (payload, is_terminal) = body;
        let body = if is_terminal {
            terminal(&id, payload)
        } else {
            item(&id, 2, payload)
        };
        assert_terminal(
            process(&mut runtime, body),
            &id,
            OutcomeKind::Failed,
            Some(CauseCategory::ProtocolError),
        );
        assert_late_frames(&mut runtime, &id);
        pop(&mut runtime, &id, 1);
        assert!(runtime.pop_buffered_event(&id).is_none());
    }
}

#[test]
fn items_do_not_mix_with_progress_events() {
    let mut runtime = ready();
    let items_id = dispatch(&mut runtime, "inv-1");
    buffer(&mut runtime, &items_id, 1);
    assert_terminal(
        process(&mut runtime, event(2, true)),
        &items_id,
        OutcomeKind::Failed,
        Some(CauseCategory::ProtocolError),
    );
    pop(&mut runtime, &items_id, 1);

    let payload = item_payload(&runtime);
    let mut events_runtime = super::runtime();
    make_ready(&mut events_runtime);
    events_runtime
        .register_dispatched_invocation(items_id.clone(), "lookup", InvocationOutputMode::Events)
        .unwrap();
    assert_terminal(
        process(&mut events_runtime, item(&items_id, 1, Some(payload))),
        &items_id,
        OutcomeKind::Failed,
        Some(CauseCategory::ProtocolError),
    );
}

#[test]
fn item_queue_count_and_byte_limits_keep_the_accepted_prefix() {
    let sample = ready();
    let id = InvocationId::new("limit").unwrap();
    let bytes = server(item(&id, 1, Some(item_payload(&sample))), "update").encoded_len();
    for (max_items, max_bytes, accepted) in [(2, 4096, 2), (8, bytes, 1), (8, bytes - 1, 0)] {
        let mut runtime = ready_with_limits(max_items, max_bytes);
        dispatch(&mut runtime, id.as_str());
        for sequence in 1..=accepted {
            buffer(&mut runtime, &id, sequence);
        }
        let excess = item(&id, accepted + 1, Some(item_payload(&runtime)));
        assert_terminal(
            process(&mut runtime, excess),
            &id,
            OutcomeKind::Failed,
            Some(CauseCategory::ResourceExhausted),
        );
        assert_late_frames(&mut runtime, &id);
        for sequence in 1..=accepted {
            pop(&mut runtime, &id, sequence);
        }
        assert!(runtime.pop_buffered_event(&id).is_none());
    }
}

#[test]
fn cancellation_and_transport_close_keep_item_prefixes() {
    let mut runtime = ready();
    let grace = Duration::from_secs(1);
    let cancelled = InvocationId::new("cancelled").unwrap();
    runtime
        .register_dispatched_invocation_with_timing(
            cancelled.clone(),
            "lookup",
            InvocationOutputMode::Items,
            InvocationTiming::new(None, grace),
        )
        .unwrap();
    let closing = dispatch(&mut runtime, "closing");
    buffer(&mut runtime, &cancelled, 100);
    buffer(&mut runtime, &closing, 200);
    let now = Instant::now();
    assert!(matches!(
        runtime.request_invocation_cancel(&cancelled, now).unwrap(),
        InvocationUpdate::LifecycleAction {
            action: InvocationAction::CancelPending { .. },
            ..
        }
    ));
    assert_terminal(
        runtime
            .observe_invocation_cancel_grace(&cancelled, now + grace)
            .unwrap(),
        &cancelled,
        OutcomeKind::Unknown,
        Some(CauseCategory::Cancelled),
    );
    assert_late_frames(&mut runtime, &cancelled);
    let [closed]: [_; 1] = runtime
        .fail_active_invocations_transport_lost()
        .try_into()
        .unwrap();
    assert_terminal(
        closed,
        &closing,
        OutcomeKind::Unknown,
        Some(CauseCategory::TransportLost),
    );
    assert!(runtime.fail_active_invocations_transport_lost().is_empty());
    pop(&mut runtime, &cancelled, 100);
    pop(&mut runtime, &closing, 200);
}
