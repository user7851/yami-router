use std::collections::HashMap;
use std::sync::Mutex;

use router_transfer::{DigestSpec, Receipt, admission::OpenMetadata};
use tokio::sync::{oneshot, watch};
use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
use tonic::Response;
use wire::{TransferFrame, transfer_frame::Body};

use super::*;
use crate::transfer_grants::TransferResultError;

const AUTHORIZATION: &str = "Bearer fixture-router";
const DATA: &[u8] = b"abcd";

#[derive(Clone, Copy)]
enum Plan {
    Complete,
    Partial,
    Length,
    Digest,
    DuplicateFrame,
    WrongScope,
    ReceiptFailure,
}

struct Entry {
    owner: u64,
    principal: &'static str,
    grant: wire::TransferGrant,
    deadline: tokio::time::Instant,
    script: Script,
    closed: watch::Receiver<bool>,
}

type Grants = Arc<Mutex<HashMap<String, Entry>>>;

struct LiveConnect {
    owner: u64,
    grants: Grants,
    closed: watch::Sender<bool>,
}

impl Drop for LiveConnect {
    fn drop(&mut self) {
        let mut grants = self.grants.lock().unwrap();
        grants.retain(|_, entry| entry.owner != self.owner);
        self.closed.send_replace(true);
    }
}

struct Script {
    plan: Plan,
    opened: oneshot::Sender<TransferFrame>,
    start: oneshot::Receiver<()>,
    receipt: oneshot::Sender<TransferFrame>,
    end: oneshot::Receiver<()>,
}

struct Barriers {
    opened: oneshot::Receiver<TransferFrame>,
    start: oneshot::Sender<()>,
    receipt: oneshot::Receiver<TransferFrame>,
    end: oneshot::Sender<()>,
}

fn script(plan: Plan) -> (Script, Barriers) {
    let (opened, opened_rx) = oneshot::channel();
    let (start, start_rx) = oneshot::channel();
    let (receipt, receipt_rx) = oneshot::channel();
    let (end, end_rx) = oneshot::channel();
    (
        Script {
            plan,
            opened,
            start: start_rx,
            receipt,
            end: end_rx,
        },
        Barriers {
            opened: opened_rx,
            start,
            receipt: receipt_rx,
            end,
        },
    )
}

struct Control {
    owner: u64,
    requests: mpsc::UnboundedSender<ClientFrame>,
    responses: mpsc::Receiver<Result<ServerFrame, Status>>,
    scripts: mpsc::Receiver<Script>,
    closed: watch::Sender<bool>,
}

struct Fixture {
    client: ModuleLinkClient<Channel>,
    controls: mpsc::Sender<Control>,
    next_owner: u64,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

struct Module {
    controls: tokio::sync::Mutex<mpsc::Receiver<Control>>,
    grants: Grants,
}

fn authenticate<T>(request: &Request<T>) -> Result<&'static str, Status> {
    if request
        .metadata()
        .get("authorization")
        .is_some_and(|value| value == AUTHORIZATION)
    {
        Ok("fixture-router")
    } else {
        Err(Status::unauthenticated("fixture authentication failed"))
    }
}

#[tonic::async_trait]
impl wire::module_link_server::ModuleLink for Module {
    type ConnectStream = std::pin::Pin<Box<dyn Stream<Item = Result<ServerFrame, Status>> + Send>>;
    type TransferStream = ReceiverStream<Result<TransferFrame, Status>>;

