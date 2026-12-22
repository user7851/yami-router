use super::*;
use sha2::{Digest, Sha256};
use std::time::Duration;
use wire::{CauseCategory, server_frame::Body};

const TIMEOUT: Duration = Duration::from_secs(5);

fn limits() -> SourceEventLimits {
    SourceEventLimits {
        queue_count: 1,
        queue_bytes: 4096,
        dedup_count: 16,
        dedup_bytes: 4096,
        dedup_retention: Duration::from_secs(60),
    }
}

pub(super) fn source_event(id: &str, json: &[u8]) -> wire::SourceEvent {
    let schema = ready_ack().descriptor.unwrap().operations[0]
        .output_schema
        .clone()
        .unwrap();
    wire::SourceEvent {
        event_id: Some(Id { value: id.into() }),
        operation_id: "lookup".into(),
        source_sequence: Some(10),
        payload: Some(wire::JsonPayload {
            schema_id: schema.schema_id,
            schema_profile: schema.schema_profile,
            schema_digest: schema.canonical_schema_digest,
            utf8_json: json.to_vec(),
        }),
        payload_digest: Some(wire::Digest {
            algorithm: "sha-256".into(),
            value: Sha256::digest(json).to_vec(),
        }),
        delivery_profile: VOLATILE_SOURCE_EVENT_PROFILE.into(),
        ..Default::default()
    }
}

