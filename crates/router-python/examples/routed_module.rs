//! TLS ModuleLink peers for the installed-wheel RoutedRouter smoke.

use std::path::PathBuf;

use router_protocol::v1::{
    self as wire, client_frame::Body as Client, server_frame::Body as Server,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
use tonic::{Request, Response, Status, Streaming, transport};

const ROUTE_ID: &str = "source-to-target";
const ROUTE_REQUEST_ID: &str = "fixture-route-request";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Source,
    Target,
    RouteFree,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Behavior {
    Normal,
    ReportGeneration,
    RoutedDiagnostics,
    WrongName,
    WithholdReady,
    FailReady,
    CancelThenRoute,
    ReportDisconnect,
    DisconnectOnInvocation,
    WrongRuntime,
    ConcurrentRoots,
}

impl Role {
    fn identity(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Source => ("module-a", "delegate", "localhost"),
            Self::Target => ("module-b", "lookup", "127.0.0.1"),
            Self::RouteFree => ("module-c", "lookup", "::1"),
        }
    }
}

#[derive(Clone)]
struct Peer {
    role: Role,
    behavior: Behavior,
    authorization: String,
    directory: PathBuf,
}

type Frames = mpsc::Sender<Result<wire::ServerFrame, Status>>;

#[tonic::async_trait]
impl wire::module_link_server::ModuleLink for Peer {
    type ConnectStream = ReceiverStream<Result<wire::ServerFrame, Status>>;
    type TransferStream = ReceiverStream<Result<wire::TransferFrame, Status>>;

    async fn connect(
        &self,
        request: Request<Streaming<wire::ClientFrame>>,
    ) -> Result<Response<Self::ConnectStream>, Status> {
        println!("connect");
        if request
            .metadata()
            .get("authorization")
            .and_then(|value| value.to_str().ok())
            != Some(self.authorization.as_str())
        {
            return Err(Status::unauthenticated("wrong fixture credential"));
        }
        println!("authenticated");
        let peer = self.clone();
        let (tx, rx) = mpsc::channel(8);
        tokio::spawn(async move {
            let result = tokio::select! {
                biased;
                _ = tx.closed() => Ok(()),
                result = peer.run(request.into_inner(), &tx) => result,
            };
            if let Err(error) = result {
                eprintln!("{} fixture: {}", peer.role.identity().0, error.message());
                println!("fixture_error");
                let _ = tx.send(Err(error)).await;
            }
            println!("closed");
        });
        Ok(Response::new(ReceiverStream::new(rx)))
    }

    async fn transfer(
        &self,
        _: Request<Streaming<wire::TransferFrame>>,
    ) -> Result<Response<Self::TransferStream>, Status> {
        Err(Status::unimplemented("fixture has no transfer service"))
    }

    async fn health(
        &self,
        _: Request<wire::HealthRequest>,
    ) -> Result<Response<wire::HealthResponse>, Status> {
        Err(Status::unimplemented("fixture has no health service"))
    }
}

