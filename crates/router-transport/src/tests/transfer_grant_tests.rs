use super::*;
use crate::transfer_grants::{GrantError, TRANSFER_RESULT_PROFILE};
use router_core::{RouterInstanceId, RuntimeId};
use router_transfer::{TransferConfig, TransferError};
use std::sync::Arc;
use std::time::Duration;

mod result_rpc_tests;

const REJECTED: GrantError = GrantError::Connect(TransportError::AdmissionRejected);

fn ready_profile() -> wire::ExtensionProfile {
    wire::ExtensionProfile {
        id: crate::transfer_grants::TRANSFER_GRANT_READY_PROFILE.into(),
        ..profile(0)
    }
}

async fn within<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .unwrap()
}

fn profile(minor: u32) -> wire::ExtensionProfile {
    wire::ExtensionProfile {
        id: TRANSFER_RESULT_PROFILE.into(),
        major: 1,
        minor,
        required: false,
    }
}

fn account(max_active: usize) -> Arc<TransferGrants> {
    Arc::new(
        TransferGrants::new(
            RouterInstanceId::new("router-a").unwrap(),
            TransferConfig::default(),
            max_active,
        )
        .unwrap(),
    )
}

struct Link {
    session: ConnectSession,
    requests: mpsc::UnboundedReceiver<ClientFrame>,
    responses: mpsc::Sender<Result<ServerFrame, Status>>,
}

