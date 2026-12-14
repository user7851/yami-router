#![forbid(unsafe_code)]

use std::fmt;

use futures_core::Stream;
use futures_util::StreamExt;
use prost::Message;
use router_core::{
    ConnectRuntime, ConnectRuntimeUpdate, InvocationId, InvocationOutputMode, InvocationTiming,
    RuntimeFrameError,
};
use router_protocol::v1::{
    self as wire, ClientFrame, Handshake, Id, Invocation, ServerFrame,
    client_frame::Body as ClientBody, module_link_client::ModuleLinkClient,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tonic::{Request, Status, transport::Channel};

mod diagnostics;
mod invocation_timer;
pub mod transfer_grants;
use diagnostics::ConnectDiagnostics;
use router_core::{DiagnosticKind, DiagnosticSink};
use transfer_grants::{GrantWriter, PendingGrant, SessionGrants, TransferGrants};

pub mod causal_work;
pub mod route_dispatch;
pub mod route_owner;
pub mod route_scopes;
pub mod session_registry;

mod source_events;
use route_owner::volatile_source::SourceGate;
pub use source_events::{
    AcceptedSourceEvent, SourceEventLimits, SourceEventReceiver, VOLATILE_SOURCE_EVENT_PROFILE,
};
use source_events::{SourceEventConfig, SourceEvents};

pub const DEFAULT_MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub const DEFAULT_OUTBOUND_FRAMES: usize = 64;
pub const DEFAULT_OUTBOUND_BYTES: usize = 8 * 1024 * 1024;
pub const DEFAULT_INBOUND_UPDATES: usize = 64;
pub const DEFAULT_INBOUND_BYTES: usize = 8 * 1024 * 1024;
pub const DEFAULT_ACTIVE_INVOCATIONS: usize = 64;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransportLimits {
    pub max_frame_bytes: usize,
    pub max_inline_data_bytes: u64,
    pub outbound_frames: usize,
    pub outbound_bytes: usize,
    pub inbound_updates: usize,
    pub inbound_bytes: usize,
    pub active_invocations: usize,
}

impl Default for TransportLimits {
    fn default() -> Self {
        let config = startup_config::Limits::default();
        Self {
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            max_inline_data_bytes: config.inline_binary_bytes,
            outbound_frames: DEFAULT_OUTBOUND_FRAMES,
            outbound_bytes: DEFAULT_OUTBOUND_BYTES,
            inbound_updates: DEFAULT_INBOUND_UPDATES,
            inbound_bytes: DEFAULT_INBOUND_BYTES,
            active_invocations: DEFAULT_ACTIVE_INVOCATIONS,
        }
    }
}

impl TransportLimits {
    /// Use the existing config bounds for Connect control messages and inline media parts.
    pub fn with_config_message_limits(
        mut self,
        config: &startup_config::Limits,
    ) -> Result<Self, TransportError> {
        self.max_frame_bytes = usize::try_from(config.control_message_bytes)
            .map_err(|_| TransportError::InvalidLimits)?;
        self.max_inline_data_bytes = config.inline_binary_bytes;
        self.validate()?;
        Ok(self)
    }

    fn validate(&self) -> Result<(), TransportError> {
        if [
            self.max_frame_bytes,
            self.outbound_frames,
            self.outbound_bytes,
            self.inbound_updates,
            self.inbound_bytes,
            self.active_invocations,
        ]
        .contains(&0)
            || self.max_inline_data_bytes == 0
            || self.inbound_bytes > u32::MAX as usize
            || self.inbound_bytes < 4
            || self.outbound_bytes < 4
            || self.outbound_bytes > u32::MAX as usize
            || self.max_frame_bytes > u32::MAX as usize
            || self.outbound_frames < 2
        {
            return Err(TransportError::InvalidLimits);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GrpcFailure {
    Cancelled,
    InvalidArgument,
    DeadlineExceeded,
    NotFound,
    AlreadyExists,
    PermissionDenied,
    ResourceExhausted,
    OutOfRange,
    FailedPrecondition,
    Aborted,
    Unauthenticated,
    Unavailable,
    Internal,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TransportError {
    InvalidLimits,
    FrameTooLarge { encoded_bytes: usize, limit: usize },
    QueueFull,
    QueueClosed,
    NotReady,
    DuplicateInvocation,
    InvocationCapacity,
    InvalidInvocation,
    InvocationDeadline,
    AdmissionRejected,
    InvalidFrame,
    Runtime(RuntimeFrameError),
    GrpcStatus(GrpcFailure),
    EndOfStream,
    HandshakeTimeout,
    TaskFailed,
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLimits => {
                f.write_str("transport limits must be nonzero or exceed supported bounds")
            }
            Self::FrameTooLarge {
                encoded_bytes,
                limit,
            } => write!(
                f,
                "encoded frame size {encoded_bytes} exceeds limit {limit}"
            ),
            Self::QueueFull => f.write_str("Connect transport queue capacity exceeded"),
            Self::QueueClosed => f.write_str("Connect transport queue is closed"),
            Self::NotReady => f.write_str("Connect session is not ready"),
            Self::DuplicateInvocation => f.write_str("invocation ID is already registered"),
            Self::InvocationCapacity => f.write_str("active invocation limit reached"),
            Self::InvalidInvocation => f.write_str("invocation is malformed"),
            Self::InvocationDeadline => f.write_str("invocation deadline elapsed before dispatch"),
            Self::AdmissionRejected => f.write_str("configured invocation admission failed"),
            Self::InvalidFrame => f.write_str("Connect frame is malformed"),
            Self::Runtime(_) => f.write_str("Connect runtime rejected a server frame"),
            Self::GrpcStatus(code) => write!(f, "Connect RPC failed ({code:?})"),
            Self::EndOfStream => f.write_str("Connect peer closed the stream"),
            Self::HandshakeTimeout => f.write_str("Connect handshake timed out"),
            Self::TaskFailed => f.write_str("Connect driver task failed"),
        }
    }
}
impl std::error::Error for TransportError {}

impl From<Status> for TransportError {
    fn from(status: Status) -> Self {
        let code = match status.code() {
            tonic::Code::Cancelled => GrpcFailure::Cancelled,
            tonic::Code::InvalidArgument => GrpcFailure::InvalidArgument,
            tonic::Code::DeadlineExceeded => GrpcFailure::DeadlineExceeded,
            tonic::Code::NotFound => GrpcFailure::NotFound,
            tonic::Code::AlreadyExists => GrpcFailure::AlreadyExists,
            tonic::Code::PermissionDenied => GrpcFailure::PermissionDenied,
            tonic::Code::ResourceExhausted => GrpcFailure::ResourceExhausted,
            tonic::Code::OutOfRange => GrpcFailure::OutOfRange,
            tonic::Code::FailedPrecondition => GrpcFailure::FailedPrecondition,
            tonic::Code::Aborted => GrpcFailure::Aborted,
            tonic::Code::Unauthenticated => GrpcFailure::Unauthenticated,
            tonic::Code::Unavailable => GrpcFailure::Unavailable,
            tonic::Code::Internal => GrpcFailure::Internal,
            _ => GrpcFailure::Unknown,
        };
        Self::GrpcStatus(code)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SessionEvent {
    Runtime(Box<ConnectRuntimeUpdate>),
    RouteRequest(Box<route_dispatch::IncomingRouteRequest>),
    CausalWork(Box<causal_work::Incoming>),
    Failure(TransportFailure),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransportFailure {
    EndOfStream,
    Grpc(GrpcFailure),
    MalformedFrame,
    InboundQueueClosed,
    InboundQueueOverflow,
    HandshakeTimeout,
    FatalProtocolError,
    SourceEventAckFailed,
}

struct QueuedEvent {
    event: SessionEvent,
    _permits: Vec<OwnedSemaphorePermit>,
    _stream_charge: Option<StreamCharge>,
}

type StreamUsage =
    std::sync::Arc<std::sync::Mutex<std::collections::HashMap<InvocationId, (usize, usize)>>>;

struct StreamCharge {
    usage: StreamUsage,
    invocation_id: InvocationId,
    bytes: usize,
}

impl StreamCharge {
    fn try_acquire(
        usage: &StreamUsage,
        invocation_id: &InvocationId,
        bytes: usize,
        (max_events, max_bytes): (usize, usize),
    ) -> Option<Self> {
        let mut pending = usage.lock().expect("stream usage lock poisoned");
        let (events, used_bytes) = pending.get(invocation_id).copied().unwrap_or_default();
        let next_bytes = used_bytes.checked_add(bytes)?;
        if events >= max_events || next_bytes > max_bytes {
            return None;
        }
        pending.insert(invocation_id.clone(), (events + 1, next_bytes));
        Some(Self {
            usage: usage.clone(),
            invocation_id: invocation_id.clone(),
            bytes,
        })
    }
}

impl Drop for StreamCharge {
    fn drop(&mut self) {
        let mut pending = self.usage.lock().expect("stream usage lock poisoned");
        let (events, bytes) = pending
            .get_mut(&self.invocation_id)
            .expect("charged stream");
        *events -= 1;
        *bytes -= self.bytes;
        if *events == 0 {
            pending.remove(&self.invocation_id);
        }
    }
}

#[derive(Clone)]
struct EventSender {
    route_changed: std::sync::Arc<tokio::sync::Notify>,
    invocation_order: std::sync::Arc<tokio::sync::Mutex<()>>,
    sender: mpsc::Sender<QueuedEvent>,
    byte_budget: std::sync::Arc<Semaphore>,
    max_bytes: usize,
    failure_permit: std::sync::Arc<Semaphore>,
    outbound_open: std::sync::Arc<tokio::sync::Mutex<bool>>,
    source_owner: Option<std::sync::Arc<SourceGate>>,
    transfer_grants: Option<std::sync::Arc<SessionGrants>>,
}

impl EventSender {
    async fn send(&self, event: SessionEvent, charge: usize) -> Result<(), TransportError> {
        if charge > self.max_bytes {
            return Err(TransportError::QueueFull);
        }
        let permits = u32::try_from(charge.max(1)).map_err(|_| TransportError::QueueFull)?;
        let permit = tokio::select! {
            _ = self.sender.closed() => return Err(TransportError::QueueClosed),
            result = self.byte_budget.clone().acquire_many_owned(permits) => {
                result.map_err(|_| TransportError::QueueClosed)?
            }
        };
        self.send_with_permit(event, permit).await
    }

    async fn send_with_permit(
        &self,
        event: SessionEvent,
        permit: OwnedSemaphorePermit,
    ) -> Result<(), TransportError> {
        self.send_with_permits(event, vec![permit]).await
    }

    async fn send_with_permits(
        &self,
        event: SessionEvent,
        permits: Vec<OwnedSemaphorePermit>,
    ) -> Result<(), TransportError> {
        self.sender
            .send(QueuedEvent {
                event,
                _permits: permits,
                _stream_charge: None,
            })
            .await
            .map_err(|_| TransportError::QueueClosed)
    }

    async fn send_cancellable_with_permits(
        &self,
        queued: QueuedEvent,
        cancellation: &mut tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), TransportError> {
        tokio::select! {
            _ = cancellation.changed() => Err(TransportError::QueueClosed),
            result = self.sender.send(queued) => result.map_err(|_| TransportError::QueueClosed),
        }
    }

    async fn reserve_failure(&self) -> Result<OwnedSemaphorePermit, TransportError> {
        self.failure_permit
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| TransportError::QueueClosed)
    }

    async fn publish_invocation_update(
        &self,
        update: router_core::InvocationUpdate,
    ) -> Result<(), TransportError> {
        self.send_update(ConnectRuntimeUpdate::Invocation(update))
            .await
    }

    async fn send_update(&self, update: ConnectRuntimeUpdate) -> Result<(), TransportError> {
        let charge = estimate_update_charge(&update).ok_or(TransportError::QueueFull)?;
        self.send(SessionEvent::Runtime(Box::new(update)), charge)
            .await
    }

    async fn publish_transport_loss(
        &self,
        runtime: &std::sync::Arc<tokio::sync::Mutex<ConnectRuntime>>,
        active_permits: &std::sync::Arc<
            std::sync::Mutex<std::collections::HashMap<String, OwnedSemaphorePermit>>,
        >,
        failure: TransportFailure,
        failure_permit: Option<OwnedSemaphorePermit>,
    ) -> Result<(), TransportError> {
        if let Some(gate) = &self.source_owner {
            gate.stop();
        }
        *self.outbound_open.lock().await = false;
        if let Some(grants) = &self.transfer_grants {
            grants.close();
        }
        self.route_changed.notify_waiters();
        let _order = self.invocation_order.lock().await;
        let failure_permit = match failure_permit {
            Some(permit) => Some(permit),
            None => Some(self.reserve_failure().await?),
        };
        let updates = {
            runtime
                .lock()
                .await
                .fail_active_invocations_transport_lost()
        };
        active_permits
            .lock()
            .expect("active permits lock poisoned")
            .clear();
        for update in updates {
            self.send_update(ConnectRuntimeUpdate::Invocation(update))
                .await?;
        }
        if let Some(permit) = failure_permit {
            self.send_with_permit(SessionEvent::Failure(failure), permit)
                .await?;
        } else {
            self.send(SessionEvent::Failure(failure), 1).await?;
        }
        Ok(())
    }
}

pub struct ConnectReceiver {
    receiver: mpsc::Receiver<QueuedEvent>,
}
impl ConnectReceiver {
    pub async fn recv(&mut self) -> Option<SessionEvent> {
        self.receiver.recv().await.map(|queued| queued.event)
    }
}

#[derive(Clone)]
pub struct ConnectSender {
    diagnostics_connection_id: Option<u64>,
    route_peer: std::sync::Arc<std::sync::OnceLock<router_core::AdmittedGeneration>>,
    route_cancels: std::sync::Arc<route_dispatch::RouteCancelTracker>,
    transfer_grants: Option<std::sync::Arc<SessionGrants>>,
    sender: mpsc::Sender<QueuedFrame>,
    byte_budget: std::sync::Arc<Semaphore>,
    data_byte_quota: std::sync::Arc<Semaphore>,
    data_frame_slots: std::sync::Arc<Semaphore>,
    control_frame_slot: std::sync::Arc<Semaphore>,
    invocation_slots: std::sync::Arc<Semaphore>,
    max_frame_bytes: usize,
    max_outbound_bytes: usize,
    protocol: std::sync::Arc<std::sync::RwLock<router_core::ProtocolVersion>>,
    generation_id: std::sync::Arc<std::sync::RwLock<String>>,
    ready: std::sync::Arc<std::sync::atomic::AtomicBool>,
    next_message: std::sync::Arc<std::sync::atomic::AtomicU64>,
    runtime: std::sync::Arc<tokio::sync::Mutex<ConnectRuntime>>,
    events: EventSender,
    active_permits:
        std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, OwnedSemaphorePermit>>>,
    timing_changed: std::sync::Arc<tokio::sync::Notify>,
    outbound_open: std::sync::Arc<tokio::sync::Mutex<bool>>,
    cancellation: tokio::sync::watch::Sender<bool>,
    #[cfg(test)]
    writer_gate: std::sync::Arc<tokio::sync::Mutex<Option<std::sync::Arc<Semaphore>>>>,
    #[cfg(test)]
    writer_gate_started: std::sync::Arc<tokio::sync::Notify>,
}

struct QueuedFrame {
    frame: ClientFrame,
    _permits: Vec<OwnedSemaphorePermit>,
    _frame_slot: OwnedSemaphorePermit,
    grant: Option<PendingGrant>,
}

enum ConfiguredInvocationGate<'a> {
    Root(
        &'a startup_config::PinnedRouteExecution,
        &'a route_owner::roots::DispatchGate<'a>,
    ),
    SourceEvent(route_owner::source_routing::DispatchGuard<'a>),
}

#[derive(Clone, Debug)]
pub struct InvocationRequest {
    pub invocation: Invocation,
    pub operation_id: String,
    pub output_mode: InvocationOutputMode,
    pub timing: InvocationTiming,
}
#[derive(Clone, Debug)]
pub enum Command {
    Invoke(Box<InvocationRequest>),
    Cancel {
        invocation_id: InvocationId,
        reason: String,
    },
    Shutdown {
        reason: String,
        grace_ms: u32,
    },
    RouteResponse(wire::RouteResponse),
    RuntimeAccepted(wire::RuntimeAccepted),
    RuntimeRejected(wire::RuntimeRejected),
    RuntimeNotice(wire::RuntimeNotice),
    RuntimeStatus(wire::RuntimeStatus),
    BranchGroupResult(wire::BranchGroupResult),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InvocationBuildError {
    OperationNotAdmitted,
    InvalidInput(router_core::PayloadValidationError),
    UnsupportedOutputMode,
}

impl InvocationRequest {
    pub fn from_pinned_route(
        route: &startup_config::PinnedRouteExecution,
        input: &router_core::JsonPayload,
        timing: router_core::InvocationTiming,
    ) -> Result<Self, InvocationBuildError> {
        let validated = route
            .validate_input(input)
            .map_err(InvocationBuildError::InvalidInput)?;
        Self::from_validated_route(route, &validated, timing)
    }

    fn from_validated_route(
        route: &startup_config::PinnedRouteExecution,
        validated: &router_core::ValidatedJsonPayload,
        timing: router_core::InvocationTiming,
    ) -> Result<Self, InvocationBuildError> {
        let metadata = route
            .operation_metadata()
            .ok_or(InvocationBuildError::OperationNotAdmitted)?;
        let output_mode = match metadata.output_mode.as_str() {
            "unary" => router_core::InvocationOutputMode::Unary,
            "events" => router_core::InvocationOutputMode::Events,
            _ => return Err(InvocationBuildError::UnsupportedOutputMode),
        };
        Ok(Self {
            invocation: router_protocol::v1::Invocation {
                invocation_id: Some(router_protocol::v1::Id {
                    value: route.execution().invocation_id().to_string(),
                }),
                causal: None,
                capability_id: route.target_capability().to_owned(),
                operation_id: route.target_operation().to_owned(),
                operation_version: metadata.semantic_version.clone(),
                input: Some(router_protocol::v1::JsonPayload {
                    utf8_json: validated.utf8_json().to_vec(),
                    schema_id: validated.schema_id().to_owned(),
                    schema_profile: validated.schema_profile().to_owned(),
                    schema_digest: Some(router_protocol::v1::Digest {
                        algorithm: "sha-256".to_owned(),
                        value: validated.schema_digest().to_vec(),
                    }),
                }),
                idempotency_key: String::new(),
                output_mode: metadata.output_mode.clone(),
            },
            operation_id: route.target_operation().to_owned(),
            output_mode,
            timing,
        })
    }
}

impl ConnectSender {
    pub async fn admitted_generation(&self) -> Option<router_core::AdmittedGeneration> {
        self.runtime
            .lock()
            .await
            .admission()
            .ready_generation()
            .cloned()
    }
    /// Send only after checking the route, its pinned generation and input schema.
    pub async fn send_admitted(
        &self,
        route: &startup_config::PinnedRouteExecution,
        request: InvocationRequest,
    ) -> Result<(), TransportError> {
        self.send_admitted_inner(route, request, None).await
    }

    async fn send_admitted_inner(
        &self,
        route: &startup_config::PinnedRouteExecution,
        request: InvocationRequest,
        root: Option<&route_owner::roots::DispatchGate<'_>>,
    ) -> Result<(), TransportError> {
        let invocation = &request.invocation;
        if invocation
            .invocation_id
            .as_ref()
            .map(|id| id.value.as_str())
            != Some(route.execution().invocation_id().as_str())
            || invocation.operation_id != route.target_operation()
            || request.operation_id != route.target_operation()
            || invocation.capability_id != route.target_capability()
            || route
                .operation_metadata()
                .map(|metadata| metadata.output_mode.as_str())
                != Some(invocation.output_mode.as_str())
        {
            return Err(TransportError::AdmissionRejected);
        }
        let input = invocation
            .input
            .as_ref()
            .ok_or(TransportError::AdmissionRejected)?;
        let payload = router_core::JsonPayload {
            utf8_json: input.utf8_json.clone(),
            schema_id: input.schema_id.clone(),
            schema_profile: input.schema_profile.clone(),
            schema_digest: input
                .schema_digest
                .as_ref()
                .map(|digest| router_core::PayloadDigest {
                    algorithm: digest.algorithm.clone(),
                    value: digest.value.clone(),
                }),
        };
        route
            .validate_input(&payload)
            .map_err(|_| TransportError::AdmissionRejected)?;
        let runtime = if let Some(deadline) = request.timing.deadline() {
            tokio::time::timeout_at(deadline.into(), self.runtime.lock())
                .await
                .map_err(|_| TransportError::InvocationDeadline)?
        } else {
            self.runtime.lock().await
        };
        let generation = runtime
            .admission()
            .ready_generation()
            .ok_or(TransportError::NotReady)?;
        if !route.matches_generation(generation)
            || generation
                .schemas()
                .validate_payload(
                    route.target_operation(),
                    router_core::PayloadRole::Input,
                    &payload,
                )
                .is_err()
        {
            return Err(TransportError::AdmissionRejected);
        }
        drop(runtime);
        if let Some(gate) = root {
            return self
                .enqueue_body(
                    ClientBody::Invocation(request.invocation.clone()),
                    Some(request),
                    None,
                    None,
                    false,
                    Some(ConfiguredInvocationGate::Root(route, gate)),
                )
                .await;
        }
        self.send(Command::Invoke(Box::new(request))).await
    }

    pub async fn send(&self, command: Command) -> Result<(), TransportError> {
        let (body, registration, cancellation) = match command {
            Command::Invoke(value) => {
                if value.operation_id != value.invocation.operation_id
                    || value.output_mode.as_str() != value.invocation.output_mode
                {
                    return Err(TransportError::InvalidInvocation);
                }
                (
                    ClientBody::Invocation(value.invocation.clone()),
                    Some(*value),
                    None,
                )
            }
            Command::Cancel {
                invocation_id,
                reason,
            } => (
                ClientBody::Cancel(wire::Cancel {
                    invocation_id: Some(Id {
                        value: invocation_id.to_string(),
                    }),
                    reason,
                }),
                None,
                Some(invocation_id),
            ),
            Command::Shutdown { reason, grace_ms } => (
                ClientBody::Shutdown(wire::Shutdown { reason, grace_ms }),
                None,
                None,
            ),
            Command::RouteResponse(value) => (ClientBody::RouteResponse(value), None, None),
            Command::RuntimeAccepted(value) => (ClientBody::RuntimeAccepted(value), None, None),
            Command::RuntimeRejected(value) => (ClientBody::RuntimeRejected(value), None, None),
            Command::RuntimeNotice(value) => (ClientBody::RuntimeNotice(value), None, None),
            Command::RuntimeStatus(value) => (ClientBody::RuntimeStatus(value), None, None),
            Command::BranchGroupResult(value) => (ClientBody::BranchGroupResult(value), None, None),
        };
        self.send_body(body, registration, cancellation).await
    }

    async fn send_body(
        &self,
        body: ClientBody,
        registration: Option<InvocationRequest>,
        cancellation: Option<InvocationId>,
    ) -> Result<(), TransportError> {
        self.send_body_guarded(body, registration, cancellation, None)
            .await
    }

    async fn send_body_guarded(
        &self,
        body: ClientBody,
        registration: Option<InvocationRequest>,
        cancellation: Option<InvocationId>,
        guard: Option<route_dispatch::DispatchGuard<'_>>,
    ) -> Result<(), TransportError> {
        let deadline = registration
            .as_ref()
            .and_then(|request| request.timing.deadline());
        let deadline = if let Some(id) = &cancellation {
            if *self.cancellation.borrow() || self.sender.is_closed() {
                return Err(TransportError::QueueClosed);
            }
            if !self.ready.load(std::sync::atomic::Ordering::Acquire) {
                return Err(TransportError::NotReady);
            }
            let Some(grace) = self.record_cancel_intent(id).await? else {
                return Ok(());
            };
            Some(grace)
        } else {
            deadline
        };
        let cancel = cancellation.is_some();
        let send = self.enqueue_body(body, registration, cancellation, guard, false, None);
        if let Some(deadline) = deadline {
            tokio::time::timeout_at(deadline.into(), send)
                .await
                .map_err(|_| {
                    if cancel {
                        TransportError::Runtime(RuntimeFrameError::InvalidTransition)
                    } else {
                        TransportError::InvocationDeadline
                    }
                })?
        } else {
            send.await
        }
    }

    async fn enqueue_body(
        &self,
        body: ClientBody,
        registration: Option<InvocationRequest>,
        cancellation: Option<InvocationId>,
        guard: Option<route_dispatch::DispatchGuard<'_>>,
        timer_cancel: bool,
        configured_gate: Option<ConfiguredInvocationGate<'_>>,
    ) -> Result<(), TransportError> {
        let is_control = matches!(
            body,
            ClientBody::Cancel(_)
                | ClientBody::Shutdown(_)
                | ClientBody::EventAck(_)
                | ClientBody::RouteResponse(_)
                | ClientBody::RuntimeAccepted(_)
                | ClientBody::RuntimeRejected(_)
                | ClientBody::RuntimeNotice(_)
                | ClientBody::RuntimeStatus(_)
                | ClientBody::BranchGroupResult(_)
        );
        if *self.cancellation.borrow() {
            return Err(TransportError::QueueClosed);
        }
        if !self.ready.load(std::sync::atomic::Ordering::Acquire) {
            return Err(TransportError::NotReady);
        }
        let mut command_cancelled = self.cancellation.subscribe();
        let outbound_open = tokio::select! {
            _ = self.sender.closed() => return Err(TransportError::QueueClosed),
            _ = command_cancelled.changed() => return Err(TransportError::QueueClosed),
            guard = self.outbound_open.lock() => guard,
        };
        if !*outbound_open {
            return Err(TransportError::QueueClosed);
        }
        drop(outbound_open);
        let protocol = *self.protocol.read().expect("protocol lock poisoned");
        let generation_id = self
            .generation_id
            .read()
            .expect("generation lock poisoned")
            .clone();
        let n = self
            .next_message
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut frame = ClientFrame {
            protocol: Some(wire::ProtocolVersion {
                major: protocol.major,
                minor: protocol.minor,
            }),
            connection_generation: Some(Id {
                value: generation_id,
            }),
            message_id: Some(Id {
                value: format!("router-{n}"),
            }),
            body: Some(body),
        };
        let size = frame.encoded_len();
        if size > self.max_frame_bytes {
            return Err(TransportError::FrameTooLarge {
                encoded_bytes: size,
                limit: self.max_frame_bytes,
            });
        }
        if size > self.max_outbound_bytes {
            return Err(TransportError::QueueFull);
        }
        if !is_control
            && size > self.max_outbound_bytes / 4 * 3 + self.max_outbound_bytes % 4 * 3 / 4
        {
            return Err(TransportError::QueueFull);
        }
        let permits = u32::try_from(size.max(1)).map_err(|_| TransportError::FrameTooLarge {
            encoded_bytes: size,
            limit: u32::MAX as usize,
        })?;
        if *command_cancelled.borrow() {
            return Err(TransportError::QueueClosed);
        }
        let mut byte_permits = Vec::with_capacity(2);
        if !is_control {
            let data_permit = tokio::select! {
                _ = self.sender.closed() => return Err(TransportError::QueueClosed),
                _ = command_cancelled.changed() => return Err(TransportError::QueueClosed),
                result = self.data_byte_quota.clone().acquire_many_owned(permits) => {
                    result.map_err(|_| TransportError::QueueClosed)?
                }
            };
            byte_permits.push(data_permit);
        }
        let global_permit = tokio::select! {
            _ = self.sender.closed() => return Err(TransportError::QueueClosed),
            _ = command_cancelled.changed() => return Err(TransportError::QueueClosed),
            result = self.byte_budget.clone().acquire_many_owned(permits) => {
                result.map_err(|_| TransportError::QueueClosed)?
            }
        };
        byte_permits.push(global_permit);
        let frame_slot_budget = if is_control {
            &self.control_frame_slot
        } else {
            &self.data_frame_slots
        };
        let frame_slot = tokio::select! {
            _ = self.sender.closed() => return Err(TransportError::QueueClosed),
            _ = command_cancelled.changed() => return Err(TransportError::QueueClosed),
            result = frame_slot_budget.clone().acquire_owned() => {
                result.map_err(|_| TransportError::QueueClosed)?
            }
        };
        let invocation_permit = if registration.is_some() {
            Some(
                self.invocation_slots
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| TransportError::InvocationCapacity)?,
            )
        } else {
            None
        };
        let slot_permit = tokio::select! {
            _ = self.sender.closed() => return Err(TransportError::QueueClosed),
            _ = command_cancelled.changed() => return Err(TransportError::QueueClosed),
            result = self.sender.clone().reserve_owned() => {
                result.map_err(|_| TransportError::QueueClosed)?
            }
        };
        // Order both outbound locks even for simultaneous reciprocal routes.
        let other_source = guard.as_ref().and_then(|guard| guard.other_source(self));
        let source_first = other_source.is_some_and(|source| {
            std::sync::Arc::as_ptr(&source.runtime) < std::sync::Arc::as_ptr(&self.runtime)
        });
        let mut source_open = None;
        if let Some(source) = other_source.filter(|_| source_first) {
            source_open = Some(source.outbound_open.lock().await);
        }
        let outbound_open = tokio::select! {
            _ = self.sender.closed() => return Err(TransportError::QueueClosed),
            _ = command_cancelled.changed() => return Err(TransportError::QueueClosed),
            guard = self.outbound_open.lock() => guard,
        };
        if !*outbound_open {
            return Err(TransportError::QueueClosed);
        }
        if let Some(source) = other_source.filter(|_| !source_first) {
            source_open = Some(source.outbound_open.lock().await);
        }
        if source_open.as_deref() == Some(&false) {
            return Err(TransportError::AdmissionRejected);
        }
        let dispatch_source = match other_source {
            Some(source) => Some(source.runtime.lock().await),
            None => None,
        };
        let mut cancellation_runtime = None;
        let cancellation_update = if let Some(request) = &registration {
            let id = InvocationId::new(
                request
                    .invocation
                    .invocation_id
                    .as_ref()
                    .map(|id| id.value.clone())
                    .ok_or(TransportError::InvalidInvocation)?,
            )
            .map_err(|_| TransportError::InvalidInvocation)?;
            let mut runtime = tokio::select! {
                _ = self.sender.closed() => return Err(TransportError::QueueClosed),
                _ = command_cancelled.changed() => return Err(TransportError::QueueClosed),
                guard = self.runtime.lock() => guard,
            };
            if !runtime.admission().is_ready() {
                return Err(TransportError::NotReady);
            }
            let route_scope = if let Some(guard) = &guard {
                Some(
                    guard
                        .check(
                            self,
                            &runtime,
                            dispatch_source.as_deref(),
                            &mut frame,
                            request.timing,
                        )
                        .await?,
                )
            } else {
                None
            };
            let mut root_gate = None;
            let mut source_event_gate = None;
            match &configured_gate {
                Some(ConfiguredInvocationGate::Root(route, gate)) => {
                    root_gate =
                        Some(gate.check(self, &runtime, route, &mut frame, request.timing)?);
                }
                Some(ConfiguredInvocationGate::SourceEvent(gate)) => {
                    // No awaits after this check. Retirement and source dispatch
                    // serialize at enqueue, including same-session routes.
                    source_event_gate =
                        Some(gate.check(self, &runtime, &mut frame, request.timing)?);
                }
                None => {}
            }
            if request
                .timing
                .is_expired(tokio::time::Instant::now().into_std())
            {
                return Err(TransportError::InvocationDeadline);
            }
            let runtime_id = self.transfer_grants.as_ref().and_then(|_| {
                let causal = match &frame.body {
                    Some(ClientBody::Invocation(invocation)) => invocation.causal.as_ref()?,
                    _ => return None,
                };
                router_core::RuntimeId::new(causal.runtime_id.as_ref()?.value.clone()).ok()
            });
            runtime
                .register_dispatched_invocation_with_runtime(
                    id.clone(),
                    request.operation_id.clone(),
                    request.output_mode,
                    request.timing,
                    runtime_id,
                )
                .map_err(|error| match error {
                    RuntimeFrameError::DuplicateInvocation => TransportError::DuplicateInvocation,
                    RuntimeFrameError::OperationNotAdmitted
                    | RuntimeFrameError::OutputModeMismatch => TransportError::AdmissionRejected,
                    _ => TransportError::Runtime(error),
                })?;
            if let Some(permit) = invocation_permit {
                self.active_permits
                    .lock()
                    .expect("active permits lock poisoned")
                    .insert(id.to_string(), permit);
            }
            slot_permit.send(QueuedFrame {
                frame,
                _permits: byte_permits,
                _frame_slot: frame_slot,
                grant: None,
            });
            if let Some(gate) = root_gate {
                gate.dispatched();
            }
            drop(route_scope);
            drop(source_event_gate);
            self.timing_changed.notify_one();
            return Ok(());
        } else if let Some(invocation_id) = &cancellation {
            let mut runtime = tokio::select! {
                _ = self.sender.closed() => return Err(TransportError::QueueClosed),
                _ = command_cancelled.changed() => return Err(TransportError::QueueClosed),
                guard = self.runtime.lock() => guard,
            };
            let Some(lifecycle) = runtime.invocation_lifecycle(invocation_id) else {
                return Err(TransportError::Runtime(
                    RuntimeFrameError::UnknownInvocation,
                ));
            };
            if lifecycle.terminal().is_some() {
                return Err(TransportError::Runtime(
                    RuntimeFrameError::InvalidTransition,
                ));
            }
            if !lifecycle
                .cancellation_request()
                .is_some_and(|(_, until)| tokio::time::Instant::now().into_std() < until)
            {
                return Err(TransportError::Runtime(
                    RuntimeFrameError::InvalidTransition,
                ));
            }
            let update = runtime
                .request_invocation_cancel(invocation_id, tokio::time::Instant::now().into_std())
                .map_err(TransportError::Runtime)?;
            cancellation_runtime = Some(runtime);
            (!timer_cancel).then_some(update)
        } else {
            let runtime = tokio::select! {
                _ = self.sender.closed() => return Err(TransportError::QueueClosed),
                _ = command_cancelled.changed() => return Err(TransportError::QueueClosed),
                guard = self.runtime.lock() => guard,
            };
            if !runtime.admission().is_ready() {
                return Err(TransportError::NotReady);
            }
            if matches!(&frame.body, Some(ClientBody::RouteResponse(response))
                if response.outcome.as_ref().is_some_and(|outcome| outcome.cause == wire::CauseCategory::CancelledCause as i32))
                && !self.verified_route_cancel(&runtime)
            {
                return Err(TransportError::AdmissionRejected);
            }
            None
        };
        slot_permit.send(QueuedFrame {
            frame,
            _permits: byte_permits,
            _frame_slot: frame_slot,
            grant: None,
        });
        drop(dispatch_source);
        drop(source_open);
        drop(outbound_open);
        drop(cancellation_runtime);
        if let Some(update) = cancellation_update {
            let release_slot = matches!(
                update,
                router_core::InvocationUpdate::Terminal {
                    disposition: router_core::TerminalDisposition::Applied,
                    ..
                }
            );
            self.events.publish_invocation_update(update).await?;
            if release_slot {
                if let Some(invocation_id) = cancellation {
                    self.active_permits
                        .lock()
                        .expect("active permits lock poisoned")
                        .remove(&invocation_id.to_string());
                }
            }
        }
        Ok(())
    }
}

pub struct ConnectSession {
    pub sender: ConnectSender,
    pub events: ConnectReceiver,
    source_events: Option<SourceEventReceiver>,
    source_owner: Option<std::sync::Arc<SourceGate>>,
    cancel: tokio::sync::watch::Sender<bool>,
    #[cfg(test)]
    event_byte_budget: std::sync::Arc<Semaphore>,
    task: Option<tokio::task::JoinHandle<Result<(), TransportError>>>,
}
impl Drop for ConnectSession {
    fn drop(&mut self) {
        self.request_close();
    }
}
impl ConnectSession {
    /// Take the single consumer for this connection's accepted source events.
    pub fn take_source_events(&mut self) -> Option<SourceEventReceiver> {
        self.source_events.take().map(SourceEventReceiver::attach)
    }

    pub fn take_events(&mut self) -> ConnectReceiver {
        let (_, receiver) = mpsc::channel(1);
        std::mem::replace(&mut self.events, ConnectReceiver { receiver })
    }
    pub fn request_close(&self) {
        if let Some(grants) = &self.sender.transfer_grants {
            grants.close();
        }
        if let Some(gate) = &self.source_owner {
            gate.stop();
        }
        let _ = self.cancel.send(true);
    }

    pub async fn join(mut self) -> Result<(), TransportError> {
        self.events.receiver.close();
        self.request_close();
        let task = self.task.take().ok_or(TransportError::TaskFailed)?;
        task.await.map_err(|_| TransportError::TaskFailed)?
    }
}

pub struct ConnectTransport {
    limits: TransportLimits,
    route_requests: bool,
    causal_work: bool,
    causal_work_offer: Option<causal_work::CausalWorkOptIn>,
    source_events: Option<std::sync::Arc<SourceEventConfig>>,
    source_owner: Option<std::sync::Arc<SourceGate>>,
    diagnostics: Option<std::sync::Arc<DiagnosticSink>>,
    transfer_grants: Option<std::sync::Arc<TransferGrants>>,
}
impl ConnectTransport {
    pub fn new(limits: TransportLimits) -> Result<Self, TransportError> {
        limits.validate()?;
        Ok(Self {
            limits,
            route_requests: false,
            causal_work: false,
            causal_work_offer: None,
            source_events: None,
            source_owner: None,
            diagnostics: None,
            transfer_grants: None,
        })
    }

    /// Deliver router-owned routing work to the session event consumer. Only
    /// enable this when that consumer drives a `RouteDispatcher`.
    pub fn with_route_requests(mut self) -> Self {
        self.route_requests = true;
        self
    }

    /// Deliver negotiated `causal-work/1.0` requests to a verified RouteOwner.
    /// The host must also offer the profile and allow it in descriptor policy.
    pub fn with_causal_work(mut self) -> Self {
        self.causal_work = true;
        self
    }

    /// Offer the typed profiles on Connect and enable their receive path.
    /// Configure descriptor policy with `CausalWorkOptIn::allow_in` and bind
    /// the independently verified Ready peer before attaching to RouteOwner.
    pub fn with_causal_work_opt_in(mut self, opt_in: causal_work::CausalWorkOptIn) -> Self {
        self.causal_work = true;
        self.causal_work_offer = Some(opt_in);
        self
    }

    /// Enable volatile acceptance with an application-authorized set of source operations.
    /// Each `open` gets its own queue and dedup retention. Take its receiver to consume the queue.
    pub fn with_source_events(
        mut self,
        module_id: impl Into<std::sync::Arc<str>>,
        allowed_operations: std::collections::BTreeSet<String>,
        limits: SourceEventLimits,
    ) -> Result<Self, TransportError> {
        limits.validate()?;
        self.source_events = Some(std::sync::Arc::new(SourceEventConfig {
            limits,
            module_id: module_id.into(),
            allowed_operations,
        }));
        Ok(self)
    }

    /// Observe Connect attempts with a bounded, best-effort sink shared across sessions.
    pub fn with_diagnostics(mut self, sink: std::sync::Arc<DiagnosticSink>) -> Self {
        self.diagnostics = Some(sink);
        self
    }

    pub fn open(
        &self,
        client: ModuleLinkClient<Channel>,
        handshake: Handshake,
        generation_id: impl Into<String>,
        runtime: ConnectRuntime,
    ) -> ConnectSession {
        self.open_with_timeout(
            client,
            handshake,
            generation_id,
            runtime,
            std::time::Duration::from_secs(15),
        )
    }

    pub fn open_with_timeout(
        &self,
        client: ModuleLinkClient<Channel>,
        handshake: Handshake,
        generation_id: impl Into<String>,
        runtime: ConnectRuntime,
        handshake_timeout: std::time::Duration,
    ) -> ConnectSession {
        self.open_with_auth(
            client,
            None,
            handshake,
            generation_id,
            runtime,
            handshake_timeout,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn open_remote<P: router_connector::CredentialProvider>(
        &self,
        endpoint: &router_connector::RemoteEndpoint,
        credential_ref: &str,
        provider: &P,
        timeouts: router_connector::ConnectTimeouts,
        handshake: Handshake,
        generation_id: impl Into<String>,
        runtime: ConnectRuntime,
    ) -> Result<ConnectSession, router_connector::ConnectorError> {
        let remote =
            router_connector::connect_remote(endpoint, credential_ref, provider, timeouts).await?;
        let (client, authorization) = remote.into_parts();
        Ok(self.open_authenticated(client, authorization, handshake, generation_id, runtime))
    }

    pub fn open_authenticated(
        &self,
        client: ModuleLinkClient<Channel>,
        authorization: tonic::metadata::MetadataValue<tonic::metadata::Ascii>,
        handshake: Handshake,
        generation_id: impl Into<String>,
        runtime: ConnectRuntime,
    ) -> ConnectSession {
        self.open_with_auth(
            client,
            Some(authorization),
            handshake,
            generation_id,
            runtime,
            std::time::Duration::from_secs(15),
        )
    }

    fn open_with_auth(
        &self,
        client: ModuleLinkClient<Channel>,
        authorization: Option<tonic::metadata::MetadataValue<tonic::metadata::Ascii>>,
        mut handshake: Handshake,
        generation_id: impl Into<String>,
        runtime: ConnectRuntime,
        handshake_timeout: std::time::Duration,
    ) -> ConnectSession {
        if let Some(opt_in) = self.causal_work_offer {
            opt_in.offer(&mut handshake);
        }
        let mut client = client.max_decoding_message_size(self.limits.max_frame_bytes);
        let mut runtime = runtime.with_inline_data_limit(self.limits.max_inline_data_bytes);
        runtime
            .admission_mut()
            .set_offered_extensions(&handshake.extensions);
        let mut diagnostics = self.diagnostics.clone().map(ConnectDiagnostics::new);
        let (tx, rx) = mpsc::channel::<QueuedFrame>(self.limits.outbound_frames);
        let (event_tx, event_rx) = mpsc::channel(self.limits.inbound_updates);
        let outbound_open = std::sync::Arc::new(tokio::sync::Mutex::new(true));
        let source_owner = self.source_owner.clone();
        let transfer_grants = self.transfer_grants.as_ref().and_then(|account| {
            SessionGrants::for_offer(account, &handshake, client.clone(), authorization.clone())
        });
        let event_sender = EventSender {
            invocation_order: Default::default(),
            route_changed: Default::default(),
            sender: event_tx,
            byte_budget: std::sync::Arc::new(Semaphore::new(self.limits.inbound_bytes)),
            max_bytes: self.limits.inbound_bytes,
            failure_permit: std::sync::Arc::new(Semaphore::new(1)),
            outbound_open: outbound_open.clone(),
            source_owner: source_owner.clone(),
            transfer_grants: transfer_grants.clone(),
        };
        let generation_id = generation_id.into();
        let stream_limits = runtime.stream_buffer_limits();
        let stream_usage = StreamUsage::default();
        let protocol = runtime
            .admission()
            .admitted_generation()
            .map(|g| g.handshake().selected_protocol())
            .unwrap_or(router_core::ProtocolVersion { major: 1, minor: 0 });
        let (cancel, mut cancellation) = tokio::sync::watch::channel(false);
        let sender = ConnectSender {
            diagnostics_connection_id: diagnostics.as_ref().map(|attempt| attempt.connection_id),
            route_peer: Default::default(),
            route_cancels: std::sync::Arc::new(route_dispatch::RouteCancelTracker::new(
                self.limits
                    .inbound_updates
                    .saturating_add(self.limits.active_invocations),
            )),
            transfer_grants: transfer_grants.clone(),
            sender: tx,
            byte_budget: std::sync::Arc::new(Semaphore::new(self.limits.outbound_bytes)),
            data_byte_quota: std::sync::Arc::new(Semaphore::new(
                self.limits.outbound_bytes / 4 * 3 + self.limits.outbound_bytes % 4 * 3 / 4,
            )),
            data_frame_slots: std::sync::Arc::new(Semaphore::new(self.limits.outbound_frames - 1)),
            control_frame_slot: std::sync::Arc::new(Semaphore::new(1)),
            invocation_slots: std::sync::Arc::new(Semaphore::new(self.limits.active_invocations)),
            max_frame_bytes: self.limits.max_frame_bytes,
            max_outbound_bytes: self.limits.outbound_bytes,
            protocol: std::sync::Arc::new(std::sync::RwLock::new(protocol)),
            generation_id: std::sync::Arc::new(std::sync::RwLock::new(generation_id.clone())),
            ready: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            next_message: Default::default(),
            runtime: std::sync::Arc::new(tokio::sync::Mutex::new(runtime)),
            events: event_sender.clone(),
            active_permits: Default::default(),
            timing_changed: Default::default(),
            outbound_open,
            cancellation: cancel.clone(),
            #[cfg(test)]
            writer_gate: std::sync::Arc::new(tokio::sync::Mutex::new(None)),
            #[cfg(test)]
            writer_gate_started: std::sync::Arc::new(tokio::sync::Notify::new()),
        };
        let driver_runtime = sender.runtime.clone();
        let active_permits = sender.active_permits.clone();
        let driver_sender = sender.clone();
        let timer_sender = sender.clone();
        let limits = self.limits.clone();
        let route_requests = self.route_requests;
        let causal_work = self.causal_work;
        let causal_work_status =
            self.causal_work_offer == Some(causal_work::CausalWorkOptIn::WithStatusAndCancel);
        let (mut source_events, source_receiver) = match &self.source_events {
            Some(config) => {
                let (mut state, receiver) = SourceEvents::new(config.clone());
                match &source_owner {
                    Some(gate) => {
                        if state.bind_owner(gate.clone(), receiver) {
                            (Some(state), None)
                        } else {
                            (None, None)
                        }
                    }
                    None => (Some(state), Some(receiver)),
                }
            }
            None => (None, None),
        };
        let driver_outbound_open = sender.outbound_open.clone();
        #[cfg(test)]
        let event_byte_budget = event_sender.byte_budget.clone();
        let source_open_cancelled = source_owner.is_some() && source_events.is_none();
        let task = tokio::spawn(async move {
            if source_open_cancelled {
                return Err(TransportError::QueueClosed);
            }
            let mut handshake_complete = false;
            let mut shutdown = cancellation.clone();
            let result = async {
                #[cfg(test)]
                let writer_gate = driver_sender.writer_gate.clone();
                #[cfg(test)]
                let writer_gate_started = driver_sender.writer_gate_started.clone();
                let stream = request_stream(
                    rx,
                    handshake,
                    protocol,
                    generation_id,
                    transfer_grants.as_ref().map(|grants| GrantWriter {
                        grants: grants.clone(),
                        runtime: driver_runtime.clone(),
                        closed: cancellation.clone(),
                    }),
                    #[cfg(test)]
                    writer_gate,
                    #[cfg(test)]
                    writer_gate_started,
                );
                let mut connect_request = Request::new(stream);
                if let Some(authorization) = authorization {
                    connect_request
                        .metadata_mut()
                        .insert("authorization", authorization);
                }
                let response = tokio::select! {
                    _ = cancellation.changed() => return Err(TransportError::QueueClosed),
                    result = client.connect(connect_request) => match result {
                    Ok(response) => response,
                    Err(status) => {
                        let failure = TransportError::from(status);
                        if let TransportError::GrpcStatus(code) = failure {
                            let _ = event_sender
                                .publish_transport_loss(
                                    &driver_runtime,
                                    &active_permits,
                                    TransportFailure::Grpc(code),
                                    event_sender.reserve_failure().await.ok(),
                                )
                                .await;
                        }
                        return Err(failure);
                    }
                }
                };
                let mut input = response.into_inner();
                let event_sender = event_sender.clone();
                let handshake_sender = driver_sender;
                let mut handshake_cancel = cancellation.clone();
                let handshake_timeout = tokio::select! {
                    _ = cancellation.changed() => return Err(TransportError::QueueClosed),
                    result = tokio::time::timeout(handshake_timeout, async {
                    loop {
                        let frame = input
                            .message()
                            .await
                            .map_err(TransportError::from)?
                            .ok_or(TransportError::EndOfStream)?;
                        let frame_size = frame.encoded_len();
                        if frame_size > limits.max_frame_bytes {
                            return Err(TransportError::FrameTooLarge {
                                encoded_bytes: frame_size,
                                limit: limits.max_frame_bytes,
                            });
                        }
                        if frame_size > limits.inbound_bytes {
                            return Err(TransportError::QueueFull);
                        }
                        let permits =
                            u32::try_from(frame_size.max(1)).map_err(|_| TransportError::QueueFull)?;
                        let byte_permit = tokio::select! {
                            _ = event_sender.sender.closed() => return Err(TransportError::QueueClosed),
                            _ = handshake_cancel.changed() => return Err(TransportError::QueueClosed),
                            result = event_sender.byte_budget.clone().acquire_many_owned(permits) => {
                                result.map_err(|_| TransportError::QueueClosed)?
                            }
                        };
                        let mut runtime = tokio::select! {
                            _ = event_sender.sender.closed() => return Err(TransportError::QueueClosed),
                            _ = handshake_cancel.changed() => return Err(TransportError::QueueClosed),
                            guard = driver_runtime.lock() => guard,
                        };
                        if let Some(grants) = &handshake_sender.transfer_grants {
                            grants.observe_ack(&frame);
                        }
                        let update = runtime
                            .process_server_frame(frame)
                            .map_err(TransportError::Runtime)?;
                        // The routed profile has no end-to-end item delivery contract.
                        if route_requests && runtime.admission().admitted_generation()
                            .is_some_and(router_core::AdmittedGeneration::has_item_operations)
                        {
                            runtime.admission_mut().fail();
                            return Err(TransportError::AdmissionRejected);
                        }
                        if let Some(diagnostics) = &mut diagnostics {
                            diagnostics.observe_admission(&runtime);
                        }
                        let update_charge = estimate_update_charge(&update)
                            .ok_or(TransportError::QueueFull)?;
                        if frame_size
                            .checked_add(update_charge)
                            .is_none_or(|charge| charge > event_sender.max_bytes)
                        {
                            drop(runtime);
                            drop(byte_permit);
                            return Err(TransportError::QueueFull);
                        }
                        let update_permit_count = u32::try_from(update_charge)
                            .map_err(|_| TransportError::QueueFull)?;
                        let ready = matches!(
                            update,
                            ConnectRuntimeUpdate::HandshakeProgress { ready: true }
                        );
                        let negotiated = if ready {
                            runtime.admission().admitted_generation().map(|admitted| {
                                (
                                    admitted.handshake().selected_protocol(),
                                    admitted.handshake().generation_id().to_string(),
                                )
                            })
                        } else {
                            None
                        };
                        drop(runtime);
                        let update_permit = tokio::select! {
                            _ = event_sender.sender.closed() => return Err(TransportError::QueueClosed),
                            _ = handshake_cancel.changed() => return Err(TransportError::QueueClosed),
                            result = event_sender.byte_budget.clone().acquire_many_owned(update_permit_count) => {
                                result.map_err(|_| TransportError::QueueClosed)?
                            }
                        };
                        if ready {
                            if let Some((protocol, generation_id)) = negotiated {
                                *handshake_sender
                                    .protocol
                                    .write()
                                    .expect("protocol lock poisoned") = protocol;
                                *handshake_sender
                                    .generation_id
                                    .write()
                                    .expect("generation lock poisoned") = generation_id;
                            }
                            handshake_sender
                                .ready
                                .store(true, std::sync::atomic::Ordering::Release);
                        }
                        event_sender
                            .send_cancellable_with_permits(
                                QueuedEvent {
                                    event: SessionEvent::Runtime(Box::new(update)),
                                    _permits: vec![byte_permit, update_permit],
                                    _stream_charge: None,
                                },
                                &mut handshake_cancel.clone(),
                            )
                            .await?;
                        if ready {
                            return Ok::<(), TransportError>(());
                        }
                    }
                }) => result,
                };
                match handshake_timeout {
                    Ok(Ok(())) => {
                        handshake_complete = true;
                        if let Some(diagnostics) = &diagnostics {
                            diagnostics.record(DiagnosticKind::GenerationReady);
                        }
                    }
                    Ok(Err(error)) => {
                        if let TransportError::GrpcStatus(code) = error {
                            let _ = event_sender
                                .publish_transport_loss(
                                    &driver_runtime,
                                    &active_permits,
                                    TransportFailure::Grpc(code),
                                    event_sender.reserve_failure().await.ok(),
                                )
                                .await;
                        } else if matches!(error, TransportError::EndOfStream) {
                            let _ = event_sender
                                .publish_transport_loss(
                                    &driver_runtime,
                                    &active_permits,
                                    TransportFailure::EndOfStream,
                                    event_sender.reserve_failure().await.ok(),
                                )
                                .await;
                        } else {
                            let _ = event_sender
                                .publish_transport_loss(
                                    &driver_runtime,
                                    &active_permits,
                                    TransportFailure::MalformedFrame,
                                    event_sender.reserve_failure().await.ok(),
                                )
                                .await;
                        }
                        return Err(error);
                    }
                    Err(_) => {
                        let _ = event_sender
                            .publish_transport_loss(
                                &driver_runtime,
                                &active_permits,
                                TransportFailure::HandshakeTimeout,
                                event_sender.reserve_failure().await.ok(),
                            )
                            .await;
                        return Err(TransportError::HandshakeTimeout);
                    }
                }
                loop {
                    let next_expiry = source_events.as_ref().and_then(SourceEvents::next_expiry);
                    let queued_frame = tokio::select! {
                        _ = cancellation.changed() => return Ok(()),
                        _ = async {
                            if let Some(expires) = next_expiry {
                                tokio::time::sleep_until(expires).await;
                            }
                        }, if next_expiry.is_some() => {
                            if let Some(source) = source_events.as_mut() {
                                source.expire(tokio::time::Instant::now());
                            }
                            continue;
                        },
                        result = input.message() => match result {
                        Ok(Some(frame)) => frame,
                        Ok(None) => {
                            let _ = event_sender
                                .publish_transport_loss(
                                    &driver_runtime,
                                    &active_permits,
                                    TransportFailure::EndOfStream,
                                    event_sender.reserve_failure().await.ok(),
                                )
                                .await;
                            return Err(TransportError::EndOfStream);
                        }
                        Err(status) => {
                            let failure = TransportError::from(status);
                            if let TransportError::GrpcStatus(code) = failure {
                                let _ = event_sender
                                    .publish_transport_loss(
                                        &driver_runtime,
                                        &active_permits,
                                        TransportFailure::Grpc(code),
                                        event_sender.reserve_failure().await.ok(),
                                    )
                                    .await;
                            }
                            return Err(failure);
                        }
                    }
                    };
                    let frame = queued_frame;
                    let size = frame.encoded_len();
                    if size > limits.max_frame_bytes {
                        if let Some(diagnostics) = &diagnostics {
                            diagnostics.record(DiagnosticKind::InvalidFrame);
                        }
                        let _ = event_sender
                            .publish_transport_loss(
                                &driver_runtime,
                                &active_permits,
                                TransportFailure::MalformedFrame,
                                event_sender.reserve_failure().await.ok(),
                            )
                            .await;
                        return Err(TransportError::FrameTooLarge {
                            encoded_bytes: size,
                            limit: limits.max_frame_bytes,
                        });
                    }
                    if matches!(frame.body, Some(wire::server_frame::Body::SourceEvent(_))) {
                        let mut runtime = tokio::select! {
                            _ = cancellation.changed() => return Ok(()),
                            _ = event_sender.sender.closed() => return Err(TransportError::QueueClosed),
                            guard = driver_runtime.lock() => guard,
                        };
                        let frame =
                            match runtime.admission_mut().validate_runtime_server_frame(frame) {
                                Ok(frame) => frame,
                                Err(error) => {
                                    drop(runtime);
                                    if let Some(diagnostics) = &diagnostics {
                                        diagnostics.record(DiagnosticKind::InvalidFrame);
                                    }
                                    let _ = event_sender
                                        .publish_transport_loss(
                                            &driver_runtime,
                                            &active_permits,
                                            TransportFailure::MalformedFrame,
                                            event_sender.reserve_failure().await.ok(),
                                        )
                                        .await;
                                    return Err(TransportError::Runtime(
                                        RuntimeFrameError::Admission(error),
                                    ));
                                }
                            };
                        let Some(wire::server_frame::Body::SourceEvent(event)) = frame.body else {
                            unreachable!("source event frame already matched");
                        };
                        let generation = runtime
                            .admission()
                            .ready_generation()
                            .expect("validated runtime frame requires Ready");
                        let ack = source_events::acknowledge(
                            source_events.as_mut(),
                            generation,
                            event,
                            size,
                        );
                        drop(runtime);
                        if let Err(error) = handshake_sender
                            .send_body(ClientBody::EventAck(ack), None, None)
                            .await
                        {
                            let _ = event_sender
                                .publish_transport_loss(
                                    &driver_runtime,
                                    &active_permits,
                                    TransportFailure::SourceEventAckFailed,
                                    None,
                                )
                                .await;
                            return Err(error);
                        }
                        continue;
                    }
                    let is_stream_frame = matches!(
                        frame.body,
                        Some(
                            wire::server_frame::Body::OperationEvent(_)
                                | wire::server_frame::Body::OperationItem(_)
                        )
                    );
                    if size > limits.inbound_bytes && !is_stream_frame {
                        let _ = event_sender
                            .publish_transport_loss(
                                &driver_runtime,
                                &active_permits,
                                TransportFailure::InboundQueueOverflow,
                                event_sender.reserve_failure().await.ok(),
                            )
                            .await;
                        return Err(TransportError::QueueFull);
                    }
                    let invocation_order = tokio::select! {
                        _ = cancellation.changed() => return Ok(()),
                        guard = event_sender.invocation_order.lock() => guard,
                    };
                    let mut runtime = tokio::select! {
                        _ = cancellation.changed() => return Ok(()),
                        _ = event_sender.sender.closed() => return Err(TransportError::QueueClosed),
                        guard = driver_runtime.lock() => guard,
                    };
                    if matches!(
                        frame.body,
                        Some(wire::server_frame::Body::TransferGrantReady(_))
                    ) {
                        let result = runtime
                            .admission_mut()
                            .validate_runtime_server_frame(frame)
                            .map_err(RuntimeFrameError::Admission)
                            .and_then(|frame| {
                                let Some(wire::server_frame::Body::TransferGrantReady(ack)) =
                                    frame.body
                                else {
                                    unreachable!("checked grant acknowledgment body");
                                };
                                handshake_sender
                                    .transfer_grants
                                    .as_ref()
                                    .ok_or(RuntimeFrameError::UnsupportedRuntimeFrame)?
                                    .receive_grant_ack(&runtime, ack)
                            });
                        drop(runtime);
                        drop(invocation_order);
                        if let Err(error) = result {
                            let _ = event_sender
                                .publish_transport_loss(
                                    &driver_runtime,
                                    &active_permits,
                                    TransportFailure::MalformedFrame,
                                    None,
                                )
                                .await;
                            return Err(TransportError::Runtime(error));
                        }
                        continue;
                    }
                    if route_requests
                        && matches!(frame.body, Some(wire::server_frame::Body::RouteCancel(_)))
                    {
                        let result =
                            route_dispatch::receive_cancel(frame, &mut runtime, &handshake_sender)
                                .await;
                        drop(runtime);
                        drop(invocation_order);
                        if let Err(error) = result {
                            let _ = event_sender
                                .publish_transport_loss(
                                    &driver_runtime,
                                    &active_permits,
                                    TransportFailure::MalformedFrame,
                                    None,
                                )
                                .await;
                            return Err(TransportError::Runtime(error));
                        }
                        continue;
                    }
                    if (route_requests
                        && matches!(frame.body, Some(wire::server_frame::Body::RouteRequest(_))))
                        || (causal_work && causal_work::handles(&frame))
                    {
                        let incoming = if causal_work::handles(&frame) {
                            causal_work::receive(
                                frame,
                                &mut runtime,
                                &handshake_sender,
                                causal_work_status,
                            )
                            .map(|request| SessionEvent::CausalWork(Box::new(request)))
                        } else {
                            route_dispatch::receive(frame, &mut runtime, &handshake_sender)
                                .map(|request| SessionEvent::RouteRequest(Box::new(request)))
                        };
                        drop(runtime);
                        drop(invocation_order);
                        match incoming {
                            Ok(incoming) => {
                                let permits = u32::try_from(size.max(1))
                                    .map_err(|_| TransportError::QueueFull)?;
                                let permit = tokio::select! {
                                    _ = cancellation.changed() => return Ok(()),
                                    _ = event_sender.sender.closed() => return Err(TransportError::QueueClosed),
                                    result = event_sender.byte_budget.clone().acquire_many_owned(permits) => {
                                        result.map_err(|_| TransportError::QueueClosed)?
                                    }
                                };
                                event_sender
                                    .send_cancellable_with_permits(
                                        QueuedEvent {
                                            event: incoming,
                                            _permits: vec![permit],
                                            _stream_charge: None,
                                        },
                                        &mut cancellation,
                                    )
                                    .await?;
                                continue;
                            }
                            Err(error) => {
                                let _ = event_sender
                                    .publish_transport_loss(
                                        &driver_runtime,
                                        &active_permits,
                                        TransportFailure::MalformedFrame,
                                        None,
                                    )
                                    .await;
                                return Err(TransportError::Runtime(error));
                            }
                        }
                    }
                    let mut frame_charge = size;
                    let mut stream_charge = None;
                    let processed = runtime
                        .process_server_frame_with_references(
                            frame,
                            tokio::time::Instant::now().into_std(),
                            |invocation, runtime, part| {
                                handshake_sender
                                    .transfer_grants
                                    .as_ref()
                                    .is_some_and(|grants| {
                                        grants.verify_reference(runtime, invocation, part)
                                    })
                            },
                        )
                        .and_then(|update| {
                            use router_core::InvocationUpdate;
                            let update = match update {
                                ConnectRuntimeUpdate::Invocation(
                                    InvocationUpdate::EventBuffered { invocation_id, .. },
                                ) => {
                                    // This driver is the sole consumer of Core's staging buffer.
                                    // Move the payload into the bounded Connect FIFO before reading
                                    // another frame, including that invocation's terminal.
                                    let stream_update = runtime
                                        .pop_buffered_event(&invocation_id)
                                        .ok_or(RuntimeFrameError::InvalidTransition)?;
                                    let charge = estimate_invocation_update(&stream_update)
                                        .and_then(|charge| size.checked_add(charge));
                                    if charge.is_some_and(|charge| charge <= limits.inbound_bytes) {
                                        stream_charge = StreamCharge::try_acquire(
                                            &stream_usage,
                                            &invocation_id,
                                            size,
                                            stream_limits,
                                        );
                                    }
                                    if stream_charge.is_some() {
                                        return Ok(ConnectRuntimeUpdate::Invocation(stream_update));
                                    }
                                    runtime.fail_invocation_stream_overflow(&invocation_id)?
                                }
                                other => {
                                    if is_stream_frame {
                                        // A rejected stream frame's payload isn't retained.
                                        frame_charge = 0;
                                    }
                                    return Ok(other);
                                }
                            };
                            frame_charge = 0;
                            Ok(ConnectRuntimeUpdate::Invocation(update))
                        });
                    if !runtime.admission().is_ready() {
                        if let Some(grants) = &handshake_sender.transfer_grants {
                            grants.close();
                        }
                    }
                    if let Ok(ConnectRuntimeUpdate::Invocation(
                        router_core::InvocationUpdate::Terminal {
                            invocation_id,
                            disposition: router_core::TerminalDisposition::Applied,
                            ..
                        },
                    )) = &processed
                    {
                        active_permits
                            .lock()
                            .expect("active permits lock poisoned")
                            .remove(invocation_id.as_str());
                        if let Some(grants) = &handshake_sender.transfer_grants {
                            grants.prune(&runtime);
                        }
                    }
                    drop(runtime);
                    if matches!(
                        &processed,
                        Ok(ConnectRuntimeUpdate::Invocation(
                            router_core::InvocationUpdate::Terminal {
                                disposition: router_core::TerminalDisposition::Applied,
                                ..
                            }
                        ))
                    ) {
                        event_sender.route_changed.notify_waiters();
                        handshake_sender.timing_changed.notify_one();
                    }
                    match processed {
                        Ok(update) => {
                            if let (
                                Some(diagnostics),
                                ConnectRuntimeUpdate::Invocation(
                                    router_core::InvocationUpdate::Diagnostic(anomaly),
                                ),
                            ) = (&diagnostics, &update)
                            {
                                diagnostics.invocation_anomaly(anomaly);
                            }
                            let combined_charge = estimate_update_charge(&update)
                                .and_then(|charge| frame_charge.checked_add(charge))
                                .filter(|charge| *charge <= event_sender.max_bytes);
                            let Some(combined_charge) = combined_charge else {
                                drop(invocation_order);
                                let _ = event_sender
                                    .publish_transport_loss(
                                        &driver_runtime,
                                        &active_permits,
                                        TransportFailure::InboundQueueOverflow,
                                        None,
                                    )
                                    .await;
                                return Err(TransportError::QueueFull);
                            };
                            let permits = u32::try_from(combined_charge)
                                .map_err(|_| TransportError::QueueFull)?;
                            let permit = tokio::select! {
                                _ = cancellation.changed() => return Ok(()),
                                _ = event_sender.sender.closed() => return Err(TransportError::QueueClosed),
                                result = event_sender.byte_budget.clone().acquire_many_owned(permits) => {
                                    result.map_err(|_| TransportError::QueueClosed)?
                                }
                            };
                            let fatal_protocol_error = matches!(
                                &update,
                                ConnectRuntimeUpdate::Server(
                                    router_core::RuntimeServerEvent::ProtocolError(error)
                                ) if error.fatal_connection
                            );
                            if let Err(error) = event_sender
                                .send_cancellable_with_permits(
                                    QueuedEvent {
                                        event: SessionEvent::Runtime(Box::new(update)),
                                        _permits: vec![permit],
                                        _stream_charge: stream_charge,
                                    },
                                    &mut cancellation,
                                )
                                .await
                            {
                                drop(invocation_order);
                                if *cancellation.borrow() {
                                    return Err(error);
                                }
                                let _ = event_sender
                                    .publish_transport_loss(
                                        &driver_runtime,
                                        &active_permits,
                                        TransportFailure::InboundQueueClosed,
                                        None,
                                    )
                                    .await;
                                return Err(error);
                            }
                            if fatal_protocol_error {
                                drop(invocation_order);
                                let _ = event_sender
                                    .publish_transport_loss(
                                        &driver_runtime,
                                        &active_permits,
                                        TransportFailure::FatalProtocolError,
                                        event_sender.reserve_failure().await.ok(),
                                    )
                                    .await;
                                return Ok(());
                            }
                        }
                        Err(error) => {
                            if let Some(diagnostics) = &diagnostics {
                                let kind = match error {
                                    RuntimeFrameError::UnsupportedRuntimeFrame => {
                                        DiagnosticKind::UnsupportedFrame
                                    }
                                    _ => DiagnosticKind::InvalidFrame,
                                };
                                diagnostics.record(kind);
                            }
                            let fatal =
                                !matches!(error, RuntimeFrameError::InvalidTerminalSemantics);
                            if fatal {
                                drop(invocation_order);
                                let _ = event_sender
                                    .publish_transport_loss(
                                        &driver_runtime,
                                        &active_permits,
                                        TransportFailure::MalformedFrame,
                                        event_sender.reserve_failure().await.ok(),
                                    )
                                    .await;
                                return Err(TransportError::Runtime(error));
                            }
                        }
                    }
                }
            };
            // Own the timer alongside the reader: stopping this driver also
            // drops any timer waiting for the reserved control lane.
            let result = tokio::select! {
                biased;
                result = result => Some(result),
                // Explicit close must also interrupt a driver blocked publishing
                // transport loss into a full but still attached consumer queue.
                _ = shutdown.wait_for(|closed| *closed) => None,
                () = timer_sender.run_invocation_timer() => unreachable!("timer is driver-owned"),
                () = async {
                    if let Some(grants) = &transfer_grants {
                        grants.sweep().await;
                    }
                }, if transfer_grants.is_some() => unreachable!("grant sweep is driver-owned"),
            };
            let result = result.unwrap_or(if handshake_complete {
                Ok(())
            } else {
                Err(TransportError::QueueClosed)
            });
            if let Some(grants) = &transfer_grants {
                grants.close();
            }
            *driver_outbound_open.lock().await = false;
            let unsettled = !active_permits
                .lock()
                .expect("active permits lock poisoned")
                .is_empty();
            if *shutdown.borrow() && unsettled {
                // A local close cannot depend on the consumer draining updates.
                // Settle Core after fencing new sends; do not publish into the
                // abandoned queue or overwrite a terminal already applied there.
                driver_runtime
                    .lock()
                    .await
                    .fail_active_invocations_transport_lost();
                active_permits
                    .lock()
                    .expect("active permits lock poisoned")
                    .clear();
            }
            event_sender.route_changed.notify_waiters();
            if let Some(diagnostics) = diagnostics {
                if !handshake_complete
                    && matches!(&result, Err(error) if *error != TransportError::QueueClosed)
                {
                    diagnostics.record(DiagnosticKind::ConnectRejected);
                }
                diagnostics.record(DiagnosticKind::ConnectClosed);
            }
            result
        });
        ConnectSession {
            sender,
            events: ConnectReceiver { receiver: event_rx },
            source_events: source_receiver,
            source_owner,
            cancel,
            #[cfg(test)]
            event_byte_budget,
            task: Some(task),
        }
    }
}

fn estimate_update_charge(update: &ConnectRuntimeUpdate) -> Option<usize> {
    match update {
        ConnectRuntimeUpdate::Invocation(update) => estimate_invocation_update(update),
        ConnectRuntimeUpdate::HandshakeProgress { .. } => Some(512),
        ConnectRuntimeUpdate::Server(event) => {
            Some(
                512usize.checked_add(match event {
                    router_core::RuntimeServerEvent::Heartbeat(_) => 128,
                    router_core::RuntimeServerEvent::ShutdownAck(_) => 512,
                    router_core::RuntimeServerEvent::ProtocolError(error) => error
                        .safe_message
                        .len()
                        .checked_add(error.diagnostic_id.len())?,
                })?,
            )
        }
    }
}

fn estimate_invocation_update(update: &router_core::InvocationUpdate) -> Option<usize> {
    let id_charge = |id: &InvocationId| checked_charge([256, id.to_string().len()]);
    let payload_charge = |payload: &router_core::JsonPayload| {
        let digest_charge = payload.schema_digest.as_ref().map_or(Some(0), |digest| {
            checked_charge([digest.algorithm.len(), digest.value.len()])
        })?;
        checked_charge([
            payload.utf8_json.len(),
            payload.schema_id.len(),
            payload.schema_profile.len(),
            digest_charge,
        ])
    };
    match update {
        router_core::InvocationUpdate::Terminal {
            invocation_id,
            outcome,
            ..
        } => {
            let payload = outcome.result.as_ref().map_or(Some(0), payload_charge)?;
            checked_charge([
                id_charge(invocation_id)?,
                payload,
                outcome.safe_message.as_ref().map_or(0, String::len),
                outcome
                    .diagnostic_id
                    .as_ref()
                    .map_or(0, |id| id.to_string().len()),
                outcome
                    .target_code_namespace
                    .as_ref()
                    .map_or(0, String::len),
                outcome.target_code.as_ref().map_or(0, String::len),
            ])
        }
        router_core::InvocationUpdate::Accepted(invocation_id)
        | router_core::InvocationUpdate::Started(invocation_id)
        | router_core::InvocationUpdate::LifecycleAction { invocation_id, .. }
        | router_core::InvocationUpdate::EventBuffered { invocation_id, .. } => {
            id_charge(invocation_id)
        }
        router_core::InvocationUpdate::Diagnostic(diagnostic) => checked_charge([
            256,
            diagnostic
                .invocation_id
                .as_ref()
                .map_or(0, |id| id.to_string().len()),
        ]),
        router_core::InvocationUpdate::OperationEvent {
            invocation_id,
            event_kind,
            payload,
            data,
            ..
        } => {
            let payload = payload.as_ref().map_or(Some(0), payload_charge)?;
            let data_charge = data
                .iter()
                .try_fold(0usize, |total, part| total.checked_add(part.encoded_len()))?;
            checked_charge([
                id_charge(invocation_id)?,
                event_kind.len(),
                payload,
                data_charge,
            ])
        }
        router_core::InvocationUpdate::OperationItem {
            invocation_id,
            payload,
            ..
        } => checked_charge([id_charge(invocation_id)?, payload_charge(payload)?]),
    }
}

fn checked_charge(parts: impl IntoIterator<Item = usize>) -> Option<usize> {
    parts
        .into_iter()
        .try_fold(0usize, |total, part| total.checked_add(part))
}

fn request_stream(
    receiver: mpsc::Receiver<QueuedFrame>,
    handshake: Handshake,
    protocol: router_core::ProtocolVersion,
    generation_id: String,
    grant_writer: Option<GrantWriter>,
    #[cfg(test)] writer_gate: std::sync::Arc<tokio::sync::Mutex<Option<std::sync::Arc<Semaphore>>>>,
    #[cfg(test)] writer_gate_started: std::sync::Arc<tokio::sync::Notify>,
) -> impl Stream<Item = ClientFrame> + Send + 'static {
    let first = ClientFrame {
        protocol: Some(wire::ProtocolVersion {
            major: protocol.major,
            minor: protocol.minor,
        }),
        connection_generation: Some(Id {
            value: generation_id,
        }),
        message_id: Some(Id {
            value: "handshake-1".to_owned(),
        }),
        body: Some(ClientBody::Handshake(handshake)),
    };
    let body_stream = futures_util::stream::unfold(
        (receiver, grant_writer),
        move |(mut receiver, grant_writer)| {
            #[cfg(test)]
            let (writer_gate, writer_gate_started) =
                (writer_gate.clone(), writer_gate_started.clone());
            async move {
                loop {
                    let mut queued = receiver.recv().await?;
                    #[cfg(test)]
                    if let Some(gate) = writer_gate.lock().await.clone() {
                        writer_gate_started.notify_one();
                        let permit = gate.acquire_owned().await.ok()?;
                        permit.forget();
                    }
                    if let Some(writer) = &grant_writer {
                        if !writer.filter(&mut queued).await {
                            continue;
                        }
                    }
                    return Some((queued.frame, (receiver, grant_writer)));
                }
            }
        },
    );
    futures_util::stream::once(async move { first }).chain(body_stream)
}

#[allow(dead_code)]
fn _invocation_seam(
    invocation: Invocation,
    operation_id: String,
    output_mode: InvocationOutputMode,
    timing: InvocationTiming,
) -> InvocationRequest {
    InvocationRequest {
        invocation,
        operation_id,
        output_mode,
        timing,
    }
}
#[allow(dead_code)]
fn _event_type(_: ConnectRuntimeUpdate, _: RuntimeFrameError, _: ServerFrame) {}

#[cfg(test)]
mod tests {
    use super::*;

    mod diagnostic_tests;
    mod invocation_timer_tests;
    mod route_dispatch_tests;
    mod route_owner_tests;
    mod source_event_tests;
    mod streaming_tests;
    mod transfer_grant_tests;

    const TEST_SCHEMA: &[u8] = br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"name":{"type":"string"}},"required":["name"],"additionalProperties":false}"#;

    fn test_runtime_pending() -> ConnectRuntime {
        test_runtime_with_causal_work(None)
    }

    fn test_runtime_with_causal_work(
        opt_in: Option<causal_work::CausalWorkOptIn>,
    ) -> ConnectRuntime {
        let mut policy = router_core::DescriptorPolicy {
            configured_module_id: "module-a".to_owned(),
            allowed_capabilities: ["lookup".to_owned()].into_iter().collect(),
            required_capabilities: ["lookup".to_owned()].into_iter().collect(),
            supported_extensions: Default::default(),
            required_extensions: Default::default(),
        };
        if let Some(opt_in) = opt_in {
            opt_in.allow_in(&mut policy);
        }
        ConnectRuntime::new(router_core::ConnectAdmission::new(
            router_core::ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 1,
            },
            policy,
            router_json_schema::Limits::default(),
        ))
    }

    fn ready_ack() -> wire::HandshakeAck {
        let compiled = router_json_schema::CompiledSchema::compile(
            "profile",
            TEST_SCHEMA,
            &router_json_schema::Limits::default(),
        )
        .unwrap();
        let schema = || wire::SchemaDocument {
            utf8_json: TEST_SCHEMA.to_vec(),
            schema_id: "profile".to_owned(),
            schema_profile: router_json_schema::PROFILE_ID.to_owned(),
            canonical_schema_digest: Some(wire::Digest {
                algorithm: "sha-256".to_owned(),
                value: compiled.digest.to_vec(),
            }),
        };
        wire::HandshakeAck {
            selected_protocol: Some(wire::ProtocolVersion { major: 1, minor: 0 }),
            descriptor: Some(wire::CapabilityDescriptor {
                module_id: "module-a".to_owned(),
                implementation_name: "test".to_owned(),
                implementation_version: "1".to_owned(),
                capabilities: vec![wire::Capability {
                    capability_id: "lookup".to_owned(),
                    semantic_version: "1.0".to_owned(),
                }],
                operations: vec![wire::OperationDescriptor {
                    operation_id: "lookup".to_owned(),
                    semantic_version: "1.0".to_owned(),
                    input_schema: Some(schema()),
                    output_schema: Some(schema()),
                    output_modes: vec!["events".to_owned()],
                    idempotent: false,
                    supports_cancel: true,
                    max_concurrency: 1,
                    media: vec![],
                    item_schema: None,
                }],
                extensions: vec![],
                max_concurrency: 1,
            }),
            generation_id: Some(Id {
                value: "generation-1".to_owned(),
            }),
            selected_extensions: vec![],
        }
    }

    fn test_runtime() -> ConnectRuntime {
        let mut runtime = test_runtime_pending();
        runtime
            .process_server_frame(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            ))
            .unwrap();
        runtime
    }

    #[tokio::test]
    async fn concurrent_terminal_and_transport_loss_preserve_first_terminal() {
        let mut ready_runtime = test_runtime();
        ready_runtime
            .process_server_frame(server_frame(
                wire::server_frame::Body::Ready(wire::Ready {
                    generation_id: Some(Id {
                        value: "generation-1".to_owned(),
                    }),
                }),
                "ready-before-race",
            ))
            .unwrap();
        let runtime = std::sync::Arc::new(tokio::sync::Mutex::new(ready_runtime));
        let invocation_id = InvocationId::new("terminal-loss-race").unwrap();
        runtime
            .lock()
            .await
            .register_dispatched_invocation_with_timing(
                invocation_id.clone(),
                "lookup".to_owned(),
                InvocationOutputMode::Events,
                InvocationTiming::new(None, std::time::Duration::from_secs(5)),
            )
            .unwrap();
        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(3));
        let terminal_runtime = runtime.clone();
        let terminal_barrier = barrier.clone();
        let terminal = tokio::spawn(async move {
            terminal_barrier.wait().await;
            terminal_runtime
                .lock()
                .await
                .process_server_frame(server_frame(
                    wire::server_frame::Body::Terminal(wire::Terminal {
                        invocation_id: Some(Id {
                            value: "terminal-loss-race".to_owned(),
                        }),
                        outcome: Some(wire::TerminalOutcome {
                            outcome: wire::OutcomeKind::Succeeded as i32,
                            cause: wire::CauseCategory::CauseUnspecified as i32,
                            execution: wire::ExecutionKnowledge::Completed as i32,
                            result: None,
                            safe_message: String::new(),
                            diagnostic_id: String::new(),
                            retry_hint: false,
                            target_code_namespace: String::new(),
                            target_code: String::new(),
                        }),
                    }),
                    "race-terminal",
                ))
        });
        let loss_runtime = runtime.clone();
        let loss_barrier = barrier.clone();
        let loss = tokio::spawn(async move {
            loss_barrier.wait().await;
            loss_runtime
                .lock()
                .await
                .fail_active_invocations_transport_lost()
        });
        barrier.wait().await;
        let _ = terminal.await.unwrap();
        let _ = loss.await.unwrap();
        let runtime = runtime.lock().await;
        let terminal = runtime
            .invocation_lifecycle(&invocation_id)
            .and_then(|lifecycle| lifecycle.terminal())
            .unwrap();
        assert!(
            (terminal.outcome == router_core::OutcomeKind::Succeeded
                && terminal.execution == router_core::ExecutionKnowledge::Completed)
                || (terminal.outcome == router_core::OutcomeKind::Unknown
                    && terminal.cause == Some(router_core::CauseCategory::TransportLost)
                    && terminal.execution == router_core::ExecutionKnowledge::PossiblyStarted)
        );
    }

    #[tokio::test]
    async fn writer_fault_before_visibility_is_unknown_and_never_replayed() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let gate = std::sync::Arc::new(Semaphore::new(0));
        let writer_gate_started = session.sender.writer_gate_started.clone();
        *session.sender.writer_gate.lock().await = Some(gate.clone());

        let handshake = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(handshake.body, Some(ClientBody::Handshake(_))));
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ack = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap()
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ready = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation(
                "fault-before-visible",
            ))))
            .await
            .unwrap();
        tokio::time::timeout(
            std::time::Duration::from_secs(3),
            writer_gate_started.notified(),
        )
        .await
        .expect("writer should reach the test gate before the injected failure");
        responses
            .send(Err(Status::unavailable("injected writer-side failure")))
            .await
            .unwrap();

        let mut saw_terminal = false;
        let mut saw_failure = false;
        while !saw_terminal || !saw_failure {
            match tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap()
            {
                Some(SessionEvent::Runtime(update)) => {
                    if let ConnectRuntimeUpdate::Invocation(
                        router_core::InvocationUpdate::Terminal {
                            invocation_id,
                            outcome,
                            disposition: router_core::TerminalDisposition::Applied,
                            ..
                        },
                    ) = *update
                    {
                        assert_eq!(invocation_id.to_string(), "fault-before-visible");
                        assert_eq!(outcome.outcome, router_core::OutcomeKind::Unknown);
                        assert_eq!(
                            outcome.cause,
                            Some(router_core::CauseCategory::TransportLost)
                        );
                        assert_eq!(
                            outcome.execution,
                            router_core::ExecutionKnowledge::PossiblyStarted
                        );
                        saw_terminal = true;
                    }
                }
                Some(SessionEvent::Failure(TransportFailure::Grpc(GrpcFailure::Unavailable))) => {
                    saw_failure = true;
                }
                other => panic!("unexpected event during injected writer failure: {other:?}"),
            }
        }
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), requests.recv())
                .await
                .is_err()
        );
        let terminal_after_fault = session
            .sender
            .runtime
            .lock()
            .await
            .invocation_lifecycle(&InvocationId::new("fault-before-visible").unwrap())
            .and_then(|lifecycle| lifecycle.terminal())
            .cloned()
            .unwrap();
        assert_eq!(
            terminal_after_fault.outcome,
            router_core::OutcomeKind::Unknown
        );
        assert_eq!(
            terminal_after_fault.cause,
            Some(router_core::CauseCategory::TransportLost)
        );
        assert_eq!(
            terminal_after_fault.execution,
            router_core::ExecutionKnowledge::PossiblyStarted
        );
        gate.close();
        assert_eq!(
            session.join().await.unwrap_err(),
            TransportError::GrpcStatus(GrpcFailure::Unavailable)
        );
    }

    #[tokio::test]
    async fn live_driver_terminal_races_peer_status_without_rewriting_first_outcome() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let handshake = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(handshake.body, Some(ClientBody::Handshake(_))));
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ack = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap()
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ready = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation("live-race"))))
            .await
            .unwrap();
        let _invocation = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();

        let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(3));
        let terminal_responses = responses.clone();
        let terminal_barrier = barrier.clone();
        let terminal_sender = tokio::spawn(async move {
            terminal_barrier.wait().await;
            terminal_responses
                .send(Ok(server_frame(
                    wire::server_frame::Body::Terminal(wire::Terminal {
                        invocation_id: Some(Id {
                            value: "live-race".to_owned(),
                        }),
                        outcome: Some(wire::TerminalOutcome {
                            outcome: wire::OutcomeKind::Succeeded as i32,
                            cause: wire::CauseCategory::CauseUnspecified as i32,
                            execution: wire::ExecutionKnowledge::Completed as i32,
                            result: None,
                            safe_message: String::new(),
                            diagnostic_id: String::new(),
                            retry_hint: false,
                            target_code_namespace: String::new(),
                            target_code: String::new(),
                        }),
                    }),
                    "racing-terminal",
                )))
                .await
                .unwrap();
        });
        let loss_responses = responses.clone();
        let loss_barrier = barrier.clone();
        let loss_sender = tokio::spawn(async move {
            loss_barrier.wait().await;
            loss_responses
                .send(Err(Status::unavailable("racing status")))
                .await
                .unwrap();
        });
        barrier.wait().await;
        terminal_sender.await.unwrap();
        loss_sender.await.unwrap();

        let mut terminal_outcome = None;
        let mut saw_failure = false;
        while !saw_failure {
            match tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap()
            {
                Some(SessionEvent::Runtime(update)) => {
                    if let ConnectRuntimeUpdate::Invocation(
                        router_core::InvocationUpdate::Terminal {
                            invocation_id,
                            outcome,
                            disposition: router_core::TerminalDisposition::Applied,
                            ..
                        },
                    ) = *update
                    {
                        assert_eq!(invocation_id.to_string(), "live-race");
                        terminal_outcome = Some(outcome);
                    }
                }
                Some(SessionEvent::Failure(TransportFailure::Grpc(GrpcFailure::Unavailable))) => {
                    saw_failure = true;
                }
                other => panic!("unexpected event during live terminal/status race: {other:?}"),
            }
        }
        let outcome = terminal_outcome.expect("transport loss must terminalize the active call");
        assert!(
            (outcome.outcome == router_core::OutcomeKind::Succeeded
                && outcome.execution == router_core::ExecutionKnowledge::Completed)
                || (outcome.outcome == router_core::OutcomeKind::Unknown
                    && outcome.cause == Some(router_core::CauseCategory::TransportLost)
                    && outcome.execution == router_core::ExecutionKnowledge::PossiblyStarted)
        );
        let terminal_after_failure = session
            .sender
            .runtime
            .lock()
            .await
            .invocation_lifecycle(&InvocationId::new("live-race").unwrap())
            .and_then(|lifecycle| lifecycle.terminal())
            .cloned()
            .unwrap();
        assert_eq!(terminal_after_failure, outcome);
        assert_eq!(
            session.join().await.unwrap_err(),
            TransportError::GrpcStatus(GrpcFailure::Unavailable)
        );
    }

    #[tokio::test]
    async fn writer_gate_models_blocked_queue_saturation_and_pre_visibility_failure() {
        let (sender, receiver) = mpsc::channel(1);
        let gate = std::sync::Arc::new(Semaphore::new(0));
        let writer_gate = std::sync::Arc::new(tokio::sync::Mutex::new(Some(gate.clone())));
        let stream = request_stream(
            receiver,
            test_handshake(),
            router_core::ProtocolVersion { major: 1, minor: 0 },
            "generation-1".to_owned(),
            None,
            writer_gate,
            std::sync::Arc::new(tokio::sync::Notify::new()),
        );
        tokio::pin!(stream);
        assert!(matches!(
            stream.next().await.and_then(|frame| frame.body),
            Some(ClientBody::Handshake(_))
        ));

        let budget = std::sync::Arc::new(Semaphore::new(10));
        let make_frame = |message_id: &str| QueuedFrame {
            frame: ClientFrame {
                protocol: Some(wire::ProtocolVersion { major: 1, minor: 0 }),
                connection_generation: Some(Id {
                    value: "generation-1".to_owned(),
                }),
                message_id: Some(Id {
                    value: message_id.to_owned(),
                }),
                body: Some(ClientBody::Shutdown(wire::Shutdown {
                    reason: message_id.to_owned(),
                    grace_ms: 0,
                })),
            },
            _permits: vec![budget.clone().try_acquire_many_owned(1).unwrap()],
            _frame_slot: budget.clone().try_acquire_many_owned(1).unwrap(),
            grant: None,
        };
        sender.send(make_frame("blocked")).await.unwrap();
        let mut next = Box::pin(stream.next());
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), &mut next)
                .await
                .is_err()
        );
        assert_eq!(sender.capacity(), 1);
        sender.send(make_frame("queued")).await.unwrap();
        assert_eq!(sender.capacity(), 0);
        assert!(sender.try_send(make_frame("saturated")).is_err());

        gate.close();
        assert!(next.await.is_none());
        assert_eq!(budget.available_permits(), 10);
        assert_eq!(sender.capacity(), 1);
    }

    #[test]
    fn default_limits_are_finite_and_valid() {
        let limits = TransportLimits::default();
        assert_eq!(limits.max_frame_bytes, 4 * 1024 * 1024);
        assert_eq!(limits.outbound_frames, 64);
        assert_eq!(limits.outbound_bytes, 8 * 1024 * 1024);
        assert_eq!(limits.inbound_updates, 64);
        assert_eq!(limits.inbound_bytes, 8 * 1024 * 1024);
        assert_eq!(limits.active_invocations, 64);
        assert!(limits.validate().is_ok());
    }

    #[test]
    fn zero_or_unsupported_limits_are_rejected() {
        let zero_limit = TransportLimits {
            inbound_updates: 0,
            ..TransportLimits::default()
        };
        assert_eq!(zero_limit.validate(), Err(TransportError::InvalidLimits));
        let too_small_inbound = TransportLimits {
            inbound_bytes: 3,
            ..TransportLimits::default()
        };
        assert_eq!(
            too_small_inbound.validate(),
            Err(TransportError::InvalidLimits)
        );
        let no_control_reserve = TransportLimits {
            outbound_frames: 1,
            ..TransportLimits::default()
        };
        assert_eq!(
            no_control_reserve.validate(),
            Err(TransportError::InvalidLimits)
        );
        let unsupported_limit = TransportLimits {
            inbound_bytes: u32::MAX as usize + 1,
            ..TransportLimits::default()
        };
        assert_eq!(
            unsupported_limit.validate(),
            Err(TransportError::InvalidLimits)
        );
    }

    #[test]
    fn grpc_status_mapping_does_not_expose_status_message() {
        let failure = TransportError::from(Status::permission_denied("sensitive server detail"));
        assert_eq!(
            failure,
            TransportError::GrpcStatus(GrpcFailure::PermissionDenied)
        );
        assert!(!failure.to_string().contains("sensitive server detail"));
    }

    struct ScriptedModule {
        requests: tokio::sync::mpsc::UnboundedSender<ClientFrame>,
        responses: std::sync::Arc<tokio::sync::Mutex<mpsc::Receiver<Result<ServerFrame, Status>>>>,
        expected_bearer: Option<&'static str>,
    }

    #[tonic::async_trait]
    impl wire::module_link_server::ModuleLink for ScriptedModule {
        type ConnectStream = tokio_stream::wrappers::ReceiverStream<Result<ServerFrame, Status>>;
        type TransferStream =
            tokio_stream::wrappers::ReceiverStream<Result<wire::TransferFrame, Status>>;

        async fn connect(
            &self,
            request: Request<tonic::Streaming<ClientFrame>>,
        ) -> Result<tonic::Response<Self::ConnectStream>, Status> {
            if let Some(expected) = self.expected_bearer {
                let actual = request
                    .metadata()
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.strip_prefix("Bearer "));
                if actual != Some(expected) {
                    return Err(Status::unauthenticated("invalid test credential"));
                }
            }
            let mut request = request.into_inner();
            let requests = self.requests.clone();
            tokio::spawn(async move {
                while let Ok(Some(frame)) = request.message().await {
                    if requests.send(frame).is_err() {
                        break;
                    }
                }
            });
            let (response_tx, response_rx) = mpsc::channel(16);
            let scripted = self.responses.clone();
            tokio::spawn(async move {
                while let Some(frame) = scripted.lock().await.recv().await {
                    if response_tx.send(frame).await.is_err() {
                        break;
                    }
                }
            });
            Ok(tonic::Response::new(
                tokio_stream::wrappers::ReceiverStream::new(response_rx),
            ))
        }

        async fn transfer(
            &self,
            _request: Request<tonic::Streaming<wire::TransferFrame>>,
        ) -> Result<tonic::Response<Self::TransferStream>, Status> {
            Err(Status::unimplemented("transfer not part of test"))
        }

        async fn health(
            &self,
            _request: Request<wire::HealthRequest>,
        ) -> Result<tonic::Response<wire::HealthResponse>, Status> {
            Err(Status::unimplemented("health not part of test"))
        }
    }

    fn scripted_module(
        expected_bearer: Option<&'static str>,
    ) -> (
        ScriptedModule,
        tokio::sync::mpsc::UnboundedReceiver<ClientFrame>,
        mpsc::Sender<Result<ServerFrame, Status>>,
    ) {
        let (request_tx, request_rx) = tokio::sync::mpsc::unbounded_channel();
        let (response_tx, response_rx) = mpsc::channel(16);
        let service = ScriptedModule {
            requests: request_tx,
            responses: std::sync::Arc::new(tokio::sync::Mutex::new(response_rx)),
            expected_bearer,
        };
        (service, request_rx, response_tx)
    }

    async fn in_process_client() -> (
        ModuleLinkClient<Channel>,
        tokio::sync::mpsc::UnboundedReceiver<ClientFrame>,
        mpsc::Sender<Result<ServerFrame, Status>>,
    ) {
        in_process_client_with_bearer(None).await
    }

    async fn in_process_client_with_bearer(
        expected_bearer: Option<&'static str>,
    ) -> (
        ModuleLinkClient<Channel>,
        tokio::sync::mpsc::UnboundedReceiver<ClientFrame>,
        mpsc::Sender<Result<ServerFrame, Status>>,
    ) {
        let (service, request_rx, response_tx) = scripted_module(expected_bearer);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(listener);
        tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(wire::module_link_server::ModuleLinkServer::new(service))
                .serve_with_incoming(incoming)
                .await
                .unwrap();
        });
        let channel = Channel::from_shared(format!("http://{address}"))
            .unwrap()
            .connect()
            .await
            .unwrap();
        (ModuleLinkClient::new(channel), request_rx, response_tx)
    }

    fn test_handshake() -> Handshake {
        Handshake {
            supported_protocol: Some(wire::VersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 1,
            }),
            configured_module_id: "module-a".to_owned(),
            router_instance_id: Some(Id {
                value: "router-a".to_owned(),
            }),
            connection_nonce: Some(Id {
                value: "nonce-a".to_owned(),
            }),
            extensions: vec![],
        }
    }

    fn server_frame(body: wire::server_frame::Body, message_id: &str) -> ServerFrame {
        ServerFrame {
            protocol: Some(wire::ProtocolVersion { major: 1, minor: 0 }),
            connection_generation: Some(Id {
                value: "generation-1".to_owned(),
            }),
            message_id: Some(Id {
                value: message_id.to_owned(),
            }),
            body: Some(body),
        }
    }

    fn ready_frames() -> [ServerFrame; 1] {
        [server_frame(
            wire::server_frame::Body::Ready(wire::Ready {
                generation_id: Some(Id {
                    value: "generation-1".to_owned(),
                }),
            }),
            "ready",
        )]
    }

    const TLS_TEST_TOKEN: &str = "test-canary-secret";

    struct TlsTestProvider;

    impl router_connector::CredentialProvider for TlsTestProvider {
        type Error = ();

        async fn resolve(&self, credential_ref: &str) -> Result<router_connector::SecretToken, ()> {
            assert_eq!(credential_ref, "credential/test");
            Ok(router_connector::SecretToken::new(TLS_TEST_TOKEN.into()).unwrap())
        }
    }

    #[tokio::test]
    async fn open_remote_tls_connect_reaches_ready() {
        use std::time::Duration;
        use tonic::transport::{Identity, Server, ServerTlsConfig};

        const TIMEOUT: Duration = Duration::from_secs(5);
        const INVOCATION_ID: &str = "tls-unary";
        let (service, mut requests, responses) = scripted_module(Some(TLS_TEST_TOKEN));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let certified = rcgen::generate_simple_self_signed(vec![address.ip().to_string()]).unwrap();
        let certificate = certified.cert.pem();
        let identity = Identity::from_pem(&certificate, certified.key_pair.serialize_pem());
        let endpoint = router_connector::RemoteEndpoint::parse(&format!("https://{address}"))
            .unwrap()
            .with_ca_pem(&certificate);
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let server = Server::builder()
            .tls_config(ServerTlsConfig::new().identity(identity))
            .unwrap()
            .add_service(wire::module_link_server::ModuleLinkServer::new(service))
            .serve_with_incoming_shutdown(
                tokio_stream::wrappers::TcpListenerStream::new(listener),
                async {
                    let _ = stopped.await;
                },
            );
        let mut server = tokio::spawn(server);

        let exchange = tokio::time::timeout(TIMEOUT, async move {
            let handshake = test_handshake();
            let opt_in = causal_work::CausalWorkOptIn::WithStatusAndCancel;
            let mut session = ConnectTransport::new(TransportLimits::default())
                .unwrap()
                .with_causal_work_opt_in(opt_in)
                .open_remote(
                    &endpoint,
                    "credential/test",
                    &TlsTestProvider,
                    router_connector::ConnectTimeouts {
                        connect: TIMEOUT,
                        tls: TIMEOUT,
                    },
                    handshake.clone(),
                    "generation-1",
                    test_runtime_with_causal_work(Some(opt_in)),
                )
                .await
                .expect("open remote TLS transport");

            let first = tokio::select! {
                request = requests.recv() => request.expect("Connect handshake frame"),
                event = session.events.recv() => panic!("Connect failed before handshake: {event:?}"),
            };
            let mut expected = handshake;
            opt_in.offer(&mut expected);
            assert_eq!(first.body, Some(ClientBody::Handshake(expected.clone())));
            assert_eq!(expected.extensions.len(), 2);
            let mut ack = ready_ack();
            ack.selected_extensions = expected.extensions;
            ack.descriptor.as_mut().unwrap().operations[0].output_modes = vec!["unary".to_owned()];
            responses
                .send(Ok(server_frame(
                    wire::server_frame::Body::HandshakeAck(ack),
                    "ack",
                )))
                .await
                .unwrap();
            let [ready] = ready_frames();
            responses.send(Ok(ready)).await.unwrap();
            for ready in [false, true] {
                let event = session.events.recv().await;
                assert!(
                    matches!(
                        &event,
                        Some(SessionEvent::Runtime(update))
                            if **update == ConnectRuntimeUpdate::HandshakeProgress { ready }
                    ),
                    "unexpected handshake progress: {event:?}"
                );
            }
            let generation = session
                .sender
                .admitted_generation()
                .await
                .expect("ready generation");
            assert_eq!(
                generation.handshake().generation_id().as_str(),
                "generation-1"
            );
            assert!(generation.causal_work_status_negotiated());
            session.bind_verified_route_peer().await.unwrap();
            responses.send(Ok(server_frame(
                wire::server_frame::Body::RuntimeQuery(wire::RuntimeQuery {
                    task_id: Some(wire::Id { value: "fixture-task".into() }),
                }),
                "query",
            ))).await.unwrap();
            assert!(matches!(session.events.recv().await,
                Some(SessionEvent::CausalWork(request)) if request.is_status()));

            let mut invocation = test_invocation(INVOCATION_ID);
            invocation.output_mode = InvocationOutputMode::Unary;
            invocation.invocation.output_mode = "unary".to_owned();
            let expected = invocation.invocation.clone();
            session
                .sender
                .send(Command::Invoke(Box::new(invocation)))
                .await
                .unwrap();
            let outgoing = requests.recv().await.expect("unary invocation frame");
            let Some(ClientBody::Invocation(received)) = outgoing.body else {
                panic!("unexpected unary request: {:?}", outgoing.body);
            };
            assert_eq!(received, expected);
            assert_eq!(outgoing.connection_generation.unwrap().value, "generation-1");
            let mut result = received.input.unwrap();
            result.utf8_json = br#"{"name":"done"}"#.to_vec();
            responses
                .send(Ok(server_frame(
                    wire::server_frame::Body::Terminal(wire::Terminal {
                    invocation_id: received.invocation_id,
                        outcome: Some(wire::TerminalOutcome {
                            outcome: wire::OutcomeKind::Succeeded as i32,
                            execution: wire::ExecutionKnowledge::Completed as i32,
                            result: Some(result),
                            ..Default::default()
                        }),
                    }),
                    "terminal",
                )))
                .await
                .unwrap();
            let event = session.events.recv().await;
            assert!(
                matches!(
                    &event,
                    Some(SessionEvent::Runtime(update)) if matches!(
                        &**update,
                        ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::Terminal {
                            invocation_id,
                            outcome,
                            disposition: router_core::TerminalDisposition::Applied,
                            ..
                        }) if invocation_id.as_str() == INVOCATION_ID
                            && outcome.outcome == router_core::OutcomeKind::Succeeded
                    )
                ),
                "unexpected unary terminal: {event:?}"
            );
            session.join().await.expect("close TLS Connect session");
        })
        .await;

        let _ = stop.send(());
        match tokio::time::timeout(TIMEOUT, &mut server).await {
            Ok(result) => result.unwrap().expect("serve TLS Connect"),
            Err(_) => {
                server.abort();
                let _ = server.await;
                panic!("TLS server shutdown timed out");
            }
        }
        exchange.expect("TLS Connect exchange timed out");
    }

    #[tokio::test]
    async fn in_process_connect_handshake_ready_and_bidirectional_shutdown() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let first = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(first.body, Some(ClientBody::Handshake(_))));
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let ack_event =
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .expect("handshake response timed out");
        assert!(
            matches!(ack_event, Some(SessionEvent::Runtime(_))),
            "unexpected ack event: {ack_event:?}"
        );
        for frame in ready_frames() {
            responses.send(Ok(frame)).await.unwrap();
        }
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .expect("ready response timed out"),
            Some(SessionEvent::Runtime(_))
        ));
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(3), async {
                while !session
                    .sender
                    .ready
                    .load(std::sync::atomic::Ordering::Acquire)
                {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .is_ok()
        );
        session
            .sender
            .send(Command::Shutdown {
                reason: "done".to_owned(),
                grace_ms: 0,
            })
            .await
            .unwrap();
        let shutdown = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(shutdown.body, Some(ClientBody::Shutdown(_))));
        drop(responses);
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Failure(TransportFailure::EndOfStream))
        );
        session.join().await.unwrap_err();
    }

    #[tokio::test]
    async fn driver_panic_is_reported_as_task_failure() {
        let (client, _requests, _responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open_with_timeout(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
                std::time::Duration::from_secs(3),
            );
        let original = session.task.take().unwrap();
        original.abort();
        let _ = original.await;
        session.task = Some(tokio::spawn(async { panic!("injected driver panic") }));

        assert!(matches!(
            session.join().await,
            Err(TransportError::TaskFailed)
        ));
    }

    #[tokio::test]
    async fn join_cancels_reader_blocked_by_full_event_queue() {
        let (client, mut requests, responses) = in_process_client().await;
        let limits = TransportLimits {
            inbound_updates: 1,
            inbound_bytes: 4096,
            ..TransportLimits::default()
        };
        let mut session = ConnectTransport::new(limits).unwrap().open_with_timeout(
            client,
            test_handshake(),
            "generation-1",
            test_runtime_pending(),
            std::time::Duration::from_secs(3),
        );
        let handshake = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(handshake.body, Some(ClientBody::Handshake(_))));
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ack = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap()
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ready = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation("join-blocked"))))
            .await
            .unwrap();
        let _invocation = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Accepted(wire::Accepted {
                    invocation_id: Some(Id {
                        value: "join-blocked".to_owned(),
                    }),
                }),
                "accepted",
            )))
            .await
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Started(wire::Started {
                    invocation_id: Some(Id {
                        value: "join-blocked".to_owned(),
                    }),
                }),
                "started",
            )))
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while session.events.receiver.capacity() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), session.join())
            .await
            .expect("join must stop a reader blocked on downstream backpressure")
            .unwrap_err();
    }

    #[tokio::test]
    async fn terminal_waits_for_aggregate_inbound_byte_capacity_after_processing_once() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits {
            inbound_updates: 4,
            inbound_bytes: 4096,
            ..TransportLimits::default()
        })
        .unwrap()
        .open(
            client,
            test_handshake(),
            "generation-1",
            test_runtime_pending(),
        );
        let _ = requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        let id = "terminal-byte-backpressure";
        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation(id))))
            .await
            .unwrap();
        let _ = requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Accepted(wire::Accepted {
                    invocation_id: Some(Id { value: id.into() }),
                }),
                "accepted",
            )))
            .await
            .unwrap();
        let _ = session.events.recv().await;

        let held = session
            .event_byte_budget
            .clone()
            .acquire_many_owned(3800)
            .await
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Terminal(wire::Terminal {
                    invocation_id: Some(Id { value: id.into() }),
                    outcome: Some(wire::TerminalOutcome {
                        outcome: wire::OutcomeKind::Succeeded as i32,
                        cause: wire::CauseCategory::CauseUnspecified as i32,
                        execution: wire::ExecutionKnowledge::Completed as i32,
                        result: None,
                        safe_message: String::new(),
                        diagnostic_id: String::new(),
                        retry_hint: false,
                        target_code_namespace: String::new(),
                        target_code: String::new(),
                    }),
                }),
                "terminal",
            )))
            .await
            .unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let runtime = session.sender.runtime.lock().await;
                if runtime
                    .invocation_lifecycle(&InvocationId::new(id).unwrap())
                    .and_then(|lifecycle| lifecycle.terminal())
                    .is_some()
                {
                    break;
                }
                drop(runtime);
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("terminal should be applied before waiting for its event charge");
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), session.events.recv())
                .await
                .is_err()
        );

        drop(held);
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Runtime(update))
                if matches!(*update, ConnectRuntimeUpdate::Invocation(
                    router_core::InvocationUpdate::Terminal { disposition: router_core::TerminalDisposition::Applied, .. }
                ))
        ));
        drop(session);
    }

    #[tokio::test]
    async fn applied_terminal_wins_over_following_peer_eof() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _ = requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let id = "terminal-before-eof";
        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation(id))))
            .await
            .unwrap();
        let _ = requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Terminal(wire::Terminal {
                    invocation_id: Some(Id { value: id.into() }),
                    outcome: Some(wire::TerminalOutcome {
                        outcome: wire::OutcomeKind::Succeeded as i32,
                        cause: wire::CauseCategory::CauseUnspecified as i32,
                        execution: wire::ExecutionKnowledge::Completed as i32,
                        result: None,
                        safe_message: "completed".to_owned(),
                        diagnostic_id: String::new(),
                        retry_hint: false,
                        target_code_namespace: String::new(),
                        target_code: String::new(),
                    }),
                }),
                "terminal",
            )))
            .await
            .unwrap();
        drop(responses);
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Runtime(update))
                if matches!(*update, ConnectRuntimeUpdate::Invocation(
                    router_core::InvocationUpdate::Terminal {
                        disposition: router_core::TerminalDisposition::Applied,
                        ref outcome,
                        ..
                    }
                ) if outcome.outcome == router_core::OutcomeKind::Succeeded)
        ));
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Failure(TransportFailure::EndOfStream))
        );
        assert!(matches!(
            session
                .sender
                .runtime
                .lock()
                .await
                .invocation_lifecycle(&InvocationId::new(id).unwrap())
                .and_then(|lifecycle| lifecycle.terminal()),
            Some(outcome) if outcome.outcome == router_core::OutcomeKind::Succeeded
        ));
        session.join().await.unwrap_err();
    }

    #[tokio::test]
    async fn terminal_event_waits_for_inbound_count_capacity() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits {
            inbound_updates: 1,
            inbound_bytes: 4096,
            ..TransportLimits::default()
        })
        .unwrap()
        .open(
            client,
            test_handshake(),
            "generation-1",
            test_runtime_pending(),
        );
        let _ = requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let id = "terminal-backpressure";
        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation(id))))
            .await
            .unwrap();
        let _ = requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Accepted(wire::Accepted {
                    invocation_id: Some(Id { value: id.into() }),
                }),
                "accepted",
            )))
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while session.events.receiver.capacity() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Terminal(wire::Terminal {
                    invocation_id: Some(Id { value: id.into() }),
                    outcome: Some(wire::TerminalOutcome {
                        outcome: wire::OutcomeKind::Succeeded as i32,
                        cause: wire::CauseCategory::CauseUnspecified as i32,
                        execution: wire::ExecutionKnowledge::Completed as i32,
                        result: None,
                        safe_message: String::new(),
                        diagnostic_id: String::new(),
                        retry_hint: false,
                        target_code_namespace: String::new(),
                        target_code: String::new(),
                    }),
                }),
                "terminal",
            )))
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                if session
                    .sender
                    .runtime
                    .lock()
                    .await
                    .invocation_lifecycle(&InvocationId::new(id).unwrap())
                    .and_then(|lifecycle| lifecycle.terminal().cloned())
                    .is_some()
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(matches!(
            session.events.recv().await,
            Some(SessionEvent::Runtime(update))
                if matches!(&*update,
                    ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::Accepted(_)))
        ));
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Runtime(update))
                if matches!(&*update,
                    ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::Terminal {
                        disposition: router_core::TerminalDisposition::Applied,
                        ..
                    }))
        ));
        drop(session);
    }

    #[tokio::test]
    async fn join_cancels_outbound_producer_waiting_for_runtime_lock() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _ = requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let runtime = session.sender.runtime.clone();
        let runtime_guard = runtime.lock().await;
        let _hold_control_slot = session
            .sender
            .control_frame_slot
            .clone()
            .acquire_owned()
            .await
            .unwrap();
        let sender = session.sender.clone();
        let pending = tokio::spawn(async move {
            sender
                .send(Command::Shutdown {
                    reason: "runtime-lock-blocked".to_owned(),
                    grace_ms: 0,
                })
                .await
        });
        tokio::task::yield_now().await;
        tokio::time::timeout(std::time::Duration::from_secs(1), session.join())
            .await
            .expect("join must interrupt a sender blocked on runtime mutex")
            .unwrap();
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(1), pending)
                .await
                .expect("producer must leave cancelled runtime lock wait")
                .unwrap(),
            Err(TransportError::QueueClosed)
        );
        drop(runtime_guard);
    }

    #[tokio::test]
    async fn join_cancels_outbound_producer_waiting_for_close_lock() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _ = requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let outbound_guard = session.sender.outbound_open.lock().await;
        let sender = session.sender.clone();
        let pending = tokio::spawn(async move {
            sender
                .send(Command::Shutdown {
                    reason: "close-lock-blocked".to_owned(),
                    grace_ms: 0,
                })
                .await
        });
        tokio::task::yield_now().await;
        session.cancel.send(true).unwrap();
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(1), pending)
                .await
                .expect("producer should leave the close-lock wait")
                .unwrap(),
            Err(TransportError::QueueClosed)
        );
        drop(outbound_guard);
        tokio::time::timeout(std::time::Duration::from_secs(1), session.join())
            .await
            .expect("cancelled session should join")
            .unwrap();
    }

    #[tokio::test]
    async fn join_cancels_outbound_producer_waiting_for_frame_count_capacity() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _ = requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let _control_slot = session
            .sender
            .control_frame_slot
            .clone()
            .acquire_owned()
            .await
            .unwrap();
        let sender = session.sender.clone();
        let pending = tokio::spawn(async move {
            sender
                .send(Command::Shutdown {
                    reason: "count-slot-blocked".to_owned(),
                    grace_ms: 0,
                })
                .await
        });
        tokio::task::yield_now().await;
        tokio::time::timeout(std::time::Duration::from_secs(1), session.join())
            .await
            .expect("join must interrupt a sender blocked on frame-count capacity")
            .unwrap();
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(1), pending)
                .await
                .expect("producer should leave the count-slot wait")
                .unwrap(),
            Err(TransportError::QueueClosed)
        );
    }

    #[tokio::test]
    async fn applied_terminal_survives_consumer_close_during_delivery() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits {
            inbound_updates: 1,
            inbound_bytes: 4096,
            ..TransportLimits::default()
        })
        .unwrap()
        .open(
            client,
            test_handshake(),
            "generation-1",
            test_runtime_pending(),
        );
        let _ = requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let id = "terminal-consumer-close";
        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation(id))))
            .await
            .unwrap();
        let _ = requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Accepted(wire::Accepted {
                    invocation_id: Some(Id { value: id.into() }),
                }),
                "accepted",
            )))
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while session.events.receiver.capacity() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Terminal(wire::Terminal {
                    invocation_id: Some(Id { value: id.into() }),
                    outcome: Some(wire::TerminalOutcome {
                        outcome: wire::OutcomeKind::Succeeded as i32,
                        cause: wire::CauseCategory::CauseUnspecified as i32,
                        execution: wire::ExecutionKnowledge::Completed as i32,
                        result: None,
                        safe_message: String::new(),
                        diagnostic_id: String::new(),
                        retry_hint: false,
                        target_code_namespace: String::new(),
                        target_code: String::new(),
                    }),
                }),
                "terminal",
            )))
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                if session
                    .sender
                    .runtime
                    .lock()
                    .await
                    .invocation_lifecycle(&InvocationId::new(id).unwrap())
                    .and_then(|lifecycle| lifecycle.terminal().cloned())
                    .is_some()
                {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(
            session
                .sender
                .runtime
                .lock()
                .await
                .invocation_lifecycle(&InvocationId::new(id).unwrap())
                .and_then(|lifecycle| lifecycle.terminal())
                .is_some()
        );
        session.events.receiver.close();
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.join())
                .await
                .unwrap()
                .unwrap_err(),
            TransportError::QueueClosed
        );
    }

    #[tokio::test]
    async fn in_process_ready_barrier_rejects_command_before_ready() {
        let (client, _requests, _responses) = in_process_client().await;
        let session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open_with_timeout(
                client,
                test_handshake(),
                "generation-1",
                test_runtime(),
                std::time::Duration::from_secs(30),
            );
        assert_eq!(
            session
                .sender
                .send(Command::Shutdown {
                    reason: "early".to_owned(),
                    grace_ms: 0
                })
                .await,
            Err(TransportError::NotReady)
        );
        drop(session);
    }

    fn test_invocation(invocation_id: &str) -> InvocationRequest {
        InvocationRequest {
            invocation: Invocation {
                invocation_id: Some(Id {
                    value: invocation_id.to_owned(),
                }),
                causal: None,
                capability_id: "lookup".to_owned(),
                operation_id: "lookup".to_owned(),
                operation_version: "1.0".to_owned(),
                input: Some(wire::JsonPayload {
                    utf8_json: br#"{"name":"x"}"#.to_vec(),
                    schema_id: "profile".to_owned(),
                    schema_profile: router_json_schema::PROFILE_ID.to_owned(),
                    schema_digest: Some(wire::Digest {
                        algorithm: "sha-256".to_owned(),
                        value: router_json_schema::CompiledSchema::compile(
                            "profile",
                            TEST_SCHEMA,
                            &router_json_schema::Limits::default(),
                        )
                        .unwrap()
                        .digest
                        .to_vec(),
                    }),
                }),
                idempotency_key: String::new(),
                output_mode: "events".to_owned(),
            },
            operation_id: "lookup".to_owned(),
            output_mode: InvocationOutputMode::Events,
            timing: InvocationTiming::new(None, std::time::Duration::from_secs(5)),
        }
    }

    #[tokio::test]
    async fn in_process_invocation_registers_before_send_and_correlates_duplicate_ids() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let handshake = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(handshake.body, Some(ClientBody::Handshake(_))));
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Runtime(_))
        ));
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Runtime(_))
        ));
        let request = test_invocation("invoke-correlated");
        assert_eq!(
            session
                .sender
                .send(Command::Invoke(Box::new(request.clone())))
                .await,
            Ok(())
        );
        let outgoing = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        let outgoing_id = match outgoing.body.unwrap() {
            ClientBody::Invocation(invocation) => invocation.invocation_id.unwrap().value,
            other => panic!("unexpected outbound body: {other:?}"),
        };
        assert_eq!(outgoing_id, "invoke-correlated");
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Accepted(wire::Accepted {
                    invocation_id: Some(Id {
                        value: outgoing_id.clone(),
                    }),
                }),
                "accepted",
            )))
            .await
            .unwrap();
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Runtime(update))
                if matches!(
                    &*update,
                    ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::Accepted(id))
                        if id.to_string() == outgoing_id
                )
        ));
        assert_eq!(
            session
                .sender
                .send(Command::Invoke(Box::new(request)))
                .await,
            Err(TransportError::DuplicateInvocation)
        );
        assert_eq!(
            session
                .sender
                .send(Command::Cancel {
                    invocation_id: InvocationId::new("missing-invocation").unwrap(),
                    reason: "not found".to_owned(),
                })
                .await,
            Err(TransportError::Runtime(
                RuntimeFrameError::UnknownInvocation
            ))
        );
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Terminal(wire::Terminal {
                    invocation_id: Some(Id {
                        value: outgoing_id.clone(),
                    }),
                    outcome: Some(wire::TerminalOutcome {
                        outcome: wire::OutcomeKind::Failed as i32,
                        cause: wire::CauseCategory::ProtocolError as i32,
                        execution: wire::ExecutionKnowledge::Completed as i32,
                        result: Some(wire::JsonPayload {
                            utf8_json: br#"{"name":"done"}"#.to_vec(),
                            schema_id: "profile".to_owned(),
                            schema_profile: router_json_schema::PROFILE_ID.to_owned(),
                            schema_digest: Some(wire::Digest {
                                algorithm: "sha-256".to_owned(),
                                value: router_json_schema::CompiledSchema::compile(
                                    "profile",
                                    TEST_SCHEMA,
                                    &router_json_schema::Limits::default(),
                                )
                                .unwrap()
                                .digest
                                .to_vec(),
                            }),
                        }),
                        safe_message: String::new(),
                        diagnostic_id: String::new(),
                        retry_hint: false,
                        target_code_namespace: String::new(),
                        target_code: String::new(),
                    }),
                }),
                "terminal",
            )))
            .await
            .unwrap();
        assert!(matches!(
            session.events.recv().await,
            Some(SessionEvent::Runtime(update))
                if matches!(&*update,
                    ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::Terminal {
                        disposition: router_core::TerminalDisposition::Applied,
                        ..
                    }))
        ));
        assert_eq!(
            session
                .sender
                .send(Command::Cancel {
                    invocation_id: InvocationId::new("invoke-correlated").unwrap(),
                    reason: "after terminal".to_owned(),
                })
                .await,
            Err(TransportError::Runtime(
                RuntimeFrameError::InvalidTransition
            ))
        );
        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation("invoke-cancel"))))
            .await
            .unwrap();
        let cancel_target =
            tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
                .await
                .unwrap()
                .unwrap();
        assert!(matches!(
            cancel_target.body,
            Some(ClientBody::Invocation(Invocation {
                invocation_id: Some(Id { value }),
                ..
            })) if value == "invoke-cancel"
        ));
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Accepted(wire::Accepted {
                    invocation_id: Some(Id {
                        value: "invoke-cancel".to_owned(),
                    }),
                }),
                "cancel-invocation-accepted",
            )))
            .await
            .unwrap();
        assert!(matches!(
            session.events.recv().await,
            Some(SessionEvent::Runtime(update))
                if matches!(&*update, ConnectRuntimeUpdate::Invocation(
                    router_core::InvocationUpdate::Accepted(_)
                ))
        ));
        session
            .sender
            .send(Command::Cancel {
                invocation_id: InvocationId::new("invoke-cancel").unwrap(),
                reason: "test cancel".to_owned(),
            })
            .await
            .unwrap();
        let cancel_frame = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            cancel_frame.body,
            Some(ClientBody::Cancel(wire::Cancel {
                invocation_id: Some(Id { value }),
                ..
            })) if value == "invoke-cancel"
        ));
        assert!(matches!(
            session.events.recv().await,
            Some(SessionEvent::Runtime(update)) if matches!(
                &*update,
                ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::LifecycleAction {
                    invocation_id,
                    action: router_core::InvocationAction::CancelPending { .. },
                }) if invocation_id.to_string() == "invoke-cancel"
            )
        ));
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Terminal(wire::Terminal {
                    invocation_id: Some(Id {
                        value: "invoke-cancel".to_owned(),
                    }),
                    outcome: Some(wire::TerminalOutcome {
                        outcome: wire::OutcomeKind::Cancelled as i32,
                        cause: 10,
                        execution: wire::ExecutionKnowledge::PossiblyStarted as i32,
                        result: None,
                        safe_message: "cancelled".to_owned(),
                        diagnostic_id: String::new(),
                        retry_hint: false,
                        target_code_namespace: String::new(),
                        target_code: String::new(),
                    }),
                }),
                "cancel-terminal",
            )))
            .await
            .unwrap();
        assert!(matches!(
            session.events.recv().await,
            Some(SessionEvent::Runtime(update))
                if matches!(&*update, ConnectRuntimeUpdate::Invocation(
                    router_core::InvocationUpdate::Terminal {
                        disposition: router_core::TerminalDisposition::Applied,
                        ..
                    }
                ))
        ));
        assert!(
            session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
        );
        drop(session);
    }

    #[tokio::test]
    async fn join_cancels_outbound_producer_waiting_for_byte_capacity() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits {
            outbound_bytes: 4096,
            ..TransportLimits::default()
        })
        .unwrap()
        .open(
            client,
            test_handshake(),
            "generation-1",
            test_runtime_pending(),
        );
        let _handshake = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ack = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ready = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        session
            .sender
            .byte_budget
            .clone()
            .acquire_many_owned(u32::try_from(4096).unwrap())
            .await
            .unwrap()
            .forget();
        let runtime = session.sender.runtime.clone();
        let pending_sender = session.sender.clone();
        let pending = tokio::spawn(async move {
            pending_sender
                .send(Command::Invoke(Box::new(test_invocation("blocked-send"))))
                .await
        });
        tokio::task::yield_now().await;
        tokio::time::timeout(std::time::Duration::from_secs(1), session.join())
            .await
            .expect("join must interrupt a sender blocked on outbound byte capacity")
            .unwrap();
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(1), pending)
                .await
                .expect("blocked producer should be cancelled")
                .unwrap(),
            Err(TransportError::QueueClosed)
        );
        assert!(
            runtime
                .lock()
                .await
                .invocation_lifecycle(&InvocationId::new("blocked-send").unwrap())
                .is_none()
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), requests.recv())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn outbound_frame_over_budget_is_not_registered_or_enqueued() {
        let (client, mut requests, responses) = in_process_client().await;
        let limits = TransportLimits {
            outbound_bytes: 4,
            ..TransportLimits::default()
        };
        let mut session = ConnectTransport::new(limits).unwrap().open(
            client,
            test_handshake(),
            "generation-1",
            test_runtime_pending(),
        );
        let handshake = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(handshake.body, Some(ClientBody::Handshake(_))));
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ack = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ready = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            session
                .sender
                .send(Command::Invoke(Box::new(test_invocation(
                    "too-large-outbound"
                ))))
                .await,
            Err(TransportError::QueueFull)
        );
        assert!(
            session
                .sender
                .runtime
                .lock()
                .await
                .invocation_lifecycle(&InvocationId::new("too-large-outbound").unwrap())
                .is_none()
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), requests.recv())
                .await
                .is_err()
        );
        drop(session);
    }

    #[tokio::test]
    async fn data_frame_above_reserved_quota_is_rejected_without_waiting() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits {
            outbound_bytes: 256,
            ..TransportLimits::default()
        })
        .unwrap()
        .open(
            client,
            test_handshake(),
            "generation-1",
            test_runtime_pending(),
        );
        requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        session.events.recv().await.unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        session.events.recv().await.unwrap();
        while !session
            .sender
            .ready
            .load(std::sync::atomic::Ordering::Acquire)
        {
            tokio::task::yield_now().await;
        }
        let mut request = test_invocation("quota");
        request.invocation.idempotency_key = "x".repeat(100);
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            session.sender.send(Command::Invoke(Box::new(request))),
        )
        .await;
        assert_eq!(result.unwrap(), Err(TransportError::QueueFull));
        assert!(
            session
                .sender
                .runtime
                .lock()
                .await
                .invocation_lifecycle(&InvocationId::new("quota").unwrap())
                .is_none()
        );
    }

    #[tokio::test]
    async fn peer_failure_terminalizes_all_sent_invocations_as_unknown() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _handshake = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ack = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ready = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        for id in ["uncertain-a", "uncertain-b"] {
            session
                .sender
                .send(Command::Invoke(Box::new(test_invocation(id))))
                .await
                .unwrap();
        }
        for _ in 0..2 {
            tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
                .await
                .unwrap()
                .unwrap();
        }
        responses
            .send(Err(Status::unavailable("peer reset")))
            .await
            .unwrap();
        let mut terminals = std::collections::BTreeSet::new();
        loop {
            match tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap()
            {
                Some(SessionEvent::Runtime(update)) => {
                    if let ConnectRuntimeUpdate::Invocation(
                        router_core::InvocationUpdate::Terminal {
                            invocation_id,
                            outcome,
                            disposition: router_core::TerminalDisposition::Applied,
                            ..
                        },
                    ) = *update
                    {
                        assert_eq!(outcome.outcome, router_core::OutcomeKind::Unknown);
                        assert_eq!(
                            outcome.cause,
                            Some(router_core::CauseCategory::TransportLost)
                        );
                        assert_eq!(
                            outcome.execution,
                            router_core::ExecutionKnowledge::PossiblyStarted
                        );
                        terminals.insert(invocation_id.to_string());
                    }
                }
                Some(SessionEvent::Failure(TransportFailure::Grpc(GrpcFailure::Unavailable))) => {
                    break;
                }
                other => panic!("unexpected event during peer failure: {other:?}"),
            }
        }
        assert_eq!(
            terminals,
            ["uncertain-a".to_owned(), "uncertain-b".to_owned()].into()
        );
        let late_terminal = session
            .sender
            .runtime
            .lock()
            .await
            .process_server_frame(server_frame(
                wire::server_frame::Body::Terminal(wire::Terminal {
                    invocation_id: Some(Id {
                        value: "uncertain-a".to_owned(),
                    }),
                    outcome: Some(wire::TerminalOutcome {
                        outcome: wire::OutcomeKind::Succeeded as i32,
                        cause: wire::CauseCategory::CauseUnspecified as i32,
                        execution: wire::ExecutionKnowledge::Completed as i32,
                        result: None,
                        safe_message: String::new(),
                        diagnostic_id: String::new(),
                        retry_hint: false,
                        target_code_namespace: String::new(),
                        target_code: String::new(),
                    }),
                }),
                "late-after-transport-loss",
            ));
        assert!(late_terminal.is_err());
        assert!(
            session
                .sender
                .runtime
                .lock()
                .await
                .admission()
                .admitted_generation()
                .is_none()
        );
        assert!(matches!(
            session
                .sender
                .runtime
                .lock()
                .await
                .invocation_lifecycle(&InvocationId::new("uncertain-a").unwrap())
                .and_then(|lifecycle| lifecycle.terminal()),
            Some(outcome)
                if outcome.outcome == router_core::OutcomeKind::Unknown
                    && outcome.cause == Some(router_core::CauseCategory::TransportLost)
                    && outcome.execution == router_core::ExecutionKnowledge::PossiblyStarted
        ));
        assert_eq!(
            session
                .sender
                .send(Command::Invoke(Box::new(test_invocation(
                    "must-not-replay"
                ))))
                .await,
            Err(TransportError::QueueClosed)
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), requests.recv())
                .await
                .is_err()
        );
        assert_eq!(
            session.join().await.unwrap_err(),
            TransportError::GrpcStatus(GrpcFailure::Unavailable)
        );
    }

    #[tokio::test]
    async fn concurrent_send_vs_join_keeps_registration_consistent_with_enqueue_result() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _handshake = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ack = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ready = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let runtime = session.sender.runtime.clone();
        let tasks: Vec<_> = (0..32)
            .map(|index| {
                let sender = session.sender.clone();
                tokio::spawn(async move {
                    let id = format!("send-close-{index}");
                    let result = sender
                        .send(Command::Invoke(Box::new(test_invocation(&id))))
                        .await;
                    (id, result)
                })
            })
            .collect();
        tokio::task::yield_now().await;
        tokio::time::timeout(std::time::Duration::from_secs(2), session.join())
            .await
            .expect("join must not wait on concurrent senders")
            .unwrap();
        for task in tasks {
            let (id, result) = tokio::time::timeout(std::time::Duration::from_secs(2), task)
                .await
                .expect("sender must settle after join")
                .unwrap();
            match result {
                Ok(()) => assert!(
                    runtime
                        .lock()
                        .await
                        .invocation_lifecycle(&InvocationId::new(id).unwrap())
                        .is_some()
                ),
                Err(TransportError::QueueClosed) => assert!(
                    runtime
                        .lock()
                        .await
                        .invocation_lifecycle(&InvocationId::new(id).unwrap())
                        .is_none()
                ),
                other => panic!("unexpected concurrent send result: {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn concurrent_distinct_invokes_are_all_registered_and_enqueued() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _handshake = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ack = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ready = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let sends = (0..16).map(|index| {
            let sender = session.sender.clone();
            async move {
                sender
                    .send(Command::Invoke(Box::new(test_invocation(&format!(
                        "parallel-{index}"
                    )))))
                    .await
            }
        });
        for result in futures_util::future::join_all(sends).await {
            result.unwrap();
        }
        let mut observed = std::collections::BTreeSet::new();
        for _ in 0..16 {
            let frame = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
                .await
                .unwrap()
                .unwrap();
            if let Some(ClientBody::Invocation(invocation)) = frame.body {
                observed.insert(invocation.invocation_id.unwrap().value);
            }
        }
        assert_eq!(observed.len(), 16);
        assert!(observed.contains("parallel-0"));
        assert!(observed.contains("parallel-15"));
        drop(responses);
        drop(session);
    }

    #[tokio::test]
    async fn cancel_uses_reserved_control_capacity_when_data_lane_is_full() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits {
            outbound_frames: 2,
            outbound_bytes: 4 * 1024 * 1024,
            ..TransportLimits::default()
        })
        .unwrap()
        .open(
            client,
            test_handshake(),
            "generation-1",
            test_runtime_pending(),
        );
        let _handshake = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ack = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ready = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation("control-target"))))
            .await
            .unwrap();
        let invoke = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(invoke.body, Some(ClientBody::Invocation(_))));
        let _hold_data_lane = session
            .sender
            .data_frame_slots
            .clone()
            .acquire_owned()
            .await
            .unwrap();
        let blocked_sender = session.sender.clone();
        let blocked = tokio::spawn(async move {
            blocked_sender
                .send(Command::Invoke(Box::new(test_invocation("blocked-data"))))
                .await
        });
        tokio::task::yield_now().await;
        tokio::time::timeout(
            std::time::Duration::from_secs(1),
            session.sender.send(Command::Cancel {
                invocation_id: InvocationId::new("control-target").unwrap(),
                reason: "control lane test".to_owned(),
            }),
        )
        .await
        .expect("Cancel must bypass saturated data-frame capacity")
        .unwrap();
        let cancel_frame = tokio::time::timeout(std::time::Duration::from_secs(1), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(cancel_frame.body, Some(ClientBody::Cancel(_))));
        assert!(
            session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
        );
        let runtime = session.sender.runtime.clone();
        assert!(
            runtime
                .lock()
                .await
                .invocation_lifecycle(&InvocationId::new("control-target").unwrap())
                .is_some()
        );
        drop(session);
        assert_eq!(blocked.await.unwrap(), Err(TransportError::QueueClosed));
    }

    #[tokio::test]
    async fn active_invocation_limit_rejects_before_registration_or_enqueue() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits {
            active_invocations: 1,
            ..TransportLimits::default()
        })
        .unwrap()
        .open(
            client,
            test_handshake(),
            "generation-1",
            test_runtime_pending(),
        );
        let _ = requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation("active-one"))))
            .await
            .unwrap();
        assert!(matches!(
            requests.recv().await.unwrap().body,
            Some(ClientBody::Invocation(_))
        ));
        assert_eq!(
            session
                .sender
                .send(Command::Invoke(Box::new(test_invocation("active-two"))))
                .await,
            Err(TransportError::InvocationCapacity)
        );
        assert!(
            session
                .sender
                .runtime
                .lock()
                .await
                .invocation_lifecycle(&InvocationId::new("active-two").unwrap())
                .is_none()
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), requests.recv())
                .await
                .is_err()
        );

        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Terminal(wire::Terminal {
                    invocation_id: Some(Id {
                        value: "active-one".to_owned(),
                    }),
                    outcome: Some(wire::TerminalOutcome {
                        outcome: wire::OutcomeKind::Succeeded as i32,
                        cause: wire::CauseCategory::CauseUnspecified as i32,
                        execution: wire::ExecutionKnowledge::Completed as i32,
                        result: None,
                        safe_message: String::new(),
                        diagnostic_id: String::new(),
                        retry_hint: false,
                        target_code_namespace: String::new(),
                        target_code: String::new(),
                    }),
                }),
                "active-one-terminal",
            )))
            .await
            .unwrap();
        assert!(matches!(
            session.events.recv().await,
            Some(SessionEvent::Runtime(_))
        ));
        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation("active-two"))))
            .await
            .unwrap();
        assert!(matches!(
            requests.recv().await.unwrap().body,
            Some(ClientBody::Invocation(invocation))
                if invocation.invocation_id.as_ref().is_some_and(|id| id.value == "active-two")
        ));
        drop(session);
    }

    #[tokio::test]
    async fn cancel_racing_transport_loss_preserves_unknown_terminal() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _handshake = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ack = session.events.recv().await.unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ready = session.events.recv().await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation("cancel-loss"))))
            .await
            .unwrap();
        let _invoke = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Accepted(wire::Accepted {
                    invocation_id: Some(Id {
                        value: "cancel-loss".to_owned(),
                    }),
                }),
                "accepted",
            )))
            .await
            .unwrap();
        let _accepted = session.events.recv().await.unwrap();

        let cancel_sender = session.sender.clone();
        let (cancel_result, peer_result) = tokio::join!(
            cancel_sender.send(Command::Cancel {
                invocation_id: InvocationId::new("cancel-loss").unwrap(),
                reason: "race test".to_owned(),
            }),
            responses.send(Err(Status::unavailable("peer reset"))),
        );
        assert!(peer_result.is_ok());
        assert!(matches!(
            cancel_result,
            Ok(()) | Err(TransportError::QueueClosed)
        ));

        loop {
            match tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap()
            {
                Some(SessionEvent::Failure(TransportFailure::Grpc(GrpcFailure::Unavailable))) => {
                    break;
                }
                Some(SessionEvent::Runtime(_)) => {}
                other => panic!("unexpected event during cancel/loss race: {other:?}"),
            }
        }
        assert!(matches!(
            session
                .sender
                .runtime
                .lock()
                .await
                .invocation_lifecycle(&InvocationId::new("cancel-loss").unwrap())
                .and_then(|lifecycle| lifecycle.terminal()),
            Some(outcome)
                if outcome.outcome == router_core::OutcomeKind::Unknown
                    && outcome.cause == Some(router_core::CauseCategory::TransportLost)
                    && outcome.execution == router_core::ExecutionKnowledge::PossiblyStarted
        ));
        session.join().await.unwrap_err();
    }

    #[tokio::test]
    async fn default_active_invocation_limit_rejects_the_65th_call() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _ = requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        for index in 0..DEFAULT_ACTIVE_INVOCATIONS {
            let id = format!("capacity-{index}");
            session
                .sender
                .send(Command::Invoke(Box::new(test_invocation(&id))))
                .await
                .unwrap();
            assert!(matches!(
                requests.recv().await.unwrap().body,
                Some(ClientBody::Invocation(invocation))
                    if invocation.invocation_id.as_ref().is_some_and(|sent| sent.value == id)
            ));
        }
        assert_eq!(
            session
                .sender
                .send(Command::Invoke(Box::new(test_invocation(
                    "capacity-overflow"
                ))))
                .await,
            Err(TransportError::InvocationCapacity)
        );
        assert!(
            session
                .sender
                .runtime
                .lock()
                .await
                .invocation_lifecycle(&InvocationId::new("capacity-overflow").unwrap())
                .is_none()
        );
        drop(session);
    }

    #[tokio::test]
    async fn concurrent_duplicate_invokes_register_and_enqueue_only_once() {
        let (client, mut requests, responses) = in_process_client().await;
        let session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _handshake = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let mut session = session;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ready = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let sender_a = session.sender.clone();
        let sender_b = session.sender.clone();
        let (result_a, result_b) = tokio::join!(
            sender_a.send(Command::Invoke(Box::new(test_invocation("duplicate-race")))),
            sender_b.send(Command::Invoke(Box::new(test_invocation("duplicate-race")))),
        );
        assert!(matches!(
            [result_a, result_b],
            [Ok(()), Err(TransportError::DuplicateInvocation)]
                | [Err(TransportError::DuplicateInvocation), Ok(())]
        ));
        let sent = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            sent.body,
            Some(ClientBody::Invocation(Invocation {
                invocation_id: Some(Id { value }),
                ..
            })) if value == "duplicate-race"
        ));
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), requests.recv())
                .await
                .is_err()
        );
        drop(session);
    }

    #[tokio::test]
    async fn in_process_multiple_invocations_are_correlated_out_of_order() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();

        for id in ["invoke-first", "invoke-second"] {
            session
                .sender
                .send(Command::Invoke(Box::new(test_invocation(id))))
                .await
                .unwrap();
        }
        for expected in ["invoke-first", "invoke-second"] {
            let frame = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(
                matches!(frame.body, Some(ClientBody::Invocation(invocation))
                if invocation.invocation_id.as_ref().is_some_and(|id| id.value == expected))
            );
        }

        for id in ["invoke-second", "invoke-first"] {
            responses
                .send(Ok(server_frame(
                    wire::server_frame::Body::Accepted(wire::Accepted {
                        invocation_id: Some(Id {
                            value: id.to_owned(),
                        }),
                    }),
                    &format!("accepted-{id}"),
                )))
                .await
                .unwrap();
        }
        for expected in ["invoke-second", "invoke-first"] {
            let event =
                tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                    .await
                    .unwrap()
                    .unwrap();
            assert!(matches!(event, SessionEvent::Runtime(update)
                if matches!(&*update,
                    ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::Accepted(id))
                        if id.to_string() == expected)));
        }
        drop(session);
    }

    #[tokio::test]
    async fn in_process_peer_eof_is_reported() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        for frame in ready_frames() {
            responses.send(Ok(frame)).await.unwrap();
        }
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        drop(responses);
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Failure(TransportFailure::EndOfStream))
        );
        assert_eq!(
            session
                .sender
                .send(Command::Shutdown {
                    reason: "after EOF".to_owned(),
                    grace_ms: 0,
                })
                .await,
            Err(TransportError::QueueClosed)
        );
        drop(session);
    }

    #[tokio::test]
    async fn in_process_oversized_runtime_frame_fails_generation() {
        let (client, mut requests, responses) = in_process_client().await;
        let limits = TransportLimits {
            max_frame_bytes: 4096,
            ..TransportLimits::default()
        };
        let mut session = ConnectTransport::new(limits).unwrap().open(
            client,
            test_handshake(),
            "generation-1",
            test_runtime_pending(),
        );
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        let oversized = server_frame(
            wire::server_frame::Body::ProtocolError(wire::ProtocolError {
                cause: wire::CauseCategory::ProtocolError as i32,
                safe_message: "x".repeat(5000),
                diagnostic_id: String::new(),
                fatal_connection: false,
            }),
            "oversized",
        );
        responses.send(Ok(oversized)).await.unwrap();
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Failure(TransportFailure::Grpc(
                GrpcFailure::OutOfRange
            )))
        );
        assert_eq!(
            session.join().await,
            Err(TransportError::GrpcStatus(GrpcFailure::OutOfRange))
        );
    }

    #[tokio::test]
    async fn oversized_terminal_is_rejected_and_active_invocation_becomes_unknown() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits {
            max_frame_bytes: 4096,
            ..TransportLimits::default()
        })
        .unwrap()
        .open(
            client,
            test_handshake(),
            "generation-1",
            test_runtime_pending(),
        );
        let _ = requests.recv().await.unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = session.events.recv().await;
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while !session
                .sender
                .ready
                .load(std::sync::atomic::Ordering::Acquire)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();

        let invocation_id = "oversized-terminal-active";
        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation(invocation_id))))
            .await
            .unwrap();
        let sent = requests.recv().await.unwrap();
        assert!(matches!(sent.body, Some(ClientBody::Invocation(_))));
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::Terminal(wire::Terminal {
                    invocation_id: Some(Id {
                        value: invocation_id.to_owned(),
                    }),
                    outcome: Some(wire::TerminalOutcome {
                        outcome: wire::OutcomeKind::Succeeded as i32,
                        cause: wire::CauseCategory::CauseUnspecified as i32,
                        execution: wire::ExecutionKnowledge::Completed as i32,
                        result: None,
                        safe_message: "oversized".repeat(1000),
                        diagnostic_id: String::new(),
                        retry_hint: false,
                        target_code_namespace: String::new(),
                        target_code: String::new(),
                    }),
                }),
                "oversized-terminal",
            )))
            .await
            .unwrap();

        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Runtime(update))
                if matches!(*update,
                    ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::Terminal {
                        invocation_id: ref id,
                        disposition: router_core::TerminalDisposition::Applied,
                        ref outcome,
                    }) if id.as_str() == invocation_id
                        && outcome.outcome == router_core::OutcomeKind::Unknown
                        && outcome.cause == Some(router_core::CauseCategory::TransportLost)
                        && outcome.execution == router_core::ExecutionKnowledge::PossiblyStarted)
        ));
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Failure(TransportFailure::Grpc(
                GrpcFailure::OutOfRange
            )))
        );
        assert_eq!(
            session.join().await,
            Err(TransportError::GrpcStatus(GrpcFailure::OutOfRange))
        );
    }

    #[tokio::test]
    async fn in_process_malformed_runtime_envelope_fails_generation() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        let mut malformed = server_frame(
            wire::server_frame::Body::Heartbeat(wire::Heartbeat {
                sequence: 0,
                sent_unix_ms: 0,
            }),
            "bad-generation",
        );
        malformed.connection_generation = Some(Id {
            value: "stale-generation".to_owned(),
        });
        responses.send(Ok(malformed)).await.unwrap();
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Failure(TransportFailure::MalformedFrame))
        );
        assert!(matches!(
            session.join().await,
            Err(TransportError::Runtime(_))
        ));
    }

    #[tokio::test]
    async fn in_process_nonfatal_protocol_error_keeps_generation_ready() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::ProtocolError(wire::ProtocolError {
                    cause: wire::CauseCategory::ProtocolError as i32,
                    safe_message: "recoverable diagnostic".to_owned(),
                    diagnostic_id: String::new(),
                    fatal_connection: false,
                }),
                "nonfatal",
            )))
            .await
            .unwrap();
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv()).await.unwrap(),
            Some(SessionEvent::Runtime(update)) if matches!(
                *update,
                ConnectRuntimeUpdate::Server(router_core::RuntimeServerEvent::ProtocolError(ref error))
                    if !error.fatal_connection
            )
        ));
        session
            .sender
            .send(Command::Shutdown {
                reason: "still ready".to_owned(),
                grace_ms: 0,
            })
            .await
            .unwrap();
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
                .await
                .unwrap()
                .unwrap()
                .body,
            Some(ClientBody::Shutdown(_))
        ));
        drop(session);
    }

    #[tokio::test]
    async fn in_process_fatal_protocol_error_closes_generation() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        session
            .sender
            .send(Command::Invoke(Box::new(test_invocation("fatal-active"))))
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::ProtocolError(wire::ProtocolError {
                    cause: wire::CauseCategory::ProtocolError as i32,
                    safe_message: "connection rejected".to_owned(),
                    diagnostic_id: String::new(),
                    fatal_connection: true,
                }),
                "fatal",
            )))
            .await
            .unwrap();
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv()).await.unwrap(),
            Some(SessionEvent::Runtime(update)) if matches!(
                *update,
                ConnectRuntimeUpdate::Server(router_core::RuntimeServerEvent::ProtocolError(ref error))
                    if error.fatal_connection
            )
        ));
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv()).await.unwrap(),
            Some(SessionEvent::Runtime(update)) if matches!(
                &*update,
                ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::Terminal {
                    invocation_id,
                    outcome,
                    disposition: router_core::TerminalDisposition::Applied,
                }) if invocation_id.to_string() == "fatal-active"
                    && outcome.cause == Some(router_core::CauseCategory::TransportLost)
                    && outcome.execution == router_core::ExecutionKnowledge::PossiblyStarted
            )
        ));
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Failure(TransportFailure::FatalProtocolError))
        );
        assert_eq!(
            session
                .sender
                .send(Command::Shutdown {
                    reason: "after fatal".to_owned(),
                    grace_ms: 0
                })
                .await,
            Err(TransportError::QueueClosed)
        );
        drop(session);
    }

    #[tokio::test]
    async fn in_process_grpc_status_is_mapped_without_exposing_message() {
        let (client, mut requests, responses) = in_process_client().await;
        let mut session = ConnectTransport::new(TransportLimits::default())
            .unwrap()
            .open(
                client,
                test_handshake(),
                "generation-1",
                test_runtime_pending(),
            );
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), requests.recv())
            .await
            .unwrap();
        responses
            .send(Ok(server_frame(
                wire::server_frame::Body::HandshakeAck(ready_ack()),
                "ack",
            )))
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Ok(ready_frames().into_iter().next().unwrap()))
            .await
            .unwrap();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
            .await
            .unwrap();
        responses
            .send(Err(Status::unavailable("private module endpoint detail")))
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(3), session.events.recv())
                .await
                .unwrap(),
            Some(SessionEvent::Failure(TransportFailure::Grpc(
                GrpcFailure::Unavailable
            )))
        );
        assert!(session.join().await.unwrap_err().to_string().len() < 100);
    }

    #[tokio::test]
    async fn transport_loss_terminalizes_active_calls_before_failure() {
        let mut runtime = test_runtime();
        runtime
            .process_server_frame(server_frame(
                wire::server_frame::Body::Ready(wire::Ready {
                    generation_id: Some(Id {
                        value: "generation-1".to_owned(),
                    }),
                }),
                "ready",
            ))
            .unwrap();
        let invocation_id = InvocationId::new("inv-loss").unwrap();
        runtime
            .register_dispatched_invocation_with_timing(
                invocation_id.clone(),
                "lookup".to_owned(),
                InvocationOutputMode::Events,
                InvocationTiming::new(None, std::time::Duration::from_secs(5)),
            )
            .unwrap();
        let runtime = std::sync::Arc::new(tokio::sync::Mutex::new(runtime));
        let active = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
        let (sender, receiver) = mpsc::channel(1);
        let events = EventSender {
            invocation_order: Default::default(),
            route_changed: Default::default(),
            sender,
            byte_budget: std::sync::Arc::new(Semaphore::new(2048)),
            max_bytes: 2048,
            failure_permit: std::sync::Arc::new(Semaphore::new(1)),
            outbound_open: std::sync::Arc::new(tokio::sync::Mutex::new(true)),
            source_owner: None,
            transfer_grants: None,
        };
        let mut receiver = ConnectReceiver { receiver };
        events
            .send(SessionEvent::Failure(TransportFailure::MalformedFrame), 1)
            .await
            .unwrap();
        let publishing = {
            let events = events.clone();
            let runtime = runtime.clone();
            let active = active.clone();
            tokio::spawn(async move {
                events
                    .publish_transport_loss(&runtime, &active, TransportFailure::EndOfStream, None)
                    .await
            })
        };
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(1), receiver.recv())
                .await
                .expect("queued event should drain"),
            Some(SessionEvent::Failure(TransportFailure::MalformedFrame))
        );
        assert!(matches!(
            tokio::time::timeout(std::time::Duration::from_secs(1), receiver.recv())
                .await
                .expect("terminal update should not be lost under event-count backpressure"),
            Some(SessionEvent::Runtime(update))
                if matches!(
                    *update,
                    ConnectRuntimeUpdate::Invocation(router_core::InvocationUpdate::Terminal {
                        invocation_id: ref id,
                        disposition: router_core::TerminalDisposition::Applied,
                        ..
                    }) if id == &invocation_id
                )
        ));
        assert_eq!(
            receiver.recv().await,
            Some(SessionEvent::Failure(TransportFailure::EndOfStream))
        );
        publishing.await.unwrap().unwrap();
    }

    #[test]
    fn update_charge_uses_checked_arithmetic() {
        assert_eq!(checked_charge([usize::MAX, 1]), None);
        assert_eq!(checked_charge([usize::MAX - 1, 1]), Some(usize::MAX));
    }

    #[test]
    fn event_size_charge_cannot_exceed_budget() {
        let event_sender = EventSender {
            invocation_order: Default::default(),
            route_changed: Default::default(),
            sender: mpsc::channel(1).0,
            byte_budget: std::sync::Arc::new(Semaphore::new(4)),
            max_bytes: 4,
            failure_permit: std::sync::Arc::new(Semaphore::new(1)),
            outbound_open: std::sync::Arc::new(tokio::sync::Mutex::new(true)),
            source_owner: None,
            transfer_grants: None,
        };
        assert_eq!(event_sender.max_bytes, 4);
        assert!(
            TransportLimits {
                inbound_bytes: 4,
                ..TransportLimits::default()
            }
            .validate()
            .is_ok()
        );
    }

    #[tokio::test]
    async fn inbound_byte_budget_applies_backpressure_until_receive() {
        let (sender, receiver) = mpsc::channel(2);
        let event_sender = EventSender {
            invocation_order: Default::default(),
            route_changed: Default::default(),
            sender,
            byte_budget: std::sync::Arc::new(Semaphore::new(4)),
            max_bytes: 4,
            failure_permit: std::sync::Arc::new(Semaphore::new(1)),
            outbound_open: std::sync::Arc::new(tokio::sync::Mutex::new(true)),
            source_owner: None,
            transfer_grants: None,
        };
        let mut receiver = ConnectReceiver { receiver };
        event_sender
            .send(SessionEvent::Failure(TransportFailure::EndOfStream), 4)
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(
                std::time::Duration::from_millis(10),
                event_sender.send(SessionEvent::Failure(TransportFailure::EndOfStream), 1)
            )
            .await
            .is_err()
        );
        assert!(matches!(
            receiver.recv().await,
            Some(SessionEvent::Failure(TransportFailure::EndOfStream))
        ));
        event_sender
            .send(SessionEvent::Failure(TransportFailure::EndOfStream), 1)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn inbound_sender_unblocks_when_receiver_closes_during_byte_backpressure() {
        let (sender, receiver) = mpsc::channel(1);
        let event_sender = EventSender {
            invocation_order: Default::default(),
            route_changed: Default::default(),
            sender,
            byte_budget: std::sync::Arc::new(Semaphore::new(1)),
            max_bytes: 1,
            failure_permit: std::sync::Arc::new(Semaphore::new(1)),
            outbound_open: std::sync::Arc::new(tokio::sync::Mutex::new(true)),
            source_owner: None,
            transfer_grants: None,
        };
        let receiver = ConnectReceiver { receiver };
        event_sender
            .send(SessionEvent::Failure(TransportFailure::EndOfStream), 1)
            .await
            .unwrap();
        let waiting_sender = event_sender.clone();
        let waiter = tokio::spawn(async move {
            waiting_sender
                .send(SessionEvent::Failure(TransportFailure::EndOfStream), 1)
                .await
        });
        tokio::task::yield_now().await;
        drop(receiver);
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(1), waiter)
                .await
                .expect("blocked producer did not observe receiver closure")
                .unwrap(),
            Err(TransportError::QueueClosed)
        );
    }

    #[tokio::test]
    async fn inbound_byte_limit_rejects_oversized_charge() {
        let event_sender = EventSender {
            invocation_order: Default::default(),
            route_changed: Default::default(),
            sender: mpsc::channel(1).0,
            byte_budget: std::sync::Arc::new(Semaphore::new(4)),
            max_bytes: 4,
            failure_permit: std::sync::Arc::new(Semaphore::new(1)),
            outbound_open: std::sync::Arc::new(tokio::sync::Mutex::new(true)),
            source_owner: None,
            transfer_grants: None,
        };
        assert_eq!(
            event_sender
                .send(SessionEvent::Failure(TransportFailure::EndOfStream), 5)
                .await,
            Err(TransportError::QueueFull)
        );
    }
}