    async fn connect(
        &self,
        request: Request<tonic::Streaming<ClientFrame>>,
    ) -> Result<Response<Self::ConnectStream>, Status> {
        let principal = authenticate(&request)?;
        let control = self.controls.lock().await.recv().await.unwrap();
        let stream = futures_util::stream::unfold(
            (
                request.into_inner(),
                control,
                LiveConnect {
                    owner: 0,
                    grants: self.grants.clone(),
                    closed: watch::channel(false).0,
                },
            ),
            move |(mut input, mut control, mut live)| async move {
                live.owner = control.owner;
                live.closed = control.closed.clone();
                loop {
                    tokio::select! {
                        response = control.responses.recv() => return Some((response?, (input, control, live))),
                        frame = input.message() => {
                            let frame = frame.ok()??;
                            if let Some(ClientBody::TransferGrant(grant)) = &frame.body {
                                let id = grant.transfer_id.as_ref().unwrap().value.clone();
                                let script = control.scripts.try_recv().expect("script installed before grant");
                                live.grants.lock().unwrap().insert(id, Entry {
                                    owner: control.owner, principal, grant: grant.clone(), script,
                                    closed: control.closed.subscribe(),
                                    deadline: tokio::time::Instant::now() + Duration::from_millis(grant.remaining_ttl_ms.into()),
                                });
                            }
                            control.requests.send(frame).ok()?;
                        }
                    }
                }
            },
        );
        Ok(Response::new(Box::pin(stream)))
    }

    async fn transfer(
        &self,
        request: Request<tonic::Streaming<TransferFrame>>,
    ) -> Result<Response<Self::TransferStream>, Status> {
        let principal = authenticate(&request)?;
        let mut input = request.into_inner();
        let open = input
            .message()
            .await?
            .ok_or_else(|| Status::invalid_argument("missing Open"))?;
        let id = open
            .transfer_id
            .as_ref()
            .ok_or_else(|| Status::invalid_argument("missing ID"))?;
        let entry = {
            let mut grants = self.grants.lock().unwrap();
            let entry = grants
                .get(&id.value)
                .ok_or_else(|| Status::permission_denied("no live grant"))?;
            if entry.principal != principal
                || *entry.closed.borrow()
                || tokio::time::Instant::now() >= entry.deadline
                || entry.grant.runtime_id != open.runtime_id
                || entry.grant.invocation_id != open.related_invocation_id
                || !matches!(&open.body, Some(Body::Open(o)) if o.direction == "module-to-router" && o.declared_length <= entry.grant.max_bytes)
            {
                return Err(Status::permission_denied("grant scope mismatch"));
            }
            grants.remove(&id.value).unwrap()
        };
        let (tx, rx) = mpsc::channel(1);
        let mut closed = entry.closed;
        tokio::spawn(async move {
            tokio::select! {
                biased;
                _ = async { let _ = closed.wait_for(|closed| *closed).await; } => {
                    let _ = tx.send(Err(Status::cancelled("Connect revoked"))).await;
                }
                _ = tx.closed() => {},
                _ = write_result(entry.script, open, input, &tx) => {},
            }
        });
        Ok(Response::new(ReceiverStream::new(rx)))
    }

    async fn health(
        &self,
        _: Request<wire::HealthRequest>,
    ) -> Result<Response<wire::HealthResponse>, Status> {
        Err(Status::unimplemented("fixture Health"))
    }
}

async fn write_result(
    script: Script,
    open: TransferFrame,
    mut input: tonic::Streaming<TransferFrame>,
    tx: &mpsc::Sender<Result<TransferFrame, Status>>,
) {
    script.opened.send(open.clone()).unwrap();
    if script.start.await.is_err() {
        return;
    }
    let frame = |body, sequence| TransferFrame {
        body: Some(body),
        sequence,
        ..open.clone()
    };
    if matches!(script.plan, Plan::DuplicateFrame) {
        let _ = tx.send(Ok(open.clone())).await;
        return;
    }
    let mut first = frame(Body::Chunk(DATA[..2].to_vec()), 0);
    if matches!(script.plan, Plan::WrongScope) {
        first.related_invocation_id.as_mut().unwrap().value = "another-call".into();
    }
    if tx.send(Ok(first)).await.is_err() || matches!(script.plan, Plan::Partial | Plan::WrongScope)
    {
        return;
    }
    if tx
        .send(Ok(frame(Body::Chunk(DATA[2..].to_vec()), 1)))
        .await
        .is_err()
    {
        return;
    }
    let digest = DigestSpec::sha256(if matches!(script.plan, Plan::Digest) {
        b"wrong"
    } else {
        DATA
    });
    let finish = wire::TransferFinish {
        actual_length: if matches!(script.plan, Plan::Length) {
            3
        } else {
            DATA.len() as u64
        },
        actual_digest: Some(wire::Digest {
            algorithm: digest.algorithm,
            value: digest.value,
        }),
    };
    if tx.send(Ok(frame(Body::Finish(finish), 2))).await.is_err() {
        return;
    }
    if let Ok(Some(receipt)) = input.message().await {
        let _ = script.receipt.send(receipt);
        let _ = script.end.await;
        if matches!(script.plan, Plan::ReceiptFailure) {
            let _ = tx
                .send(Err(Status::unavailable("failed receipt exchange")))
                .await;
        }
    }
}

