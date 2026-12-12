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
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Request, Status, transport::Channel};

pub const DEFAULT_MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub const DEFAULT_OUTBOUND_FRAMES: usize = 64;
pub const DEFAULT_OUTBOUND_BYTES: usize = 8 * 1024 * 1024;
pub const DEFAULT_INBOUND_UPDATES: usize = 64;
pub const DEFAULT_INBOUND_BYTES: usize = 8 * 1024 * 1024;
pub const DEFAULT_ACTIVE_INVOCATIONS: usize = 64;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransportLimits {
    pub max_frame_bytes: usize,
    pub outbound_frames: usize,
    pub outbound_bytes: usize,
    pub inbound_updates: usize,
    pub inbound_bytes: usize,
    pub active_invocations: usize,
}

impl Default for TransportLimits {
    fn default() -> Self {
        Self {
            max_frame_bytes: DEFAULT_MAX_FRAME_BYTES,
            outbound_frames: DEFAULT_OUTBOUND_FRAMES,
            outbound_bytes: DEFAULT_OUTBOUND_BYTES,
            inbound_updates: DEFAULT_INBOUND_UPDATES,
            inbound_bytes: DEFAULT_INBOUND_BYTES,
            active_invocations: DEFAULT_ACTIVE_INVOCATIONS,
        }
    }
}

impl TransportLimits {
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
            || self.inbound_bytes > u32::MAX as usize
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
}

struct QueuedEvent {
    event: SessionEvent,
    _permit: OwnedSemaphorePermit,
}