impl Peer {
    async fn run(
        &self,
        mut requests: Streaming<wire::ClientFrame>,
        tx: &Frames,
    ) -> Result<(), Status> {
        let (module_id, operation, _) = self.role.identity();
        let first = requests
            .message()
            .await?
            .ok_or_else(|| Status::invalid_argument("missing handshake"))?;
        let generation = first
            .connection_generation
            .ok_or_else(|| Status::invalid_argument("missing generation"))?;
        if !matches!(first.body, Some(Client::Handshake(ref hello)) if hello.configured_module_id == module_id)
        {
            return Err(Status::invalid_argument("wrong configured fixture module"));
        }
        let input = schema(operation, "input");
        let output = schema(operation, "output");
        let max_concurrency = if self.behavior == Behavior::ConcurrentRoots {
            2
        } else {
            1
        };
        send(
            tx,
            &generation,
            "ack",
            Server::HandshakeAck(wire::HandshakeAck {
                selected_protocol: Some(protocol()),
                generation_id: Some(generation.clone()),
                descriptor: Some(wire::CapabilityDescriptor {
                    module_id: module_id.into(),
                    implementation_name: "routed-wheel-fixture".into(),
                    implementation_version: "1.0".into(),
                    max_concurrency,
                    capabilities: vec![wire::Capability {
                        capability_id: operation.into(),
                        semantic_version: "1.0".into(),
                    }],
                    operations: vec![wire::OperationDescriptor {
                        operation_id: operation.into(),
                        semantic_version: "1.0".into(),
                        input_schema: Some(input),
                        output_schema: Some(output.clone()),
                        output_modes: vec!["unary".into()],
                        max_concurrency,
                        ..Default::default()
                    }],
                    ..Default::default()
                }),
                ..Default::default()
            }),
        )
        .await?;
        if self.behavior == Behavior::FailReady {
            println!("ready_withheld");
            while !self.directory.join("fail-ready").exists() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            println!("ready_failed");
            let _ = tx
                .send(Err(Status::failed_precondition("fixture failed at Ready")))
                .await;
            return Ok(());
        } else if self.behavior == Behavior::WithholdReady {
            // Keep the live, authenticated Connect open until the router rolls back.
            println!("ready_withheld");
        } else {
            send(
                tx,
                &generation,
                "ready",
                Server::Ready(wire::Ready {
                    generation_id: Some(generation.clone()),
                }),
            )
            .await?;
            println!("ready");
            if matches!(
                self.behavior,
                Behavior::ReportGeneration | Behavior::RoutedDiagnostics
            ) {
                println!("ready_generation {}", generation.value);
            }
        }

        let mut parent = None;
        let mut held_root = None;
        let mut pending_route = None;
        let mut route_sent = false;
        let mut invocations = 0;
        while let Some(request) = requests.message().await? {
            match request.body {
                Some(Client::Invocation(invocation)) => {
                    println!("invocation");
                    if (invocations != 0
                        && !matches!(
                            self.behavior,
                            Behavior::RoutedDiagnostics | Behavior::ConcurrentRoots
                        ))
                        || self.behavior == Behavior::WithholdReady
                        || invocation.operation_id != operation
                        || invocation.capability_id != operation
                        || invocation.output_mode != "unary"
                    {
                        return Err(Status::invalid_argument("unexpected fixture invocation"));
                    }
                    invocations += 1;
                    let invocation_id = invocation
                        .invocation_id
                        .ok_or_else(|| Status::invalid_argument("missing invocation ID"))?;
                    let mut causal = invocation
                        .causal
                        .filter(|ctx| ctx.runtime_id.is_some())
                        .ok_or_else(|| Status::invalid_argument("missing runtime context"))?;
                    let input = decode(invocation.input)?;
                    if self.behavior == Behavior::DisconnectOnInvocation {
                        // End only this Connect after reading the invocation, without a terminal.
                        // The listener stays up so any automatic reconnect remains observable.
                        println!("disconnect_after_invocation");
                        return Ok(());
                    }
                    if self.role == Role::Source {
                        let query = input
                            .get("query")
                            .and_then(Value::as_str)
                            .ok_or_else(|| Status::invalid_argument("missing query"))?;
                        if self.behavior == Behavior::ConcurrentRoots && query == "hold" {
                            if held_root.replace(invocation_id).is_some() {
                                return Err(Status::invalid_argument(
                                    "unexpected second held root",
                                ));
                            }
                            println!("root_held");
                            continue;
                        }
                        if self.behavior == Behavior::WrongRuntime
                            || (self.behavior == Behavior::RoutedDiagnostics && invocations == 3)
                        {
                            // A well-formed request with a valid parent but no scope for this runtime.
                            causal.runtime_id = Some(id("fixture-unowned-runtime"));
                        }
                        let route = wire::RouteRequest {
                            request_id: Some(self.route_request_id(invocations)),
                            route_id: ROUTE_ID.into(),
                            causal: Some(wire::CausalContext {
                                parent_invocation_id: Some(invocation_id.clone()),
                                ..causal
                            }),
                            payload: Some(payload(
                                &schema("lookup", "input"),
                                json!({"delegated": query}),
                            )),
                            ..Default::default()
                        };
                        parent = Some(invocation_id);
                        if self.behavior == Behavior::CancelThenRoute {
                            pending_route = Some(route);
                            println!("waiting_for_cancel");
                        } else {
                            send_route(tx, &generation, route).await?;
                            route_sent = true;
                        }
                    } else {
                        let parent_id = causal
                            .parent_invocation_id
                            .filter(|parent| *parent != invocation_id)
                            .ok_or_else(|| {
                                Status::invalid_argument("missing distinct parent ID")
                            })?;
                        if self.behavior == Behavior::RoutedDiagnostics && invocations == 1 {
                            println!("failed_invocation {}", invocation_id.value);
                            let terminal = wire::TerminalOutcome {
                                outcome: wire::OutcomeKind::Failed as i32,
                                cause: wire::CauseCategory::ModuleError as i32,
                                execution: wire::ExecutionKnowledge::Completed as i32,
                                safe_message: "fixture-private-terminal-text".into(),
                                diagnostic_id: "fixture-private-diagnostic-id".into(),
                                target_code_namespace: "fixture-private-namespace".into(),
                                target_code: "fixture-private-code".into(),
                                ..Default::default()
                            };
                            send_terminal(tx, &generation, invocation_id, terminal).await?;
                            continue;
                        }
                        let result = json!({
                            "peer": module_id,
                            "input": input,
                            "parent_id": parent_id.value,
                            "child_id": invocation_id.value,
                        });
                        send_terminal(tx, &generation, invocation_id, success(&output, result))
                            .await?;
                    }
                }
                Some(Client::Cancel(cancel)) if self.behavior == Behavior::ConcurrentRoots => {
                    let id = held_root
                        .take()
                        .filter(|id| Some(id) == cancel.invocation_id.as_ref())
                        .ok_or_else(|| Status::invalid_argument("uncorrelated root Cancel"))?;
                    println!("cancel {}", id.value);
                    send_terminal(
                        tx,
                        &generation,
                        id,
                        wire::TerminalOutcome {
                            outcome: wire::OutcomeKind::Cancelled as i32,
                            cause: wire::CauseCategory::ModuleError as i32,
                            execution: wire::ExecutionKnowledge::NotApplicable as i32,
                            ..Default::default()
                        },
                    )
                    .await?;
                }
                Some(Client::Cancel(cancel)) if self.behavior == Behavior::CancelThenRoute => {
                    let parent_id = parent
                        .as_ref()
                        .filter(|parent| Some(*parent) == cancel.invocation_id.as_ref())
                        .ok_or_else(|| Status::invalid_argument("uncorrelated Cancel"))?;
                    let route = pending_route
                        .take()
                        .ok_or_else(|| Status::invalid_argument("unexpected duplicate Cancel"))?;
                    println!("cancel {}", parent_id.value);
                    send_route(tx, &generation, route).await?;
                    route_sent = true;
                }
                Some(Client::RouteResponse(response)) if self.role == Role::Source => {
                    println!("route_response");
                    let parent = parent
                        .take()
                        .filter(|_| {
                            route_sent
                                && response.request_id == Some(self.route_request_id(invocations))
                        })
                        .ok_or_else(|| Status::invalid_argument("uncorrelated RouteResponse"))?;
                    let outcome = response
                        .outcome
                        .ok_or_else(|| Status::invalid_argument("missing route outcome"))?;
                    let terminal = self.source_terminal(&output, outcome)?;
                    send_terminal(tx, &generation, parent, terminal).await?;
                }
                Some(Client::Shutdown(_)) => {
                    send(
                        tx,
                        &generation,
                        "shutdown",
                        Server::ShutdownAck(wire::ShutdownAck { drained: true }),
                    )
                    .await?;
                    break;
                }
                _ => return Err(Status::invalid_argument("unexpected fixture frame")),
            }
        }
        Ok(())
    }