fn event(id: &str) -> wire::SourceEvent {
    source_event(id, br#"{"name":"first"}"#)
}

struct Link {
    session: ConnectSession,
    requests: mpsc::UnboundedReceiver<ClientFrame>,
    responses: mpsc::Sender<Result<ServerFrame, Status>>,
}

impl Link {
    async fn open(limits: SourceEventLimits, module_id: &str, operations: &[&str]) -> Self {
        let (client, mut requests, responses) = in_process_client().await;
        let session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .with_source_events(
                module_id,
                operations.iter().map(|op| (*op).into()).collect(),
                limits,
            )
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        assert!(matches!(
            tokio::time::timeout(TIMEOUT, requests.recv())
                .await
                .unwrap()
                .unwrap()
                .body,
            Some(ClientBody::Handshake(_))
        ));
        Self {
            session,
            requests,
            responses,
        }
    }

    async fn ready(&mut self, generation: &str) {
        let mut ack = ready_ack();
        ack.generation_id.as_mut().unwrap().value = generation.into();
        let operations = &mut ack.descriptor.as_mut().unwrap().operations;
        let mut unpermitted = operations[0].clone();
        unpermitted.operation_id = "not-allowed".into();
        operations.push(unpermitted);
        let mut frames =
            std::iter::once(server_frame(Body::HandshakeAck(ack), "ack")).chain(ready_frames());
        for ready in [false, true] {
            let mut frame = frames.next().unwrap();
            frame.connection_generation.as_mut().unwrap().value = generation.into();
            if let Some(Body::Ready(ready)) = frame.body.as_mut() {
                ready.generation_id.as_mut().unwrap().value = generation.into();
            }
            self.responses.send(Ok(frame)).await.unwrap();
            let update = tokio::time::timeout(TIMEOUT, self.session.events.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(update, SessionEvent::Runtime(update)
                if *update == ConnectRuntimeUpdate::HandshakeProgress { ready }));
        }
    }

    async fn ack(&mut self, event: wire::SourceEvent, generation: &str, expected: CauseCategory) {
        let id = event.event_id.clone();
        let mut frame = server_frame(Body::SourceEvent(event), "source");
        frame.connection_generation.as_mut().unwrap().value = generation.into();
        self.responses.send(Ok(frame)).await.unwrap();
        let frame = tokio::time::timeout(TIMEOUT, self.requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(frame.connection_generation.unwrap().value, generation);
        let Some(ClientBody::EventAck(ack)) = frame.body else {
            panic!("missing event ACK")
        };
        let accepted = expected == CauseCategory::CauseUnspecified;
        assert_eq!(ack.event_id, id);
        assert_eq!(ack.accepted, accepted);
        assert_eq!(ack.rejection_cause, expected as i32);
        assert_eq!(
            ack.ack_point,
            if accepted {
                VOLATILE_SOURCE_EVENT_PROFILE
            } else {
                ""
            }
        );
    }
}

async fn recv(receiver: &mut SourceEventReceiver) -> Option<AcceptedSourceEvent> {
    tokio::time::timeout(TIMEOUT, receiver.recv())
        .await
        .unwrap()
}

#[tokio::test]
async fn admission_dedup_conflict_and_queue_count() {
    use CauseCategory::*;
    let mut link = Link::open(limits(), "module-a", &["lookup"]).await;
    link.ready("generation-1").await;
    link.ack(event("one"), "generation-1", Unavailable).await;
    let mut consumer = link.session.take_source_events().unwrap();
    assert!(link.session.take_source_events().is_none());
    let first = event("one");
    link.ack(first.clone(), "generation-1", CauseUnspecified)
        .await;
    link.ack(first.clone(), "generation-1", CauseUnspecified)
        .await;
    link.ack(
        source_event("one", br#"{"name":"changed"}"#),
        "generation-1",
        ProtocolError,
    )
    .await;
    let mut second = event("two");
    second.source_sequence = Some(1);
    link.ack(second.clone(), "generation-1", ResourceExhausted)
        .await;

    let accepted = recv(&mut consumer).await.unwrap();
    assert_eq!(accepted.event, first);
    assert_eq!(&*accepted.module_id, "module-a");
    assert_eq!(accepted.generation_id.as_str(), "generation-1");
    link.ack(second.clone(), "generation-1", CauseUnspecified)
        .await;
    link.ack(first, "generation-1", CauseUnspecified).await;
    link.session.join().await.unwrap();
    assert_eq!(recv(&mut consumer).await.unwrap().event, second);
    assert!(recv(&mut consumer).await.is_none());
}

#[tokio::test]
async fn rejects_permission_schema_and_unverified_digest() {
    use CauseCategory::*;
    let mut link = Link::open(limits(), "module-a", &["lookup", "not-advertised"]).await;
    let mut consumer = link.session.take_source_events().unwrap();
    link.ready("generation-1").await;
    for operation in ["not-allowed", "not-advertised"] {
        let mut denied = event("one");
        denied.operation_id = operation.into();
        link.ack(denied, "generation-1", PermissionDenied).await;
    }
    link.ack(
        source_event("one", br#"{"name":42}"#),
        "generation-1",
        ProtocolError,
    )
    .await;
    let mut wrong_schema = event("one");
    wrong_schema.payload.as_mut().unwrap().schema_id = "unadmitted".into();
    link.ack(wrong_schema, "generation-1", ProtocolError).await;
    link.ack(event("one"), "generation-1", CauseUnspecified)
        .await;
    let mut forged = event("one");
    forged.payload.as_mut().unwrap().utf8_json = br#"{"name":"modified"}"#.to_vec();
    link.ack(forged, "generation-1", ProtocolError).await;
    let mut unsupported = event("two");
    unsupported.delivery_profile = "durable-accepted-1".into();
    link.ack(unsupported, "generation-1", Unsupported).await;
    link.session.join().await.unwrap();
    assert_eq!(recv(&mut consumer).await.unwrap().event, event("one"));
    assert!(recv(&mut consumer).await.is_none());

    let mut link = Link::open(limits(), "some-other-module", &["lookup"]).await;
    let mut consumer = link.session.take_source_events().unwrap();
    link.ready("generation-1").await;
    link.ack(event("one"), "generation-1", PermissionDenied)
        .await;
    link.session.join().await.unwrap();
    assert!(recv(&mut consumer).await.is_none());
}

#[tokio::test]
async fn queue_bytes_release_on_receive_and_consumer_close() {
    use CauseCategory::*;
    let size = server_frame(Body::SourceEvent(event("one")), "source").encoded_len();
    let mut link = Link::open(
        SourceEventLimits {
            queue_count: 3,
            queue_bytes: size,
            ..limits()
        },
        "module-a",
        &["lookup"],
    )
    .await;
    let mut consumer = link.session.take_source_events().unwrap();
    link.ready("generation-1").await;
    link.ack(event("one"), "generation-1", CauseUnspecified)
        .await;
    link.ack(event("two"), "generation-1", ResourceExhausted)
        .await;
    assert_eq!(recv(&mut consumer).await.unwrap().event, event("one"));
    link.ack(event("two"), "generation-1", CauseUnspecified)
        .await;
    drop(consumer);
    link.ack(event("two"), "generation-1", CauseUnspecified)
        .await;
    link.ack(event("new"), "generation-1", Unavailable).await;
    link.session.join().await.unwrap();
}

#[tokio::test]
async fn dedup_count_and_bytes_preserve_existing_acceptance() {
    use CauseCategory::*;
    for bounded in [
        SourceEventLimits {
            dedup_count: 1,
            ..limits()
        },
        SourceEventLimits {
            // Retention accounts for fixed map/Arc/String bookkeeping too.
            dedup_bytes: "onelookup".len() + 32 + 64,
            ..limits()
        },
    ] {
        let mut link = Link::open(bounded, "module-a", &["lookup"]).await;
        let mut consumer = link.session.take_source_events().unwrap();
        link.ready("generation-1").await;
        link.ack(event("one"), "generation-1", CauseUnspecified)
            .await;
        assert_eq!(recv(&mut consumer).await.unwrap().event, event("one"));
        link.ack(event("two"), "generation-1", ResourceExhausted)
            .await;
        link.ack(event("one"), "generation-1", CauseUnspecified)
            .await;
        link.session.join().await.unwrap();
        assert!(recv(&mut consumer).await.is_none());
    }

    let mut link = Link::open(
        SourceEventLimits {
            dedup_bytes: "onelookup".len() + 32 + 63,
            ..limits()
        },
        "module-a",
        &["lookup"],
    )
    .await;
    let mut consumer = link.session.take_source_events().unwrap();
    link.ready("generation-1").await;
    link.ack(event("one"), "generation-1", ResourceExhausted)
        .await;
    link.session.join().await.unwrap();
    assert!(recv(&mut consumer).await.is_none());
}

#[tokio::test]
async fn expiry_releases_retention_and_allows_readmission() {
    use CauseCategory::*;
    let mut link = Link::open(
        SourceEventLimits {
            dedup_count: 1,
            dedup_retention: Duration::from_millis(10),
            ..limits()
        },
        "module-a",
        &["lookup"],
    )
    .await;
    let mut consumer = link.session.take_source_events().unwrap();
    link.ready("generation-1").await;
    link.ack(event("one"), "generation-1", CauseUnspecified)
        .await;
    assert_eq!(recv(&mut consumer).await.unwrap().event, event("one"));
    tokio::time::sleep(Duration::from_millis(30)).await;
    let changed = source_event("one", br#"{"name":"after expiry"}"#);
    link.ack(changed.clone(), "generation-1", CauseUnspecified)
        .await;
    assert_eq!(recv(&mut consumer).await.unwrap().event, changed);
    link.session.join().await.unwrap();
}

#[tokio::test]
async fn wrong_generation_is_fatal_and_new_connection_has_no_retention() {
    let mut link = Link::open(limits(), "module-a", &["lookup"]).await;
    let mut consumer = link.session.take_source_events().unwrap();
    link.ready("generation-1").await;
    link.ack(
        event("one"),
        "generation-1",
        CauseCategory::CauseUnspecified,
    )
    .await;
    let mut wrong = server_frame(Body::SourceEvent(event("two")), "source");
    wrong.connection_generation.as_mut().unwrap().value = "generation-2".into();
    link.responses.send(Ok(wrong)).await.unwrap();
    assert!(matches!(
        tokio::time::timeout(TIMEOUT, link.session.events.recv())
            .await
            .unwrap(),
        Some(SessionEvent::Failure(TransportFailure::MalformedFrame))
    ));
    assert!(matches!(
        link.session.join().await,
        Err(TransportError::Runtime(RuntimeFrameError::Admission(
            router_core::ConnectAdmissionError::FrameGenerationMismatch
        )))
    ));
    assert_eq!(recv(&mut consumer).await.unwrap().event, event("one"));
    assert!(recv(&mut consumer).await.is_none());
    assert!(link.requests.try_recv().is_err());

    let mut new_link = Link::open(limits(), "module-a", &["lookup"]).await;
    let mut consumer = new_link.session.take_source_events().unwrap();
    new_link.ready("generation-2").await;
    new_link
        .ack(
            event("one"),
            "generation-2",
            CauseCategory::CauseUnspecified,
        )
        .await;
    assert_eq!(
        recv(&mut consumer).await.unwrap().generation_id.as_str(),
        "generation-2"
    );
    new_link.session.join().await.unwrap();
}

#[tokio::test]
async fn before_ready_never_admits() {
    let mut link = Link::open(limits(), "module-a", &["lookup"]).await;
    let mut consumer = link.session.take_source_events().unwrap();
    link.responses
        .send(Ok(server_frame(Body::SourceEvent(event("one")), "early")))
        .await
        .unwrap();
    assert!(matches!(
        tokio::time::timeout(TIMEOUT, link.session.events.recv())
            .await
            .unwrap(),
        Some(SessionEvent::Failure(TransportFailure::MalformedFrame))
    ));
    assert!(link.session.join().await.is_err());
    assert!(recv(&mut consumer).await.is_none());
    assert!(link.requests.try_recv().is_err());
}