impl Link {
    async fn open(
        account: &Arc<TransferGrants>,
        offered: bool,
        supported: bool,
        limits: TransportLimits,
    ) -> Self {
        let (client, requests, responses) = within(in_process_client()).await;
        Self::open_client(
            account, offered, supported, limits, client, requests, responses, None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn open_client(
        account: &Arc<TransferGrants>,
        offered: bool,
        supported: bool,
        limits: TransportLimits,
        client: ModuleLinkClient<Channel>,
        requests: mpsc::UnboundedReceiver<ClientFrame>,
        responses: mpsc::Sender<Result<ServerFrame, Status>>,
        authorization: Option<&'static str>,
    ) -> Self {
        let mut handshake = test_handshake();
        if offered {
            handshake.extensions.push(profile(0));
            handshake.extensions.push(ready_profile());
        }
        let runtime = ConnectRuntime::new(router_core::ConnectAdmission::new(
            router_core::ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 1,
            },
            router_core::DescriptorPolicy {
                configured_module_id: "module-a".into(),
                allowed_capabilities: ["lookup".into()].into_iter().collect(),
                required_capabilities: Default::default(),
                supported_extensions: supported
                    .then(|| [profile(0), ready_profile()].map(|p| (p.id, (1, 0))))
                    .into_iter()
                    .flatten()
                    .collect(),
                required_extensions: Default::default(),
            },
            router_json_schema::Limits::default(),
        ));
        let transport = ConnectTransport::new(limits)
            .unwrap()
            .with_transfer_grants(account.clone());
        let session = match authorization {
            Some(authorization) => transport.open_authenticated(
                client,
                authorization.parse().unwrap(),
                handshake,
                "generation-1",
                runtime,
            ),
            None => transport.open(client, handshake, "generation-1", runtime),
        };
        let mut link = Self {
            session,
            requests,
            responses,
        };
        assert!(matches!(
            link.request().await.body,
            Some(ClientBody::Handshake(_))
        ));
        link
    }

    async fn ready(
        &mut self,
        selected: Vec<wire::ExtensionProfile>,
        advertised: bool,
        media: bool,
    ) {
        let mut ack = ready_ack();
        let advertise_ready = selected.contains(&ready_profile());
        ack.selected_extensions = selected;
        let descriptor = ack.descriptor.as_mut().unwrap();
        if advertised {
            descriptor.extensions.push(profile(0));
            if advertise_ready {
                descriptor.extensions.push(ready_profile());
            }
        }
        if media {
            descriptor.operations[0].media.push(wire::MediaCapability {
                media_kind: "binary".into(),
                media_types: vec!["application/octet-stream".into()],
                encodings: vec!["identity".into()],
                supports_transfer: true,
                extension_profile: TRANSFER_RESULT_PROFILE.into(),
                ..Default::default()
            });
        }
        self.respond(server_frame(
            wire::server_frame::Body::HandshakeAck(ack),
            "ack",
        ))
        .await;
        self.respond(ready_frames().into_iter().next().unwrap())
            .await;
        for ready in [false, true] {
            assert!(matches!(within(self.session.events.recv()).await,
                Some(SessionEvent::Runtime(update)) if *update == ConnectRuntimeUpdate::HandshakeProgress { ready }));
        }
    }

    async fn respond(&self, frame: ServerFrame) {
        within(self.responses.send(Ok(frame))).await.unwrap();
    }

    async fn request(&mut self) -> ClientFrame {
        within(self.requests.recv()).await.unwrap()
    }

    async fn dispatch(&mut self, id: &str, runtime: Option<&str>) -> InvocationId {
        let mut invocation = test_invocation(id);
        invocation.invocation.causal = runtime.map(|runtime| wire::CausalContext {
            runtime_id: Some(Id {
                value: runtime.into(),
            }),
            ..Default::default()
        });
        within(
            self.session
                .sender
                .send(Command::Invoke(Box::new(invocation))),
        )
        .await
        .unwrap();
        assert!(matches!(
            self.request().await.body,
            Some(ClientBody::Invocation(_))
        ));
        InvocationId::new(id).unwrap()
    }

    async fn grant(
        &self,
        id: &InvocationId,
        bytes: u64,
    ) -> Result<router_core::TransferId, GrantError> {
        within(self.session.grant_transfer_result(id, bytes)).await
    }

    async fn expect_grant(
        &mut self,
        id: &InvocationId,
        transfer: &router_core::TransferId,
        bytes: u64,
    ) {
        let frame = self.request().await;
        assert_eq!(frame.connection_generation.unwrap().value, "generation-1");
        let Some(ClientBody::TransferGrant(grant)) = frame.body else {
            panic!("expected grant")
        };
        assert_eq!(grant.invocation_id.unwrap().value, id.as_str());
        assert_eq!(grant.transfer_id.unwrap().value, transfer.as_str());
        assert_eq!(grant.runtime_id.unwrap().value, "runtime");
        assert_eq!(grant.max_bytes, bytes);
        assert!((1..=5000).contains(&grant.remaining_ttl_ms));
    }
}

#[tokio::test]
async fn requires_offer_exact_selection_and_policy_admitted_descriptor() {
    for (offered, supported, selected, advertised) in [
        (false, true, vec![profile(0)], true),
        (true, true, vec![], true),
        (true, true, vec![profile(1)], true),
        (true, true, vec![profile(0), profile(0)], true),
        (true, false, vec![profile(0)], true),
        (true, true, vec![profile(0)], false),
    ] {
        let mut link =
            Link::open(&account(1), offered, supported, TransportLimits::default()).await;
        link.ready(selected, advertised, true).await;
        assert_eq!(
            link.session.bind_verified_transfer_peer().await,
            Err(TransportError::AdmissionRejected)
        );
        let id = link.dispatch("call", Some("runtime")).await;
        assert_eq!(link.grant(&id, 1).await, Err(REJECTED));
    }
}

#[tokio::test]
async fn awaiting_ack_is_scoped_and_uses_the_original_deadline() {
    let account = account(2);
    let mut first = Link::open(&account, true, true, TransportLimits::default()).await;
    let mut second = Link::open(&account, true, true, TransportLimits::default()).await;
    for link in [&mut first, &mut second] {
        link.ready(vec![profile(0), ready_profile()], true, true)
            .await;
        link.session.bind_verified_transfer_peer().await.unwrap();
        link.dispatch("call", Some("runtime")).await;
    }
    let inv = InvocationId::new("call").unwrap();
    let id = first.grant(&inv, 4).await.unwrap();
    first.expect_grant(&inv, &id, 4).await;
    let metadata = router_transfer::admission::OpenMetadata {
        declared_length: 4,
        declared_digest: router_transfer::DigestSpec::sha256(b"abcd"),
        media_type: "application/octet-stream".into(),
        chunk_limit: 2,
    };
    let owner = RouterInstanceId::new("router-a").unwrap();
    let runtime = RuntimeId::new("runtime").unwrap();
    let mut receive = std::pin::pin!(
        first
            .session
            .receive_transfer_result(&owner, &runtime, &inv, &id, metadata,)
    );
    assert!(futures_util::poll!(&mut receive).is_pending());
    second
        .respond(server_frame(
            wire::server_frame::Body::TransferGrantReady(wire::TransferGrantReady {
                transfer_id: Some(Id {
                    value: id.to_string(),
                }),
                runtime_id: Some(Id {
                    value: runtime.to_string(),
                }),
                invocation_id: Some(Id {
                    value: inv.to_string(),
                }),
            }),
            "wrong-session-ack",
        ))
        .await;
    // A subsequent valid Connect message fences processing on the other stream.
    second
        .respond(server_frame(
            wire::server_frame::Body::Heartbeat(wire::Heartbeat::default()),
            "fence",
        ))
        .await;
    assert!(matches!(
        within(second.session.events.recv()).await,
        Some(SessionEvent::Runtime(_))
    ));
    assert!(futures_util::poll!(&mut receive).is_pending());
    // Complete the real Connect I/O before freezing Tokio's clock. Otherwise
    // it can auto-advance a fixture timeout while the socket is still pending.
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(5)).await;
    assert!(matches!(
        receive.await,
        Err(crate::transfer_grants::TransferResultError::Grant(
            GrantError::Admission(TransferError::Expired | TransferError::UnknownTransfer,)
        ))
    ));
}

