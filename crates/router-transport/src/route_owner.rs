//! Rust owner for inter-module Connect routing. Connectors still own peer
//! verification and deployment policy; this owner runs the admitted streams.

pub(crate) mod roots;
pub(crate) mod source_routing;
mod updates;
pub(crate) mod volatile_source;

pub use roots::{
    BranchGroupError, BranchGroupHandle, BranchGroupRequest, BranchGroupStatus, BranchStatus,
    RoutedBranch,
};
pub use roots::{ChildContext, ChildError, ChildHandle, ChildProfile, ChildRequest};
pub use roots::{RootError, RootHandle, RootRequest, RootState, RootStatus};
pub use router_runtime::{BranchJoin, JoinPolicy};
use source_routing::SourceRouting;
pub use source_routing::{
    SourceRouteOrdering, SourceRouteReport, SourceRouteReports, SourceRoutingOptions,
};
use updates::UpdateSink;
pub use updates::{RouteUpdateError, RouteUpdateLimits, RouteUpdates};
use volatile_source::VolatileSource;
pub use volatile_source::{
    OrderedSourceEvent, OrderedSourceEvents, OrderedSourceRouteOutcome, VolatileSourceEvent,
    VolatileSourceEvents, VolatileSourceOptions,
};

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use futures_util::stream::{FuturesUnordered, StreamExt};
use router_core::{ConnectRuntimeUpdate, DiagnosticSink, InvocationUpdate, OpaqueId};
use startup_config::{ConfigGenerationId, PinnedRouteExecution, ServingStartup, ValidatedSnapshot};
use tokio::{
    sync::{Mutex, Semaphore, watch},
    task::JoinHandle,
    time::timeout,
};

use crate::{
    ConnectReceiver, ConnectSender, ConnectSession, ConnectTransport, Handshake, InvocationRequest,
    ModuleLinkClient, SessionEvent, TransportError,
    causal_work::CausalWorkOptIn,
    route_dispatch::{IncomingRouteRequest, RouteDispatcher},
    route_scopes::RouteScopeRegistry,
    session_registry::{SessionRegistration, SessionRegistry, SessionRegistryError},
};

pub struct RouteOwnerLimits {
    pub max_sessions: usize,
    pub max_scopes: usize,
    pub max_requests: usize,
    pub max_dispatches: usize,
    pub timeout: Duration,
}

pub struct RouteOwner {
    state: Arc<State>,
    pumps: Mutex<Vec<JoinHandle<()>>>,
    close: watch::Sender<bool>,
    max_sessions: usize,
    volatile_source: Option<VolatileSource>,
    source_routing: Option<SourceRouting>,
}

struct State {
    roots: roots::Roots,
    groups: roots::BranchGroups,
    sessions: Mutex<SessionRegistry>,
    scopes: RouteScopeRegistry,
    dispatcher: RouteDispatcher,
    diagnostics: Option<Arc<DiagnosticSink>>,
    dispatch_slots: Semaphore,
    wire_work_slots: Semaphore,
    wire_status_slots: Semaphore,
    timeout: Duration,
}

impl RouteOwner {
    /// Prepare Connect startup for a configured module on this child-enabled
    /// owner. Use the returned transport and runtime with the same handshake.
    /// After Ready, independently attest the peer on that stream before `attach`.
    /// This sets up negotiation only; it does not confer route or task authority.
    pub async fn prepare_causal_work_connect(
        &self,
        transport: ConnectTransport,
        handshake: &Handshake,
        opt_in: CausalWorkOptIn,
    ) -> Result<(ConnectTransport, router_core::ConnectRuntime), TransportError> {
        if !self.state.roots.has_child_profile()
            || handshake.extensions.iter().any(|extension| {
                extension.id == router_core::CAUSAL_WORK_PROFILE_ID
                    || extension.id == router_core::CAUSAL_WORK_STATUS_PROFILE_ID
            })
        {
            return Err(TransportError::AdmissionRejected);
        }
        let version = handshake
            .supported_protocol
            .as_ref()
            .ok_or(TransportError::InvalidFrame)?;
        let sessions = self.state.sessions.lock().await;
        let snapshot = sessions.snapshot();
        let mut policy = snapshot
            .descriptor_policy(&handshake.configured_module_id)
            .ok_or(TransportError::AdmissionRejected)?;
        opt_in.allow_in(&mut policy);
        let limits = snapshot
            .schema_limits()
            .map_err(|_| TransportError::InvalidLimits)?;
        let runtime = router_core::ConnectRuntime::new(router_core::ConnectAdmission::new(
            router_core::ProtocolVersionRange {
                major: version.major,
                min_minor: version.min_minor,
                max_minor: version.max_minor,
            },
            policy,
            limits,
        ));
        Ok((
            transport
                .with_route_requests()
                .with_causal_work_opt_in(opt_in),
            runtime,
        ))
    }

