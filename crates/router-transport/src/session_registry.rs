//! Instance-owned Ready sessions for [`RouteDispatcher`](crate::route_dispatch::RouteDispatcher).

use std::{collections::HashMap, fmt, sync::Arc};

use router_core::{AdmittedGeneration, GenerationId};
use startup_config::{
    ConfigError, ConfigGenerationId, PinnedExecution, PinnedRouteExecution, ServingStartup,
    ValidatedSnapshot,
};

use crate::{ConnectSender, ConnectSession, source_events::SourceEventConfig};

#[derive(Debug)]
pub enum SessionRegistryError {
    InvalidCapacity,
    AtCapacity,
    UnknownModule,
    MismatchedSession,
    NotReady,
    UnverifiedPeer,
    Configuration(ConfigError),
    ModuleOccupied,
    GenerationCollision,
    InvalidSourcePolicy,
}

impl fmt::Display for SessionRegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidCapacity => "Connect session registry capacity must be nonzero",
            Self::AtCapacity => "Connect session registry is full",
            Self::UnknownModule => "Connect session module is not configured",
            Self::MismatchedSession => "Connect sender does not belong to this session",
            Self::NotReady => "Connect session is not Ready",
            Self::UnverifiedPeer => "Connect peer has not been independently verified",
            Self::ModuleOccupied => "a Connect session already owns this module slot",
            Self::GenerationCollision => "a Connect session already owns this generation ID",
            Self::InvalidSourcePolicy => "invalid volatile source startup policy",
            Self::Configuration(error) => return error.fmt(f),
        })
    }
}

impl std::error::Error for SessionRegistryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Configuration(error) => Some(error),
            _ => None,
        }
    }
}

/// Identifies a particular registration, not just a module or wire generation ID.
#[derive(Clone, Debug)]
pub struct SessionRegistration {
    module_id: String,
    identity: Arc<()>,
}

impl SessionRegistration {
    pub fn module_id(&self) -> &str {
        &self.module_id
    }

    pub fn same_registration(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.identity, &other.identity)
    }
}

struct Entry {
    identity: Arc<()>,
    generation: AdmittedGeneration,
    session: ConnectSession,
}

/// Owns at most one Ready session per configured module and per active wire
/// generation ID. Closed sessions occupy their slots until explicitly removed.
/// The instance owns event polling, scope lifetime, and reconnect scheduling.
pub struct SessionRegistry {
    snapshot: ValidatedSnapshot,
    max_sessions: usize,
    sessions: HashMap<String, Entry>,
}

impl SessionRegistry {
    pub(crate) fn snapshot(&self) -> &ValidatedSnapshot {
        &self.snapshot
    }

    pub fn new(
        snapshot: ValidatedSnapshot,
        max_sessions: usize,
    ) -> Result<Self, SessionRegistryError> {
        if max_sessions == 0 {
            return Err(SessionRegistryError::InvalidCapacity);
        }
        Ok(Self {
            snapshot,
            max_sessions,
            sessions: HashMap::new(),
        })
    }

    /// Register a completed handshake for the module selected by the instance's
    /// connector. First independently authenticate that peer on this exact stream
    /// and call [`ConnectSession::bind_verified_route_peer`]. Neither a module ID
    /// in a descriptor nor outbound credentials constitute that attestation.
    ///
    /// Take event receivers before passing ownership; keep draining them while
    /// serving. A failed registration drops and closes the supplied session.
    pub async fn register(
        &mut self,
        configured_module_id: &str,
        session: ConnectSession,
    ) -> Result<SessionRegistration, SessionRegistryError> {
        use SessionRegistryError as Error;
        if self.snapshot.module(configured_module_id).is_none() {
            return Err(Error::UnknownModule);
        }
        if !session.cancel.same_channel(&session.sender.cancellation) {
            return Err(Error::MismatchedSession);
        }
        if self.sessions.contains_key(configured_module_id) {
            return Err(Error::ModuleOccupied);
        }
        if self.sessions.len() >= self.max_sessions {
            return Err(Error::AtCapacity);
        }

        let sender = &session.sender;
        let open = sender.outbound_open.lock().await;
        let runtime = sender.runtime.lock().await;
        let generation = ready_admission(sender, &runtime, *open)?;
        self.snapshot
            .validate_admitted_generation(configured_module_id, generation)
            .map_err(Error::Configuration)?;
        if self
            .sessions
            .values()
            .any(|entry| wire_generation(&entry.generation) == wire_generation(generation))
        {
            return Err(Error::GenerationCollision);
        }
        let generation = generation.clone();
        drop(runtime);
        drop(open);

        let registration = SessionRegistration {
            module_id: configured_module_id.to_owned(),
            identity: Arc::new(()),
        };
        self.sessions.insert(
            registration.module_id.clone(),
            Entry {
                identity: registration.identity.clone(),
                generation,
                session,
            },
        );
        Ok(registration)
    }

