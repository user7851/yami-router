//! Bounded storage for the router owner's active parent invocation scopes.
//!
//! Only the owner may register or revoke a scope. Registration uses the
//! original execution pin, locally assigned runtime ID, and authenticated
//! sender from the owner's execution state, never values from `RouteRequest`.
//! Keep one registry per owner and drive revocation from that same state.

use std::{collections::HashMap, sync::Arc};

use router_core::{InvocationId, OpaqueId};
use startup_config::PinnedExecution;
use tokio::sync::Mutex;

use crate::{
    ConnectSender, TransportError,
    route_dispatch::{IncomingRouteRequest, RouteScope},
};

type SessionKey = usize;
type ScopeKey = (SessionKey, InvocationId);

fn session_key(sender: &ConnectSender) -> SessionKey {
    // The scope retains this allocation until it is revoked and removed.
    // Unlike wire generation IDs, this identity cannot collide on reconnect.
    Arc::as_ptr(&sender.runtime) as SessionKey
}

struct RegisteredScope {
    runtime_id: OpaqueId,
    scope: Arc<RouteScope>,
}

/// An owner-driven registry. A full registry rejects registration without
/// evicting other scopes. Entries occupy capacity until the owner revokes them.
pub struct RouteScopeRegistry {
    max_scopes: usize,
    scopes: Mutex<HashMap<ScopeKey, RegisteredScope>>,
}

impl RouteScopeRegistry {
    pub fn new(max_scopes: usize) -> Result<Self, TransportError> {
        if max_scopes == 0 {
            return Err(TransportError::InvalidLimits);
        }
        Ok(Self {
            max_scopes,
            scopes: Mutex::new(HashMap::new()),
        })
    }

    /// Register an already dispatched parent of an active owner runtime. The
    /// owner's parent invocation timing must already include any runtime deadline
    /// (i.e. use the earlier of the invocation and runtime deadlines). The
    /// dispatcher inherits that Core timing, including while waiting to enqueue.
    ///
    /// The owner must serialize registration with its execution state transitions
    /// and never re-register an ended parent/runtime. This active-only registry
    /// does not retain tombstones. Capacity and duplicate failures use
    /// `InvocationCapacity` and `DuplicateInvocation`, respectively.
    pub async fn register(
        &self,
        source: &ConnectSender,
        execution: PinnedExecution,
        runtime_id: OpaqueId,
    ) -> Result<(), TransportError> {
        let key = (session_key(source), execution.invocation_id().clone());
        let mut scopes = self.scopes.lock().await;
        if scopes.contains_key(&key) {
            return Err(TransportError::DuplicateInvocation);
        }
        if scopes.len() >= self.max_scopes {
            return Err(TransportError::InvocationCapacity);
        }
        let scope = Arc::new(RouteScope::bind(source, execution, runtime_id.clone()).await?);
        scopes.insert(key, RegisteredScope { runtime_id, scope });
        Ok(())
    }

    /// Reserve scope capacity before sending, and serialize scope lookup with
    /// publication so a fast peer cannot race its parent's registration.
    pub(crate) async fn publish_parent(
        &self,
        source: &ConnectSender,
        execution: PinnedExecution,
        runtime_id: OpaqueId,
        send: impl Future<Output = Result<(), TransportError>>,
    ) -> Result<(), TransportError> {
        let key = (session_key(source), execution.invocation_id().clone());
        let mut scopes = self.scopes.lock().await;
        if scopes.contains_key(&key) {
            return Err(TransportError::DuplicateInvocation);
        }
        if scopes.len() >= self.max_scopes {
            return Err(TransportError::InvocationCapacity);
        }
        send.await?;
        // A terminal, expired parent or disconnect can win before binding.
        // The invocation was still sent; never report it as rejected or retry it.
        if let Ok(scope) = RouteScope::bind(source, execution, runtime_id.clone()).await {
            scopes.insert(
                key,
                RegisteredScope {
                    runtime_id,
                    scope: Arc::new(scope),
                },
            );
        }
        Ok(())
    }

