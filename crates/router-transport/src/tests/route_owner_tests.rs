use super::source_event_tests::source_event;
use super::*;
use crate::route_owner::{
    RouteOwner, RouteOwnerLimits, RouteUpdateError, RouteUpdateLimits, RouteUpdates,
    VolatileSourceOptions,
};
use crate::session_registry::SessionRegistryError;
use router_core::{InvocationUpdate, OpaqueId};
use startup_config::{
    CliOverrides, ConfigGenerationId, ModuleChange, ModuleConnection, ModuleDefinition, RawConfig,
    RawSource, RouteChange, RouteDefinition, ServingStartup, SourceProvenance, ValidatedSnapshot,
    resolve_startup,
};
use std::time::Duration;
use tokio::time::timeout;
use wire::server_frame::Body;

const WAIT: Duration = Duration::from_secs(5);
const DISPATCH_TIMEOUT: Duration = Duration::from_secs(15);
const PARENT: &str = "router-parent";
const RUNTIME: &str = "router-runtime";
const ROUTE: &str = "a-to-b";
const INDEPENDENT: &str = "a-to-c";

fn id(value: &str) -> Id {
    Id {
        value: value.into(),
    }
}

fn snapshot() -> ValidatedSnapshot {
    snapshot_with_limits(None)
}

fn snapshot_with_limits(limits: Option<startup_config::Limits>) -> ValidatedSnapshot {
    snapshot_with_independent_operation(limits, "lookup")
}

fn snapshot_with_independent_operation(
    limits: Option<startup_config::Limits>,
    operation: &str,
) -> ValidatedSnapshot {
    snapshot_with_extra_route(limits, operation, false)
}

