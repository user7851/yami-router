use std::{path::PathBuf, pin::Pin, sync::Arc, time::Duration};

use router_protocol::v1::{self as wire, Id, ProtocolVersion, ServerFrame, server_frame::Body};
use tokio::sync::{Semaphore, mpsc, watch};
use tokio_stream::{Stream, wrappers::ReceiverStream};
use tonic::{Request, Response, Status};

#[derive(Default)]
struct ScriptedModule {
    tls: Option<TlsFixture>,
    events: bool,
    advertise_media: bool,
    withhold_ready: bool,
    #[cfg(target_os = "linux")]
    ready_marker: Option<std::path::PathBuf>,
}

struct TlsFixture {
    authorization: String,
    connect_marker: PathBuf,
    mode: String,
    rotation: Option<RotationFixture>,
}

// Fixed two-credential fixture with a shared revocation signal and bounded streams.
struct RotationFixture {
    replacement_authorization: String,
    replacement_ready: PathBuf,
    revoked: watch::Receiver<bool>,
    slots: Arc<Semaphore>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Credential {
    Old,
    Replacement,
}

impl Credential {
    fn label(self) -> &'static str {
        match self {
            Self::Old => "old",
            Self::Replacement => "replacement",
        }
    }
}

async fn wait_for_signal(path: PathBuf) {
    while !path.is_file() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

impl RotationFixture {
    fn start(signal_base: &std::path::Path, replacement_authorization: String) -> Self {
        let (revoke, revoked) = watch::channel(false);
        let signal = signal_base.with_extension("revoke-old");
        tokio::spawn(async move {
            tokio::select! {
                _ = revoke.closed() => {},
                _ = tokio::time::timeout(Duration::from_secs(60), wait_for_signal(signal)) => {
                    // Expiry without a signal also fails closed.
                    revoke.send_replace(true);
                }
            }
        });
        Self {
            replacement_authorization,
            replacement_ready: signal_base.with_extension("replacement-ready"),
            revoked,
            slots: Arc::new(Semaphore::new(2)),
        }
    }
}

struct ConnectClosed(std::path::PathBuf);

impl Drop for ConnectClosed {
    fn drop(&mut self) {
        let _ = std::fs::write(&self.0, b"Connect closed");
    }
}

struct ReportConnectClosed(bool);

impl Drop for ReportConnectClosed {
    fn drop(&mut self) {
        if self.0 {
            println!("connect_closed");
        }
    }
}

#[tonic::async_trait]
impl wire::module_link_server::ModuleLink for ScriptedModule {
    type ConnectStream = Pin<Box<dyn Stream<Item = Result<ServerFrame, Status>> + Send>>;
    type TransferStream = ReceiverStream<Result<wire::TransferFrame, Status>>;

    async fn connect(
        &self,
        request: Request<tonic::Streaming<wire::ClientFrame>>,
    ) -> Result<Response<Self::ConnectStream>, Status> {
        let mut rotation_session = None;
        let closed = if let Some(tls) = &self.tls {
            let authorization = request
                .metadata()
                .get("authorization")
                .and_then(|v| v.to_str().ok());
            if let Some(rotation) = &tls.rotation {
                let revoked = rotation.revoked.clone();
                let credential = if authorization == Some(tls.authorization.as_str()) {
                    if *revoked.borrow() {
                        println!("rejected old");
                        return Err(Status::unauthenticated("fixture-private-auth-detail"));
                    }
                    Credential::Old
                } else if authorization == Some(rotation.replacement_authorization.as_str()) {
                    Credential::Replacement
                } else {
                    return Err(Status::unauthenticated("fixture-private-auth-detail"));
                };
                let permit = rotation
                    .slots
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| Status::resource_exhausted("fixture Connect capacity"))?;
                println!("admitted {}", credential.label());
                rotation_session = Some((
                    credential,
                    revoked,
                    rotation.replacement_ready.clone(),
                    permit,
                ));
                None
            } else {
                if authorization != Some(tls.authorization.as_str()) {
                    std::fs::write(&tls.connect_marker, b"rejected Connect")
                        .map_err(|_| Status::internal("could not write fixture marker"))?;
                    // Synthetic peer detail to exercise client-side redaction.
                    return Err(Status::unauthenticated("fixture-private-auth-detail"));
                }
                std::fs::write(&tls.connect_marker, b"authenticated Connect")
                    .map_err(|_| Status::internal("could not write fixture marker"))?;
                let closed = ConnectClosed(tls.connect_marker.with_extension("closed"));
                if tls.mode == "stall" {
                    // Await without returning headers; the client must bound the RPC open too.
                    std::future::pending::<()>().await;
                }
                Some(closed)
            }
        } else {
            None
        };
        let mut requests = request.into_inner();
        let (responses, receiver) = mpsc::channel(8);
        let events = self.events;
        let advertise_media = self.advertise_media;
        let withhold_ready = self.withhold_ready;
        #[cfg(target_os = "linux")]
        let ready_marker = self.ready_marker.clone();
        let rotation_peer = rotation_session
            .as_ref()
            .map(|(credential, _, gate, _)| (*credential, gate.clone()));
        let disconnect = responses.clone();
        let stream_task = async move {
            let _report_closed = ReportConnectClosed(events || withhold_ready);
            let _closed = closed;
            let Ok(Some(_handshake)) = requests.message().await else {
                return;
            };
            let connection_generation = _handshake
                .connection_generation
                .as_ref()
                .map(|id| id.value.clone())
                .unwrap_or_else(|| "generation-1".to_owned());
            let output_schema = schema("lookup:output");
            let output_digest = output_schema
                .canonical_schema_digest
                .as_ref()
                .expect("fixture schema has digest")
                .value
                .clone();
            let ack = wire::HandshakeAck {
                selected_protocol: Some(ProtocolVersion { major: 1, minor: 0 }),
                descriptor: Some(wire::CapabilityDescriptor {
                    module_id: "module-a".to_owned(),
                    implementation_name: "python-test-module".to_owned(),
                    implementation_version: "1".to_owned(),
                    capabilities: vec![wire::Capability {
                        capability_id: "lookup".to_owned(),
                        semantic_version: "1.0".to_owned(),
                    }],
                    operations: vec![wire::OperationDescriptor {
                        operation_id: "lookup".to_owned(),
                        semantic_version: "1.0".to_owned(),
                        input_schema: Some(schema("lookup:input")),
                        output_schema: Some(output_schema),
                        output_modes: vec![if events { "events" } else { "unary" }.to_owned()],
                        idempotent: false,
                        supports_cancel: true,
                        max_concurrency: 1,
                        item_schema: None,
                        media: if advertise_media {
                            vec![
                                wire::MediaCapability {
                                    media_kind: "binary".to_owned(),
                                    media_types: vec!["application/octet-stream".to_owned()],
                                    encodings: vec!["identity".to_owned()],
                                    max_inline_bytes: 3,
                                    ..Default::default()
                                },
                                wire::MediaCapability {
                                    media_kind: "text".to_owned(),
                                    media_types: vec!["text/plain".to_owned()],
                                    encodings: vec!["utf-8".to_owned()],
                                    max_inline_bytes: 5,
                                    ..Default::default()
                                },
                            ]
                        } else {
                            vec![]
                        },
                    }],
                    extensions: vec![],
                    max_concurrency: 1,
                }),
                generation_id: Some(Id {
                    value: connection_generation.clone(),
                }),
                selected_extensions: vec![],
            };
            if !matches!(
                _handshake.body,
                Some(wire::client_frame::Body::Handshake(_))
            ) {
                return;
            }
            if responses
                .send(Ok(frame(
                    Body::HandshakeAck(ack),
                    &connection_generation,
                    "ack",
                )))
                .await
                .is_err()
            {
                return;
            }
            if withhold_ready {
                // Ack has been queued after a real Handshake. Keep Connect open
                // without Ready until the client ends the stream.
                println!("ready_withheld");
                tokio::select! {
                    _ = responses.closed() => {},
                    _ = async { while let Ok(Some(_)) = requests.message().await {} } => {},
                }
                return;
            }
            if let Some((credential, gate)) = &rotation_peer {
                if *credential == Credential::Replacement {
                    println!("waiting replacement Ready");
                    if tokio::time::timeout(Duration::from_secs(20), wait_for_signal(gate.clone()))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
            #[cfg(target_os = "linux")]
            if let Some(marker) = ready_marker {
                std::fs::write(marker, b"sending Ready").expect("write fixture Ready marker");
            }
            if responses
                .send(Ok(frame(
                    Body::Ready(wire::Ready {
                        generation_id: Some(Id {
                            value: connection_generation.clone(),
                        }),
                    }),
                    &connection_generation,
                    "ready",
                )))
                .await
                .is_err()
            {
                return;
            }
            if let Some((credential, _)) = &rotation_peer {
                println!("ready {}", credential.label());
            }
            while let Ok(Some(request)) = requests.message().await {
                if let Some(wire::client_frame::Body::Invocation(invocation)) = request.body.clone()
                {
                    let Some(invocation_id) = invocation.invocation_id else {
                        continue;
                    };
                    let payload = invocation
                        .input
                        .map(|input| input.utf8_json)
                        .unwrap_or_default();
                    let parsed_payload = serde_json::from_slice::<serde_json::Value>(&payload);
                    let query = parsed_payload
                        .as_ref()
                        .ok()
                        .and_then(|value| value.get("query"))
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_owned();
                    if let Some((credential, _)) = &rotation_peer {
                        println!("invocation {} {}", credential.label(), invocation_id.value);
                        if query == "hold-for-revocation" {
                            if responses
                                .send(Ok(frame(
                                    Body::Accepted(wire::Accepted {
                                        invocation_id: Some(invocation_id),
                                    }),
                                    &connection_generation,
                                    "revocation-accepted",
                                )))
                                .await
                                .is_err()
                            {
                                return;
                            }
                            continue;
                        }
                    }
                    if query == "disconnect" {
                        return;
                    }
                    if events {
                        assert_eq!(invocation.output_mode, "events");
                        let count = match query.as_str() {
                            "overflow" => 128,
                            "full-queue" => 64,
                            "cancel" | "close" => 1,
                            _ => 3,
                        };
                        for sequence in 1..=count {
                            let mut event_payload = wire::JsonPayload {
                                utf8_json: serde_json::json!({"step":sequence,"query":query})
                                    .to_string()
                                    .into_bytes(),
                                schema_id: "lookup:output".to_owned(),
                                schema_profile: router_json_schema::PROFILE_ID.to_owned(),
                                schema_digest: Some(wire::Digest {
                                    algorithm: "sha-256".to_owned(),
                                    value: output_digest.clone(),
                                }),
                            };
                            if query == "bad-schema" && sequence == 2 {
                                event_payload.schema_id = "wrong-schema".to_owned();
                            }
                            let mut data = Vec::new();
                            if sequence == 2
                                && matches!(
                                    query.as_str(),
                                    "media" | "media-only" | "media-ref" | "media-oversize"
                                )
                            {
                                let mut binary = wire::DataPart {
                                    media_kind: "binary".to_owned(),
                                    media_type: "application/octet-stream".to_owned(),
                                    encoding: "identity".to_owned(),
                                    length: 3,
                                    inline_data: vec![0, 0xff, 0x80],
                                    // The digest is opaque metadata in this slice.
                                    digest: Some(wire::Digest {
                                        algorithm: "sha-256".to_owned(),
                                        value: vec![0xa5; 32],
                                    }),
                                    expires_unix_ms: 1_900_000_000_000,
                                    ..Default::default()
                                };
                                if query == "media-oversize" {
                                    binary.inline_data.push(1);
                                    binary.length += 1;
                                }
                                data.push(binary);

                                let mut text = wire::DataPart {
                                    media_kind: "text".to_owned(),
                                    media_type: "text/plain".to_owned(),
                                    encoding: "utf-8".to_owned(),
                                    length: 5,
                                    inline_data: "café".as_bytes().to_vec(),
                                    ..Default::default()
                                };
                                if query == "media-ref" {
                                    text.inline_data.clear();
                                    text.transfer_id = Some(Id {
                                        value: "not-an-inline-part".to_owned(),
                                    });
                                }
                                data.push(text);
                            }
                            if responses
                                .send(Ok(frame(
                                    Body::OperationEvent(wire::OperationEvent {
                                        invocation_id: Some(invocation_id.clone()),
                                        sequence,
                                        event_kind: "progress".to_owned(),
                                        payload: (!(query == "media-only" && sequence == 2))
                                            .then_some(event_payload),
                                        data,
                                    }),
                                    &connection_generation,
                                    &format!("{}-event-{sequence}", invocation_id.value),
                                )))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                    } else {
                        assert_eq!(invocation.output_mode, "unary");
                    }
                    if matches!(query.as_str(), "cancel" | "close") {
                        continue;
                    }
                    if !events && query == "overflow" {
                        for sequence in 0..128 {
                            if responses
                                .send(Ok(frame(
                                    Body::Accepted(wire::Accepted {
                                        invocation_id: Some(invocation_id.clone()),
                                    }),
                                    &connection_generation,
                                    &format!("accepted-{sequence}"),
                                )))
                                .await
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                    let result = if parsed_payload.is_ok() {
                        Some(wire::JsonPayload {
                            utf8_json: br#"{"ok":true,"echo":{"query":"hello"}}"#.to_vec(),
                            schema_id: "lookup:output".to_owned(),
                            schema_profile: router_json_schema::PROFILE_ID.to_owned(),
                            schema_digest: Some(wire::Digest {
                                algorithm: "sha-256".to_owned(),
                                value: output_digest.clone(),
                            }),
                        })
                    } else {
                        None
                    };
                    let outcome = wire::TerminalOutcome {
                        outcome: wire::OutcomeKind::Succeeded as i32,
                        cause: wire::CauseCategory::CauseUnspecified as i32,
                        execution: wire::ExecutionKnowledge::Completed as i32,
                        result,
                        safe_message: String::new(),
                        diagnostic_id: String::new(),
                        retry_hint: false,
                        target_code_namespace: String::new(),
                        target_code: String::new(),
                    };
                    if responses
                        .send(Ok(frame(
                            Body::Terminal(wire::Terminal {
                                invocation_id: Some(invocation_id),
                                outcome: Some(outcome),
                            }),
                            &connection_generation,
                            "terminal",
                        )))
                        .await
                        .is_err()
                    {
                        return;
                    }
                } else if let Some(wire::client_frame::Body::Cancel(cancel)) = request.body {
                    if let Some(invocation_id) = cancel.invocation_id {
                        let outcome = wire::TerminalOutcome {
                            outcome: wire::OutcomeKind::Cancelled as i32,
                            cause: wire::CauseCategory::ModuleError as i32,
                            execution: wire::ExecutionKnowledge::NotApplicable as i32,
                            result: None,
                            safe_message: "cancelled".to_owned(),
                            diagnostic_id: String::new(),
                            retry_hint: false,
                            target_code_namespace: String::new(),
                            target_code: String::new(),
                        };
                        let _ = responses
                            .send(Ok(frame(
                                Body::Terminal(wire::Terminal {
                                    invocation_id: Some(invocation_id),
                                    outcome: Some(outcome),
                                }),
                                &connection_generation,
                                "cancelled",
                            )))
                            .await;
                    }
                }
            }
        };
        tokio::spawn(async move {
            if let Some((credential, mut revoked, _, _permit)) = rotation_session {
                tokio::select! {
                    biased;
                    _ = revoked.wait_for(|value| *value), if credential == Credential::Old => {
                        println!("revoked old");
                    }
                    _ = disconnect.closed() => {},
                    _ = stream_task => {},
                }
                println!("closed {}", credential.label());
            } else {
                stream_task.await;
            }
        });
        let stream = ReceiverStream::new(receiver);
        Ok(Response::new(Box::pin(stream)))
    }

    async fn transfer(
        &self,
        _request: Request<tonic::Streaming<wire::TransferFrame>>,
    ) -> Result<Response<Self::TransferStream>, Status> {
        Err(Status::unimplemented("transfer not used in this fixture"))
    }

    async fn health(
        &self,
        _request: Request<wire::HealthRequest>,
    ) -> Result<Response<wire::HealthResponse>, Status> {
        Ok(Response::new(wire::HealthResponse {
            ready: true,
            state: "ready".to_owned(),
            generation_id: Some(Id {
                value: "generation-1".to_owned(),
            }),
        }))
    }
}

fn schema(id: &str) -> wire::SchemaDocument {
    let source = if id == "lookup:input" {
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"query":{"type":"string"}},"required":["query"],"additionalProperties":false}"#.to_vec()
    } else {
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","additionalProperties":true}"#.to_vec()
    };
    let compiled = router_json_schema::CompiledSchema::compile(
        id,
        &source,
        &router_json_schema::Limits::default(),
    )
    .unwrap_or_else(|error| panic!("fixture schema {id} failed: {error:?}"));
    wire::SchemaDocument {
        utf8_json: source,
        schema_id: id.to_owned(),
        schema_profile: router_json_schema::PROFILE_ID.to_owned(),
        canonical_schema_digest: Some(wire::Digest {
            algorithm: "sha-256".to_owned(),
            value: compiled.digest.to_vec(),
        }),
    }
}

fn frame(body: Body, connection_generation: &str, message_id: &str) -> ServerFrame {
    ServerFrame {
        protocol: Some(ProtocolVersion { major: 1, minor: 0 }),
        connection_generation: Some(Id {
            value: connection_generation.to_owned(),
        }),
        message_id: Some(Id {
            value: message_id.to_owned(),
        }),
        body: Some(body),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).as_deref() == Some("--uds") {
        return serve_uds().await;
    }
    if std::env::args().nth(1).as_deref() == Some("--tls") {
        return serve_tls().await;
    }
    let address = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:50071".to_owned());
    let listener = tokio::net::TcpListener::bind(address).await?;
    println!("{}", listener.local_addr()?);
    let mode = std::env::args().nth(2);
    tonic::transport::Server::builder()
        .add_service(wire::module_link_server::ModuleLinkServer::new(
            ScriptedModule {
                events: matches!(mode.as_deref(), Some("--events" | "--events-with-media")),
                advertise_media: mode.as_deref() == Some("--events-with-media"),
                withhold_ready: mode.as_deref() == Some("--withhold-ready"),
                ..Default::default()
            },
        ))
        .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener))
        .await?;
    Ok(())
}

async fn serve_tls() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os().nth(2).ok_or(std::io::Error::other(
        "missing TLS fixture certificate path",
    ))?;
    let connect_marker = std::env::args_os().nth(3).ok_or(std::io::Error::other(
        "missing TLS fixture Connect marker path",
    ))?;
    let mode = std::env::args().nth(4).unwrap_or_default();
    let token = std::env::var("ROUTER_TEST_BEARER_TOKEN")
        .map_err(|_| std::io::Error::other("missing TLS fixture token"))?;
    let connect_marker = PathBuf::from(connect_marker);
    let rotation = if mode == "rotation" {
        let replacement = std::env::var("ROUTER_TEST_REPLACEMENT_TOKEN")
            .map_err(|_| std::io::Error::other("missing replacement fixture token"))?;
        if token.is_empty() || replacement.is_empty() || token == replacement {
            return Err(
                std::io::Error::other("fixture credentials must be nonempty and distinct").into(),
            );
        }
        Some(RotationFixture::start(
            &connect_marker,
            format!("Bearer {replacement}"),
        ))
    } else {
        None
    };
    let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()])?;
    let certificate = certified.cert.pem();
    std::fs::write(path, &certificate)?;
    let identity =
        tonic::transport::Identity::from_pem(certificate, certified.key_pair.serialize_pem());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let server = tonic::transport::Server::builder()
        .tls_config(tonic::transport::ServerTlsConfig::new().identity(identity))?
        .add_service(wire::module_link_server::ModuleLinkServer::new(
            ScriptedModule {
                tls: Some(TlsFixture {
                    authorization: format!("Bearer {token}"),
                    connect_marker,
                    mode,
                    rotation,
                }),
                ..Default::default()
            },
        ));
    println!("{}", listener.local_addr()?.port());
    server
        .serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(listener))
        .await?;
    Ok(())
}

