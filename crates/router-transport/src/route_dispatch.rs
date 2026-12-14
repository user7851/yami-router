//! In-process owner of module-originated Connect calls. The instance supplies
//! authenticated sessions and router-owned invocation/runtime scopes.

use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Arc, Mutex, atomic::AtomicU64},
    time::Duration,
};

use router_core::{
    CauseCategory as Cause, DiagnosticEvent, DiagnosticSink, ExecutionKnowledge, InvocationStage,
    OpaqueId, OutcomeKind, TerminalOutcome,
};
use sha2::{Digest, Sha256};
use startup_config::{
    InvocationAdmissionError, PinnedExecution, RouteAdmissionError, TrustedRouteSource,
};

use super::*;

/// A validated envelope, bound to the exact stream that received it. Clones
/// share identity and cannot be redirected to a different response stream.
#[derive(Clone)]
pub struct IncomingRouteRequest(Arc<Incoming>);

struct Incoming {
    source: ConnectSender,
    request: wire::RouteRequest,
    id: OpaqueId,
    active_parent: Option<InvocationId>,
    authenticated: bool,
    cancellation: Arc<RouteCancellation>,
    cancel_tracking_full: bool,
}

#[derive(Default)]
pub(super) struct RouteCancelTracker {
    pending: Mutex<HashMap<OpaqueId, std::sync::Weak<RouteCancellation>>>,
    limit: usize,
}