    /// Resolve an untrusted parent ID on the exact stream bound to the envelope.
    /// The peer's runtime/task references can only rule out a match, never
    /// grant one or select a different scope. Pass the result via
    /// `Option::as_deref()` to `RouteDispatcher::dispatch`; that dispatcher checks
    /// the envelope's actual origin and rechecks the scope at enqueue.
    pub async fn resolve(&self, incoming: &IncomingRouteRequest) -> Option<Arc<RouteScope>> {
        let source = incoming.source();
        let parent = incoming.parent_invocation_id()?;
        let scope = self.parent_scope(source, parent).await?;
        scope.resolves(incoming).await.then_some(scope)
    }

    pub(crate) async fn parent_scope(
        &self,
        source: &ConnectSender,
        parent: &InvocationId,
    ) -> Option<Arc<RouteScope>> {
        Some(
            self.scopes
                .lock()
                .await
                .get(&(session_key(source), parent.clone()))?
                .scope
                .clone(),
        )
    }

    /// Release the scope for a parent that reached terminal on this session.
    pub async fn revoke_parent(&self, source: &ConnectSender, parent: &InvocationId) {
        let mut scopes = self.scopes.lock().await;
        let key = (session_key(source), parent.clone());
        if let Some(record) = scopes.get(&key) {
            record.scope.revoke().await;
            scopes.remove(&key);
        }
    }

    /// Release all scopes on the disconnected session, even on reconnect with
    /// the same wire generation ID. Callers must pass the old session's sender.
    pub async fn revoke_session(&self, source: &ConnectSender) {
        let session = session_key(source);
        self.revoke_matching(|key, _| key.0 == session).await;
    }

    /// Release scopes in an ended runtime across all sessions. The runtime ID
    /// must come from the owner's execution state and be unique for the owner epoch.
    pub async fn revoke_runtime(&self, runtime_id: &OpaqueId) {
        self.revoke_matching(|_, record| &record.runtime_id == runtime_id)
            .await;
    }