impl Fixture {
    async fn new() -> Self {
        let (controls, rx) = mpsc::channel(2);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let module = Module {
            controls: tokio::sync::Mutex::new(rx),
            grants: Default::default(),
        };
        let server = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(wire::module_link_server::ModuleLinkServer::new(module))
                .serve_with_incoming(TcpListenerStream::new(listener))
                .await
                .unwrap();
        });
        let channel = Channel::from_shared(format!("http://{address}"))
            .unwrap()
            .connect()
            .await
            .unwrap();
        Self {
            client: ModuleLinkClient::new(channel),
            controls,
            next_owner: 1,
            server,
        }
    }

    async fn connect(
        &mut self,
        account: &Arc<TransferGrants>,
    ) -> (Link, mpsc::Sender<Script>, watch::Receiver<bool>) {
        let (requests, requests_rx) = mpsc::unbounded_channel();
        let (responses, responses_rx) = mpsc::channel(2);
        let (scripts, scripts_rx) = mpsc::channel(2);
        let (closed, closed_rx) = watch::channel(false);
        self.controls
            .send(Control {
                owner: self.next_owner,
                requests,
                responses: responses_rx,
                scripts: scripts_rx,
                closed,
            })
            .await
            .unwrap();
        self.next_owner += 1;
        let mut link = Link::open_client(
            account,
            true,
            true,
            TransportLimits::default(),
            self.client.clone(),
            requests_rx,
            responses,
            Some(AUTHORIZATION),
        )
        .await;
        link.ready(vec![profile(0)], true, true).await;
        link.session.bind_verified_transfer_peer().await.unwrap();
        (link, scripts, closed_rx)
    }
}

async fn prepare(
    link: &mut Link,
    scripts: &mpsc::Sender<Script>,
    inv: &InvocationId,
    plan: Plan,
) -> (router_core::TransferId, Barriers) {
    let (script, barriers) = script(plan);
    scripts.send(script).await.ok().unwrap();
    let id = link.grant(inv, DATA.len() as u64).await.unwrap();
    link.expect_grant(inv, &id, DATA.len() as u64).await;
    (id, barriers)
}

async fn receive(
    session: &ConnectSession,
    inv: &InvocationId,
    id: &router_core::TransferId,
) -> Result<Receipt, TransferResultError> {
    session
        .receive_transfer_result(
            &RouterInstanceId::new("router-a").unwrap(),
            &RuntimeId::new("runtime").unwrap(),
            inv,
            id,
            OpenMetadata {
                declared_length: DATA.len() as u64,
                declared_digest: DigestSpec::sha256(DATA),
                media_type: "application/octet-stream".into(),
                chunk_limit: 2,
            },
        )
        .await
}

async fn read(
    session: &ConnectSession,
    owner: &str,
    runtime: &str,
    inv: &InvocationId,
    id: &router_core::TransferId,
) -> Result<Vec<u8>, TransferResultError> {
    let mut bytes = [0; 16];
    let count = session
        .read_transfer_result(
            &RouterInstanceId::new(owner).unwrap(),
            &RuntimeId::new(runtime).unwrap(),
            inv,
            id,
            0,
            &mut bytes,
        )
        .await?;
    Ok(bytes[..count].to_vec())
}

