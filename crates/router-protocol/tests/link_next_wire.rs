use prost::Message;
use router_protocol::link_next::{
    Activate, Call, CallOutcome, CallReason, CallResult, Cancel, CancelAck, CancelStatus,
    ChangeAck, ChangeStatus, Chunk, ClientFrame, Complete, Delivery, ErrorCode, Hello, Invoke,
    PeerRef, Phase, Presence, Publish, PublishAck, Ready, Replacement, RequestError, ServerFrame,
    StateDelete, StateRead, StateWrite, SubscriptionChange, client_frame, server_frame,
    state_write, subscription_change,
};

const MAX_FRAME: usize = 8 * 1024 * 1024;
const GOLDEN: &str = include_str!("../../../development/protocol/router_link_next_golden.txt");

fn client(request_id: u64, body: client_frame::Body) -> ClientFrame {
    ClientFrame {
        request_id,
        body: Some(body),
    }
}

fn server(request_id: u64, body: server_frame::Body) -> ServerFrame {
    ServerFrame {
        request_id,
        body: Some(body),
    }
}

fn assert_golden<M: Message + Default + PartialEq + std::fmt::Debug>(name: &str, frame: M) {
    let hex = GOLDEN
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(' '))
        .unwrap_or_else(|| panic!("missing golden frame {name}"));
    assert_eq!(hex.len() % 2, 0, "{name}");
    let bytes: Vec<_> = (0..hex.len())
        .step_by(2)
        .map(|start| u8::from_str_radix(&hex[start..start + 2], 16).unwrap())
        .collect();
    assert_eq!(frame.encode_to_vec(), bytes, "{name}");
    assert_eq!(M::decode(bytes.as_slice()).unwrap(), frame, "{name}");
}

#[test]
fn router_link_has_a_separate_v2_service() {
    use router_protocol::{link, link_next};
    use tonic::server::NamedService;

    assert_eq!(
        link::router_link_server::RouterLinkServer::<()>::NAME,
        "yami.router.v1.RouterLink"
    );
    assert_eq!(
        link_next::router_link_server::RouterLinkServer::<()>::NAME,
        "yami.router.v2.RouterLink"
    );
}

#[test]
fn client_frames_match_shared_golden_bytes() {
    use client_frame::Body;
    use state_write::Input;
    use subscription_change::Change;

    let subscription = |change| {
        Body::SubscriptionChange(SubscriptionChange {
            change: Some(change),
        })
    };
    let write = |input| Body::StateWrite(StateWrite { input: Some(input) });
    let empty_edits = br#"{"edits":[]}"#;

    for (name, id, body) in [
        (
            "hello",
            0,
            Body::Hello(Hello {
                participant: "a".into(),
                token: "t".into(),
            }),
        ),
        ("add", 125, subscription(Change::Add(b"true".to_vec()))),
        (
            "remove",
            126,
            subscription(Change::Remove(b"true".to_vec())),
        ),
        (
            "replace",
            127,
            subscription(Change::Replace(Replacement {
                old: b"true".to_vec(),
                new: br#"{"x":true}"#.to_vec(),
            })),
        ),
        ("write_start", 128, write(Input::UploadBytes(4))),
        (
            "upload_first",
            128,
            Body::UploadPart(Chunk {
                index: 0,
                data: b"\"\xc3".to_vec(),
                last: false,
            }),
        ),
        (
            "publish",
            129,
            Body::Publish(Publish {
                json: b"true".to_vec(),
            }),
        ),
        (
            "upload_last",
            128,
            Body::UploadPart(Chunk {
                index: 1,
                data: b"\xa9\"".to_vec(),
                last: true,
            }),
        ),
        ("cancel", 130, Body::Cancel(Cancel { target_id: 128 })),
        (
            "read",
            131,
            Body::StateRead(StateRead {
                json: br#"{"addresses":[true]}"#.to_vec(),
            }),
        ),
        (
            "write_inline",
            132,
            write(Input::Json(empty_edits.to_vec())),
        ),
        (
            "delete",
            133,
            Body::StateDelete(StateDelete {
                json: empty_edits.to_vec(),
            }),
        ),
    ] {
        assert_golden(name, client(id, body));
    }
}

#[test]
fn server_frames_match_shared_golden_bytes() {
    use server_frame::Body;

    for (name, id, body) in [
        ("ready", 0, Body::Ready(Ready::default())),
        (
            "delivery",
            0,
            Body::Delivery(Delivery {
                sender: "a".into(),
                json: b"true".to_vec(),
                sender_generation: 0,
            }),
        ),
        (
            "publish_ack",
            129,
            Body::PublishAck(PublishAck {
                queued: 1,
                skipped: 2,
            }),
        ),
        (
            "result_last",
            128,
            Body::ResultPart(Chunk {
                index: 0,
                data: b"null".to_vec(),
                last: true,
            }),
        ),
        (
            "cancelled_error",
            128,
            Body::RequestError(RequestError {
                code: ErrorCode::Cancelled as i32,
            }),
        ),
        (
            "cancel_ack",
            130,
            Body::CancelAck(CancelAck {
                status: CancelStatus::Cancelled as i32,
            }),
        ),
        (
            "change_ack",
            127,
            Body::ChangeAck(ChangeAck {
                status: ChangeStatus::NoChange as i32,
            }),
        ),
    ] {
        assert_golden(name, server(id, body));
    }
}