fn snapshot_with_extra_route(
    limits: Option<startup_config::Limits>,
    operation: &str,
    extra_route: bool,
) -> ValidatedSnapshot {
    let modules = ["module-a", "module-b", "module-c"]
        .into_iter()
        .map(|module| {
            ModuleChange::Add(ModuleDefinition {
                id: module.into(),
                connection: ModuleConnection::Local {
                    program: "fixture".into(),
                    argv: vec![],
                    working_directory: None,
                },
                allowed_capabilities: ["lookup".into()].into_iter().collect(),
            })
        })
        .collect();
    let routes = [
        (ROUTE, "module-a", "module-b"),
        (INDEPENDENT, "module-a", "module-c"),
    ]
    .into_iter()
    .chain(extra_route.then_some(("unselected", "module-a", "module-c")))
    .map(|(route, source, target)| {
        RouteChange::Add(RouteDefinition {
            id: route.into(),
            source_module: source.into(),
            source_operation: if route == INDEPENDENT {
                operation
            } else {
                "lookup"
            }
            .into(),
            target_module: target.into(),
            target_capability: "lookup".into(),
            target_operation: "lookup".into(),
        })
    })
    .collect();
    resolve_startup(
        vec![RawSource {
            provenance: SourceProvenance::file("/cfg/router.json", "/cfg/router.json"),
            config: RawConfig {
                modules,
                routes,
                model: None,
                limits,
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
    generation: &'static str,
    requests: mpsc::UnboundedReceiver<ClientFrame>,
    responses: mpsc::Sender<Result<ServerFrame, Status>>,
    ordered_source: bool,
    select_ordered_source: bool,
    select_causal_work: bool,
    select_causal_work_status: bool,
    target_input_schema: Option<wire::SchemaDocument>,
}

impl Peer {
    async fn ready(
        snapshot: &ValidatedSnapshot,
        module: &str,
        generation: &'static str,
    ) -> (ConnectSession, Self) {
        Self::ready_with_mode(snapshot, module, generation, "events").await
    }

    async fn ready_with_mode(
        snapshot: &ValidatedSnapshot,
        module: &str,
        generation: &'static str,
        mode: &str,
    ) -> (ConnectSession, Self) {
        let (mut session, mut peer) = Self::open(snapshot, module, generation, None).await;
        peer.send_ready_with_mode(module, &mut session, true, mode)
            .await;
        (session, peer)
    }

    async fn open(
        snapshot: &ValidatedSnapshot,
        module: &str,
        generation: &'static str,
        owner: Option<&RouteOwner>,
    ) -> (ConnectSession, Self) {
        Self::open_with_ordering(snapshot, module, generation, owner, false).await
    }

    async fn open_with_ordering(
        snapshot: &ValidatedSnapshot,
        module: &str,
        generation: &'static str,
        owner: Option<&RouteOwner>,
        ordered_source: bool,
    ) -> (ConnectSession, Self) {
        Self::open_with_profiles(snapshot, module, generation, owner, ordered_source, false).await
    }

    async fn open_with_profiles(
        snapshot: &ValidatedSnapshot,
        module: &str,
        generation: &'static str,
        owner: Option<&RouteOwner>,
        ordered_source: bool,
        causal_work: bool,
    ) -> (ConnectSession, Self) {
        let (client, requests, responses) = timeout(WAIT, in_process_client()).await.unwrap();
        let mut peer = Self {
            generation,
            requests,
            responses,
            ordered_source,
            select_ordered_source: ordered_source,
            select_causal_work: causal_work,
            select_causal_work_status: false,
            target_input_schema: None,
        };
        let session = open_fixture_session(
            client,
            snapshot,
            module,
            generation,
            owner,
            ordered_source,
            causal_work,
        );
        let ClientBody::Handshake(sent) = peer.next().await else {
            panic!("expected handshake");
        };
        if causal_work {
            assert!(sent.extensions.contains(&causal_work_profile()));
            assert!(sent.extensions.contains(&causal_work_status_profile()));
        }
        (session, peer)
    }

    async fn send_ready(&mut self, module: &str, session: &mut ConnectSession, verified: bool) {
        self.send_ready_with_mode(module, session, verified, "events")
            .await;
    }

    async fn send_ready_with_mode(
        &mut self,
        module: &str,
        session: &mut ConnectSession,
        verified: bool,
        mode: &str,
    ) {
        let generation = self.generation;
        let mut ack = ready_ack();
        if self.select_ordered_source {
            ack.selected_extensions.push(ordered_profile());
        }
        if self.select_causal_work {
            ack.selected_extensions.push(causal_work_profile());
        }
        if self.select_causal_work_status {
            ack.selected_extensions.push(causal_work_status_profile());
        }
        ack.generation_id = Some(id(generation));
        let descriptor = ack.descriptor.as_mut().unwrap();
        descriptor.module_id = module.into();
        descriptor.operations[0].output_modes = vec![mode.into()];
        if let Some(schema) = self.target_input_schema.take() {
            descriptor.operations[0].input_schema = Some(schema);
        }
        if self.ordered_source && module == "module-a" {
            let mut operation = descriptor.operations[0].clone();
            operation.operation_id = "other-event".into();
            descriptor.operations.push(operation);
        }
        self.send("ack", Body::HandshakeAck(ack)).await;
        self.send(
            "ready",
            Body::Ready(wire::Ready {
                generation_id: Some(id(generation)),
            }),
        )
        .await;
        for ready in [false, true] {
            assert!(matches!(
                timeout(WAIT, session.events.recv()).await.unwrap(),
                Some(SessionEvent::Runtime(update))
                    if *update == ConnectRuntimeUpdate::HandshakeProgress { ready }
            ));
        }
        // The fixture owns both endpoints of each loopback stream.
        if verified {
            timeout(WAIT, session.bind_verified_route_peer())
                .await
                .unwrap()
                .unwrap();
        }
    }

    async fn source_ack(&mut self, event: wire::SourceEvent, cause: wire::CauseCategory) {
        let event_id = event.event_id.clone();
        self.send("source", Body::SourceEvent(event)).await;
        let ClientBody::EventAck(ack) = self.next().await else {
            panic!("expected EventAck");
        };
        assert_eq!(ack.event_id, event_id);
        assert_eq!(ack.rejection_cause, cause as i32);
        assert_eq!(ack.accepted, cause == wire::CauseCategory::CauseUnspecified);
        assert_eq!(
            ack.ack_point,
            if ack.accepted {
                VOLATILE_SOURCE_EVENT_PROFILE
            } else {
                ""
            }
        );
    }

    async fn send(&self, message: &str, body: Body) {
        let mut frame = server_frame(body, message);
        frame.connection_generation = Some(id(self.generation));
        timeout(WAIT, self.responses.send(Ok(frame)))
            .await
            .unwrap()
            .unwrap();
    }

    async fn next(&mut self) -> ClientBody {
        timeout(WAIT, self.requests.recv())
            .await
            .expect("expected a client frame")
            .expect("Connect request stream closed")
            .body
            .unwrap()
    }

    async fn invocation(&mut self) -> wire::Invocation {
        let ClientBody::Invocation(invocation) = self.next().await else {
            panic!("expected Invocation on {}", self.generation);
        };
        invocation
    }

    async fn outcome(&mut self, request_id: &str) -> wire::TerminalOutcome {
        let ClientBody::RouteResponse(response) = self.next().await else {
            panic!("expected RouteResponse for {request_id}");
        };
        assert_eq!(response.request_id, Some(id(request_id)));
        response.outcome.unwrap()
    }

    async fn finish(&self, invocation: wire::Invocation) -> wire::TerminalOutcome {
        self.finish_with_name(invocation, "target-result").await
    }

    async fn finish_with_name(
        &self,
        invocation: wire::Invocation,
        name: &str,
    ) -> wire::TerminalOutcome {
        let mut result = invocation.input.expect("target invocation has JSON input");
        result.utf8_json = serde_json::to_vec(&serde_json::json!({"name": name})).unwrap();
        let outcome = wire::TerminalOutcome {
            outcome: wire::OutcomeKind::Succeeded as i32,
            execution: wire::ExecutionKnowledge::Completed as i32,
            result: Some(result),
            ..Default::default()
        };
        self.send(
            "terminal",
            Body::Terminal(wire::Terminal {
                invocation_id: invocation.invocation_id,
                outcome: Some(outcome.clone()),
            }),
        )
        .await;
        outcome
    }

    async fn assert_quiet(&mut self) {
        let next = timeout(Duration::from_millis(100), self.requests.recv()).await;
        assert!(
            next.is_err(),
            "expected {} to stay open and quiet: {next:?}",
            self.generation
        );
    }
}

fn open_fixture_session(
    client: ModuleLinkClient<tonic::transport::Channel>,
    snapshot: &ValidatedSnapshot,
    module: &str,
    generation: &str,
    owner: Option<&RouteOwner>,
    ordered_source: bool,
    causal_work: bool,
) -> ConnectSession {
    let mut policy = snapshot.descriptor_policy(module).unwrap();
    if ordered_source {
        policy.supported_extensions.insert(
            router_core::ORDERED_SOURCE_PROFILE_ID.into(),
            router_core::ORDERED_SOURCE_PROFILE_VERSION,
        );
    }
    if causal_work {
        crate::causal_work::CausalWorkOptIn::WithStatusAndCancel.allow_in(&mut policy);
    }
    let runtime = ConnectRuntime::new(router_core::ConnectAdmission::new(
        router_core::ProtocolVersionRange {
            major: 1,
            min_minor: 0,
            max_minor: 1,
        },
        policy,
        router_json_schema::Limits::default(),
    ));
    let mut handshake = test_handshake();
    handshake.configured_module_id = module.into();
    if ordered_source {
        handshake.extensions.push(ordered_profile());
    }
    let mut transport = ConnectTransport::new(TransportLimits::default())
        .unwrap()
        .with_route_requests();
    if causal_work {
        transport = transport
            .with_causal_work_opt_in(crate::causal_work::CausalWorkOptIn::WithStatusAndCancel);
    }
    if let Some(owner) = owner {
        owner
            .open_volatile_source(transport, client, None, handshake, generation, runtime)
            .unwrap()
    } else {
        transport.open(client, handshake, generation, runtime)
    }
}

#[path = "branch_group_tests.rs"]
mod branch_group_tests;
#[path = "causal_work_tests.rs"]
mod causal_work_tests;
#[path = "root_tests.rs"]
mod root_tests;

#[path = "source_routing_tests.rs"]
mod source_routing_tests;

struct Fixture {
    owner: RouteOwner,
    startup: ServingStartup,
    source: ConnectSender,
    a: Peer,
    b: Peer,
    c: Peer,
}

impl Fixture {
    async fn new() -> Self {
        Self::build(None).await.0
    }

    async fn with_updates(capacity: usize) -> (Self, RouteUpdates) {
        let (fixture, updates) =
            Self::build(Some(RouteUpdateLimits::new(capacity, 4096).unwrap())).await;
        (fixture, updates.unwrap())
    }

    async fn build(limits: Option<RouteUpdateLimits>) -> (Self, Option<RouteUpdates>) {
        Self::with_dispatch_capacity(limits, 4).await
    }

    async fn with_dispatch_capacity(
        limits: Option<RouteUpdateLimits>,
        max_dispatches: usize,
    ) -> (Self, Option<RouteUpdates>) {
        let snapshot = snapshot();
        let owner = RouteOwner::new(
            snapshot.clone(),
            RouteOwnerLimits {
                max_sessions: 3,
                max_scopes: 4,
                max_requests: 16,
                max_dispatches,
                timeout: DISPATCH_TIMEOUT,
            },
        )
        .unwrap();
        let ((a_session, a), (b_session, b), (c_session, c)) = tokio::join!(
            Peer::ready(&snapshot, "module-a", "generation-a"),
            Peer::ready(&snapshot, "module-b", "generation-b"),
            Peer::ready(&snapshot, "module-c", "generation-c"),
        );
        let source = a_session.sender.clone();
        let updates = if let Some(limits) = limits {
            let (_, updates) = timeout(
                WAIT,
                owner.attach_with_updates("module-a", a_session, limits),
            )
            .await
            .unwrap()
            .unwrap();
            Some(updates)
        } else {
            timeout(WAIT, owner.attach("module-a", a_session))
                .await
                .unwrap()
                .unwrap();
            None
        };
        for (module, session) in [("module-b", b_session), ("module-c", c_session)] {
            timeout(WAIT, owner.attach(module, session))
                .await
                .unwrap()
                .unwrap();
        }
        let startup = timeout(
            WAIT,
            owner.admit_startup(ConfigGenerationId::new("config-1").unwrap()),
        )
        .await
        .unwrap()
        .unwrap();
        let fixture = Self {
            owner,
            startup,
            source,
            a,
            b,
            c,
        };
        (fixture, updates)
    }

    async fn start_parent(&mut self) -> wire::Invocation {
        let pin = self
            .startup
            .admit_host_invocation(
                InvocationId::new(PARENT).unwrap(),
                "module-a",
                "lookup",
                "lookup",
            )
            .unwrap();
        timeout(
            WAIT,
            self.owner.start_parent(
                &self.source,
                &pin,
                test_invocation(PARENT),
                OpaqueId::new(RUNTIME).unwrap(),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        let invocation = self.a.invocation().await;
        assert_eq!(invocation.invocation_id, Some(id(PARENT)));
        invocation
    }

    async fn close(&mut self) {
        timeout(WAIT, self.owner.close())
            .await
            .expect("owner close must join its pumps");
    }
}

fn source_owner(snapshot: &ValidatedSnapshot, operation: &str) -> RouteOwner {
    source_owner_with_queue_bytes(snapshot, operation, 4096)
}

fn source_owner_with_queue_bytes(
    snapshot: &ValidatedSnapshot,
    operation: &str,
    queue_bytes: usize,
) -> RouteOwner {
    RouteOwner::new_with_volatile_source(
        snapshot.clone(),
        RouteOwnerLimits {
            max_sessions: 3,
            max_scopes: 4,
            max_requests: 16,
            max_dispatches: 4,
            timeout: DISPATCH_TIMEOUT,
        },
        config_generation(),
        VolatileSourceOptions {
            module_id: "module-a".into(),
            allowed_operations: [operation.into()].into_iter().collect(),
            limits: SourceEventLimits {
                queue_count: 1,
                queue_bytes,
                dedup_count: 2,
                dedup_bytes: 4096,
                dedup_retention: Duration::from_secs(60),
            },
        },
    )
    .unwrap()
}

fn config_generation() -> ConfigGenerationId {
    ConfigGenerationId::new("config-1").unwrap()
}

async fn attach_other_modules(owner: &RouteOwner, snapshot: &ValidatedSnapshot) -> (Peer, Peer) {
    let ((b, peer_b), (c, peer_c)) = tokio::join!(
        Peer::ready(snapshot, "module-b", "generation-b"),
        Peer::ready(snapshot, "module-c", "generation-c"),
    );
    for (module, session) in [("module-b", b), ("module-c", c)] {
        owner.attach(module, session).await.unwrap();
    }
    (peer_b, peer_c)
}

fn event(event_id: &str) -> wire::SourceEvent {
    source_event(event_id, br#"{"name":"source"}"#)
}

fn ordered_profile() -> wire::ExtensionProfile {
    let (major, minor) = router_core::ORDERED_SOURCE_PROFILE_VERSION;
    wire::ExtensionProfile {
        id: router_core::ORDERED_SOURCE_PROFILE_ID.into(),
        major,
        minor,
        required: false,
    }
}

fn causal_work_profile() -> wire::ExtensionProfile {
    let (major, minor) = router_core::CAUSAL_WORK_PROFILE_VERSION;
    wire::ExtensionProfile {
        id: router_core::CAUSAL_WORK_PROFILE_ID.into(),
        major,
        minor,
        required: false,
    }
}

fn causal_work_status_profile() -> wire::ExtensionProfile {
    let (major, minor) = router_core::CAUSAL_WORK_STATUS_PROFILE_VERSION;
    wire::ExtensionProfile {
        id: router_core::CAUSAL_WORK_STATUS_PROFILE_ID.into(),
        major,
        minor,
        required: false,
    }
}

fn ordered_owner(snapshot: &ValidatedSnapshot) -> RouteOwner {
    RouteOwner::new_with_ordered_source(
        snapshot.clone(),
        RouteOwnerLimits {
            max_sessions: 3,
            max_scopes: 4,
            max_requests: 16,
            max_dispatches: 4,
            timeout: DISPATCH_TIMEOUT,
        },
        config_generation(),
        VolatileSourceOptions {
            module_id: "module-a".into(),
            allowed_operations: ["lookup".into(), "other-event".into()]
                .into_iter()
                .collect(),
            limits: SourceEventLimits {
                queue_count: 2,
                queue_bytes: 4096,
                dedup_count: 16,
                dedup_bytes: 4096,
                dedup_retention: Duration::from_secs(60),
            },
        },
        [ROUTE.into(), INDEPENDENT.into()].into_iter().collect(),
    )
    .unwrap()
}

#[tokio::test]
async fn ordered_source_stops_only_the_affected_route_and_resets_on_replacement() {
    use wire::CauseCategory::CauseUnspecified;
    let snapshot = snapshot_with_independent_operation(None, "other-event");
    let mut owner = ordered_owner(&snapshot);
    let (mut session, mut peer) =
        Peer::open_with_ordering(&snapshot, "module-a", "generation-a", Some(&owner), true).await;
    peer.send_ready("module-a", &mut session, true).await;
    let registration = owner.attach_volatile_source(session).await.unwrap();
    let (mut b, mut c) = attach_other_modules(&owner, &snapshot).await;
    assert!(owner.take_ordered_source_events().is_none());
    let startup = owner.admit_startup(config_generation()).await.unwrap();
    assert!(owner.take_volatile_source_events().is_none());
    let mut reader = owner.take_ordered_source_events().unwrap();

    for (event_id, operation, sequence, expected) in [
        ("zero", "lookup", Some(0), Some((ROUTE, None))),
        ("zero", "lookup", None, None), // retained ID wins before processing
        ("one", "lookup", Some(1), Some((ROUTE, None))),
        (
            "other-before-gap",
            "other-event",
            Some(u64::MAX - 1),
            Some((INDEPENDENT, None)),
        ),
        (
            "new-id-same-sequence",
            "lookup",
            Some(1),
            Some((ROUTE, Some(router_core::CauseCategory::EventGap))),
        ),
        ("after-gap", "lookup", Some(2), None),
        (
            "other-after-gap",
            "other-event",
            Some(u64::MAX),
            Some((INDEPENDENT, None)),
        ),
        (
            "other-wrap",
            "other-event",
            Some(0),
            Some((INDEPENDENT, Some(router_core::CauseCategory::EventGap))),
        ),
    ] {
        let mut input = event(event_id);
        input.operation_id = operation.into();
        input.source_sequence = sequence;
        peer.source_ack(input.clone(), CauseUnspecified).await;
        if let Some((route, cause)) = expected {
            let issued = timeout(WAIT, reader.recv()).await.unwrap().unwrap();
            assert_eq!(issued.event(), &input);
            assert!(issued.registration().same_registration(&registration));
            assert!(
                issued
                    .generation()
                    .admitted()
                    .same_admission(startup.module("module-a").unwrap().admitted())
            );
            let [outcome] = issued.outcomes() else {
                panic!("expected one local route outcome")
            };
            assert_eq!(outcome.route(), snapshot.route(route).unwrap());
            assert_eq!(outcome.cause(), cause);
        }
    }
    peer.source_ack(event("discarded"), CauseUnspecified).await;
    drop(peer.responses);
    timeout(WAIT, owner.wait_for_retired_pump(2)).await.unwrap();
    assert!(reader.recv().await.is_none());
    assert!(b.requests.try_recv().is_err());
    assert!(c.requests.try_recv().is_err());

    let (mut session, mut peer) =
        Peer::open_with_ordering(&snapshot, "module-a", "generation-a", Some(&owner), true).await;
    peer.send_ready("module-a", &mut session, true).await;
    let replacement = owner.attach_volatile_source(session).await.unwrap();
    assert!(!registration.same_registration(&replacement));
    owner.admit_startup(config_generation()).await.unwrap();
    let mut reader = owner.take_ordered_source_events().unwrap();
    assert!(futures_util::poll!(std::pin::pin!(reader.recv())).is_pending());
    let mut missing = event("missing");
    missing.source_sequence = None;
    peer.source_ack(missing.clone(), CauseUnspecified).await;
    let gap = timeout(WAIT, reader.recv()).await.unwrap().unwrap();
    assert_eq!(gap.event(), &missing);
    assert_eq!(
        gap.outcomes()[0].cause(),
        Some(router_core::CauseCategory::EventGap)
    );
    drop(gap);
    let mut other = event("other-baseline");
    other.operation_id = "other-event".into();
    peer.source_ack(other, CauseUnspecified).await;
    let baseline = timeout(WAIT, reader.recv()).await.unwrap().unwrap();
    assert!(baseline.registration().same_registration(&replacement));
    assert!(
        !baseline
            .generation()
            .admitted()
            .same_admission(startup.module("module-a").unwrap().admitted())
    );
    assert_eq!(baseline.outcomes()[0].cause(), None);
    timeout(WAIT, owner.close()).await.unwrap();
}

#[tokio::test]
async fn ordered_source_requires_negotiation() {
    let snapshot = snapshot_with_independent_operation(None, "other-event");
    let mut owner = ordered_owner(&snapshot);
    let (mut session, mut peer) =
        Peer::open_with_ordering(&snapshot, "module-a", "generation-a", Some(&owner), true).await;
    peer.select_ordered_source = false;
    peer.send_ready("module-a", &mut session, true).await;
    owner.attach_volatile_source(session).await.unwrap();
    let (_b, _c) = attach_other_modules(&owner, &snapshot).await;
    assert!(matches!(
        owner.admit_startup(config_generation()).await,
        Err(SessionRegistryError::InvalidSourcePolicy)
    ));
    assert!(owner.take_ordered_source_events().is_none());
    timeout(WAIT, owner.close()).await.unwrap();
}

#[tokio::test]
async fn volatile_source_is_disabled_for_ordinary_attach() {
    let fixture = Fixture::new().await;
    let Fixture {
        mut owner, mut a, ..
    } = fixture;
    assert!(owner.take_volatile_source_events().is_none());
    a.source_ack(event("disabled"), wire::CauseCategory::Unavailable)
        .await;
    timeout(WAIT, owner.close()).await.unwrap();

    let snapshot = snapshot();
    let mut owner = source_owner(&snapshot, "lookup");
    let (session, _) = Peer::open(&snapshot, "module-a", "generation-a", Some(&owner)).await;
    assert!(matches!(
        owner.attach("module-a", session).await,
        Err(SessionRegistryError::MismatchedSession)
    ));
    timeout(WAIT, owner.close()).await.unwrap();
}

#[tokio::test]
async fn volatile_source_checks_ready_peer_and_rolls_back_invalid_policy() {
    let snapshot = snapshot();
    let mut owner = source_owner(&snapshot, "absent-operation");
    let (session, _peer) = Peer::open(&snapshot, "module-a", "generation-a", Some(&owner)).await;
    assert!(matches!(
        owner.attach_volatile_source(session).await,
        Err(SessionRegistryError::NotReady)
    ));
    owner.close().await;

    let mut owner = source_owner(&snapshot, "absent-operation");
    let (mut session, mut peer) =
        Peer::open(&snapshot, "module-a", "generation-a", Some(&owner)).await;
    peer.send_ready("module-a", &mut session, false).await;
    assert!(matches!(
        owner.attach_volatile_source(session).await,
        Err(SessionRegistryError::UnverifiedPeer)
    ));
    assert!(owner.take_volatile_source_events().is_none());
    owner.close().await;

    let mut owner = source_owner(&snapshot, "absent-operation");
    let (mut session, mut peer) =
        Peer::open(&snapshot, "module-a", "generation-a", Some(&owner)).await;
    peer.send_ready("module-a", &mut session, true).await;
    owner.attach_volatile_source(session).await.unwrap();
    let (_b, _c) = attach_other_modules(&owner, &snapshot).await;
    assert!(matches!(
        owner.admit_startup(config_generation()).await,
        Err(SessionRegistryError::InvalidSourcePolicy)
    ));
    assert!(owner.take_volatile_source_events().is_none());
    timeout(WAIT, owner.close()).await.unwrap();
}

#[tokio::test]
async fn volatile_source_fifo_uses_exact_pin_and_bounds_delivery() {
    use wire::CauseCategory::*;
    let snapshot = snapshot();
    let mut owner = source_owner(&snapshot, "lookup");
    let (mut session, mut peer) =
        Peer::open(&snapshot, "module-a", "generation-a", Some(&owner)).await;
    peer.send_ready("module-a", &mut session, true).await;
    assert!(session.take_source_events().is_none());
    let registration = owner.attach_volatile_source(session).await.unwrap();
    let (_b, _c) = attach_other_modules(&owner, &snapshot).await;
    assert!(owner.take_volatile_source_events().is_none());
    let first = event("first");
    peer.source_ack(first.clone(), Unavailable).await;

    let startup = owner.admit_startup(config_generation()).await.unwrap();
    let mut forbidden = event("denied");
    forbidden.operation_id = "other".into();
    peer.source_ack(forbidden, PermissionDenied).await;
    peer.source_ack(source_event("bad-json", br#"{"name":42}"#), ProtocolError)
        .await;
    peer.source_ack(first.clone(), CauseUnspecified).await;
    peer.source_ack(first.clone(), CauseUnspecified).await;
    peer.source_ack(
        source_event("first", br#"{"name":"changed"}"#),
        ProtocolError,
    )
    .await;
    let mut second = event("second");
    second.source_sequence = None;
    peer.source_ack(second.clone(), ResourceExhausted).await;

    let mut reader = owner.take_volatile_source_events().unwrap();
    assert!(owner.take_volatile_source_events().is_none());
    let issued = timeout(WAIT, reader.recv()).await.unwrap().unwrap();
    assert_eq!(issued.event(), &first);
    assert!(issued.registration().same_registration(&registration));
    assert_eq!(
        issued.generation().config_generation_id(),
        &config_generation()
    );
    assert!(
        issued
            .generation()
            .admitted()
            .same_admission(startup.module("module-a").unwrap().admitted())
    );
    peer.source_ack(second.clone(), CauseUnspecified).await;
    assert!(futures_util::poll!(std::pin::pin!(reader.recv())).is_pending());
    drop(issued);
    let second_issued = timeout(WAIT, reader.recv()).await.unwrap().unwrap();
    assert_eq!(second_issued.event(), &second);
    peer.source_ack(event("dedup-full"), ResourceExhausted)
        .await;
    timeout(WAIT, owner.close()).await.unwrap();
    assert!(reader.recv().await.is_none());
    assert_eq!(second_issued.event(), &second);
}

#[tokio::test]
async fn volatile_source_queue_bytes_and_owner_drop_discard_pending() {
    use wire::CauseCategory::*;
    let snapshot = snapshot();
    let mut frame = server_frame(Body::SourceEvent(event("fits")), "source");
    frame.connection_generation = Some(id("generation-a"));
    let owner = source_owner_with_queue_bytes(&snapshot, "lookup", frame.encoded_len());
    let (mut session, mut peer) =
        Peer::open(&snapshot, "module-a", "generation-a", Some(&owner)).await;
    peer.send_ready("module-a", &mut session, true).await;
    owner.attach_volatile_source(session).await.unwrap();
    let (_b, _c) = attach_other_modules(&owner, &snapshot).await;
    owner.admit_startup(config_generation()).await.unwrap();
    peer.source_ack(event("does-not-fit"), ResourceExhausted)
        .await;
    peer.source_ack(event("fits"), CauseUnspecified).await;
    let mut reader = owner.take_volatile_source_events().unwrap();
    drop(owner);
    assert!(timeout(WAIT, reader.recv()).await.unwrap().is_none());
}

#[tokio::test]
async fn volatile_source_driver_retirement_discards_fifo_and_never_replays() {
    use wire::CauseCategory::CauseUnspecified;
    let snapshot = snapshot();
    let mut owner = source_owner(&snapshot, "lookup");
    let (mut session, mut peer) =
        Peer::open(&snapshot, "module-a", "generation-a", Some(&owner)).await;
    peer.send_ready("module-a", &mut session, true).await;
    let old_registration = owner.attach_volatile_source(session).await.unwrap();
    let (_b, _c) = attach_other_modules(&owner, &snapshot).await;
    owner.admit_startup(config_generation()).await.unwrap();
    let mut old_reader = owner.take_volatile_source_events().unwrap();
    peer.source_ack(event("issued"), CauseUnspecified).await;
    let issued = timeout(WAIT, old_reader.recv()).await.unwrap().unwrap();
    peer.source_ack(event("discarded"), CauseUnspecified).await;
    drop(peer.responses);
    // Pending even with a queued event: the first delivery still owns its slot.
    assert!(timeout(WAIT, old_reader.recv()).await.unwrap().is_none());
    let (client, _, _) = in_process_client().await;
    assert!(matches!(
        owner.open_volatile_source(
            ConnectTransport::new(TransportLimits::default()).unwrap(),
            client,
            None,
            test_handshake(),
            "generation-a",
            test_runtime_pending(),
        ),
        Err(SessionRegistryError::AtCapacity)
    ));
    drop(issued);
    timeout(WAIT, owner.wait_for_retired_pump(2)).await.unwrap();
    let (mut session, mut peer) =
        Peer::open(&snapshot, "module-a", "generation-a", Some(&owner)).await;
    peer.send_ready("module-a", &mut session, true).await;
    let registration = owner.attach_volatile_source(session).await.unwrap();
    assert!(!registration.same_registration(&old_registration));
    owner.admit_startup(config_generation()).await.unwrap();
    let mut reader = owner.take_volatile_source_events().unwrap();
    assert!(futures_util::poll!(std::pin::pin!(reader.recv())).is_pending());
    peer.source_ack(event("discarded"), CauseUnspecified).await;
    let issued = timeout(WAIT, reader.recv()).await.unwrap().unwrap();
    assert!(issued.registration().same_registration(&registration));
    drop(issued);
    let (ended, ()) = timeout(WAIT, async { tokio::join!(reader.recv(), owner.close()) })
        .await
        .unwrap();
    assert!(ended.is_none());
    assert!(old_reader.recv().await.is_none());
}

#[tokio::test]
async fn route_owner_delivers_parent_updates_in_order_and_closes_explicitly() {
    let (mut fixture, mut updates) = Fixture::with_updates(3).await;
    let invocation = fixture.start_parent().await;
    fixture
        .a
        .send(
            "started",
            Body::Started(wire::Started {
                invocation_id: invocation.invocation_id.clone(),
            }),
        )
        .await;
    fixture
        .a
        .send(
            "event",
            Body::OperationEvent(wire::OperationEvent {
                invocation_id: invocation.invocation_id.clone(),
                sequence: 1,
                event_kind: "progress".into(),
                payload: invocation.input.clone(),
                data: vec![],
            }),
        )
        .await;
    let expected = fixture.a.finish(invocation).await;
    assert_eq!(
        timeout(WAIT, updates.recv()).await.unwrap(),
        Ok(InvocationUpdate::Started(
            InvocationId::new(PARENT).unwrap()
        ))
    );
    assert!(
        matches!(timeout(WAIT, updates.recv()).await.unwrap().unwrap(),
            InvocationUpdate::OperationEvent { invocation_id, sequence: 1, .. }
            if invocation_id.as_str() == PARENT
        )
    );
    assert!(
        matches!(timeout(WAIT, updates.recv()).await.unwrap().unwrap(),
            InvocationUpdate::Terminal { invocation_id, outcome, .. }
            if invocation_id.as_str() == PARENT
                && outcome.outcome == router_core::OutcomeKind::Succeeded
                && outcome.result.as_ref().map(|result| &result.utf8_json)
                    == expected.result.as_ref().map(|result| &result.utf8_json)
        )
    );

    fixture.close().await;
    assert_eq!(
        timeout(WAIT, updates.recv()).await.unwrap(),
        Err(RouteUpdateError::Closed)
    );
}

#[tokio::test]
async fn route_owner_reports_lost_terminal_without_stalling_same_session() {
    let (mut fixture, mut updates) = Fixture::with_updates(1).await;
    let invocation = fixture.start_parent().await;
    fixture
        .a
        .send(
            "accepted",
            Body::Accepted(wire::Accepted {
                invocation_id: invocation.invocation_id.clone(),
            }),
        )
        .await;
    fixture.a.finish(invocation).await;
    fixture
        .a
        .send(
            "after-terminal",
            Body::RouteRequest(request("late", ROUTE, RUNTIME)),
        )
        .await;

    // Do not read the host queue until the pump proves it read past the
    // dropped terminal. The same Connect session still responds to routes.
    let late = fixture.a.outcome("late").await;
    assert_eq!(late.cause, wire::CauseCategory::PermissionDenied as i32);
    assert_eq!(
        timeout(WAIT, updates.recv()).await.unwrap(),
        Ok(InvocationUpdate::Accepted(
            InvocationId::new(PARENT).unwrap()
        ))
    );
    for _ in 0..2 {
        assert_eq!(
            timeout(WAIT, updates.recv()).await.unwrap(),
            Err(RouteUpdateError::Overflow)
        );
    }
    fixture.close().await;
}

#[tokio::test]
async fn route_owner_preserves_transport_loss_terminal_before_failure() {
    let (mut fixture, mut updates) = Fixture::with_updates(1).await;
    fixture.start_parent().await;
    timeout(
        WAIT,
        fixture
            .a
            .responses
            .send(Err(Status::unavailable("lost source"))),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        matches!(timeout(WAIT, updates.recv()).await.unwrap().unwrap(),
            InvocationUpdate::Terminal { invocation_id, outcome, .. }
            if invocation_id.as_str() == PARENT && outcome.cause == Some(router_core::CauseCategory::TransportLost)
        )
    );
    assert_eq!(
        timeout(WAIT, updates.recv()).await.unwrap(),
        Err(RouteUpdateError::SessionFailed(TransportFailure::Grpc(
            GrpcFailure::Unavailable
        )))
    );
    fixture.close().await;
}

fn request(request_id: &str, route_id: &str, runtime_id: &str) -> wire::RouteRequest {
    wire::RouteRequest {
        request_id: Some(id(request_id)),
        route_id: route_id.into(),
        payload: test_invocation(PARENT).invocation.input,
        causal: Some(wire::CausalContext {
            runtime_id: Some(id(runtime_id)),
            parent_invocation_id: Some(id(PARENT)),
            remaining_budget_ms: 1,
            traceparent: "peer-supplied".into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[tokio::test]
async fn owner_dispatch_capacity_is_shared_across_targets() {
    let (mut fixture, _) = Fixture::with_dispatch_capacity(None, 1).await;
    fixture.start_parent().await;
    fixture
        .a
        .send("held", Body::RouteRequest(request("held", ROUTE, RUNTIME)))
        .await;
    let held = fixture.b.invocation().await;

    let denied = request("over-capacity", INDEPENDENT, RUNTIME);
    fixture
        .a
        .send("over-capacity", Body::RouteRequest(denied.clone()))
        .await;
    let outcome = fixture.a.outcome("over-capacity").await;
    assert_eq!(outcome.outcome, wire::OutcomeKind::Failed as i32);
    assert_eq!(outcome.cause, wire::CauseCategory::ResourceExhausted as i32);
    assert_eq!(
        outcome.execution,
        wire::ExecutionKnowledge::NotStarted as i32
    );

    let outcome = fixture.b.finish(held).await;
    assert_eq!(fixture.a.outcome("held").await, outcome);
    let mut fresh = request("fresh", INDEPENDENT, RUNTIME);
    fresh.payload.as_mut().unwrap().utf8_json = br#"{"name":"fresh"}"#.to_vec();
    fixture
        .a
        .send("fresh", Body::RouteRequest(fresh.clone()))
        .await;
    let call = fixture.c.invocation().await;
    assert_eq!(call.input, fresh.payload);
    fixture.a.send("retry", Body::RouteRequest(denied)).await;
    // A later response on the same stream establishes that the retry was
    // handled; the duplicate must not send a response of its own.
    fixture
        .a
        .send(
            "barrier",
            Body::RouteRequest(request("barrier", ROUTE, RUNTIME)),
        )
        .await;
    assert_eq!(
        fixture.a.outcome("barrier").await.cause,
        wire::CauseCategory::ResourceExhausted as i32
    );
    let outcome = fixture.c.finish(call).await;
    assert_eq!(fixture.a.outcome("fresh").await, outcome);
    fixture.close().await;
    // Check for any unexpected response or target invocation without sleeping.
    assert!(fixture.a.requests.try_recv().is_err());
    assert!(fixture.b.requests.try_recv().is_err());
    assert!(fixture.c.requests.try_recv().is_err());
}

// D-01: Drive the whole exchange using only owner entry points and wire frames.
#[tokio::test]
async fn route_owner_correlates_one_target_invocation_and_response() {
    let mut fixture = Fixture::new().await;
    fixture.start_parent().await;
    let request = request("allowed", ROUTE, RUNTIME);
    fixture
        .a
        .send("request", Body::RouteRequest(request.clone()))
        .await;
    let invocation = fixture.b.invocation().await;
    let target_id = invocation
        .invocation_id
        .as_ref()
        .expect("router assigns a target ID");
    assert_ne!(target_id, &id(PARENT));
    assert_ne!(Some(target_id), request.request_id.as_ref());
    assert_eq!(invocation.operation_id, "lookup");
    assert_eq!(invocation.input, request.payload);
    let causal = invocation.causal.as_ref().unwrap();
    assert_eq!(causal.runtime_id, Some(id(RUNTIME)));
    assert_eq!(causal.parent_invocation_id, Some(id(PARENT)));
    assert!(causal.traceparent.is_empty());
    assert!(
        causal.remaining_budget_ms > 1
            && causal.remaining_budget_ms <= DISPATCH_TIMEOUT.as_millis() as u32
    );

    fixture
        .a
        .send("duplicate", Body::RouteRequest(request))
        .await;
    let terminal = fixture.b.finish(invocation).await;
    assert_eq!(fixture.a.outcome("allowed").await, terminal);
    tokio::join!(
        fixture.a.assert_quiet(),
        fixture.b.assert_quiet(),
        fixture.c.assert_quiet()
    );
    fixture.close().await;
}

// D-02: A valid route and live parent on the same verified stream do not
// authorize a peer-supplied runtime ID that differs from the owner's scope.
#[tokio::test]
async fn route_owner_refuses_forged_runtime_without_invoking_target() {
    let mut fixture = Fixture::new().await;
    fixture.start_parent().await;
    fixture
        .a
        .send(
            "forged",
            Body::RouteRequest(request("denied", ROUTE, "forged-runtime")),
        )
        .await;
    let denied = fixture.a.outcome("denied").await;
    assert_eq!(denied.cause, wire::CauseCategory::PermissionDenied as i32);
    assert_eq!(
        denied.execution,
        wire::ExecutionKnowledge::NotStarted as i32
    );
    fixture.b.assert_quiet().await;
    fixture.close().await;
}

// D-08 and C-08: The same owner distinguishes before/after enqueue and
// keeps a concurrent invocation on another module alive when the first target disconnects.
#[tokio::test]
async fn route_owner_distinguishes_target_loss_and_keeps_independent_route_serving() {
    let mut fixture = Fixture::new().await;
    fixture.start_parent().await;
    fixture
        .a
        .send(
            "in-flight",
            Body::RouteRequest(request("after-send", ROUTE, RUNTIME)),
        )
        .await;
    fixture.b.invocation().await;
    fixture
        .a
        .send(
            "independent",
            Body::RouteRequest(request("still-serving", INDEPENDENT, RUNTIME)),
        )
        .await;
    let independent = fixture.c.invocation().await;
    timeout(
        WAIT,
        fixture
            .b
            .responses
            .send(Err(Status::unavailable("fixture lost target"))),
    )
    .await
    .unwrap()
    .unwrap();

    let lost = fixture.a.outcome("after-send").await;
    assert_eq!(lost.outcome, wire::OutcomeKind::Unknown as i32);
    assert_eq!(lost.cause, wire::CauseCategory::TransportLost as i32);
    assert_eq!(
        lost.execution,
        wire::ExecutionKnowledge::PossiblyStarted as i32
    );

    fixture
        .a
        .send(
            "missing-target",
            Body::RouteRequest(request("before-send", ROUTE, RUNTIME)),
        )
        .await;
    let missing = fixture.a.outcome("before-send").await;
    assert_eq!(missing.outcome, wire::OutcomeKind::Failed as i32);
    assert_eq!(missing.cause, wire::CauseCategory::Unavailable as i32);
    assert_eq!(
        missing.execution,
        wire::ExecutionKnowledge::NotStarted as i32
    );

    let terminal = fixture.c.finish(independent).await;
    assert_eq!(fixture.a.outcome("still-serving").await, terminal);
    fixture.close().await;
}