#[tokio::test]
async fn grant_is_bound_to_attested_live_connect_and_active_runtime() {
    let account = account(1);
    let mut first = Link::open(&account, true, true, TransportLimits::default()).await;
    assert_eq!(
        first.session.bind_verified_transfer_peer().await,
        Err(TransportError::NotReady)
    );
    first.ready(vec![profile(0)], true, true).await;
    let id = first.dispatch("call", Some("runtime")).await;
    assert_eq!(first.grant(&id, 8).await, Err(REJECTED));
    first.session.bind_verified_transfer_peer().await.unwrap();
    let missing_runtime = first.dispatch("missing-runtime", None).await;
    assert_eq!(first.grant(&missing_runtime, 8).await, Err(REJECTED));
    let transfer = first.grant(&id, 8).await.unwrap();
    first.expect_grant(&id, &transfer, 8).await;

    // Same endpoint role, wire generation, nonce, and invocation IDs on a new Connect.
    let mut second = Link::open(&account, true, true, TransportLimits::default()).await;
    second.ready(vec![profile(0)], true, true).await;
    let reused_id = second.dispatch("call", Some("runtime")).await;
    assert_eq!(second.grant(&reused_id, 8).await, Err(REJECTED));
    second.session.bind_verified_transfer_peer().await.unwrap();
    assert_eq!(
        second.grant(&reused_id, 8).await,
        Err(GrantError::Admission(TransferError::QuotaExceeded))
    );
    first.session.request_close();
    assert_eq!(
        first.grant(&id, 8).await,
        Err(GrantError::Connect(TransportError::QueueClosed))
    );
    let new_transfer = second.grant(&reused_id, 8).await.unwrap();
    assert_ne!(new_transfer, transfer);
    second.expect_grant(&reused_id, &new_transfer, 8).await;
    second
        .session
        .revoke_transfer_runtime(&RuntimeId::new("runtime").unwrap())
        .await;
    assert_eq!(second.grant(&reused_id, 8).await, Err(REJECTED));
    let other = second.dispatch("other", Some("runtime-2")).await;
    second.grant(&other, 8).await.unwrap();
}

#[tokio::test]
async fn requires_the_dispatch_operations_transfer_media_capability() {
    let mut link = Link::open(&account(1), true, true, TransportLimits::default()).await;
    link.ready(vec![profile(0)], true, false).await;
    link.session.bind_verified_transfer_peer().await.unwrap();
    let id = link.dispatch("call", Some("runtime")).await;
    assert_eq!(link.grant(&id, 8).await, Err(REJECTED));
}