    fn route_request_id(&self, invocation: usize) -> wire::Id {
        if matches!(
            self.behavior,
            Behavior::RoutedDiagnostics | Behavior::ConcurrentRoots
        ) {
            id(&format!("{ROUTE_REQUEST_ID}-{invocation}"))
        } else {
            id(ROUTE_REQUEST_ID)
        }
    }

    fn source_terminal(
        &self,
        schema: &wire::SchemaDocument,
        outcome: wire::TerminalOutcome,
    ) -> Result<wire::TerminalOutcome, Status> {
        use wire::{CauseCategory as Cause, ExecutionKnowledge as Execution, OutcomeKind as Kind};
        let observed = (outcome.outcome(), outcome.cause(), outcome.execution());
        let terminal = match (self.behavior, observed) {
            (
                Behavior::Normal
                | Behavior::ReportGeneration
                | Behavior::RoutedDiagnostics
                | Behavior::ConcurrentRoots,
                (Kind::Succeeded, Cause::CauseUnspecified, Execution::Completed),
            ) => success(
                schema,
                json!({"peer": "module-a", "routed": decode(outcome.result)?}),
            ),
            (
                Behavior::CancelThenRoute | Behavior::WrongRuntime | Behavior::RoutedDiagnostics,
                (Kind::Failed, Cause::PermissionDenied, Execution::NotStarted),
            ) if outcome.result.is_none() => {
                println!("route_denied");
                if self.behavior == Behavior::CancelThenRoute {
                    // The v1 IDL has no cancellation cause. Use the same fixture
                    // convention as scripted_module for a peer-confirmed cancellation.
                    wire::TerminalOutcome {
                        outcome: Kind::Cancelled as i32,
                        cause: Cause::ModuleError as i32,
                        execution: Execution::NotApplicable as i32,
                        ..Default::default()
                    }
                } else {
                    outcome
                }
            }
            (
                Behavior::RoutedDiagnostics,
                (Kind::Failed, Cause::ModuleError, Execution::Completed),
            ) => wire::TerminalOutcome {
                outcome: outcome.outcome,
                cause: outcome.cause,
                execution: outcome.execution,
                ..Default::default()
            },
            (
                Behavior::ReportDisconnect,
                (Kind::Unknown, Cause::TransportLost, Execution::PossiblyStarted),
            ) if outcome.result.is_none() => {
                // A reports the route outcome as its own terminal in the disconnect scenario.
                outcome
            }
            _ => {
                return Err(Status::invalid_argument(format!(
                    "unexpected route outcome: {observed:?}"
                )));
            }
        };
        Ok(terminal)
    }
}