    /// Remove and request closure only of the exact registered session. The
    /// instance may join the returned session. Stale registrations are no-ops.
    pub fn remove(&mut self, registration: &SessionRegistration) -> Option<ConnectSession> {
        let slot = self.sessions.get(&registration.module_id)?;
        if !Arc::ptr_eq(&slot.identity, &registration.identity) {
            return None;
        }
        let entry = self.sessions.remove(&registration.module_id)?;
        entry.session.request_close();
        Some(entry.session)
    }

    pub(crate) fn owns(&self, sender: &ConnectSender) -> bool {
        self.sessions
            .values()
            .any(|entry| entry.session.cancel.same_channel(&sender.cancellation))
    }

    pub(crate) fn request_close(&self) {
        for entry in self.sessions.values() {
            entry.session.request_close();
        }
    }

    pub(crate) fn transfer_senders(&self) -> Vec<ConnectSender> {
        self.sessions
            .values()
            .filter_map(|entry| {
                let sender = &entry.session.sender;
                sender.transfer_grants.as_ref().map(|_| sender.clone())
            })
            .collect()
    }

    /// Pin the configured set of sessions for new executions. A subsequent
    /// disconnect does not alter the returned startup; sends still check the
    /// live connection against its pin.
    pub async fn admit_startup(
        &self,
        config_generation: ConfigGenerationId,
    ) -> Result<ServingStartup, SessionRegistryError> {
        let mut generations = std::collections::BTreeMap::new();
        for (module, entry) in &self.sessions {
            let sender = &entry.session.sender;
            let open = sender.outbound_open.lock().await;
            let runtime = sender.runtime.lock().await;
            let ready = ready_admission(sender, &runtime, *open)?;
            if !ready.same_admission(&entry.generation) {
                return Err(SessionRegistryError::NotReady);
            }
            generations.insert(module.clone(), ready.clone());
        }
        self.snapshot
            .admit_startup(config_generation, generations)
            .map_err(SessionRegistryError::Configuration)
    }

    pub(crate) async fn activate_source(
        &self,
        startup: &ServingStartup,
        config: &SourceEventConfig,
    ) -> Result<(), SessionRegistryError> {
        use SessionRegistryError as Error;
        let module_id = config.module_id.as_ref();
        let entry = self.sessions.get(module_id).ok_or(Error::NotReady)?;
        let gate = entry
            .session
            .source_owner
            .as_ref()
            .ok_or(Error::InvalidSourcePolicy)?;
        let pin = startup.module(module_id).ok_or(Error::NotReady)?;
        let sender = &entry.session.sender;
        let open = sender.outbound_open.lock().await;
        let runtime = sender.runtime.lock().await;
        let ready = ready_admission(sender, &runtime, *open)?;
        if !ready.same_admission(pin.admitted()) || !ready.same_admission(&entry.generation) {
            return Err(Error::NotReady);
        }
        gate.activate(
            config,
            SessionRegistration {
                module_id: module_id.to_owned(),
                identity: entry.identity.clone(),
            },
            pin.clone(),
        )
    }

    /// Resolve the route from the original router-owned execution pin. This is
    /// destination lookup only; pass the result and the genuine runtime scope to
    /// `RouteDispatcher::dispatch`, which authorizes and rechecks before sending.
    pub async fn target(
        &self,
        execution: &PinnedExecution,
        route_id: &str,
    ) -> Option<ConnectSender> {
        let route = execution.pin_route(route_id).ok()?;
        self.sender_for_pin(&route).await
    }

    pub(crate) async fn sender_for_pin(
        &self,
        route: &PinnedRouteExecution,
    ) -> Option<ConnectSender> {
        let entry = self.sessions.get(route.target_module())?;
        if !entry
            .generation
            .same_admission(route.target_generation().admitted())
        {
            return None;
        }

        let sender = &entry.session.sender;
        let open = sender.outbound_open.lock().await;
        let runtime = sender.runtime.lock().await;
        let ready = ready_admission(sender, &runtime, *open).ok()?;
        ready
            .same_admission(&entry.generation)
            .then(|| sender.clone())
    }
}