impl RouteCancelTracker {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            limit,
            ..Self::default()
        }
    }

    fn track(&self, id: &OpaqueId) -> Option<Arc<RouteCancellation>> {
        let mut pending = self
            .pending
            .lock()
            .expect("route cancellation lock poisoned");
        pending.retain(|_, entry| entry.strong_count() != 0);
        if let Some(cancellation) = pending.get(id).and_then(std::sync::Weak::upgrade) {
            // Whichever retry claims dispatch uses the same wire cancellation intent.
            return Some(cancellation);
        }
        if pending.len() >= self.limit {
            return None;
        }
        let cancellation = Arc::new(RouteCancellation::default());
        pending.insert(id.clone(), Arc::downgrade(&cancellation));
        Some(cancellation)
    }

    fn get(&self, id: &OpaqueId) -> Option<Arc<RouteCancellation>> {
        self.pending
            .lock()
            .expect("route cancellation lock poisoned")
            .get(id)?
            .upgrade()
    }

    fn finish(&self, incoming: &IncomingRouteRequest) {
        let mut pending = self
            .pending
            .lock()
            .expect("route cancellation lock poisoned");
        if let Entry::Occupied(entry) = pending.entry(incoming.0.id.clone()) {
            if entry
                .get()
                .ptr_eq(&Arc::downgrade(&incoming.0.cancellation))
            {
                entry.remove();
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct RouteCancellation {
    requested: tokio::sync::Mutex<bool>,
    changed: tokio::sync::Notify,
}

impl RouteCancellation {
    pub(crate) async fn request(&self) {
        let mut requested = self.requested.lock().await;
        if !*requested {
            *requested = true;
            self.changed.notify_waiters();
        }
    }

    pub(crate) async fn wait(&self) {
        let changed = self.changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        if !self.is_requested().await {
            changed.await;
        }
    }

    pub(crate) async fn is_requested(&self) -> bool {
        *self.requested.lock().await
    }
}

impl fmt::Debug for IncomingRouteRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IncomingRouteRequest")
            .finish_non_exhaustive()
    }
}

impl PartialEq for IncomingRouteRequest {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl IncomingRouteRequest {
    /// The exact router-owned sender for the stream that received this envelope.
    pub fn source(&self) -> &ConnectSender {
        &self.0.source
    }

    /// An untrusted lookup hint. Passing the wrong scope to `dispatch` fails closed.
    pub fn parent_invocation_id(&self) -> Option<&InvocationId> {
        self.0.active_parent.as_ref()
    }

    /// Requested configuration key, for destination lookup only. Dispatch
    /// still checks authorization and the exact destination admission.
    pub fn route_id(&self) -> &str {
        &self.0.request.route_id
    }

    /// Request cancellation from the trusted in-process owner. This is an
    /// intent, not a terminal acknowledgement. On a negotiated stream, retries
    /// of the same request ID share the intent; reconnects never do.
    /// The owner must keep driving `RouteDispatcher::dispatch` to completion.
    pub async fn request_cancel(&self) {
        self.0.cancellation.request().await;
    }
}

pub(super) fn receive(
    frame: ServerFrame,
    runtime: &mut ConnectRuntime,
    source: &ConnectSender,
) -> Result<IncomingRouteRequest, RuntimeFrameError> {
    let frame = runtime
        .admission_mut()
        .validate_runtime_server_frame(frame)
        .map_err(RuntimeFrameError::Admission)?;
    let Some(wire::server_frame::Body::RouteRequest(request)) = frame.body else {
        return Err(RuntimeFrameError::UnexpectedFrameBody);
    };
    let id = request
        .request_id
        .as_ref()
        .and_then(|id| OpaqueId::new(&id.value).ok())
        .ok_or(RuntimeFrameError::InvalidInvocationId)?;
    let active_parent = request
        .causal
        .as_ref()
        .and_then(|causal| causal.parent_invocation_id.as_ref())
        .and_then(|id| InvocationId::new(&id.value).ok())
        .filter(|id| active(runtime, id));
    let verified = source.verified(runtime);
    let negotiated = verified.is_some_and(router_core::AdmittedGeneration::route_cancel_negotiated);
    let tracked = negotiated
        .then(|| source.route_cancels.track(&id))
        .flatten();
    let cancel_tracking_full = negotiated && tracked.is_none();
    Ok(IncomingRouteRequest(Arc::new(Incoming {
        source: source.clone(),
        request,
        id,
        active_parent,
        authenticated: verified.is_some(),
        cancellation: tracked.unwrap_or_default(),
        cancel_tracking_full,
    })))
}

pub(super) async fn receive_cancel(
    frame: ServerFrame,
    runtime: &mut ConnectRuntime,
    source: &ConnectSender,
) -> Result<(), RuntimeFrameError> {
    let frame = runtime
        .admission_mut()
        .validate_runtime_server_frame(frame)
        .map_err(RuntimeFrameError::Admission)?;
    let Some(wire::server_frame::Body::RouteCancel(cancel)) = frame.body else {
        return Err(RuntimeFrameError::UnexpectedFrameBody);
    };
    // Well-formed cancels outside the exact verified Ready admission are inert.
    if source.verified_route_cancel(runtime) {
        let id = cancel
            .request_id
            .as_ref()
            .and_then(|id| OpaqueId::new(&id.value).ok())
            .ok_or(RuntimeFrameError::InvalidInvocationId)?;
        if let Some(cancellation) = source.route_cancels.get(&id) {
            cancellation.request().await;
        }
    }
    Ok(())
}

fn active(runtime: &ConnectRuntime, id: &InvocationId) -> bool {
    runtime.invocation_lifecycle(id).is_some_and(|lifecycle| {
        lifecycle.cancellation_request().is_none()
            && matches!(
                lifecycle.stage(),
                InvocationStage::Dispatched | InvocationStage::Accepted | InvocationStage::Running
            )
    })
}

impl ConnectSession {
    /// Router-owner attestation: call only after independently verifying that
    /// the connector authenticated the configured module on this exact stream.
    /// Outbound authorization metadata and peer-supplied IDs are not proof.
    pub async fn bind_verified_route_peer(&self) -> Result<(), TransportError> {
        let sender = &self.sender;
        let open = sender.outbound_open.lock().await;
        let runtime = sender.runtime.lock().await;
        let ready = runtime
            .admission()
            .ready_generation()
            .filter(|_| *open && sender.connected())
            .ok_or(TransportError::NotReady)?;
        if ready.has_item_operations() {
            return Err(TransportError::AdmissionRejected);
        }
        let bound = sender.route_peer.get_or_init(|| ready.clone());
        if !ready.same_admission(bound) {
            return Err(TransportError::AdmissionRejected);
        }
        Ok(())
    }
}

impl ConnectSender {
    pub(super) fn verified_route_cancel(&self, runtime: &ConnectRuntime) -> bool {
        self.verified(runtime)
            .is_some_and(router_core::AdmittedGeneration::route_cancel_negotiated)
    }

    fn connected(&self) -> bool {
        !*self.cancellation.borrow() && !self.sender.is_closed()
    }

    pub(crate) fn verified<'a>(
        &self,
        runtime: &'a ConnectRuntime,
    ) -> Option<&'a router_core::AdmittedGeneration> {
        let ready = runtime.admission().ready_generation()?;
        (self.connected() && ready.same_admission(self.route_peer.get()?)).then_some(ready)
    }
}

