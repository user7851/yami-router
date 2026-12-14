use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

use startup_config::{RouteAdmissionError, TrustedRouteSource};
use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
use tonic::{Request, Response, Status, Streaming, transport};
use wire::{client_frame::Body as Client, server_frame::Body as Server};

const TEST_TIMEOUT: Duration = Duration::from_secs(5);
const ROUTE: &str = "source-to-target";

#[derive(Clone)]
struct Peer {
    id: &'static str,
    connects: Arc<AtomicUsize>,
    events: mpsc::UnboundedSender<&'static str>,
    ready_gate: Option<Arc<Semaphore>>,
}

#[tonic::async_trait]
impl wire::module_link_server::ModuleLink for Peer {
    type ConnectStream = ReceiverStream<Result<wire::ServerFrame, Status>>;
    type TransferStream = ReceiverStream<Result<wire::TransferFrame, Status>>;

    async fn connect(
        &self,
        request: Request<Streaming<wire::ClientFrame>>,
    ) -> Result<Response<Self::ConnectStream>, Status> {
        self.connects.fetch_add(1, Ordering::Relaxed);
        assert_eq!(
            request.metadata().get("authorization").unwrap(),
            "Bearer fixture-token"
        );
        let peer = self.clone();
        let mut requests = request.into_inner();
        let (frames, output) = mpsc::channel(4);
        tokio::spawn(async move {
            let hello = requests.message().await.unwrap().unwrap();
            assert!(
                matches!(hello.body, Some(Client::Handshake(hello)) if hello.configured_module_id == peer.id)
            );
            let generation = hello.connection_generation.unwrap();
            let frame = |id: &str, body| {
                Ok(wire::ServerFrame {
                    protocol: Some(wire::ProtocolVersion { major: 1, minor: 0 }),
                    connection_generation: Some(generation.clone()),
                    message_id: Some(wire::Id { value: id.into() }),
                    body: Some(body),
                })
            };
            frames
                .send(frame(
                    "ack",
                    Server::HandshakeAck(wire::HandshakeAck {
                        selected_protocol: Some(wire::ProtocolVersion { major: 1, minor: 0 }),
                        generation_id: Some(generation.clone()),
                        descriptor: Some(descriptor(peer.id)),
                        selected_extensions: Vec::new(),
                    }),
                ))
                .await
                .unwrap();
            if let Some(gate) = peer.ready_gate {
                peer.events.send("waiting for Ready").unwrap();
                tokio::select! {
                    _ = frames.closed() => {},
                    _ = gate.acquire() => {
                        let _ = frames.send(Err(Status::failed_precondition("fixture failed at Ready"))).await;
                    }
                }
            } else {
                frames
                    .send(frame(
                        "ready",
                        Server::Ready(wire::Ready {
                            generation_id: Some(generation.clone()),
                        }),
                    ))
                    .await
                    .unwrap();
                peer.events.send("Ready sent").unwrap();
            }
            tokio::select! {
                _ = frames.closed() => {},
                _ = async { while let Ok(Some(_)) = requests.message().await {} } => {},
            }
            let _ = peer.events.send("closed");
        });
        Ok(Response::new(ReceiverStream::new(output)))
    }

    async fn transfer(
        &self,
        _: Request<Streaming<wire::TransferFrame>>,
    ) -> Result<Response<Self::TransferStream>, Status> {
        Err(Status::unimplemented("fixture has no Transfer service"))
    }

    async fn health(
        &self,
        _: Request<wire::HealthRequest>,
    ) -> Result<Response<wire::HealthResponse>, Status> {
        Err(Status::unimplemented("fixture has no Health service"))
    }
}