#[derive(Clone)]
struct EventSender {
    sender: mpsc::Sender<QueuedEvent>,
    byte_budget: std::sync::Arc<Semaphore>,
    max_bytes: usize,
    failure_permit: std::sync::Arc<Semaphore>,
    outbound_open: std::sync::Arc<tokio::sync::Mutex<bool>>,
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
        self.sender
            .send(QueuedEvent {
                event,
                _permit: permit,
            })
            .await
            .map_err(|_| TransportError::QueueClosed)
    }

    async fn send_cancellable(
        &self,
        event: SessionEvent,
        permit: OwnedSemaphorePermit,
        cancellation: &mut tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), TransportError> {
        tokio::select! {
            _ = cancellation.changed() => Err(TransportError::QueueClosed),
            result = self.send_with_permit(event, permit) => result,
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
        let charge = estimate_invocation_update(&update);
        self.send(
            SessionEvent::Runtime(Box::new(ConnectRuntimeUpdate::Invocation(update))),
            charge,
        )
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
        *self.outbound_open.lock().await = false;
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
            let charge = estimate_invocation_update(&update);
            self.send(
                SessionEvent::Runtime(Box::new(ConnectRuntimeUpdate::Invocation(update))),
                charge,
            )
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
    outbound_open: std::sync::Arc<tokio::sync::Mutex<bool>>,
    cancellation: tokio::sync::watch::Sender<bool>,
}

struct QueuedFrame {
    frame: ClientFrame,
    _permit: OwnedSemaphorePermit,
    _frame_slot: OwnedSemaphorePermit,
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
    EventAck(wire::EventAck),
    RouteResponse(wire::RouteResponse),
    RuntimeAccepted(wire::RuntimeAccepted),
    RuntimeNotice(wire::RuntimeNotice),
    BranchGroupResult(wire::BranchGroupResult),
}

impl ConnectSender {
    pub async fn send(&self, command: Command) -> Result<(), TransportError> {
        let (body, registration, cancellation) = match command {
            Command::Invoke(value) => (
                ClientBody::Invocation(value.invocation.clone()),
                Some(*value),
                None,
            ),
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
            Command::EventAck(value) => (ClientBody::EventAck(value), None, None),
            Command::RouteResponse(value) => (ClientBody::RouteResponse(value), None, None),
            Command::RuntimeAccepted(value) => {
                (ClientBody::RuntimeAccepted(value), None, None)
            }
            Command::RuntimeNotice(value) => (ClientBody::RuntimeNotice(value), None, None),
            Command::BranchGroupResult(value) => {
                (ClientBody::BranchGroupResult(value), None, None)
            }
        };
        self.send_body(body, registration, cancellation).await
    }

    async fn send_body(
        &self,
        body: ClientBody,
        registration: Option<InvocationRequest>,
        cancellation: Option<InvocationId>,
    ) -> Result<(), TransportError> {
        let is_control = matches!(body, ClientBody::Cancel(_) | ClientBody::Shutdown(_));
        if *self.cancellation.borrow() {
            return Err(TransportError::QueueClosed);
        }
        if !self.ready.load(std::sync::atomic::Ordering::Acquire) {
            return Err(TransportError::NotReady);
        }
        if !*self.outbound_open.lock().await {
            return Err(TransportError::QueueClosed);
        }
        let protocol = *self.protocol.read().expect("protocol lock poisoned");
        let generation_id = self
            .generation_id
            .read()
            .expect("generation lock poisoned")
            .clone();
        let n = self
            .next_message
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let frame = ClientFrame {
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
        let permits = u32::try_from(size.max(1)).map_err(|_| TransportError::FrameTooLarge {
            encoded_bytes: size,
            limit: u32::MAX as usize,
        })?;
        let mut command_cancelled = self.cancellation.subscribe();
        if *command_cancelled.borrow() {
            return Err(TransportError::QueueClosed);
        }
        let byte_permit = tokio::select! {
            _ = self.sender.closed() => return Err(TransportError::QueueClosed),
            _ = command_cancelled.changed() => return Err(TransportError::QueueClosed),
            result = byte_budget.clone().acquire_many_owned(permits) => {
                result.map_err(|_| TransportError::QueueClosed)?
            }
        };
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
        let slot_permit = match tokio::select! {
            _ = self.sender.closed() => return Err(TransportError::QueueClosed),
            _ = command_cancelled.changed() => return Err(TransportError::QueueClosed),
            result = self.sender.clone().reserve_owned() => {
                result.map_err(|_| TransportError::QueueClosed)?
            }
        } {
            permit => permit,
        };
        let outbound_open = tokio::select! {
            _ = self.sender.closed() => return Err(TransportError::QueueClosed),
            _ = command_cancelled.changed() => return Err(TransportError::QueueClosed),
            guard = self.outbound_open.lock() => guard,
        };
        if !*outbound_open {
            return Err(TransportError::QueueClosed);
        }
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
            let mut runtime = self.runtime.lock().await;
            if !runtime.admission().is_ready() {
                return Err(TransportError::NotReady);
            }
            if runtime.invocation_lifecycle(&id).is_some() {
                return Err(TransportError::DuplicateInvocation);
            }
            runtime
                .register_dispatched_invocation_with_timing(
                    id,
                    request.operation_id.clone(),
                    request.output_mode,
                    request.timing,
                )
                .map_err(|_| TransportError::DuplicateInvocation)?;
            None
        } else if let Some(invocation_id) = &cancellation {
            let mut runtime = self.runtime.lock().await;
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
            let update = runtime
                .request_invocation_cancel(invocation_id, std::time::Instant::now())
                .map_err(TransportError::Runtime)?;
            cancellation_runtime = Some(runtime);
            Some(update)
        } else {
            if !self.runtime.lock().await.admission().is_ready() {
                return Err(TransportError::NotReady);
            }
            None
        };
        if let Some(request) = &registration {
            let id = request
                .invocation
                .invocation_id
                .as_ref()
                .map(|id| id.value.clone())
                .ok_or(TransportError::InvalidInvocation)?;
            if let Some(permit) = invocation_permit {
                self.active_permits
                    .lock()
                    .expect("active permits lock poisoned")
                    .insert(id, permit);
            }
        }
        slot_permit.send(QueuedFrame {
            frame,
            _permit: byte_permit,
            _frame_slot: frame_slot,
        });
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
    cancel: tokio::sync::watch::Sender<bool>,
    task: Option<tokio::task::JoinHandle<Result<(), TransportError>>>,
}
impl Drop for ConnectSession {
    fn drop(&mut self) {
        let _ = self.cancel.send(true);
    }
}
impl ConnectSession {
    pub async fn join(mut self) -> Result<(), TransportError> {
        self.events.receiver.close();
        self.cancel.send(true).ok();
        let task = self.task.take().ok_or(TransportError::TaskFailed)?;
        task.await.map_err(|_| TransportError::TaskFailed)?
    }
}

pub struct ConnectTransport {
    limits: TransportLimits,
}
impl ConnectTransport {
    pub fn new(limits: TransportLimits) -> Result<Self, TransportError> {
        limits.validate()?;
        Ok(Self { limits })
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
        mut client: ModuleLinkClient<Channel>,
        handshake: Handshake,
        generation_id: impl Into<String>,
        runtime: ConnectRuntime,
        handshake_timeout: std::time::Duration,
    ) -> ConnectSession {
        let (tx, rx) = mpsc::channel::<QueuedFrame>(self.limits.outbound_frames);
        let (event_tx, event_rx) = mpsc::channel(self.limits.inbound_updates);
        let outbound_open = std::sync::Arc::new(tokio::sync::Mutex::new(true));
        let event_sender = EventSender {
            sender: event_tx,
            byte_budget: std::sync::Arc::new(Semaphore::new(self.limits.inbound_bytes)),
            max_bytes: self.limits.inbound_bytes,
            failure_permit: std::sync::Arc::new(Semaphore::new(1)),
            outbound_open: outbound_open.clone(),
        };
        let generation_id = generation_id.into();
        let protocol = runtime
            .admission()
            .admitted_generation()
            .map(|g| g.handshake().selected_protocol())
            .unwrap_or(router_core::ProtocolVersion { major: 1, minor: 0 });
        let (cancel, mut cancellation) = tokio::sync::watch::channel(false);
        let sender = ConnectSender {
            sender: tx,
            byte_budget: std::sync::Arc::new(Semaphore::new(self.limits.outbound_bytes * 3 / 4)),
            control_byte_budget: std::sync::Arc::new(Semaphore::new(
                self.limits.outbound_bytes
                    - (self.limits.outbound_bytes / 4 * 3 + self.limits.outbound_bytes % 4 * 3 / 4),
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
            runtime: std::sync::Arc::new(tokio::sync::Mutex::new(runtime.clone())),
            events: event_sender.clone(),
            active_permits: Default::default(),
            outbound_open,
            cancellation: cancel.clone(),
        };
        let driver_runtime = sender.runtime.clone();
        let active_permits = sender.active_permits.clone();
        let driver_sender = sender.clone();
        let limits = self.limits.clone();
        let driver_outbound_open = sender.outbound_open.clone();
        let task = tokio::spawn(async move {
            let result = async {
                let stream = request_stream(rx, handshake, protocol, generation_id);
                let response = tokio::select! {
                    _ = cancellation.changed() => return Err(TransportError::QueueClosed),
                    result = client.connect(Request::new(stream)) => match result {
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
                        let update = runtime
                            .process_server_frame(frame)
                            .map_err(TransportError::Runtime)?;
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
                        event_sender
                            .send_cancellable(
                                SessionEvent::Runtime(Box::new(update)),
                                byte_permit,
                                &mut handshake_cancel.clone(),
                            )
                            .await?;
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
                            return Ok::<(), TransportError>(());
                        }
                    }
                }) => result,
                };
                match handshake_timeout {
                    Ok(Ok(())) => {}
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
                    let queued_frame = tokio::select! {
                        _ = cancellation.changed() => {
                            let _ = event_sender
                                .publish_transport_loss(
                                    &driver_runtime,
                                    &active_permits,
                                    TransportFailure::InboundQueueClosed,
                                    event_sender.reserve_failure().await.ok(),
                                )
                                .await;
                            return Ok(());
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
                    if size > limits.inbound_bytes {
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
                    let permits =
                        u32::try_from(size.max(1)).map_err(|_| TransportError::QueueFull)?;
                    let byte_permit = tokio::select! {
                        _ = cancellation.changed() => {
                            let _ = event_sender
                                .publish_transport_loss(
                                    &driver_runtime,
                                    &active_permits,
                                    TransportFailure::InboundQueueClosed,
                                    event_sender.reserve_failure().await.ok(),
                                )
                                .await;
                            return Ok(());
                        },
                        _ = event_sender.sender.closed() => return Err(TransportError::QueueClosed),
                        result = event_sender.byte_budget.clone().acquire_many_owned(permits) => {
                            result.map_err(|_| TransportError::QueueClosed)?
                        }
                    };
                    let terminal_id = terminal_invocation_id(&frame);
                    let mut runtime = tokio::select! {
                        _ = cancellation.changed() => {
                            let _ = event_sender
                                .publish_transport_loss(
                                    &driver_runtime,
                                    &active_permits,
                                    TransportFailure::InboundQueueClosed,
                                    event_sender.reserve_failure().await.ok(),
                                )
                                .await;
                            return Ok(());
                        },
                        _ = event_sender.sender.closed() => return Err(TransportError::QueueClosed),
                        guard = driver_runtime.lock() => guard,
                    };
                    let processed = runtime.process_server_frame(frame);
                    drop(runtime);
                    match processed {
                        Ok(update) => {
                            let applied_terminal = matches!(
                                &update,
                                ConnectRuntimeUpdate::Invocation(
                                    router_core::InvocationUpdate::Terminal {
                                        disposition: router_core::TerminalDisposition::Applied,
                                        ..
                                    }
                                )
                            );
                            let fatal_protocol_error = matches!(
                                &update,
                                ConnectRuntimeUpdate::Server(
                                    router_core::RuntimeServerEvent::ProtocolError(error)
                                ) if error.fatal_connection
                            );
                            if applied_terminal {
                                if let Some(id) = terminal_id {
                                    active_permits
                                        .lock()
                                        .expect("active permits lock poisoned")
                                        .remove(&id);
                                }
                            }
                            if let Err(error) = event_sender
                                .send_cancellable(
                                    SessionEvent::Runtime(Box::new(update)),
                                    byte_permit,
                                    &mut cancellation,
                                )
                                .await
                            {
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
                            let fatal =
                                !matches!(error, RuntimeFrameError::InvalidTerminalSemantics);
                            if fatal {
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
            let result = result.await;
            *driver_outbound_open.lock().await = false;
            result
        });
        ConnectSession {
            sender,
            events: ConnectReceiver { receiver: event_rx },
            cancel,
            task: Some(task),
        }
    }
}

fn estimate_invocation_update(update: &router_core::InvocationUpdate) -> usize {
    let id_charge = |id: &InvocationId| 256usize.saturating_add(id.to_string().len());
    match update {
        router_core::InvocationUpdate::Terminal {
            invocation_id,
            outcome,
            ..
        } => {
            let payload_charge = outcome.result.as_ref().map_or(0, |payload| {
                payload
                    .utf8_json
                    .len()
                    .saturating_add(payload.schema_id.len())
                    .saturating_add(payload.schema_profile.len())
                    .saturating_add(payload.schema_digest.as_ref().map_or(0, |digest| {
                        digest.algorithm.len().saturating_add(digest.value.len())
                    }))
            });
            id_charge(invocation_id)
                .saturating_add(payload_charge)
                .saturating_add(outcome.safe_message.as_ref().map_or(0, String::len))
                .saturating_add(
                    outcome
                        .diagnostic_id
                        .as_ref()
                        .map_or(0, |id| id.to_string().len()),
                )
                .saturating_add(
                    outcome
                        .target_code_namespace
                        .as_ref()
                        .map_or(0, String::len),
                )
                .saturating_add(outcome.target_code.as_ref().map_or(0, String::len))
        }
        router_core::InvocationUpdate::Accepted(invocation_id)
        | router_core::InvocationUpdate::Started(invocation_id)
        | router_core::InvocationUpdate::LifecycleAction { invocation_id, .. }
        | router_core::InvocationUpdate::EventBuffered { invocation_id, .. } => {
            id_charge(invocation_id)
        }
        router_core::InvocationUpdate::Diagnostic(diagnostic) => 256usize.saturating_add(
            diagnostic
                .invocation_id
                .as_ref()
                .map_or(0, |id| id.to_string().len()),
        ),
        router_core::InvocationUpdate::OperationEvent {
            invocation_id,
            event_kind,
            payload,
            data,
            ..
        } => {
            let payload_charge = payload.as_ref().map_or(0, |payload| {
                payload
                    .utf8_json
                    .len()
                    .saturating_add(payload.schema_id.len())
                    .saturating_add(payload.schema_profile.len())
                    .saturating_add(payload.schema_digest.as_ref().map_or(0, |digest| {
                        digest.algorithm.len().saturating_add(digest.value.len())
                    }))
            });
            id_charge(invocation_id)
                .saturating_add(event_kind.len())
                .saturating_add(payload_charge)
                .saturating_add(data.iter().fold(0usize, |total, part| {
                    total.saturating_add(part.encoded_len())
                }))
        }
    }
}

fn terminal_invocation_id(frame: &ServerFrame) -> Option<String> {
    match frame.body.as_ref()? {
        wire::server_frame::Body::Terminal(terminal) => {
            terminal.invocation_id.as_ref().map(|id| id.value.clone())
        }
        _ => None,
    }
}

fn request_stream(
    receiver: mpsc::Receiver<QueuedFrame>,
    handshake: Handshake,
    protocol: router_core::ProtocolVersion,
    generation_id: String,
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
    futures_util::stream::once(async move { first })
        .chain(ReceiverStream::new(receiver).map(|queued| queued.frame))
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

    const TEST_SCHEMA: &[u8] = br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"name":{"type":"string"}},"required":["name"],"additionalProperties":false}"#;

    fn test_runtime_pending() -> ConnectRuntime {
        let policy = router_core::DescriptorPolicy {
            configured_module_id: "module-a".to_owned(),
            allowed_capabilities: ["lookup".to_owned()].into_iter().collect(),
            required_capabilities: ["lookup".to_owned()].into_iter().collect(),
            supported_extensions: Default::default(),
            required_extensions: Default::default(),
        };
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

    async fn in_process_client() -> (
        ModuleLinkClient<Channel>,
        tokio::sync::mpsc::UnboundedReceiver<ClientFrame>,
        mpsc::Sender<Result<ServerFrame, Status>>,
    ) {
        let (request_tx, request_rx) = tokio::sync::mpsc::unbounded_channel();
        let (response_tx, response_rx) = mpsc::channel(16);
        let service = ScriptedModule {
            requests: request_tx,
            responses: std::sync::Arc::new(tokio::sync::Mutex::new(response_rx)),
        };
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
        drop(session);
    }

    #[tokio::test]
    async fn join_cancels_outbound_producer_waiting_for_frame_budget() {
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
        let charge = 1;
        session
            .sender
            .byte_budget
            .clone()
            .acquire_many_owned(u32::try_from(4096 * 3 / 4).unwrap())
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
            outbound_bytes: 1,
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
        drop(session);
        assert_eq!(blocked.await.unwrap(), Err(TransportError::QueueClosed));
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
            Some(SessionEvent::Failure(TransportFailure::MalformedFrame))
        );
        assert!(matches!(
            session.join().await,
            Err(TransportError::FrameTooLarge { .. })
        ));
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
                InvocationOutputMode::Unary,
                InvocationTiming::new(None, std::time::Duration::from_secs(5)),
            )
            .unwrap();
        let runtime = std::sync::Arc::new(tokio::sync::Mutex::new(runtime));
        let active = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
        let (sender, receiver) = mpsc::channel(1);
        let events = EventSender {
            sender,
            byte_budget: std::sync::Arc::new(Semaphore::new(2048)),
            max_bytes: 2048,
            failure_permit: std::sync::Arc::new(Semaphore::new(1)),
            outbound_open: std::sync::Arc::new(tokio::sync::Mutex::new(true)),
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
    fn event_size_charge_cannot_exceed_budget() {
        let event_sender = EventSender {
            sender: mpsc::channel(1).0,
            byte_budget: std::sync::Arc::new(Semaphore::new(4)),
            max_bytes: 4,
            failure_permit: std::sync::Arc::new(Semaphore::new(1)),
            outbound_open: std::sync::Arc::new(tokio::sync::Mutex::new(true)),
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
            sender,
            byte_budget: std::sync::Arc::new(Semaphore::new(4)),
            max_bytes: 4,
            failure_permit: std::sync::Arc::new(Semaphore::new(1)),
            outbound_open: std::sync::Arc::new(tokio::sync::Mutex::new(true)),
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
            sender,
            byte_budget: std::sync::Arc::new(Semaphore::new(1)),
            max_bytes: 1,
            failure_permit: std::sync::Arc::new(Semaphore::new(1)),
            outbound_open: std::sync::Arc::new(tokio::sync::Mutex::new(true)),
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
            sender: mpsc::channel(1).0,
            byte_budget: std::sync::Arc::new(Semaphore::new(4)),
            max_bytes: 4,
            failure_permit: std::sync::Arc::new(Semaphore::new(1)),
            outbound_open: std::sync::Arc::new(tokio::sync::Mutex::new(true)),
        };
        assert_eq!(
            event_sender
                .send(SessionEvent::Failure(TransportFailure::EndOfStream), 5)
                .await,
            Err(TransportError::QueueFull)
        );
    }
}