    pub fn new(
        snapshot: ValidatedSnapshot,
        limits: RouteOwnerLimits,
    ) -> Result<Self, TransportError> {
        Self::new_with_diagnostics(snapshot, limits, None)
    }

    /// Set the combined capacity for live runtimes, retained results and expiry
    /// markers. Full capacity rejects new roots without evicting old ones.
    pub fn new_with_root_capacity(
        snapshot: ValidatedSnapshot,
        limits: RouteOwnerLimits,
        max_root_records: usize,
    ) -> Result<Self, TransportError> {
        Self::build(snapshot, limits, max_root_records, None, None)
    }

    /// Share the owner's bounded diagnostics sink with its Connect transports.
    pub fn new_with_diagnostics(
        snapshot: ValidatedSnapshot,
        limits: RouteOwnerLimits,
        diagnostics: Option<Arc<DiagnosticSink>>,
    ) -> Result<Self, TransportError> {
        Self::build(snapshot, limits, 256, diagnostics, None)
    }

    /// Enable one explicitly configured local child profile for this owner epoch.
    pub fn new_with_child_profile(
        snapshot: ValidatedSnapshot,
        limits: RouteOwnerLimits,
        profile: ChildProfile,
    ) -> Result<Self, TransportError> {
        Self::new_with_child_profile_and_diagnostics(snapshot, limits, profile, None)
    }

    /// Enable a trusted local child profile and optionally record owner diagnostics.
    pub fn new_with_child_profile_and_diagnostics(
        snapshot: ValidatedSnapshot,
        limits: RouteOwnerLimits,
        profile: ChildProfile,
        diagnostics: Option<Arc<DiagnosticSink>>,
    ) -> Result<Self, TransportError> {
        Self::build(snapshot, limits, 256, diagnostics, Some(profile))
    }

    fn build(
        snapshot: ValidatedSnapshot,
        limits: RouteOwnerLimits,
        max_root_records: usize,
        diagnostics: Option<Arc<DiagnosticSink>>,
        child_profile: Option<ChildProfile>,
    ) -> Result<Self, TransportError> {
        if !(1..=Semaphore::MAX_PERMITS).contains(&limits.max_dispatches) {
            return Err(TransportError::InvalidLimits);
        }
        let roots =
            roots::Roots::new(&snapshot, &limits, max_root_records, child_profile.as_ref())?;
        let groups = roots::BranchGroups::new(&snapshot, &limits, diagnostics.clone());
        let sessions = SessionRegistry::new(snapshot, limits.max_sessions)
            .map_err(|_| TransportError::InvalidLimits)?;
        Ok(Self {
            state: Arc::new(State {
                roots,
                groups,
                sessions: Mutex::new(sessions),
                scopes: RouteScopeRegistry::new(limits.max_scopes)?,
                dispatcher: RouteDispatcher::new(limits.max_requests, limits.timeout)?
                    .with_diagnostics(diagnostics.clone()),
                diagnostics,
                dispatch_slots: Semaphore::new(limits.max_dispatches),
                wire_work_slots: Semaphore::new(limits.max_dispatches),
                wire_status_slots: Semaphore::new(limits.max_dispatches),
                timeout: limits.timeout,
            }),
            pumps: Mutex::new(Vec::new()),
            close: watch::channel(false).0,
            max_sessions: limits.max_sessions,
            volatile_source: None,
            source_routing: None,
        })
    }