fn wire_generation(generation: &AdmittedGeneration) -> &GenerationId {
    generation.handshake().generation_id()
}

fn ready_admission<'a>(
    sender: &ConnectSender,
    runtime: &'a router_core::ConnectRuntime,
    outbound_open: bool,
) -> Result<&'a AdmittedGeneration, SessionRegistryError> {
    use SessionRegistryError as Error;
    let ready = runtime
        .admission()
        .ready_generation()
        .filter(|_| {
            outbound_open
                && sender.ready.load(std::sync::atomic::Ordering::Acquire)
                && !*sender.cancellation.borrow()
                && !sender.sender.is_closed()
        })
        .ok_or(Error::NotReady)?;
    if !sender
        .route_peer
        .get()
        .is_some_and(|attested| ready.same_admission(attested))
    {
        return Err(Error::UnverifiedPeer);
    }
    Ok(ready)
}

#[cfg(test)]
mod tests {
    use std::{mem, time::Duration};

    use router_core::{ConnectAdmission, ConnectRuntime, ConnectRuntimeUpdate, InvocationId};
    use startup_config::{
        CliOverrides, Limits, ModuleChange, ModuleConnection, ModuleDefinition, RawConfig,
        RawSource, RouteChange, RouteDefinition, SourceProvenance, resolve_startup,
    };
    use tokio::{net::TcpListener, sync::mpsc, time::timeout};
    use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
    use tonic::{
        Request, Response, Status, Streaming,
        transport::{Endpoint, Server},
    };

    use super::*;
    use crate::{ConnectTransport, SessionEvent, TransportLimits, wire};
    use SessionRegistryError as Error;

    const WAIT: Duration = Duration::from_secs(5);
    const SOURCE: &str = "source";
    const TARGET: &str = "target";
    const ROUTE: &str = "route";

    fn snapshot() -> ValidatedSnapshot {
        let modules = [SOURCE, TARGET]
            .map(|id| {
                ModuleChange::Add(ModuleDefinition {
                    id: id.into(),
                    connection: ModuleConnection::Local {
                        program: "fixture".into(),
                        argv: vec![],
                        working_directory: None,
                    },
                    allowed_capabilities: ["lookup".into()].into_iter().collect(),
                })
            })
            .into();
        resolve_startup(
            vec![RawSource {
                provenance: SourceProvenance::file("/cfg/router.json", "/cfg/router.json"),
                config: RawConfig {
                    modules,
                    routes: vec![RouteChange::Add(RouteDefinition {
                        id: ROUTE.into(),
                        source_module: SOURCE.into(),
                        source_operation: "lookup".into(),
                        target_module: TARGET.into(),
                        target_capability: "lookup".into(),
                        target_operation: "lookup".into(),
                    })],
                    model: None,
                    limits: Some(Limits::default()),
                },
            }],
            CliOverrides::default(),
            SourceProvenance::cli("fixture", None),
            vec![],
            SourceProvenance::environment("fixture", None),
        )
        .unwrap()
    }

    struct Peer {
        module: &'static str,
        send_ready: bool,
    }

    fn id(value: &str) -> Option<wire::Id> {
        Some(wire::Id {
            value: value.into(),
        })
    }

    #[tonic::async_trait]
    impl wire::module_link_server::ModuleLink for Peer {
        type ConnectStream = ReceiverStream<Result<wire::ServerFrame, Status>>;
        type TransferStream = ReceiverStream<Result<wire::TransferFrame, Status>>;