    async fn revoke_matching(&self, matches: impl Fn(&ScopeKey, &RegisteredScope) -> bool) {
        let mut scopes = self.scopes.lock().await;
        // Invalidate before removal so outstanding Arc handles cannot admit new
        // work. If this future is dropped, the owner can retry the same revoke.
        let mut revoked = Vec::new();
        for (key, record) in scopes.iter().filter(|(key, record)| matches(key, record)) {
            record.scope.revoke().await;
            revoked.push(key.clone());
        }
        for key in revoked {
            scopes.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ConnectRuntime, EventSender, InvocationOutputMode, InvocationTiming,
        route_dispatch::{RouteDispatchStatus, RouteDispatcher, receive},
        wire::{self, server_frame::Body},
    };
    use router_core::{ConnectAdmission, ProtocolVersion, ProtocolVersionRange};
    use startup_config::{
        CliOverrides, ConfigGenerationId, Limits, ModuleChange, ModuleConnection, ModuleDefinition,
        RawConfig, RawSource, RouteChange, RouteDefinition, ServingStartup, SourceProvenance,
        ValidatedSnapshot, resolve_startup,
    };
    use std::time::{Duration, Instant};
    use tokio::sync::{Semaphore, mpsc, watch};

    const MODULE: &str = "module";
    const GENERATION: &str = "generation";
    const OPERATION: &str = "op";
    const WAIT: Duration = Duration::from_secs(5);

    fn id(value: &str) -> wire::Id {
        wire::Id {
            value: value.into(),
        }
    }

    fn frame(body: Body, message: &str) -> wire::ServerFrame {
        wire::ServerFrame {
            protocol: Some(wire::ProtocolVersion { major: 1, minor: 0 }),
            connection_generation: Some(id(GENERATION)),
            message_id: Some(id(message)),
            body: Some(body),
        }
    }

    fn config() -> ValidatedSnapshot {
        resolve_startup(
            vec![RawSource {
                provenance: SourceProvenance::file("/router.json", "/router.json"),
                config: RawConfig {
                    modules: vec![ModuleChange::Add(ModuleDefinition {
                        id: MODULE.into(),
                        connection: ModuleConnection::Local {
                            program: "fixture".into(),
                            argv: vec![],
                            working_directory: None,
                        },
                        allowed_capabilities: [OPERATION.into()].into_iter().collect(),
                    })],
                    routes: vec![RouteChange::Add(RouteDefinition {
                        id: "route".into(),
                        source_module: MODULE.into(),
                        source_operation: OPERATION.into(),
                        target_module: MODULE.into(),
                        target_capability: OPERATION.into(),
                        target_operation: OPERATION.into(),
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

    fn schema() -> wire::SchemaDocument {
        let bytes =
            br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","additionalProperties":false}"#;
        let compiled = router_json_schema::CompiledSchema::compile(
            "schema",
            bytes,
            &router_json_schema::Limits::default(),
        )
        .unwrap();
        wire::SchemaDocument {
            utf8_json: bytes.to_vec(),
            schema_id: "schema".into(),
            schema_profile: router_json_schema::PROFILE_ID.into(),
            canonical_schema_digest: Some(wire::Digest {
                algorithm: "sha-256".into(),
                value: compiled.digest.to_vec(),
            }),
        }
    }

    // Drive admission and enqueue through the production Core/transport paths,
    // without a gRPC writer consuming the test queue.
    fn session(
        verified: bool,
    ) -> (
        ConnectSender,
        ServingStartup,
        mpsc::Receiver<crate::QueuedFrame>,
    ) {
        let config = config();
        let mut runtime = ConnectRuntime::new(ConnectAdmission::new(
            ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 0,
            },
            config.descriptor_policy(MODULE).unwrap(),
            router_json_schema::Limits::default(),
        ));
        runtime
            .process_server_frame(frame(
                Body::HandshakeAck(wire::HandshakeAck {
                    selected_protocol: Some(wire::ProtocolVersion { major: 1, minor: 0 }),
                    descriptor: Some(wire::CapabilityDescriptor {
                        module_id: MODULE.into(),
                        implementation_name: "fixture".into(),
                        implementation_version: "1".into(),
                        capabilities: vec![wire::Capability {
                            capability_id: OPERATION.into(),
                            semantic_version: "1.0".into(),
                        }],
                        operations: vec![wire::OperationDescriptor {
                            operation_id: OPERATION.into(),
                            semantic_version: "1.0".into(),
                            input_schema: Some(schema()),
                            output_schema: Some(schema()),
                            output_modes: vec!["unary".into()],
                            max_concurrency: 2,
                            ..Default::default()
                        }],
                        max_concurrency: 2,
                        ..Default::default()
                    }),
                    generation_id: Some(id(GENERATION)),
                    ..Default::default()
                }),
                "ack",
            ))
            .unwrap();
        runtime
            .process_server_frame(frame(
                Body::Ready(wire::Ready {
                    generation_id: Some(id(GENERATION)),
                }),
                "ready",
            ))
            .unwrap();
        let ready = runtime.admission().ready_generation().unwrap().clone();
        let pins = config
            .admit_startup(
                ConfigGenerationId::new("config").unwrap(),
                [(MODULE.into(), ready.clone())].into_iter().collect(),
            )
            .unwrap();
        let (sender, frames) = mpsc::channel(4);
        let (events, _) = mpsc::channel(4);
        let outbound_open = Arc::new(Mutex::new(true));
        let route_peer = if verified {
            Arc::new(ready.into())
        } else {
            Default::default()
        };
        let source = ConnectSender {
            diagnostics_connection_id: None,
            route_peer,
            route_cancels: Default::default(),
            transfer_grants: None,
            sender,
            byte_budget: Arc::new(Semaphore::new(16_384)),
            data_byte_quota: Arc::new(Semaphore::new(12_288)),
            data_frame_slots: Arc::new(Semaphore::new(3)),
            control_frame_slot: Arc::new(Semaphore::new(1)),
            invocation_slots: Arc::new(Semaphore::new(2)),
            max_frame_bytes: 16_384,
            max_outbound_bytes: 16_384,
            protocol: Arc::new(ProtocolVersion { major: 1, minor: 0 }.into()),
            generation_id: Arc::new(GENERATION.to_owned().into()),
            ready: Arc::new(true.into()),
            next_message: Default::default(),
            runtime: Arc::new(Mutex::new(runtime)),
            events: EventSender {
                invocation_order: Default::default(),
                route_changed: Default::default(),
                sender: events,
                byte_budget: Arc::new(Semaphore::new(16_384)),
                max_bytes: 16_384,
                failure_permit: Arc::new(Semaphore::new(1)),
                outbound_open: outbound_open.clone(),
                source_owner: None,
                transfer_grants: None,
            },
            active_permits: Default::default(),
            timing_changed: Default::default(),
            outbound_open,
            cancellation: watch::channel(false).0,
            writer_gate: Default::default(),
            writer_gate_started: Default::default(),
        };
        (source, pins, frames)
    }

    async fn parent(source: &ConnectSender, id: &str, deadline: Option<Instant>) -> InvocationId {
        let id = InvocationId::new(id).unwrap();
        source
            .runtime
            .lock()
            .await
            .register_dispatched_invocation_with_timing(
                id.clone(),
                OPERATION,
                InvocationOutputMode::Unary,
                InvocationTiming::new(deadline, Duration::ZERO),
            )
            .unwrap();
        id
    }

    async fn request(
        source: &ConnectSender,
        message: &str,
        parent: &InvocationId,
        runtime_id: &str,
    ) -> IncomingRouteRequest {
        let schema = schema();
        let mut runtime = source.runtime.lock().await;
        receive(
            frame(
                Body::RouteRequest(wire::RouteRequest {
                    request_id: Some(id(message)),
                    route_id: "route".into(),
                    causal: Some(wire::CausalContext {
                        parent_invocation_id: Some(id(parent.as_str())),
                        runtime_id: Some(id(runtime_id)),
                        remaining_budget_ms: u32::MAX,
                        ..Default::default()
                    }),
                    payload: Some(wire::JsonPayload {
                        utf8_json: b"{}".to_vec(),
                        schema_id: schema.schema_id,
                        schema_profile: schema.schema_profile,
                        schema_digest: schema.canonical_schema_digest,
                    }),
                    ..Default::default()
                }),
                message,
            ),
            &mut runtime,
            source,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn resolves_only_on_original_verified_admission() {
        let registry = RouteScopeRegistry::new(2).unwrap();
        let (source, pins, _source_frames) = session(true);
        let (reconnect, reconnect_pins, _reconnect_frames) = session(true);
        let (unverified, unverified_pins, _unverified_frames) = session(false);
        let id = parent(&source, "parent", None).await;
        parent(&reconnect, id.as_str(), None).await;
        parent(&unverified, id.as_str(), None).await;
        let runtime = OpaqueId::new("runtime").unwrap();
        let pin = pins.pin_invocation(id.clone());
        assert_eq!(
            registry
                .register(&reconnect, pin.clone(), runtime.clone())
                .await,
            Err(TransportError::AdmissionRejected)
        );
        assert_eq!(
            registry
                .register(
                    &unverified,
                    unverified_pins.pin_invocation(id.clone()),
                    runtime.clone()
                )
                .await,
            Err(TransportError::AdmissionRejected)
        );
        registry
            .register(&source, pin, runtime.clone())
            .await
            .unwrap();
        let good = request(&source, "good", &id, "runtime").await;
        let wrong_runtime = request(&source, "wrong-runtime", &id, "foreign").await;
        let foreign = request(&reconnect, "foreign", &id, "runtime").await;
        let resolved = registry.resolve(&good).await.unwrap();
        assert_eq!(resolved.execution().invocation_id(), &id);
        assert!(registry.resolve(&wrong_runtime).await.is_none());
        assert!(registry.resolve(&foreign).await.is_none());
        registry
            .register(
                &reconnect,
                reconnect_pins.pin_invocation(id.clone()),
                runtime,
            )
            .await
            .unwrap();
        source.cancellation.send_replace(true);
        assert!(registry.resolve(&good).await.is_none());
        registry.revoke_session(&source).await;
        assert!(registry.resolve(&foreign).await.is_some());
    }

    #[tokio::test]
    async fn bounded_registration_terminal_and_runtime_revocation() {
        assert!(matches!(
            RouteScopeRegistry::new(0),
            Err(TransportError::InvalidLimits)
        ));
        let registry = RouteScopeRegistry::new(2).unwrap();
        let (source, pins, mut source_frames) = session(true);
        let (other, other_pins, _other_frames) = session(true);
        let first = parent(&source, "first", None).await;
        let second = parent(&source, "second", None).await;
        let third = parent(&other, "third", None).await;
        let runtime = OpaqueId::new("runtime").unwrap();
        for id in [&first, &second] {
            registry
                .register(&source, pins.pin_invocation(id.clone()), runtime.clone())
                .await
                .unwrap();
        }
        assert_eq!(
            registry
                .register(&source, pins.pin_invocation(first.clone()), runtime.clone())
                .await,
            Err(TransportError::DuplicateInvocation)
        );
        assert_eq!(
            registry
                .register(
                    &other,
                    other_pins.pin_invocation(third.clone()),
                    runtime.clone()
                )
                .await,
            Err(TransportError::InvocationCapacity)
        );

        let terminal_request = request(&source, "terminal-request", &first, "runtime").await;
        source
            .runtime
            .lock()
            .await
            .process_server_frame(frame(
                Body::Terminal(wire::Terminal {
                    invocation_id: Some(id(first.as_str())),
                    outcome: Some(wire::TerminalOutcome {
                        outcome: wire::OutcomeKind::Succeeded as i32,
                        execution: wire::ExecutionKnowledge::Completed as i32,
                        ..Default::default()
                    }),
                }),
                "terminal",
            ))
            .unwrap();
        assert!(registry.resolve(&terminal_request).await.is_none());
        registry.revoke_parent(&source, &first).await;

        registry
            .register(
                &other,
                other_pins.pin_invocation(third.clone()),
                runtime.clone(),
            )
            .await
            .unwrap();
        let across_sessions = request(&other, "across-sessions", &third, "runtime").await;
        assert!(registry.resolve(&across_sessions).await.is_some());
        let pending = request(&source, "pending", &second, "runtime").await;
        let held = registry.resolve(&pending).await.unwrap();
        registry.revoke_runtime(&runtime).await;
        assert!(registry.resolve(&pending).await.is_none());
        assert!(registry.resolve(&across_sessions).await.is_none());

        let dispatcher = RouteDispatcher::new(1, WAIT).unwrap();
        assert_eq!(
            dispatcher
                .dispatch(&pending, Some(&held), Some(&source))
                .await,
            RouteDispatchStatus::Responded
        );
        let frame = source_frames.try_recv().unwrap();
        let Some(crate::ClientBody::RouteResponse(response)) = frame.frame.body else {
            panic!("revoked handle must not enqueue an invocation");
        };
        assert_eq!(
            response.outcome.unwrap().cause,
            wire::CauseCategory::PermissionDenied as i32
        );
    }

    #[tokio::test]
    async fn dispatch_budget_comes_from_parent_timing() {
        let registry = RouteScopeRegistry::new(2).unwrap();
        let (source, pins, mut frames) = session(true);
        let runtime = OpaqueId::new("runtime").unwrap();
        let expired = parent(&source, "expired", Some(Instant::now())).await;
        assert_eq!(
            registry
                .register(&source, pins.pin_invocation(expired), runtime.clone())
                .await,
            Err(TransportError::InvocationDeadline)
        );

        let parent_budget = Duration::from_secs(2);
        let deadline = Instant::now() + parent_budget;
        let live = parent(&source, "live", Some(deadline)).await;
        registry
            .register(&source, pins.pin_invocation(live.clone()), runtime)
            .await
            .unwrap();
        let incoming = request(&source, "request", &live, "runtime").await;
        let scope = registry.resolve(&incoming).await.unwrap();
        let dispatcher = RouteDispatcher::new(1, WAIT).unwrap();
        let dispatch = dispatcher.dispatch(&incoming, Some(&scope), Some(&source));
        tokio::pin!(dispatch);
        let queued = tokio::select! {
            frame = frames.recv() => frame.unwrap(),
            status = &mut dispatch => panic!("route finished before enqueue: {status:?}"),
        };
        let Some(crate::ClientBody::Invocation(invocation)) = queued.frame.body else {
            panic!("expected routed invocation");
        };
        let budget = invocation.causal.unwrap().remaining_budget_ms;
        assert!((1..=parent_budget.as_millis() as u32).contains(&budget));
        let child = InvocationId::new(invocation.invocation_id.unwrap().value).unwrap();
        let child_timing = source
            .runtime
            .lock()
            .await
            .invocation_lifecycle(&child)
            .unwrap()
            .timing()
            .unwrap();
        assert_eq!(child_timing.deadline(), Some(deadline));
    }
}