fn succeeded_frame(inv: &InvocationId) -> ServerFrame {
    server_frame(
        wire::server_frame::Body::Terminal(wire::Terminal {
            invocation_id: Some(Id {
                value: inv.to_string(),
            }),
            outcome: Some(wire::TerminalOutcome {
                outcome: wire::OutcomeKind::Succeeded as i32,
                execution: wire::ExecutionKnowledge::Completed as i32,
                ..Default::default()
            }),
        }),
        "terminal",
    )
}

async fn terminal_event(events: &mut ConnectReceiver) {
    assert!(matches!(within(events.recv()).await,
        Some(SessionEvent::Runtime(update)) if matches!(*update, ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::Terminal { .. }))));
}

fn admission_error(error: TransferError) -> TransferResultError {
    TransferResultError::Grant(GrantError::Admission(error))
}

#[tokio::test]
#[ignore = "requires independent Python gRPC Transfer peer"]
async fn python_grpc_transfer_peer() {
    let port: u16 = std::env::var("ROUTER_TRANSFER_PEER_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let client = ModuleLinkClient::new(
        tonic::transport::Endpoint::from_shared(format!("http://127.0.0.1:{port}"))
            .unwrap()
            .connect()
            .await
            .unwrap(),
    );
    let mut handshake = test_handshake();
    let companion = wire::ExtensionProfile {
        id: crate::transfer_grants::TRANSFER_GRANT_READY_PROFILE.into(),
        ..profile(0)
    };
    handshake.extensions = vec![profile(0), companion.clone()];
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
            supported_extensions: [profile(0).id, companion.id]
                .into_iter()
                .map(|id| (id, (1, 0)))
                .collect(),
            required_extensions: Default::default(),
        },
        router_json_schema::Limits::default(),
    ));
    let mut session = ConnectTransport::new(TransportLimits::default())
        .unwrap()
        .with_transfer_grants(account(2))
        .open_authenticated(
            client.clone(),
            AUTHORIZATION.parse().unwrap(),
            handshake,
            "generation-1",
            runtime,
        );
    for ready in [false, true] {
        assert!(matches!(within(session.events.recv()).await,
            Some(SessionEvent::Runtime(update)) if *update == ConnectRuntimeUpdate::HandshakeProgress { ready }));
    }
    session.bind_verified_transfer_peer().await.unwrap();
    let inv = InvocationId::new("call").unwrap();
    let mut invocation = test_invocation(inv.as_str());
    invocation.invocation.causal = Some(wire::CausalContext {
        runtime_id: Some(Id {
            value: "runtime".into(),
        }),
        ..Default::default()
    });
    session
        .sender
        .send(Command::Invoke(Box::new(invocation)))
        .await
        .unwrap();
    let id = session.grant_transfer_result(&inv, 4).await.unwrap();
    let mode = std::env::var("ROUTER_TRANSFER_PEER_MODE").unwrap();
    if mode == "early-reference" {
        let mut events = session.take_events();
        let (result, ()) = within(async {
            tokio::join!(receive(&session, &inv, &id), async {
                let Some(SessionEvent::Runtime(update)) = events.recv().await else {
                    panic!("expected invocation failure before Transfer trailers");
                };
                assert!(matches!(*update, ConnectRuntimeUpdate::Invocation(
                    router_core::InvocationUpdate::Terminal { outcome, .. }
                ) if outcome.cause == Some(router_core::CauseCategory::ProtocolError)));
            })
        })
        .await;
        assert!(result.is_err());
        assert!(
            read(&session, "router-a", "runtime", &inv, &id)
                .await
                .is_err()
        );
        assert!(receive(&session, &inv, &id).await.is_err());
        session.request_close();
        return;
    }
    let result = {
        let mut receiving = std::pin::pin!(receive(&session, &inv, &id));
        assert!(futures_util::poll!(&mut receiving).is_pending());
        within(receiving).await
    };
    if mode == "receipt-error" {
        assert_eq!(result, Err(TransferResultError::Rpc(tonic::Code::DataLoss)));
        assert!(
            read(&session, "router-a", "runtime", &inv, &id)
                .await
                .is_err()
        );
    } else {
        assert_eq!(result.unwrap().actual_length, DATA.len() as u64);
        let Some(SessionEvent::Runtime(update)) = within(session.events.recv()).await else {
            panic!("expected reference or invocation failure");
        };
        if mode == "wrong-reference" {
            assert!(matches!(*update, ConnectRuntimeUpdate::Invocation(
                router_core::InvocationUpdate::Terminal { outcome, .. }
            ) if outcome.cause == Some(router_core::CauseCategory::ProtocolError)));
            assert!(
                read(&session, "router-a", "runtime", &inv, &id)
                    .await
                    .is_err()
            );
        } else {
            let ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::OperationEvent {
                data,
                ..
            }) = *update
            else {
                panic!("reference was not delivered: {update:?}");
            };
            assert_eq!(data.len(), 1);
            let reference =
                router_core::TransferId::new(&data[0].transfer_id.as_ref().unwrap().value).unwrap();
            assert_eq!(reference, id);
            assert!(data[0].inline_data.is_empty());
            assert!(
                read(&session, "wrong-owner", "runtime", &inv, &reference)
                    .await
                    .is_err()
            );
            assert_eq!(
                read(&session, "router-a", "runtime", &inv, &reference)
                    .await
                    .unwrap(),
                DATA
            );
        }
    }
    assert!(receive(&session, &inv, &id).await.is_err());
    session.request_close();
}