/// A router-owned runtime's permission to issue calls from one pinned parent.
/// Keep this only while the owning runtime is active; `revoke` closes it even
/// if the parent invocation has not yet reached a terminal state.
pub struct RouteScope {
    source: ConnectSender,
    execution: PinnedExecution,
    runtime_id: OpaqueId,
    live: tokio::sync::Mutex<bool>,
    revoked: tokio::sync::Notify,
}

impl RouteScope {
    /// Original router-owned pin, used to select the exact destination admission.
    pub fn execution(&self) -> &PinnedExecution {
        &self.execution
    }

    /// The owner must pass the original execution pin and the runtime ID it
    /// assigned to the parent, never a pin or runtime ID derived from a request.
    pub async fn bind(
        source: &ConnectSender,
        execution: PinnedExecution,
        runtime_id: OpaqueId,
    ) -> Result<Self, TransportError> {
        let open = source.outbound_open.lock().await;
        let runtime = source.runtime.lock().await;
        let generation = source
            .verified(&runtime)
            .ok_or(TransportError::AdmissionRejected)?;
        if !*open || !pinned(&execution, generation) {
            return Err(TransportError::AdmissionRejected);
        }
        check_parent_timing(&runtime, execution.invocation_id())?;
        Ok(Self {
            source: source.clone(),
            execution,
            runtime_id,
            live: tokio::sync::Mutex::new(true),
            revoked: Default::default(),
        })
    }

    pub async fn revoke(&self) {
        *self.live.lock().await = false;
        self.revoked.notify_waiters();
    }

    pub(crate) async fn wait_revoked(&self) {
        let revoked = self.revoked.notified();
        tokio::pin!(revoked);
        revoked.as_mut().enable();
        if *self.live.lock().await {
            revoked.await;
        }
    }

    pub(crate) async fn live_parent<'a>(
        &self,
        runtime: &'a ConnectRuntime,
    ) -> Result<(&'a router_core::AdmittedGeneration, &'a str), Cause> {
        let generation = self
            .source
            .verified(runtime)
            .ok_or(Cause::PermissionDenied)?;
        let parent = self.execution.invocation_id();
        check_parent_timing(runtime, parent).map_err(|error| match error {
            TransportError::InvocationDeadline => Cause::Deadline,
            _ => Cause::PermissionDenied,
        })?;
        if !*self.live.lock().await {
            return Err(Cause::PermissionDenied);
        }
        let operation = runtime
            .invocation_operation(parent)
            .ok_or(Cause::PermissionDenied)?;
        Ok((generation, operation))
    }

    pub(crate) async fn lock_live(&self) -> tokio::sync::MutexGuard<'_, bool> {
        self.live.lock().await
    }

    pub(crate) async fn resolves(&self, incoming: &IncomingRouteRequest) -> bool {
        if !incoming.0.authenticated || !self.matches(&incoming.0) {
            return false;
        }
        let source = &self.source;
        let open = source.outbound_open.lock().await;
        let runtime = source.runtime.lock().await;
        *open
            && source.verified(&runtime).is_some()
            && check_parent_timing(&runtime, self.execution.invocation_id()).is_ok()
            && *self.live.lock().await
    }

    fn matches(&self, incoming: &Incoming) -> bool {
        Arc::ptr_eq(&self.source.runtime, &incoming.source.runtime)
            && incoming.active_parent.as_ref() == Some(self.execution.invocation_id())
            && incoming.request.causal.as_ref().is_some_and(|causal| {
                causal.parent_task_id.is_none()
                    && causal
                        .runtime_id
                        .as_ref()
                        .is_some_and(|id| id.value == self.runtime_id.as_str())
            })
    }
}

fn check_parent_timing(
    runtime: &ConnectRuntime,
    parent: &InvocationId,
) -> Result<(), TransportError> {
    if !active(runtime, parent) {
        return Err(TransportError::AdmissionRejected);
    }
    let timing = runtime
        .invocation_lifecycle(parent)
        .and_then(|parent| parent.timing())
        .ok_or(TransportError::AdmissionRejected)?;
    if timing.is_expired(tokio::time::Instant::now().into_std()) {
        return Err(TransportError::InvocationDeadline);
    }
    Ok(())
}

fn pinned(execution: &PinnedExecution, generation: &router_core::AdmittedGeneration) -> bool {
    execution
        .module(generation.handshake().descriptor().module_id())
        .is_some_and(|pin| generation.same_admission(pin.admitted()))
}