    /// Freeze a single volatile source policy with the startup snapshot and
    /// config generation. `new` leaves source delivery disabled.
    pub fn new_with_volatile_source(
        snapshot: ValidatedSnapshot,
        limits: RouteOwnerLimits,
        config_generation: ConfigGenerationId,
        options: VolatileSourceOptions,
    ) -> Result<Self, SessionRegistryError> {
        Self::new_with_source_routes(snapshot, limits, config_generation, options, None)
    }

    /// Enable local ordered consumption for the named routes in this snapshot.
    /// The source must negotiate `ordered-source` 1.0 before startup activates it.
    pub fn new_with_ordered_source(
        snapshot: ValidatedSnapshot,
        limits: RouteOwnerLimits,
        config_generation: ConfigGenerationId,
        options: VolatileSourceOptions,
        route_ids: std::collections::BTreeSet<String>,
    ) -> Result<Self, SessionRegistryError> {
        Self::new_with_source_routes(
            snapshot,
            limits,
            config_generation,
            options,
            Some(
                route_ids
                    .into_iter()
                    .map(|id| (id, SourceRouteOrdering::Ordered))
                    .collect(),
            ),
        )
    }

    /// Route accepted source events using only the named startup routes. The
    /// returned best-effort reports are local processing outcomes, never ACKs.
    pub fn new_with_source_routing(
        snapshot: ValidatedSnapshot,
        limits: RouteOwnerLimits,
        config_generation: ConfigGenerationId,
        options: SourceRoutingOptions,
    ) -> Result<(Self, SourceRouteReports), SessionRegistryError> {
        let mut owner = Self::new_with_source_routes(
            snapshot,
            limits,
            config_generation,
            options.source,
            Some(options.routes),
        )?;
        let (routing, reports) = SourceRouting::new(options.report_capacity)?;
        owner.source_routing = Some(routing);
        Ok((owner, reports))
    }

    fn new_with_source_routes(
        snapshot: ValidatedSnapshot,
        limits: RouteOwnerLimits,
        config_generation: ConfigGenerationId,
        options: VolatileSourceOptions,
        routes: Option<BTreeMap<String, SourceRouteOrdering>>,
    ) -> Result<Self, SessionRegistryError> {
        let source = VolatileSource::new(&snapshot, config_generation, options, routes)?;
        let mut owner =
            Self::new(snapshot, limits).map_err(|_| SessionRegistryError::InvalidCapacity)?;
        owner.volatile_source = Some(source);
        Ok(owner)
    }

    /// Open the configured source on the connector's stream, reserving the sole
    /// source budget before opening it. The connector must independently verify
    /// the peer on this stream and bind that attestation after Ready, before
    /// calling `attach_volatile_source`. Authorization here is outbound only.
    pub fn open_volatile_source(
        &self,
        mut transport: ConnectTransport,
        client: ModuleLinkClient<tonic::transport::Channel>,
        authorization: Option<tonic::metadata::MetadataValue<tonic::metadata::Ascii>>,
        handshake: Handshake,
        generation_id: impl Into<String>,
        runtime: router_core::ConnectRuntime,
    ) -> Result<ConnectSession, SessionRegistryError> {
        let source = self
            .volatile_source
            .as_ref()
            .ok_or(SessionRegistryError::InvalidSourcePolicy)?;
        if handshake.configured_module_id != source.config.module_id.as_ref() {
            return Err(SessionRegistryError::UnknownModule);
        }
        let gate = source.reserve(transport.limits.max_frame_bytes)?;
        transport.source_events = Some(source.config.clone());
        transport.source_owner = Some(gate);
        Ok(transport.with_route_requests().open_with_auth(
            client,
            authorization,
            handshake,
            generation_id,
            runtime,
            Duration::from_secs(15),
        ))
    }