fn descriptor(id: &str) -> wire::CapabilityDescriptor {
    let schema = |id: &str| {
        let json = br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","additionalProperties":true}"#;
        let compiled =
            router_json_schema::CompiledSchema::compile(id, json, &Default::default()).unwrap();
        wire::SchemaDocument {
            schema_id: id.into(),
            schema_profile: router_json_schema::PROFILE_ID.into(),
            utf8_json: json.to_vec(),
            canonical_schema_digest: Some(wire::Digest {
                algorithm: "sha-256".into(),
                value: compiled.digest.to_vec(),
            }),
        }
    };
    wire::CapabilityDescriptor {
        module_id: id.into(),
        implementation_name: "native-startup-fixture".into(),
        implementation_version: "1.0".into(),
        max_concurrency: 1,
        capabilities: vec![wire::Capability {
            capability_id: "lookup".into(),
            semantic_version: "1.0".into(),
        }],
        operations: vec![wire::OperationDescriptor {
            operation_id: "lookup".into(),
            semantic_version: "1.0".into(),
            input_schema: Some(schema("lookup:input")),
            output_schema: Some(schema("lookup:output")),
            output_modes: vec!["unary".into()],
            max_concurrency: 1,
            ..Default::default()
        }],
        ..Default::default()
    }
}

struct Fixture {
    module: RemoteModule,
    connects: Arc<AtomicUsize>,
    events: mpsc::UnboundedReceiver<&'static str>,
    server: tokio::task::JoinHandle<()>,
}

impl Fixture {
    async fn start(id: &'static str, name: &str, ready_gate: Option<Arc<Semaphore>>) -> Self {
        let loopback = if name == "::1" { "::1" } else { "127.0.0.1" };
        let socket = tokio::net::TcpListener::bind((loopback, 0)).await.unwrap();
        let port = socket.local_addr().unwrap().port();
        let certified = rcgen::generate_simple_self_signed(vec![name.into()]).unwrap();
        let cert = certified.cert.pem();
        let identity = transport::Identity::from_pem(&cert, certified.key_pair.serialize_pem());
        let connects = Arc::new(AtomicUsize::new(0));
        let (event_tx, events) = mpsc::unbounded_channel();
        let peer = Peer {
            id,
            connects: connects.clone(),
            events: event_tx,
            ready_gate,
        };
        let server = tokio::spawn(async move {
            transport::Server::builder()
                .tls_config(transport::ServerTlsConfig::new().identity(identity))
                .unwrap()
                .add_service(wire::module_link_server::ModuleLinkServer::new(peer))
                .serve_with_incoming(TcpListenerStream::new(socket))
                .await
                .unwrap();
        });
        let host = if name == "::1" { "[::1]" } else { name };
        let module = RemoteModule::new(
            id.into(),
            &format!("https://{host}:{port}"),
            "lookup".into(),
            "lookup".into(),
            format!("fixture/{id}"),
            "fixture-token".into(),
            Some(&cert),
        )
        .unwrap();
        Self {
            module,
            connects,
            events,
            server,
        }
    }