async fn raw_open(client: &ModuleLinkClient<Channel>, open: TransferFrame) -> tonic::Code {
    let mut request = Request::new(tokio_stream::iter([open]));
    request
        .metadata_mut()
        .insert("authorization", AUTHORIZATION.parse().unwrap());
    client.clone().transfer(request).await.unwrap_err().code()
}

#[tokio::test]
async fn complete_checked_receipt_retains_exact_scope_through_success() {
    let account = account(2);
    let mut fixture = Fixture::new().await;
    let (mut link, scripts, _) = fixture.connect(&account).await;
    let (mut other, _, _) = fixture.connect(&account).await;
    let inv = link.dispatch("call", Some("runtime")).await;
    let wrong_inv = link.dispatch("another-call", Some("runtime")).await;
    other.dispatch("call", Some("runtime")).await;
    let (id, b) = prepare(&mut link, &scripts, &inv, Plan::Complete).await;
    let (pending, _) = prepare(&mut link, &scripts, &inv, Plan::Complete).await;
    let mut events = link.session.take_events();
    let response = link.responses.clone();
    let receive = receive(&link.session, &inv, &id);
    let control = async {
        let open = b.opened.await.unwrap();
        assert!(
            matches!(open.body, Some(Body::Open(ref o)) if o.chunk_limit == 2 && o.declared_length == 4)
        );
        assert_eq!(
            raw_open(&fixture.client, open.clone()).await,
            tonic::Code::PermissionDenied
        );
        assert_eq!(
            read(&link.session, "router-a", "runtime", &inv, &id).await,
            Err(admission_error(TransferError::NotFinished))
        );
        b.start.send(()).unwrap();
        let receipt = b.receipt.await.unwrap();
        assert!(
            matches!(receipt.body, Some(Body::Receipt(r)) if r.complete && r.failure == 0 && r.expires_unix_ms > 0)
        );
        assert_eq!(receipt.transfer_id, open.transfer_id);
        assert_eq!(receipt.runtime_id, open.runtime_id);
        assert_eq!(receipt.related_invocation_id, open.related_invocation_id);
        assert_eq!(
            read(&link.session, "router-a", "runtime", &inv, &id).await,
            Err(admission_error(TransferError::NotFinished))
        );
        response.send(Ok(succeeded_frame(&inv))).await.unwrap();
        terminal_event(&mut events).await;
        assert_eq!(link.grant(&inv, 1).await, Err(REJECTED));
        assert!(
            read(&link.session, "router-a", "runtime", &inv, &pending)
                .await
                .is_err()
        );
        let sender = &link.session.sender;
        let mut runtime = sender.runtime.lock().await;
        let runtime_id = RuntimeId::new("runtime").unwrap();
        assert_eq!(
            sender
                .retire_transfer_invocation(&mut runtime, &runtime_id, &inv)
                .unwrap()
                .outcome,
            router_core::OutcomeKind::Succeeded
        );
        assert!(runtime.invocation_lifecycle(&inv).is_none());
        drop(runtime);
        assert_eq!(
            read(&link.session, "router-a", "runtime", &inv, &id).await,
            Err(admission_error(TransferError::NotFinished))
        );
        b.end.send(()).unwrap();
    };
    let (result, ()) = within(async { tokio::join!(receive, control) }).await;
    assert_eq!(result.unwrap().actual_length, 4);
    assert_eq!(
        read(&link.session, "router-a", "runtime", &inv, &id)
            .await
            .unwrap(),
        DATA
    );
    let mut bounded = [0; 8];
    assert_eq!(
        link.session
            .read_transfer_result(
                &RouterInstanceId::new("router-a").unwrap(),
                &RuntimeId::new("runtime").unwrap(),
                &inv,
                &id,
                1,
                &mut bounded,
            )
            .await
            .unwrap(),
        3,
        "reads cannot exceed the remaining completed payload"
    );
    assert_eq!(&bounded[..3], &DATA[1..]);
    assert!(matches!(
        link.session
            .read_transfer_result(
                &RouterInstanceId::new("router-a").unwrap(),
                &RuntimeId::new("runtime").unwrap(),
                &inv,
                &id,
                DATA.len() + 1,
                &mut bounded,
            )
            .await,
        Err(TransferResultError::Grant(GrantError::Admission(
            TransferError::InvalidOffset
        )))
    ));
    assert!(
        read(&link.session, "router-b", "runtime", &inv, &id)
            .await
            .is_err()
    );
    assert!(
        read(&link.session, "router-a", "runtime-b", &inv, &id)
            .await
            .is_err()
    );
    assert!(
        read(&link.session, "router-a", "runtime", &wrong_inv, &id)
            .await
            .is_err()
    );
    assert!(
        read(&other.session, "router-a", "runtime", &inv, &id)
            .await
            .is_err()
    );
    link.session
        .revoke_transfer_runtime(&RuntimeId::new("runtime").unwrap())
        .await;
    assert!(
        read(&link.session, "router-a", "runtime", &inv, &id)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn partial_mismatch_duplicate_and_failed_receipt_leave_no_object() {
    let account = account(1);
    let mut fixture = Fixture::new().await;
    let (mut link, scripts, _) = fixture.connect(&account).await;
    let inv = link.dispatch("call", Some("runtime")).await;
    for (plan, expected) in [
        (Plan::Partial, TransferResultError::Incomplete),
        (Plan::Length, admission_error(TransferError::LengthMismatch)),
        (Plan::Digest, admission_error(TransferError::DigestMismatch)),
        (Plan::DuplicateFrame, TransferResultError::InvalidFrame),
        (Plan::WrongScope, TransferResultError::InvalidFrame),
        (
            Plan::ReceiptFailure,
            TransferResultError::Rpc(tonic::Code::Unavailable),
        ),
    ] {
        let (id, b) = prepare(&mut link, &scripts, &inv, plan).await;
        let control = async {
            b.opened.await.unwrap();
            b.start.send(()).unwrap();
            if matches!(plan, Plan::ReceiptFailure) {
                b.receipt.await.unwrap();
                b.end.send(()).unwrap();
            } else {
                assert!(b.receipt.await.is_err());
            }
        };
        let (result, ()) =
            within(async { tokio::join!(receive(&link.session, &inv, &id), control) }).await;
        assert_eq!(result, Err(expected));
        assert_eq!(
            read(&link.session, "router-a", "runtime", &inv, &id).await,
            Err(admission_error(TransferError::UnknownTransfer))
        );
    }
}

#[tokio::test]
async fn revoking_exact_connect_leaves_replacement_and_its_grant_live() {
    let account = account(3);
    let mut fixture = Fixture::new().await;
    let (mut first, scripts, mut closed) = fixture.connect(&account).await;
    let (mut second, other_scripts, _) = fixture.connect(&account).await;
    let inv = first.dispatch("call", Some("runtime")).await;
    second.dispatch("call", Some("runtime")).await;
    let (id, b) = prepare(&mut first, &scripts, &inv, Plan::Complete).await;
    let (pending, _) = prepare(&mut first, &scripts, &inv, Plan::Complete).await;
    let (replacement, next) = prepare(&mut second, &other_scripts, &inv, Plan::Complete).await;
    let mut events = first.session.take_events();
    let control = async {
        let mut old_open = b.opened.await.unwrap();
        first
            .responses
            .send(Err(Status::unavailable("fixture Connect loss")))
            .await
            .unwrap();
        within(closed.wait_for(|closed| *closed)).await.unwrap();
        loop {
            if matches!(events.recv().await.unwrap(), SessionEvent::Failure(_)) {
                break;
            }
        }
        old_open.transfer_id = Some(Id {
            value: pending.to_string(),
        });
        assert_eq!(
            raw_open(&fixture.client, old_open).await,
            tonic::Code::PermissionDenied
        );
    };
    let (result, ()) =
        within(async { tokio::join!(receive(&first.session, &inv, &id), control) }).await;
    assert!(result.is_err());
    assert!(
        read(&first.session, "router-a", "runtime", &inv, &id)
            .await
            .is_err()
    );
    let control = async {
        next.opened.await.unwrap();
        next.start.send(()).unwrap();
        next.receipt.await.unwrap();
        next.end.send(()).unwrap();
    };
    let (result, ()) =
        within(async { tokio::join!(receive(&second.session, &inv, &replacement), control) }).await;
    result.unwrap();
    assert!(
        read(&second.session, "router-a", "runtime", &inv, &replacement)
            .await
            .is_ok()
    );
    second.session.request_close();
    assert!(
        read(&second.session, "router-a", "runtime", &inv, &replacement)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn cancel_intent_fences_receipt_in_flight_and_expiry_fences_completed_read() {
    let account = account(1);
    let mut fixture = Fixture::new().await;
    let (mut link, scripts, _) = fixture.connect(&account).await;
    let inv = link.dispatch("cancelled-call", Some("runtime")).await;
    let (id, mut b) = prepare(&mut link, &scripts, &inv, Plan::Complete).await;
    let control = async {
        b.opened.await.unwrap();
        b.start.send(()).unwrap();
        b.receipt.await.unwrap();
        link.session
            .sender
            .send(Command::Cancel {
                invocation_id: inv.clone(),
                reason: "test".into(),
            })
            .await
            .unwrap();
        // Keep the Transfer open until the Router fences the exchange.
        b.end.closed().await;
    };
    let (result, ()) =
        within(async { tokio::join!(receive(&link.session, &inv, &id), control) }).await;
    assert!(result.is_err());
    assert!(
        read(&link.session, "router-a", "runtime", &inv, &id)
            .await
            .is_err()
    );
    assert!(matches!(
        link.request().await.body,
        Some(ClientBody::Cancel(_))
    ));

    let inv = link.dispatch("expiring-call", Some("runtime")).await;
    let (id, b) = prepare(&mut link, &scripts, &inv, Plan::Complete).await;
    let control = async {
        b.opened.await.unwrap();
        b.start.send(()).unwrap();
        b.receipt.await.unwrap();
        b.end.send(()).unwrap();
    };
    let (result, ()) =
        within(async { tokio::join!(receive(&link.session, &inv, &id), control) }).await;
    result.unwrap();
    assert_eq!(
        read(&link.session, "router-a", "runtime", &inv, &id)
            .await
            .unwrap(),
        DATA
    );
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(5)).await;
    assert!(
        read(&link.session, "router-a", "runtime", &inv, &id)
            .await
            .is_err()
    );
    tokio::time::resume();
}