fn schema(operation: &str, direction: &str) -> wire::SchemaDocument {
    let schema_id = format!("{operation}:{direction}");
    let utf8_json =
        br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","additionalProperties":true}"#.to_vec();
    let compiled = router_json_schema::CompiledSchema::compile(
        schema_id.as_str(),
        &utf8_json,
        &router_json_schema::Limits::default(),
    )
    .expect("valid fixture schema");
    wire::SchemaDocument {
        utf8_json,
        schema_id,
        schema_profile: router_json_schema::PROFILE_ID.into(),
        canonical_schema_digest: Some(wire::Digest {
            algorithm: "sha-256".into(),
            value: compiled.digest.to_vec(),
        }),
    }
}

fn payload(schema: &wire::SchemaDocument, value: Value) -> wire::JsonPayload {
    wire::JsonPayload {
        utf8_json: value.to_string().into_bytes(),
        schema_id: schema.schema_id.clone(),
        schema_profile: schema.schema_profile.clone(),
        schema_digest: schema.canonical_schema_digest.clone(),
    }
}

fn decode(payload: Option<wire::JsonPayload>) -> Result<Value, Status> {
    let payload = payload.ok_or_else(|| Status::invalid_argument("missing fixture payload"))?;
    serde_json::from_slice(&payload.utf8_json)
        .map_err(|_| Status::invalid_argument("invalid fixture JSON"))
}

fn id(value: &str) -> wire::Id {
    wire::Id {
        value: value.into(),
    }
}

fn protocol() -> wire::ProtocolVersion {
    wire::ProtocolVersion { major: 1, minor: 0 }
}