    async fn expect(&mut self, event: &str) {
        let actual = timeout(TEST_TIMEOUT, self.events.recv()).await;
        assert_eq!(actual, Ok(Some(event)), "{}", self.module.module_id);
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn peers(gate: Option<Arc<Semaphore>>) -> [Fixture; 3] {
    [
        Fixture::start("target", "127.0.0.1", None).await,
        Fixture::start("source", "localhost", None).await,
        Fixture::start("route-free", "::1", gate).await,
    ]
}

fn module_set(peers: &[Fixture; 3]) -> Vec<(String, RemoteTls)> {
    peers
        .iter()
        .map(|peer| (peer.module.module_id.clone(), peer.module.remote.clone()))
        .collect()
}

fn configuration(peers: &[Fixture; 3]) -> Configuration {
    Configuration::from_modules(
        &peers.each_ref().map(|peer| &peer.module),
        vec![RouteDefinition {
            id: ROUTE.into(),
            source_module: "source".into(),
            source_operation: "lookup".into(),
            target_module: "target".into(),
            target_capability: "lookup".into(),
            target_operation: "lookup".into(),
        }],
        peers[1].module.operation(),
        Some("1.0".into()),
    )
    .unwrap()
}

#[tokio::test]
async fn pins_three_required_tls_modules_and_the_configured_route() {
    let mut peers = peers(None).await;
    let config = configuration(&peers);
    let mut owner = route_owner(&config.startup, None).unwrap();
    let mut slots = [None, None, None];
    let serving = timeout(
        TEST_TIMEOUT,
        attach_configured(config, &owner, &mut slots, None),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(slots.iter().all(Option::is_none));
    assert_eq!(
        serving
            .startup
            .modules()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["route-free", "source", "target"]
    );
    let id = InvocationId::new("native-startup-test").unwrap();
    assert_eq!(
        serving
            .source
            .pin(&serving.startup, id.clone())
            .unwrap()
            .target_module(),
        "source"
    );
    let pin = serving.startup.pin_invocation(id);
    let source = |id| TrustedRouteSource::new(pin.module(id).unwrap().admitted(), "lookup");
    let schema = descriptor("target")
        .operations
        .remove(0)
        .input_schema
        .unwrap();
    let input = router_core::JsonPayload {
        utf8_json: b"{}".to_vec(),
        schema_id: schema.schema_id,
        schema_profile: schema.schema_profile,
        schema_digest: schema.canonical_schema_digest.map(|digest| PayloadDigest {
            algorithm: digest.algorithm,
            value: digest.value,
        }),
    };
    let route = pin
        .admit_route_request(source("source"), ROUTE, &input)
        .unwrap();
    assert_eq!(route.route().target_module(), "target");
    assert_eq!(
        pin.admit_route_request(source("route-free"), ROUTE, &input)
            .unwrap_err(),
        RouteAdmissionError::SourceNotAllowed
    );
    assert!(
        pin.admit_route_request(source("source"), "implicit-route", &input)
            .is_err()
    );
    drop(serving);
    timeout(TEST_TIMEOUT, owner.close()).await.unwrap();
    for peer in &mut peers {
        assert_eq!(peer.connects.load(Ordering::Relaxed), 1);
        peer.expect("Ready sent").await;
        peer.expect("closed").await;
    }
}

#[tokio::test]
async fn duplicate_module_is_rejected_before_connect() {
    Python::initialize();
    let peers = peers(None).await;
    let mut modules = module_set(&peers);
    modules[2].0 = modules[0].0.clone();
    let error = TlsStartup::new(modules, configuration(&peers).startup.snapshot)
        .err()
        .unwrap();
    assert!(error.to_string().contains("distinct module IDs"));
    assert!(
        peers
            .iter()
            .all(|peer| peer.connects.load(Ordering::Relaxed) == 0)
    );
}

#[tokio::test]
async fn failure_at_last_ready_barrier_closes_all_opened_sessions() {
    Python::initialize();
    let fail = Arc::new(Semaphore::new(0));
    let mut peers = peers(Some(fail.clone())).await;
    let control = Arc::new(Control {
        state: Mutex::new(State::Configured(Box::new(configuration(&peers)))),
        stop: watch::channel(false).0,
        diagnostics: None,
    });
    let startup = tokio::spawn({
        let control = control.clone();
        async move { control.connect(TEST_TIMEOUT * 2).await }
    });
    peers[0].expect("Ready sent").await;
    peers[1].expect("Ready sent").await;
    peers[2].expect("waiting for Ready").await;
    assert!(control.commands().is_err());
    assert!(!startup.is_finished());
    fail.add_permits(1);
    let error = timeout(TEST_TIMEOUT, startup)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert!(error.to_string().contains("failed before Ready"));
    assert!(control.commands().is_err());
    for peer in &mut peers {
        assert_eq!(peer.connects.load(Ordering::Relaxed), 1);
        peer.expect("closed").await;
    }
    timeout(TEST_TIMEOUT, control.close())
        .await
        .unwrap()
        .unwrap();
}