#[cfg(target_os = "linux")]
async fn serve_uds() -> Result<(), Box<dyn std::error::Error>> {
    let socket = std::path::PathBuf::from(
        std::env::var_os("ROUTER_MODULE_SOCKET")
            .ok_or(std::io::Error::other("missing ROUTER_MODULE_SOCKET"))?,
    );
    if !socket.is_absolute() || std::env::var_os("ROUTER_TEST_HOST_ONLY").is_some() {
        return Err(std::io::Error::other("invalid fixture environment").into());
    }
    if let Some(marker) = std::env::var_os("ROUTER_TEST_STARTED_FILE") {
        std::fs::write(
            marker,
            format!("{}\n{}", std::process::id(), socket.display()),
        )?;
    }
    if std::env::var_os("ROUTER_TEST_STALL_SOCKET").is_some() {
        std::future::pending::<()>().await;
    }
    let listener = tokio::net::UnixListener::bind(socket)?;
    tonic::transport::Server::builder()
        .add_service(wire::module_link_server::ModuleLinkServer::new(
            ScriptedModule {
                ready_marker: std::env::var_os("ROUTER_TEST_READY_FILE").map(Into::into),
                ..Default::default()
            },
        ))
        .serve_with_incoming(tokio_stream::wrappers::UnixListenerStream::new(listener))
        .await?;
    Ok(())
}