pub(super) struct DispatchGuard<'a> {
    scope: &'a RouteScope,
    route: &'a startup_config::PinnedRouteExecution,
    cancellation: &'a RouteCancellation,
}

impl DispatchGuard<'_> {
    pub(super) fn other_source(&self, target: &ConnectSender) -> Option<&ConnectSender> {
        (!Arc::ptr_eq(&target.runtime, &self.scope.source.runtime)).then_some(&self.scope.source)
    }

    pub(super) async fn check<'a>(
        &'a self,
        target: &ConnectSender,
        runtime: &ConnectRuntime,
        source_runtime: Option<&ConnectRuntime>,
        frame: &mut ClientFrame,
        timing: InvocationTiming,
    ) -> Result<
        (
            tokio::sync::MutexGuard<'a, bool>,
            tokio::sync::MutexGuard<'a, bool>,
        ),
        TransportError,
    > {
        let source_runtime = source_runtime.unwrap_or(runtime);
        let live = self.scope.live.lock().await;
        if !*live
            || self.scope.source.verified(source_runtime).is_none()
            || !active(source_runtime, self.scope.execution.invocation_id())
            || !target.verified(runtime).is_some_and(|generation| {
                generation.same_admission(self.route.target_generation().admitted())
            })
        {
            return Err(TransportError::AdmissionRejected);
        }
        let cancellation = self.cancellation.requested.lock().await;
        if *cancellation {
            return Err(TransportError::AdmissionRejected);
        }
        let now = tokio::time::Instant::now().into_std();
        if timing.is_expired(now) {
            return Err(TransportError::InvocationDeadline);
        }
        let Some(ClientBody::Invocation(invocation)) = &mut frame.body else {
            return Err(TransportError::InvalidInvocation);
        };
        let causal = invocation
            .causal
            .as_mut()
            .expect("route invocation causal context");
        // The size was reserved with UINT32_MAX for this field so rewriting
        // the remaining budget can never grow the queued frame.
        causal.remaining_budget_ms = timing
            .remaining_budget(now)
            .expect("route deadline")
            .as_millis()
            .clamp(1, u32::MAX as u128) as u32;
        // Both guards are held through registration and enqueue by the transport.
        Ok((live, cancellation))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RouteDispatchStatus {
    Responded,
    /// Same request already owns the response. Never starts another invocation.
    Duplicate,
    /// The same stream reused a request ID with different content and was closed.
    ProtocolConflict,
    /// Response could not be delivered on the original stream.
    SourceClosed,
    /// The exact outcome is available to the owner, but cannot be sent in a
    /// RouteResponse on the source's negotiated profile.
    OutcomeNotRepresentable(Box<TerminalOutcome>),
}

struct RequestRecord {
    envelope: std::sync::Weak<Incoming>,
    digest: [u8; 32],
    source: std::sync::Weak<tokio::sync::Mutex<ConnectRuntime>>,
}

/// Use one dispatcher for the owner epoch, including reconnects. Retains bounded
/// tombstones without eviction: at capacity new IDs fail closed, never re-execute
/// an old request. The instance owns polling, session selection, and shutdown.
pub struct RouteDispatcher {
    requests: Mutex<HashMap<(String, OpaqueId), RequestRecord>>,
    max_requests: usize,
    timeout: Duration,
    diagnostics: Option<Arc<DiagnosticSink>>,
}

static NEXT_ROUTED_INVOCATION: AtomicU64 = AtomicU64::new(0);

pub(crate) fn next_routed_invocation() -> Result<InvocationId, Cause> {
    // `try_update` is not available at the workspace MSRV.
    #[allow(deprecated)]
    let id = NEXT_ROUTED_INVOCATION
        .fetch_update(
            std::sync::atomic::Ordering::Relaxed,
            std::sync::atomic::Ordering::Relaxed,
            |next| next.checked_add(1),
        )
        .map_err(|_| Cause::ResourceExhausted)?;
    Ok(InvocationId::new(format!("router-route-{id}")).expect("valid router invocation ID"))
}

impl RouteDispatcher {
    pub fn new(max_requests: usize, timeout: Duration) -> Result<Self, TransportError> {
        if max_requests == 0
            || timeout.is_zero()
            || timeout > Duration::from_millis(u32::MAX.into())
        {
            return Err(TransportError::InvalidLimits);
        }
        Ok(Self {
            requests: Mutex::new(HashMap::new()),
            max_requests,
            timeout,
            diagnostics: None,
        })
    }

    pub(crate) fn with_diagnostics(mut self, diagnostics: Option<Arc<DiagnosticSink>>) -> Self {
        self.diagnostics = diagnostics;
        self
    }

    /// Own this future to completion and keep draining both sessions' event queues.
    /// Dropping it never allows a retry to dispatch again.
    pub async fn dispatch(
        &self,
        incoming: &IncomingRouteRequest,
        scope: Option<&RouteScope>,
        target: Option<&ConnectSender>,
    ) -> RouteDispatchStatus {
        self.dispatch_with_capacity(incoming, scope, target, true)
            .await
    }

    /// The owner supplies its nonblocking admission decision. If it could not
    /// acquire a dispatch permit, a fresh authenticated request is tombstoned
    /// and receives ResourceExhausted without dispatching. The caller must hold
    /// an acquired permit until this future returns.
    pub(crate) async fn dispatch_with_capacity(
        &self,
        incoming: &IncomingRouteRequest,
        scope: Option<&RouteScope>,
        target: Option<&ConnectSender>,
        has_capacity: bool,
    ) -> RouteDispatchStatus {
        let source = &incoming.0.source;
        let runtime = source.runtime.lock().await;
        let Some(ready) = runtime
            .admission()
            .ready_generation()
            .filter(|_| source.connected())
        else {
            return RouteDispatchStatus::SourceClosed;
        };
        let authenticated = incoming.0.authenticated && source.verified(&runtime).is_some();
        let can_send_cancelled = authenticated && ready.route_cancel_negotiated();
        let module = ready.handshake().descriptor().module_id().to_string();
        drop(runtime);

        let result = match self.claim(&module, incoming, authenticated) {
            Claim::New if !authenticated => Err(Cause::PermissionDenied),
            Claim::New if !has_capacity || incoming.0.cancel_tracking_full => {
                Err(Cause::ResourceExhausted)
            }
            Claim::New => self.execute(&incoming.0, scope, target).await,
            Claim::Duplicate => return RouteDispatchStatus::Duplicate,
            Claim::StreamConflict => {
                let _ = source.cancellation.send(true);
                return RouteDispatchStatus::ProtocolConflict;
            }
            Claim::Conflict => Err(Cause::ProtocolError),
            Claim::Unavailable => Ok(unknown(Cause::ResultExpired)),
            Claim::Full => Err(Cause::ResourceExhausted),
        };
        source.route_cancels.finish(incoming);
        let outcome = result.unwrap_or_else(rejected);
        if outcome.cause == Some(Cause::Cancelled) && !can_send_cancelled {
            return RouteDispatchStatus::OutcomeNotRepresentable(Box::new(outcome));
        }
        let Ok(wire_outcome) = wire::TerminalOutcome::try_from(&outcome) else {
            return RouteDispatchStatus::OutcomeNotRepresentable(Box::new(outcome));
        };
        let response = wire::RouteResponse {
            request_id: Some(Id {
                value: incoming.0.id.to_string(),
            }),
            outcome: Some(wire_outcome),
        };
        match tokio::time::timeout(self.timeout, source.send(Command::RouteResponse(response)))
            .await
        {
            Ok(Ok(())) => RouteDispatchStatus::Responded,
            _ => RouteDispatchStatus::SourceClosed,
        }
    }

    fn claim(&self, module: &str, incoming: &IncomingRouteRequest, authenticated: bool) -> Claim {
        let digest = Sha256::digest(incoming.0.request.encode_to_vec()).into();
        let mut requests = self.requests.lock().expect("route dedup lock poisoned");
        let full = requests.len() >= self.max_requests;
        // Unverified sessions can be rejected and deduplicated, but cannot
        // poison another session's authenticated module namespace.
        let namespace = if authenticated {
            module.to_owned()
        } else {
            format!("\0{:p}", Arc::as_ptr(&incoming.0.source.runtime))
        };
        match requests.entry((namespace, incoming.0.id.clone())) {
            Entry::Occupied(entry) => {
                let record = entry.get();
                if record.envelope.ptr_eq(&Arc::downgrade(&incoming.0)) {
                    Claim::Duplicate
                } else if record.digest != digest {
                    if record
                        .source
                        .ptr_eq(&Arc::downgrade(&incoming.0.source.runtime))
                    {
                        Claim::StreamConflict
                    } else {
                        Claim::Conflict
                    }
                } else if record
                    .source
                    .ptr_eq(&Arc::downgrade(&incoming.0.source.runtime))
                {
                    Claim::Duplicate
                } else {
                    Claim::Unavailable
                }
            }
            Entry::Vacant(_) if full => Claim::Full,
            Entry::Vacant(entry) => {
                entry.insert(RequestRecord {
                    envelope: Arc::downgrade(&incoming.0),
                    digest,
                    source: Arc::downgrade(&incoming.0.source.runtime),
                });
                Claim::New
            }
        }
    }

    async fn execute(
        &self,
        incoming: &Incoming,
        scope: Option<&RouteScope>,
        target: Option<&ConnectSender>,
    ) -> Result<TerminalOutcome, Cause> {
        let scope = scope
            .filter(|scope| scope.matches(incoming))
            .ok_or(Cause::PermissionDenied)?;
        let runtime = incoming.source.runtime.lock().await;
        let generation = incoming
            .source
            .verified(&runtime)
            .ok_or(Cause::PermissionDenied)?;
        let parent = scope.execution.invocation_id();
        if !active(&runtime, parent) || !*scope.live.lock().await {
            return Err(Cause::PermissionDenied);
        }
        let parent_timing = runtime
            .invocation_lifecycle(parent)
            .and_then(|parent| parent.timing())
            .ok_or(Cause::PermissionDenied)?;
        let operation = runtime
            .invocation_operation(parent)
            .ok_or(Cause::PermissionDenied)?;
        let payload = incoming
            .request
            .payload
            .as_ref()
            .ok_or(Cause::InvalidInput)?
            .into();
        let id = next_routed_invocation()?;
        let execution = scope.execution.for_invocation(id.clone());
        let admitted = execution
            .admit_route_request(
                TrustedRouteSource::new(generation, operation),
                &incoming.request.route_id,
                &payload,
            )
            .map_err(admission_cause)?;
        drop(runtime);
        if *incoming.cancellation.requested.lock().await {
            return Ok(cancelled_before_dispatch());
        }
        let target = target.ok_or(Cause::Unavailable)?;
        let now = tokio::time::Instant::now().into_std();
        let mut deadline = now + self.timeout;
        if let Some(parent_deadline) = parent_timing.deadline() {
            deadline = deadline.min(parent_deadline);
        }
        let timing = InvocationTiming::new(
            Some(deadline),
            parent_timing.cancellation_grace().min(self.timeout),
        );
        let route = admitted.route();
        let mut request = InvocationRequest::from_validated_route(route, admitted.input(), timing)
            .map_err(|_| Cause::Unsupported)?;
        request.invocation.causal = Some(wire::CausalContext {
            runtime_id: Some(Id {
                value: scope.runtime_id.to_string(),
            }),
            parent_invocation_id: Some(Id {
                value: parent.to_string(),
            }),
            remaining_budget_ms: u32::MAX,
            ..Default::default()
        });
        request.invocation.idempotency_key = incoming.request.idempotency_key.clone();
        Ok(self
            .execute_prepared(scope, target, route, request, &incoming.cancellation, false)
            .await)
    }

    pub(crate) async fn execute_prepared(
        &self,
        scope: &RouteScope,
        target: &ConnectSender,
        route: &startup_config::PinnedRouteExecution,
        request: InvocationRequest,
        cancellation: &RouteCancellation,
        retire: bool,
    ) -> TerminalOutcome {
        let id = route.execution().invocation_id();
        let parent = scope.execution.invocation_id();
        let guard = DispatchGuard {
            scope,
            route,
            cancellation,
        };
        let enqueue = target.send_body_guarded(
            ClientBody::Invocation(request.invocation.clone()),
            Some(request),
            None,
            Some(guard),
        );
        let result = tokio::select! {
            biased;
            _ = cancellation.wait() => return cancelled_before_dispatch(),
            result = enqueue => result,
        };
        match result {
            Ok(()) => {}
            // Cancellation can be recorded while enqueue is polling, before
            // it acquires the cancellation guard (and before registration).
            Err(TransportError::AdmissionRejected) if *cancellation.requested.lock().await => {
                return cancelled_before_dispatch();
            }
            Err(error) => {
                return rejected(match error {
                    TransportError::InvocationDeadline => Cause::Deadline,
                    TransportError::AdmissionRejected => Cause::PermissionDenied,
                    TransportError::InvocationCapacity
                    | TransportError::QueueFull
                    | TransportError::FrameTooLarge { .. } => Cause::ResourceExhausted,
                    _ => Cause::Unavailable,
                });
            }
        }
        // The exact target sender retains its router-owned attempt ID after close.
        let connection_id = target.diagnostics_connection_id;
        if let Some(sink) = &self.diagnostics {
            sink.record(DiagnosticEvent::route_enqueued(
                connection_id,
                id.clone(),
                parent.clone(),
            ));
        }
        let mut outcome = wait_for_target(target, id, cancellation).await;
        if retire {
            let mut runtime = target.runtime.lock().await;
            let runtime_id = router_core::RuntimeId::new(scope.runtime_id.as_str())
                .expect("same opaque ID format");
            outcome = target
                .retire_transfer_invocation(&mut runtime, &runtime_id, id)
                .unwrap_or(outcome);
            target
                .active_permits
                .lock()
                .expect("active permits lock poisoned")
                .remove(id.as_str());
        }
        if let Some(sink) = &self.diagnostics {
            sink.record(DiagnosticEvent::routed_invocation_terminal(
                connection_id,
                id.clone(),
                outcome.outcome,
                outcome.cause,
                outcome.execution,
            ));
        }
        outcome
    }
}

enum Claim {
    New,
    Duplicate,
    Conflict,
    StreamConflict,
    Unavailable,
    Full,
}

pub(crate) fn admission_cause(error: RouteAdmissionError) -> Cause {
    match error {
        RouteAdmissionError::InvalidInput(_) => Cause::InvalidInput,
        RouteAdmissionError::Destination(InvocationAdmissionError::UnknownRoute { .. }) => {
            Cause::RouteNotFound
        }
        RouteAdmissionError::Destination(_) => Cause::Unavailable,
        _ => Cause::PermissionDenied,
    }
}

pub(crate) fn rejected(cause: Cause) -> TerminalOutcome {
    route_outcome(OutcomeKind::Failed, cause, ExecutionKnowledge::NotStarted)
}

pub(crate) fn cancelled_before_dispatch() -> TerminalOutcome {
    route_outcome(
        OutcomeKind::Cancelled,
        Cause::Cancelled,
        ExecutionKnowledge::NotStarted,
    )
}

fn unknown(cause: Cause) -> TerminalOutcome {
    route_outcome(
        OutcomeKind::Unknown,
        cause,
        ExecutionKnowledge::PossiblyStarted,
    )
}

fn route_outcome(
    outcome: OutcomeKind,
    cause: Cause,
    execution: ExecutionKnowledge,
) -> TerminalOutcome {
    TerminalOutcome {
        outcome,
        cause: Some(cause),
        execution,
        result: None,
        safe_message: None,
        diagnostic_id: None,
        retry_hint: false,
        target_code_namespace: None,
        target_code: None,
    }
}

async fn wait_for_target(
    target: &ConnectSender,
    id: &InvocationId,
    cancellation: &RouteCancellation,
) -> TerminalOutcome {
    tokio::select! {
        biased;
        outcome = terminal_or_closed(target, id) => return outcome,
        _ = cancellation.wait() => {},
    }
    let send = target.send(Command::Cancel {
        invocation_id: id.clone(),
        reason: "route cancelled".into(),
    });
    tokio::select! {
        biased;
        outcome = terminal_or_closed(target, id) => outcome,
        _ = send => terminal_or_closed(target, id).await,
    }
}

fn terminal(runtime: &ConnectRuntime, id: &InvocationId) -> Option<TerminalOutcome> {
    runtime.invocation_lifecycle(id)?.terminal().cloned()
}

pub(crate) async fn terminal_or_closed(
    target: &ConnectSender,
    id: &InvocationId,
) -> TerminalOutcome {
    let mut cancellation = target.cancellation.subscribe();
    loop {
        let changed = target.events.route_changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();
        let open = target.outbound_open.lock().await;
        let runtime = target.runtime.lock().await;
        if let Some(outcome) = terminal(&runtime, id) {
            return outcome;
        }
        if !*open || !target.connected() || !runtime.admission().is_ready() {
            return unknown(Cause::TransportLost);
        }
        drop(runtime);
        drop(open);
        tokio::select! {
            _ = changed => {},
            _ = cancellation.changed() => {},
            _ = target.sender.closed() => {},
        }
    }
}