    /// Attach the paused FIFO opened by this owner. It remains paused until
    /// `admit_startup` pins this exact Ready admission.
    pub async fn attach_volatile_source(
        &self,
        session: ConnectSession,
    ) -> Result<SessionRegistration, SessionRegistryError> {
        let source = self
            .volatile_source
            .as_ref()
            .ok_or(SessionRegistryError::InvalidSourcePolicy)?;
        if !session
            .source_owner
            .as_ref()
            .is_some_and(|gate| source.owns(gate))
        {
            return Err(SessionRegistryError::MismatchedSession);
        }
        self.attach_inner(&source.config.module_id, session, None)
            .await
    }

    /// Take the single reader for the currently pinned source attachment.
    pub fn take_volatile_source_events(&self) -> Option<VolatileSourceEvents> {
        self.volatile_source.as_ref()?.take_events(false)
    }

    /// Take the sole local reader on the activated ordered source admission.
    pub fn take_ordered_source_events(&self) -> Option<OrderedSourceEvents> {
        if self.source_routing.is_some() {
            return None;
        }
        self.volatile_source
            .as_ref()?
            .take_events(true)
            .map(OrderedSourceEvents)
    }

    #[cfg(test)]
    pub(crate) async fn wait_for_source_fifo(&self) {
        while !self
            .volatile_source
            .as_ref()
            .expect("test source")
            .is_fifo_empty()
        {
            tokio::task::yield_now().await;
        }
    }

    #[cfg(test)]
    pub(crate) async fn wait_for_retired_pump(&self, remaining: usize) {
        loop {
            if self
                .pumps
                .lock()
                .await
                .iter()
                .filter(|task| !task.is_finished())
                .count()
                == remaining
            {
                return;
            }
            tokio::task::yield_now().await;
        }
    }

    /// Attach a Ready, independently verified session opened with route requests
    /// enabled. The routing pump takes its Connect event receiver.
    pub async fn attach(
        &self,
        configured_module_id: &str,
        session: ConnectSession,
    ) -> Result<SessionRegistration, SessionRegistryError> {
        if session.source_owner.is_some() {
            return Err(SessionRegistryError::MismatchedSession);
        }
        self.attach_inner(configured_module_id, session, None).await
    }

    /// Like [`Self::attach`], also return the sole host update receiver for
    /// this attachment. It sees all invocation updates (including internal
    /// routed calls) on this exact session, without replay or reconnect.
    /// Hosts interested in their own calls should correlate invocation IDs
    /// on this receiver. Handshake, server events and route requests stay
    /// internal. Overflow ends only the subscription, never the session.
    pub async fn attach_with_updates(
        &self,
        configured_module_id: &str,
        session: ConnectSession,
        limits: RouteUpdateLimits,
    ) -> Result<(SessionRegistration, RouteUpdates), SessionRegistryError> {
        if session.source_owner.is_some() {
            return Err(SessionRegistryError::MismatchedSession);
        }
        let (sink, updates) = UpdateSink::channel(limits);
        let registration = self
            .attach_inner(configured_module_id, session, Some(sink))
            .await?;
        Ok((registration, updates))
    }

    async fn attach_inner(
        &self,
        configured_module_id: &str,
        mut session: ConnectSession,
        updates: Option<UpdateSink>,
    ) -> Result<SessionRegistration, SessionRegistryError> {
        let mut pumps = self.pumps.lock().await;
        pumps.retain(|task| !task.is_finished());
        if *self.close.borrow() {
            return Err(SessionRegistryError::NotReady);
        }
        if pumps.len() >= self.max_sessions {
            return Err(SessionRegistryError::AtCapacity);
        }
        let sender = session.sender.clone();
        let events = session.take_events();
        let mut sessions = self.state.sessions.lock().await;
        if *self.close.borrow() {
            return Err(SessionRegistryError::NotReady);
        }
        let registration = sessions.register(configured_module_id, session).await?;
        drop(sessions);
        pumps.push(tokio::spawn(pump(
            self.state.clone(),
            registration.clone(),
            sender,
            events,
            updates,
            self.close.subscribe(),
        )));
        Ok(registration)
    }