async fn send(
    tx: &Frames,
    generation: &wire::Id,
    message_id: &str,
    body: Server,
) -> Result<(), Status> {
    tx.send(Ok(wire::ServerFrame {
        protocol: Some(protocol()),
        connection_generation: Some(generation.clone()),
        message_id: Some(id(message_id)),
        body: Some(body),
    }))
    .await
    .map_err(|_| Status::cancelled("fixture Connect closed"))
}

async fn send_route(
    tx: &Frames,
    generation: &wire::Id,
    route: wire::RouteRequest,
) -> Result<(), Status> {
    send(tx, generation, "route", Server::RouteRequest(route)).await?;
    println!("route_request");
    Ok(())
}

fn success(schema: &wire::SchemaDocument, result: Value) -> wire::TerminalOutcome {
    wire::TerminalOutcome {
        outcome: wire::OutcomeKind::Succeeded as i32,
        execution: wire::ExecutionKnowledge::Completed as i32,
        result: Some(payload(schema, result)),
        ..Default::default()
    }
}

async fn send_terminal(
    tx: &Frames,
    generation: &wire::Id,
    invocation_id: wire::Id,
    outcome: wire::TerminalOutcome,
) -> Result<(), Status> {
    send(
        tx,
        generation,
        "terminal",
        Server::Terminal(wire::Terminal {
            invocation_id: Some(invocation_id),
            outcome: Some(outcome),
        }),
    )
    .await?;
    println!("terminal");
    Ok(())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let role = match args.next().as_deref().and_then(std::ffi::OsStr::to_str) {
        Some("source") => Role::Source,
        Some("target") => Role::Target,
        Some("route-free") => Role::RouteFree,
        _ => return Err(std::io::Error::other("invalid fixture role").into()),
    };
    let directory = PathBuf::from(
        args.next()
            .ok_or_else(|| std::io::Error::other("missing fixture directory"))?,
    );
    let behavior = match (
        role,
        args.next().as_deref().and_then(std::ffi::OsStr::to_str),
    ) {
        (_, None) => Behavior::Normal,
        (_, Some("report-generation")) => Behavior::ReportGeneration,
        (_, Some("routed-diagnostics")) => Behavior::RoutedDiagnostics,
        (Role::Target, Some("wrong-name")) => Behavior::WrongName,
        (Role::Target, Some("withhold-ready")) => Behavior::WithholdReady,
        (Role::RouteFree, Some("fail-ready")) => Behavior::FailReady,
        (Role::Source, Some("cancel-then-route")) => Behavior::CancelThenRoute,
        (Role::Source, Some("report-disconnect")) => Behavior::ReportDisconnect,
        (_, Some("disconnect-on-invocation")) => Behavior::DisconnectOnInvocation,
        (Role::Source, Some("wrong-runtime")) => Behavior::WrongRuntime,
        (_, Some("concurrent-roots")) => Behavior::ConcurrentRoots,
        _ => return Err(std::io::Error::other("invalid fixture behavior").into()),
    };
    let tls_name = if behavior == Behavior::WrongName {
        Role::Source.identity().2
    } else {
        role.identity().2
    };
    let token = std::env::var("ROUTER_TEST_BEARER_TOKEN")
        .map_err(|_| std::io::Error::other("missing fixture token"))?;
    let certificate = rcgen::generate_simple_self_signed(vec![tls_name.into()])?;
    let pem = certificate.cert.pem();
    std::fs::write(directory.join("cert.pem"), &pem)?;
    let identity = transport::Identity::from_pem(pem, certificate.key_pair.serialize_pem());
    let address = if role == Role::RouteFree {
        "[::1]:0"
    } else {
        "127.0.0.1:0"
    };
    let listener = tokio::net::TcpListener::bind(address).await?;
    let server = transport::Server::builder()
        .tls_config(transport::ServerTlsConfig::new().identity(identity))?
        .add_service(wire::module_link_server::ModuleLinkServer::new(Peer {
            role,
            behavior,
            authorization: format!("Bearer {token}"),
            directory,
        }));
    println!("{}", listener.local_addr()?.port());
    server
        .serve_with_incoming(TcpListenerStream::new(listener))
        .await?;
    Ok(())
}