        async fn connect(
            &self,
            request: Request<Streaming<wire::ClientFrame>>,
        ) -> Result<Response<Self::ConnectStream>, Status> {
            use wire::server_frame::Body;
            let mut requests = request.into_inner();
            let first = requests.message().await?.unwrap();
            assert!(
                matches!(first.body, Some(wire::client_frame::Body::Handshake(hello))
                if hello.configured_module_id == self.module)
            );
            let generation = first.connection_generation;
            let protocol = Some(wire::ProtocolVersion { major: 1, minor: 0 });
            let frame = |message_id, body| {
                Ok(wire::ServerFrame {
                    protocol,
                    connection_generation: generation.clone(),
                    message_id: id(message_id),
                    body: Some(body),
                })
            };
            let bytes = br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","additionalProperties":false}"#;
            let compiled = router_json_schema::CompiledSchema::compile(
                "lookup",
                bytes,
                &router_json_schema::Limits::default(),
            )
            .unwrap();
            let schema = || {
                Some(wire::SchemaDocument {
                    utf8_json: bytes.to_vec(),
                    schema_id: "lookup".into(),
                    schema_profile: router_json_schema::PROFILE_ID.into(),
                    canonical_schema_digest: Some(wire::Digest {
                        algorithm: "sha-256".into(),
                        value: compiled.digest.to_vec(),
                    }),
                })
            };
            let (tx, rx) = mpsc::channel(2);
            tx.try_send(frame(
                "ack",
                Body::HandshakeAck(wire::HandshakeAck {
                    selected_protocol: protocol,
                    descriptor: Some(wire::CapabilityDescriptor {
                        module_id: self.module.into(),
                        implementation_name: "fixture".into(),
                        implementation_version: "1".into(),
                        capabilities: vec![wire::Capability {
                            capability_id: "lookup".into(),
                            semantic_version: "1.0".into(),
                        }],
                        operations: vec![wire::OperationDescriptor {
                            operation_id: "lookup".into(),
                            semantic_version: "1.0".into(),
                            input_schema: schema(),
                            output_schema: schema(),
                            output_modes: vec!["unary".into()],
                            max_concurrency: 1,
                            ..Default::default()
                        }],
                        max_concurrency: 1,
                        ..Default::default()
                    }),
                    generation_id: generation.clone(),
                    ..Default::default()
                }),
            ))
            .unwrap();
            if self.send_ready {
                tx.try_send(frame(
                    "ready",
                    Body::Ready(wire::Ready {
                        generation_id: generation.clone(),
                    }),
                ))
                .unwrap();
            }
            tokio::spawn(async move {
                // Keep both sides of the stream alive until the session closes.
                tx.closed().await;
                drop(requests);
            });
            Ok(Response::new(ReceiverStream::new(rx)))
        }

        async fn transfer(
            &self,
            _: Request<Streaming<wire::TransferFrame>>,
        ) -> Result<Response<Self::TransferStream>, Status> {
            Err(Status::unimplemented("fixture"))
        }

        async fn health(
            &self,
            _: Request<wire::HealthRequest>,
        ) -> Result<Response<wire::HealthResponse>, Status> {
            Err(Status::unimplemented("fixture"))
        }
    }

    async fn session(
        snapshot: &ValidatedSnapshot,
        module: &'static str,
        generation: &str,
        ready: bool,
        attest: bool,
    ) -> ConnectSession {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(
            Server::builder()
                .add_service(wire::module_link_server::ModuleLinkServer::new(Peer {
                    module,
                    send_ready: ready,
                }))
                .serve_with_incoming(TcpListenerStream::new(listener)),
        );
        let channel = timeout(WAIT, Endpoint::from_shared(endpoint).unwrap().connect())
            .await
            .unwrap()
            .unwrap();
        let client = wire::module_link_client::ModuleLinkClient::new(channel);
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .with_route_requests()
            .open(
                client,
                wire::Handshake {
                    supported_protocol: Some(wire::VersionRange {
                        major: 1,
                        min_minor: 0,
                        max_minor: 0,
                    }),
                    configured_module_id: module.into(),
                    router_instance_id: id("fixture"),
                    connection_nonce: id("nonce"),
                    extensions: vec![],
                },
                generation,
                ConnectRuntime::new(ConnectAdmission::new(
                    router_core::ProtocolVersionRange {
                        major: 1,
                        min_minor: 0,
                        max_minor: 0,
                    },
                    snapshot.descriptor_policy(module).unwrap(),
                    snapshot.schema_limits().unwrap(),
                )),
            );
        for expected in [false, true].into_iter().take(if ready { 2 } else { 1 }) {
            assert!(
                matches!(timeout(WAIT, session.events.recv()).await.unwrap(),
                Some(SessionEvent::Runtime(update)) if *update == ConnectRuntimeUpdate::HandshakeProgress { ready: expected })
            );
        }
        if attest {
            // The fixture created the actual loopback peer for this module.
            session.bind_verified_route_peer().await.unwrap();
        }
        session
    }

    fn pin(
        snapshot: &ValidatedSnapshot,
        source: AdmittedGeneration,
        target: AdmittedGeneration,
    ) -> PinnedExecution {
        snapshot
            .admit_startup(
                ConfigGenerationId::new("config").unwrap(),
                [(SOURCE.to_owned(), source), (TARGET.to_owned(), target)].into(),
            )
            .unwrap()
            .pin_invocation(InvocationId::new("invocation").unwrap())
    }