    pub async fn admit_startup(
        &self,
        config_generation: ConfigGenerationId,
    ) -> Result<ServingStartup, SessionRegistryError> {
        if *self.close.borrow() {
            return Err(SessionRegistryError::NotReady);
        }
        let sessions = self.state.sessions.lock().await;
        if *self.close.borrow() {
            return Err(SessionRegistryError::NotReady);
        }
        let Some(source) = &self.volatile_source else {
            return sessions.admit_startup(config_generation).await;
        };
        let result = async {
            if source.config_generation != config_generation {
                return Err(SessionRegistryError::InvalidSourcePolicy);
            }
            let startup = sessions.admit_startup(config_generation).await?;
            if self.source_routing.is_some() {
                source_routing::validate_targets(source, &startup)?;
            }
            sessions.activate_source(&startup, &source.config).await?;
            if let Some(routing) = &self.source_routing {
                if let Some(events) = source.take_events(true) {
                    routing.start(self.state.clone(), startup.clone(), events);
                }
            }
            Ok(startup)
        }
        .await;
        if result.is_err() {
            source.stop();
            self.close.send_replace(true);
            sessions.request_close();
        }
        result
    }

    /// Dispatch a host-owned parent and publish its trusted route scope. The
    /// parent's timing must already include the owning runtime's deadline.
    /// The `host-root-` runtime and invocation ID prefix is reserved for `start_root`.
    pub async fn start_parent(
        &self,
        source: &ConnectSender,
        route: &PinnedRouteExecution,
        mut request: InvocationRequest,
        runtime_id: OpaqueId,
    ) -> Result<(), TransportError> {
        if roots::is_root_id(runtime_id.as_str())
            || roots::is_root_id(route.execution().invocation_id().as_str())
        {
            return Err(TransportError::AdmissionRejected);
        }
        if *self.close.borrow() || !self.state.sessions.lock().await.owns(source) {
            return Err(TransportError::NotReady);
        }
        request
            .invocation
            .causal
            .get_or_insert_with(Default::default)
            .runtime_id = Some(crate::Id {
            value: runtime_id.to_string(),
        });
        self.state
            .scopes
            .publish_parent(source, route.execution().clone(), runtime_id, async {
                timeout(self.state.timeout, source.send_admitted(route, request))
                    .await
                    .map_err(|_| TransportError::InvocationDeadline)?
            })
            .await
    }

    /// Stop admission from a host-owned runtime. Target invocations already
    /// sent still follow the dispatcher's ordinary terminal and deadline rules.
    pub async fn revoke_runtime(&self, runtime_id: &OpaqueId) {
        self.state.scopes.revoke_runtime(runtime_id).await;
        self.revoke_runtime_transfers(
            &router_core::RuntimeId::new(runtime_id.as_str()).expect("same opaque ID format"),
        )
        .await;
    }

    async fn revoke_runtime_transfers(&self, runtime_id: &router_core::RuntimeId) {
        let sessions = self.state.sessions.lock().await.transfer_senders();
        for sender in sessions {
            sender.revoke_transfer_runtime(runtime_id).await;
        }
    }

    pub async fn close(&mut self) {
        self.state.roots.begin_close();
        self.state.groups.begin_close().await;
        if let Some(source) = &self.volatile_source {
            source.stop();
        }
        // Keep pumps running during grace. If the bound elapses, disconnect
        // to settle remaining roots from Core using their actual send state.
        let _ = timeout(self.state.roots.shutdown_budget(), async {
            tokio::join!(self.state.roots.drained(), self.state.groups.drained());
        })
        .await;
        self.close.send_replace(true);
        self.state.sessions.lock().await.request_close();
        self.state.roots.drained().await;
        self.state.groups.drained().await;
        self.state.roots.shutdown();
        while let Some(task) = self.pumps.get_mut().last_mut() {
            let _ = task.await;
            self.pumps.get_mut().pop();
        }
        if let Some(routing) = &mut self.source_routing {
            routing.join().await;
        }
        self.source_routing.take();
    }
}

