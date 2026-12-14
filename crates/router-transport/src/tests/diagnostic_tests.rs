use std::sync::Arc;
use std::time::Duration;

use router_core::{DiagnosticOverflowPolicy, DiagnosticSnapshot};

use super::*;

fn sink(capacity: usize, policy: DiagnosticOverflowPolicy) -> Arc<DiagnosticSink> {
    Arc::new(DiagnosticSink::new(capacity, policy, 100.try_into().unwrap()).unwrap())
}

fn assert_safe_output(snapshot: &DiagnosticSnapshot) {
    for event in &snapshot.events {
        let json = serde_json::to_string(&event.safe_projection()).unwrap();
        for output in [json, event.to_string(), format!("{event:?}")] {
            assert!(!output.contains("canary"), "{output}");
        }
    }
}

#[tokio::test]
async fn authenticated_session_reports_admission_frame_rejection_and_close_without_secrets() {
    tokio::time::timeout(Duration::from_secs(10), async {
        // The module verifies that the authorization canary actually crossed the wire.
        let (client, mut requests, responses) =
            in_process_client_with_bearer(Some("auth-canary")).await;
        let sink = sink(8, DiagnosticOverflowPolicy::DropOldest);
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .with_diagnostics(sink.clone())
            .open_authenticated(
                client,
                "Bearer auth-canary".parse().unwrap(),
                test_handshake(),
                "unvalidated-generation-canary",
                test_runtime_pending(),
            );
        assert!(matches!(
            requests.recv().await.unwrap().body,
            Some(ClientBody::Handshake(_))
        ));
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        for frame in ready_frames() {
            responses.send(Ok(frame)).await.unwrap();
        }
        for ready in [false, true] {
            let Some(SessionEvent::Runtime(update)) = session.events.recv().await else {
                panic!("expected handshake progress");
            };
            assert_eq!(*update, ConnectRuntimeUpdate::HandshakeProgress { ready });
        }
        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation(
                "tracked-invocation",
            ))))
            .await
            .unwrap();
        assert!(matches!(
            requests.recv().await.unwrap().body,
            Some(ClientBody::Invocation(_))
        ));
        for message_id in ["first-accepted", "duplicate-accepted"] {
            responses
                .send(Ok(server_frame(
                    wire::server_frame::Body::Accepted(wire::Accepted {
                        invocation_id: Some(Id {
                            value: "tracked-invocation".into(),
                        }),
                    }),
                    message_id,
                )))
                .await
                .unwrap();
        }
        // Runtime exposes an unknown ID to the application, but it must not reach diagnostics.
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Accepted(wire::Accepted {
                    invocation_id: Some(Id {
                        value: "unknown-id-canary".into(),
                    }),
                }),
                "accepted",
            )))
            .await
            .unwrap();
        // Invalid invocation ID makes Core reject this frame before using any of its payload.
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::OperationEvent(wire::OperationEvent {
                    payload: Some(wire::JsonPayload {
                        utf8_json: br#""payload-canary""#.to_vec(),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                "invalid",
            )))
            .await
            .unwrap();
        loop {
            match session.events.recv().await {
                Some(SessionEvent::Runtime(_)) => {}
                Some(SessionEvent::Failure(TransportFailure::MalformedFrame)) => break,
                other => panic!("expected malformed frame failure, got {other:?}"),
            }
        }
        assert_eq!(
            session.join().await,
            Err(TransportError::Runtime(
                RuntimeFrameError::InvalidInvocationId
            ))
        );

        let snapshot = sink.drain().unwrap();
        assert_eq!(
            snapshot
                .events
                .iter()
                .map(|event| event.kind())
                .collect::<Vec<_>>(),
            [
                DiagnosticKind::GenerationAdmitted,
                DiagnosticKind::GenerationReady,
                DiagnosticKind::DuplicateInvocation,
                DiagnosticKind::UnknownInvocation,
                DiagnosticKind::InvalidFrame,
                DiagnosticKind::ConnectClosed,
            ]
        );
        let connection_id = snapshot.events[0].safe_projection().connection_id.unwrap();
        for event in &snapshot.events {
            let projection = event.safe_projection();
            assert_eq!(projection.connection_id, Some(connection_id));
            assert_eq!(projection.generation_id.unwrap().as_str(), "generation-1");
            assert_eq!(
                projection.invocation_id.map(InvocationId::as_str),
                (event.kind() == DiagnosticKind::DuplicateInvocation)
                    .then_some("tracked-invocation")
            );
        }
        assert_safe_output(&snapshot);
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn pre_ready_rejection_and_overflow_do_not_change_connect_result() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let all = sink(4, DiagnosticOverflowPolicy::DropOldest);
        let drop_oldest = sink(1, DiagnosticOverflowPolicy::DropOldest);
        let reject_newest = sink(1, DiagnosticOverflowPolicy::RejectNewest);
        for diagnostics in [
            None,
            Some(&all),
            Some(&all),
            Some(&drop_oldest),
            Some(&reject_newest),
        ] {
            let transport = ConnectTransport::new(TransportLimits::default()).unwrap();
            let transport = match diagnostics {
                Some(sink) => transport.with_diagnostics(sink.clone()),
                None => transport,
            };
            let (client, mut requests, responses) = in_process_client().await;
            let mut session = transport.open(
                client,
                test_handshake(),
                "unvalidated-generation-canary",
                test_runtime_pending(),
            );
            requests.recv().await.unwrap();
            responses
                .send(Err(Status::with_details(
                    tonic::Code::PermissionDenied,
                    "peer-status-canary",
                    (&b"peer-details-canary"[..]).into(),
                )))
                .await
                .unwrap();
            assert!(matches!(
                session.events.recv().await,
                Some(SessionEvent::Failure(TransportFailure::Grpc(
                    GrpcFailure::PermissionDenied
                )))
            ));
            assert_eq!(
                session.join().await,
                Err(TransportError::GrpcStatus(GrpcFailure::PermissionDenied))
            );
        }

        let snapshot = all.snapshot().unwrap();
        let [rejected, closed, next_rejected, next_closed] = snapshot.events.as_slice() else {
            unreachable!()
        };
        assert_eq!(rejected.kind(), DiagnosticKind::ConnectRejected);
        assert_eq!(closed.kind(), DiagnosticKind::ConnectClosed);
        assert!(rejected.generation_id().is_none() && closed.generation_id().is_none());
        assert!(rejected.safe_projection().connection_id.is_some());
        assert_eq!(
            rejected.safe_projection().connection_id,
            closed.safe_projection().connection_id
        );
        assert_ne!(
            rejected.safe_projection().connection_id,
            next_rejected.safe_projection().connection_id
        );
        assert_eq!(
            next_rejected.safe_projection().connection_id,
            next_closed.safe_projection().connection_id
        );
        assert_safe_output(&snapshot);

        let evicted = drop_oldest.snapshot().unwrap();
        assert_eq!(evicted.events.len(), 1);
        assert_eq!(evicted.events[0].kind(), DiagnosticKind::ConnectClosed);
        assert_eq!(evicted.counters.accepted, 2);
        assert_eq!(evicted.counters.evicted, 1);
        let preserved = reject_newest.snapshot().unwrap();
        assert_eq!(preserved.events.len(), 1);
        assert_eq!(preserved.events[0].kind(), DiagnosticKind::ConnectRejected);
        assert_eq!(preserved.counters.accepted, 1);
        assert_eq!(preserved.counters.rejected, 1);
    })
    .await
    .unwrap();
}