#[tokio::test]
async fn queue_full_rolls_back_and_terminal_drops_queued_grant() {
    let mut link = Link::open(
        &account(2),
        true,
        true,
        TransportLimits {
            outbound_frames: 2,
            ..TransportLimits::default()
        },
    )
    .await;
    link.ready(vec![profile(0)], true, true).await;
    link.session.bind_verified_transfer_peer().await.unwrap();
    let id = link.dispatch("call", Some("runtime")).await;
    let gate = Arc::new(Semaphore::new(0));
    *link.session.sender.writer_gate.lock().await = Some(gate.clone());
    link.grant(&id, 8).await.unwrap();
    within(link.session.sender.writer_gate_started.notified()).await;
    for _ in 0..2 {
        assert_eq!(
            link.grant(&id, 8).await,
            Err(GrantError::Connect(TransportError::QueueFull))
        );
    }
    link.respond(server_frame(
        wire::server_frame::Body::Terminal(wire::Terminal {
            invocation_id: Some(Id {
                value: id.to_string(),
            }),
            outcome: Some(wire::TerminalOutcome {
                outcome: wire::OutcomeKind::Succeeded as i32,
                execution: wire::ExecutionKnowledge::Completed as i32,
                ..Default::default()
            }),
        }),
        "terminal",
    ))
    .await;
    assert!(matches!(within(link.session.events.recv()).await,
        Some(SessionEvent::Runtime(update)) if matches!(*update, ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::Terminal { .. }))));
    assert_eq!(link.grant(&id, 8).await, Err(REJECTED));
    gate.add_permits(2);
    within(link.session.sender.send(Command::Shutdown {
        reason: "barrier".into(),
        grace_ms: 0,
    }))
    .await
    .unwrap();
    assert!(matches!(
        link.request().await.body,
        Some(ClientBody::Shutdown(_))
    ));
}

#[tokio::test]
async fn expiry_drops_queued_grant_and_reclaims_capacity() {
    let mut link = Link::open(&account(1), true, true, TransportLimits::default()).await;
    link.ready(vec![profile(0)], true, true).await;
    link.session.bind_verified_transfer_peer().await.unwrap();
    let id = link.dispatch("call", Some("runtime")).await;
    let gate = Arc::new(Semaphore::new(0));
    *link.session.sender.writer_gate.lock().await = Some(gate.clone());
    let expired = link.grant(&id, 8).await.unwrap();
    within(link.session.sender.writer_gate_started.notified()).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(5)).await;
    let fresh = link.grant(&id, 8).await.unwrap();
    assert_ne!(expired, fresh);
    tokio::time::resume();
    gate.add_permits(2);
    link.expect_grant(&id, &fresh, 8).await;
}

#[tokio::test]
async fn cancel_intent_and_disconnect_release_shared_quota() {
    let account = account(1);
    let mut first = Link::open(&account, true, true, TransportLimits::default()).await;
    first.ready(vec![profile(0)], true, true).await;
    first.session.bind_verified_transfer_peer().await.unwrap();
    let id = first.dispatch("call", Some("runtime")).await;
    let transfer = first.grant(&id, 8).await.unwrap();
    first.expect_grant(&id, &transfer, 8).await;
    within(first.session.sender.send(Command::Cancel {
        invocation_id: id.clone(),
        reason: "test".into(),
    }))
    .await
    .unwrap();
    assert!(matches!(
        first.request().await.body,
        Some(ClientBody::Cancel(_))
    ));
    assert_eq!(first.grant(&id, 8).await, Err(REJECTED));

    let id = first.dispatch("other-call", Some("runtime")).await;
    let transfer = first.grant(&id, 8).await.unwrap();
    first.expect_grant(&id, &transfer, 8).await;
    within(
        first
            .responses
            .send(Err(Status::unavailable("test disconnect"))),
    )
    .await
    .unwrap();
    loop {
        if matches!(
            within(first.session.events.recv()).await.unwrap(),
            SessionEvent::Failure(_)
        ) {
            break;
        }
    }
    assert_eq!(
        first.grant(&id, 8).await,
        Err(GrantError::Connect(TransportError::QueueClosed))
    );

    let mut second = Link::open(&account, true, true, TransportLimits::default()).await;
    second.ready(vec![profile(0)], true, true).await;
    second.session.bind_verified_transfer_peer().await.unwrap();
    let id = second.dispatch("replacement", Some("runtime")).await;
    second.grant(&id, 8).await.unwrap();
}