impl Drop for RouteOwner {
    fn drop(&mut self) {
        self.state.roots.begin_close();
        if let Some(source) = &self.volatile_source {
            source.stop();
        }
        self.close.send_replace(true);
    }
}

async fn pump(
    state: Arc<State>,
    registration: SessionRegistration,
    source: ConnectSender,
    mut events: ConnectReceiver,
    mut updates: Option<UpdateSink>,
    mut close: watch::Receiver<bool>,
) {
    let mut inflight = FuturesUnordered::new();
    let mut wire_work = FuturesUnordered::new();
    let mut wire_overflow = None;
    // At most one overload response per stream can wait for control capacity.
    // Keep polling admitted work while backpressuring additional inbound frames.
    let mut overflow = None;
    while !*close.borrow() {
        tokio::select! {
            _ = close.changed() => break,
            _ = inflight.next(), if !inflight.is_empty() => {},
            _ = wire_work.next(), if !wire_work.is_empty() => {},
            _ = async { if let Some(job) = &mut wire_overflow { job.await; } }, if wire_overflow.is_some() => {
                wire_overflow = None;
            }
            _ = async { if let Some(job) = &mut overflow { job.await; } }, if overflow.is_some() => {
                overflow = None;
            }
            event = events.recv(), if overflow.is_none() && wire_overflow.is_none() => match event {
                Some(SessionEvent::CausalWork(incoming)) => {
                    // A child notice waiter can hold its work slot for the
                    // child's lifetime; cancellation must still be admitted.
                    let slots = if incoming.is_status() { &state.wire_status_slots } else { &state.wire_work_slots };
                    let work = roots::WireWork::new(&source, *incoming, close.clone());
                    match slots.try_acquire() {
                        Ok(permit) => wire_work.push(work.run(&state, Some(permit))),
                        Err(_) => wire_overflow = Some(Box::pin(work.run(&state, None))),
                    }
                }
                Some(SessionEvent::RouteRequest(incoming)) => {
                    match state.dispatch_slots.try_acquire() {
                        Ok(permit) => inflight.push(state.dispatch(*incoming, Some(permit))),
                        Err(_) => overflow = Some(Box::pin(state.dispatch(*incoming, None))),
                    }
                }
                Some(SessionEvent::Runtime(update)) => {
                    if let ConnectRuntimeUpdate::Invocation(update) = *update {
                        if let InvocationUpdate::Terminal { invocation_id, .. } = &update {
                            state.scopes.revoke_parent(&source, invocation_id).await;
                        }
                        updates = updates.and_then(|sink| sink.publish(update));
                    }
                }
                Some(SessionEvent::Failure(failure)) => {
                    if let Some(sink) = updates.take() {
                        sink.finish(RouteUpdateError::SessionFailed(failure));
                    }
                    break;
                }
                None => break,
            }
        }
    }
    drop(wire_work);
    drop(wire_overflow);
    drop(updates);
    drop(events);
    let retired = state.sessions.lock().await.remove(&registration);
    state.scopes.revoke_session(&source).await;
    if let Some(session) = retired {
        let _ = session.join().await;
    }
    // Already enqueued routes must continue driving target terminal and grace
    // even if the source goes away. Never replay them onto another connection.
    while inflight.next().await.is_some() {}
}

impl State {
    async fn dispatch(
        &self,
        incoming: IncomingRouteRequest,
        permit: Option<tokio::sync::SemaphorePermit<'_>>,
    ) {
        let (scope, target) = if permit.is_some() {
            let scope = self.scopes.resolve(&incoming).await;
            let target = match &scope {
                Some(scope) => {
                    self.sessions
                        .lock()
                        .await
                        .target(scope.execution(), incoming.route_id())
                        .await
                }
                None => None,
            };
            (scope, target)
        } else {
            (None, None)
        };
        self.dispatcher
            .dispatch_with_capacity(
                &incoming,
                scope.as_deref(),
                target.as_ref(),
                permit.is_some(),
            )
            .await;
    }
}