#[test]
fn runtime_frames_match_shared_golden_bytes() {
    use client_frame::Body as Client;
    use server_frame::Body as Server;

    let caller = PeerRef {
        participant: "a".into(),
        generation: 128,
    };
    let executor = PeerRef {
        participant: "b".into(),
        generation: 129,
    };
    let operation = "example.echo";
    let untargeted = Call {
        operation: operation.into(),
        json: b"{}".to_vec(),
        timeout_ms: 1000,
        target: None,
    };
    for (name, id, body) in [
        (
            "activate",
            134,
            Client::Activate(Activate {
                operations: vec![operation.into()],
            }),
        ),
        ("activate_empty", 134, Client::Activate(Activate::default())),
        (
            "call_targeted",
            135,
            Client::Call(Call {
                target: Some(executor.clone()),
                ..untargeted.clone()
            }),
        ),
        ("call_untargeted", 135, Client::Call(untargeted)),
        (
            "complete",
            2,
            Client::Complete(Complete {
                invocation_id: 256,
                succeeded: true,
                json: b"null".to_vec(),
            }),
        ),
    ] {
        assert_golden(name, client(id, body));
    }

    for (name, id, body) in [
        (
            "ready_peers",
            0,
            Server::Ready(Ready {
                generation: 128,
                peers: vec![
                    Presence {
                        peer: Some(caller.clone()),
                        phase: Phase::Connected as i32,
                        operations: vec![],
                    },
                    Presence {
                        peer: Some(executor.clone()),
                        phase: Phase::Active as i32,
                        operations: vec![operation.into()],
                    },
                ],
            }),
        ),
        (
            "delivery_generation",
            0,
            Server::Delivery(Delivery {
                sender: "a".into(),
                json: b"true".to_vec(),
                sender_generation: 128,
            }),
        ),
        (
            "invoke",
            0,
            Server::Invoke(Invoke {
                invocation_id: 256,
                caller: Some(caller),
                operation: operation.into(),
                json: b"{}".to_vec(),
                timeout_ms: 1000,
            }),
        ),
        (
            "call_succeeded",
            135,
            Server::CallResult(CallResult {
                outcome: CallOutcome::Succeeded as i32,
                json: b"null".to_vec(),
                reason: CallReason::None as i32,
                executor: Some(executor.clone()),
            }),
        ),
        (
            "peer_disconnected",
            0,
            Server::PeerChanged(Presence {
                peer: Some(executor.clone()),
                phase: Phase::Disconnected as i32,
                operations: vec![],
            }),
        ),
        (
            "call_unknown",
            135,
            Server::CallResult(CallResult {
                outcome: CallOutcome::Unknown as i32,
                json: vec![],
                reason: CallReason::TargetDisconnected as i32,
                executor: Some(executor),
            }),
        ),
        (
            "call_unavailable",
            135,
            Server::CallResult(CallResult {
                outcome: CallOutcome::Unavailable as i32,
                json: vec![],
                reason: CallReason::NoExecutor as i32,
                executor: None,
            }),
        ),
        (
            "permission_denied",
            135,
            Server::RequestError(RequestError {
                code: ErrorCode::PermissionDenied as i32,
            }),
        ),
    ] {
        assert_golden(name, server(id, body));
    }
}

fn json_string(len: usize) -> Vec<u8> {
    let mut data = vec![b'a'; len];
    data[0] = b'"';
    data[len - 1] = b'"';
    data
}

fn assert_encoded_size(frame: impl Message, expected: usize) {
    assert_eq!(frame.encoded_len(), expected);
    assert_eq!(frame.encode_to_vec().len(), expected);
}

#[test]
fn complete_envelopes_hit_both_sides_of_the_frame_limit() {
    // Around 8 MiB both length prefixes are four-byte varints. The remaining
    // overhead depends on the encoded ID, index, and whether last is present.
    for (id, index, last, overhead) in [
        (1, 0, true, 14),
        (127, 127, false, 14),
        (128, 128, true, 18),
        (u64::MAX, 128, true, 26),
    ] {
        for size in MAX_FRAME - 1..=MAX_FRAME + 1 {
            let chunk = Chunk {
                index,
                data: json_string(size - overhead),
                last,
            };
            assert_encoded_size(
                client(id, client_frame::Body::UploadPart(chunk.clone())),
                size,
            );
            assert_encoded_size(server(id, server_frame::Body::ResultPart(chunk)), size);
        }
    }

    let json = json_string(MAX_FRAME - 12);
    let publish = client(
        1,
        client_frame::Body::Publish(Publish { json: json.clone() }),
    );
    let delivery = server(
        0,
        server_frame::Body::Delivery(Delivery {
            sender: "module".into(),
            json: json.clone(),
            sender_generation: 0,
        }),
    );
    assert_encoded_size(publish, MAX_FRAME);
    assert_encoded_size(delivery, MAX_FRAME + 6);
    assert_encoded_size(
        server(
            0,
            server_frame::Body::Delivery(Delivery {
                sender: "module".into(),
                json,
                sender_generation: 128,
            }),
        ),
        MAX_FRAME + 9,
    );
}