    #[tokio::test]
    async fn requires_ready_attestation_and_configured_identity_on_exact_session() {
        let config = snapshot();
        let mut registry = SessionRegistry::new(config.clone(), 2).unwrap();
        let pending = session(&config, SOURCE, "source-1", false, false).await;
        assert!(matches!(
            registry.register(SOURCE, pending).await,
            Err(Error::NotReady)
        ));
        let unverified = session(&config, SOURCE, "source-1", true, false).await;
        assert!(matches!(
            registry.register(SOURCE, unverified).await,
            Err(Error::UnverifiedPeer)
        ));
        let wrong = session(&config, TARGET, "target-1", true, true).await;
        assert!(matches!(
            registry.register(SOURCE, wrong).await,
            Err(Error::Configuration(_))
        ));
        let mut swapped = session(&config, SOURCE, "source-1", true, true).await;
        let mut other = session(&config, SOURCE, "source-2", true, true).await;
        mem::swap(&mut swapped.sender, &mut other.sender);
        assert!(matches!(
            registry.register(SOURCE, swapped).await,
            Err(Error::MismatchedSession)
        ));
        assert!(registry.sessions.is_empty());
    }

    #[tokio::test]
    async fn refuses_capacity_and_registration_collisions_without_displacing_sessions() {
        let config = snapshot();
        assert!(matches!(
            SessionRegistry::new(config.clone(), 0),
            Err(Error::InvalidCapacity)
        ));
        let mut registry = SessionRegistry::new(config.clone(), 2).unwrap();
        let source = session(&config, SOURCE, "generation", true, true).await;
        let registration = registry.register(SOURCE, source).await.unwrap();
        let duplicate = session(&config, SOURCE, "different-generation", true, true).await;
        assert!(matches!(
            registry.register(SOURCE, duplicate).await,
            Err(Error::ModuleOccupied)
        ));
        let collision = session(&config, TARGET, "generation", true, true).await;
        assert!(matches!(
            registry.register(TARGET, collision).await,
            Err(Error::GenerationCollision)
        ));
        let mut limited = SessionRegistry::new(config.clone(), 1).unwrap();
        let other = session(&config, SOURCE, "source-2", true, true).await;
        limited.register(SOURCE, other).await.unwrap();
        let extra = session(&config, TARGET, "target-1", true, true).await;
        assert!(matches!(
            limited.register(TARGET, extra).await,
            Err(Error::AtCapacity)
        ));
        assert!(limited.remove(&registration).is_none());
        assert!(registry.remove(&registration).is_some());
    }

    #[tokio::test]
    async fn lookup_pins_exact_admission_and_stale_removal_cannot_touch_replacement() {
        let config = snapshot();
        let source = session(&config, SOURCE, "source-1", true, true).await;
        let target = session(&config, TARGET, "target-1", true, true).await;
        let source_admission = source.sender.admitted_generation().await.unwrap();
        let old_pin = pin(
            &config,
            source_admission.clone(),
            target.sender.admitted_generation().await.unwrap(),
        );
        let mut registry = SessionRegistry::new(config.clone(), 2).unwrap();
        registry.register(SOURCE, source).await.unwrap();
        let old = registry.register(TARGET, target).await.unwrap();
        assert!(registry.target(&old_pin, ROUTE).await.is_some());
        assert!(registry.target(&old_pin, "missing-route").await.is_none());
        let retired_sender = registry.target(&old_pin, ROUTE).await.unwrap();
        let retired = registry.remove(&old).unwrap();
        assert!(*retired_sender.cancellation.borrow());

        let replacement = session(&config, TARGET, "target-1", true, true).await;
        let pin = pin(
            &config,
            source_admission,
            replacement.sender.admitted_generation().await.unwrap(),
        );
        let current = registry.register(TARGET, replacement).await.unwrap();
        assert!(registry.remove(&old).is_none());
        assert!(registry.target(&old_pin, ROUTE).await.is_none());
        let sender = registry.target(&pin, ROUTE).await.unwrap();
        assert!(!sender.cancellation.same_channel(&retired.cancel));
        sender.cancellation.send(true).unwrap();
        assert!(registry.target(&pin, ROUTE).await.is_none());
        assert!(registry.remove(&current).is_some());
    }
}
