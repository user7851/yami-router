//! Opt-in Connect control plane for module-to-Router invocation-result grants.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use router_core::{
    AdmittedGeneration, ConnectionNonce, InvocationStage, ModuleId, RouterInstanceId, RuntimeId,
    TransferId,
};
use router_transfer::{
    Principal, TransferConfig, TransferError,
    admission::{ReadyScope, TransferAdmission, TransferScope},
};
use tokio::time::Instant;

use super::*;

mod result_rpc;
pub use result_rpc::TransferResultError;

pub const TRANSFER_RESULT_PROFILE: &str = "transfer-result";
pub const TRANSFER_GRANT_READY_PROFILE: &str = "transfer-grant-ready";
const VERSION: (u32, u32) = (1, 0);
const GRANT_TTL_MS: u64 = 5_000;
const SWEEP_INTERVAL: Duration = Duration::from_millis(250);
static NEXT_SESSION: AtomicU64 = AtomicU64::new(0);

/// Shared by the opted-in Connect sessions of one Router instance. The owner
/// must supply a fresh instance ID and share this account across those sessions.
pub struct TransferGrants {
    owner: RouterInstanceId,
    clock: Instant,
    admission: TransferAdmission,
    rpc_slots: Arc<Semaphore>,
}

impl TransferGrants {
    pub fn new(
        owner: RouterInstanceId,
        mut config: TransferConfig,
        max_active: usize,
    ) -> Result<Self, TransferError> {
        if max_active > Semaphore::MAX_PERMITS {
            return Err(TransferError::InvalidLimit);
        }
        config.incomplete_ttl_ms = GRANT_TTL_MS;
        config.completed_lease_ms = GRANT_TTL_MS;
        Ok(Self {
            admission: TransferAdmission::new(&owner, config, max_active)?,
            rpc_slots: Arc::new(Semaphore::new(max_active)),
            owner,
            clock: Instant::now(),
        })
    }

    fn now_ms(&self) -> u64 {
        self.clock
            .elapsed()
            .as_millis()
            .try_into()
            .unwrap_or(u64::MAX)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GrantError {
    Connect(TransportError),
    Admission(TransferError),
}

struct BoundReady {
    admitted: AdmittedGeneration,
    scope: ReadyScope,
    require_grant_ack: bool,
}

#[derive(Default)]
struct State {
    selected: bool,
    selected_grant_ack: bool,
    closed: bool,
    bound: Option<BoundReady>,
}

pub(super) struct SessionGrants {
    account: Arc<TransferGrants>,
    session_nonce: ConnectionNonce,
    configured_module: ModuleId,
    offered_grant_ack: bool,
    state: Mutex<State>,
    client: ModuleLinkClient<Channel>,
    authorization: Option<tonic::metadata::MetadataValue<tonic::metadata::Ascii>>,
    changed: tokio::sync::watch::Sender<()>,
}

impl SessionGrants {
    pub(super) fn for_offer(
        account: &Arc<TransferGrants>,
        handshake: &Handshake,
        client: ModuleLinkClient<Channel>,
        authorization: Option<tonic::metadata::MetadataValue<tonic::metadata::Ascii>>,
    ) -> Option<Arc<Self>> {
        if handshake.router_instance_id.as_ref()?.value != account.owner.as_str()
            || ConnectionNonce::new(handshake.connection_nonce.as_ref()?.value.clone()).is_err()
            || !exact_profile(&handshake.extensions, TRANSFER_RESULT_PROFILE)
        {
            return None;
        }
        // `try_update` is not available at the crate's MSRV.
        #[allow(deprecated)]
        let serial = NEXT_SESSION
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok()?;
        Some(Arc::new(Self {
            account: account.clone(),
            // Internal, per live Connect object; reusing a wire nonce cannot alias it.
            session_nonce: ConnectionNonce::new(format!("transfer-connect-{serial}"))
                .expect("bounded nonce"),
            configured_module: ModuleId::new(handshake.configured_module_id.clone()).ok()?,
            offered_grant_ack: exact_profile(&handshake.extensions, TRANSFER_GRANT_READY_PROFILE),
            state: Mutex::default(),
            client,
            authorization,
            changed: tokio::sync::watch::channel(()).0,
        }))
    }

    pub(super) fn observe_ack(&self, frame: &ServerFrame) {
        if let Some(wire::server_frame::Body::HandshakeAck(ack)) = &frame.body {
            let mut state = self.lock();
            state.selected = exact_profile(&ack.selected_extensions, TRANSFER_RESULT_PROFILE);
            state.selected_grant_ack =
                exact_profile(&ack.selected_extensions, TRANSFER_GRANT_READY_PROFILE);
        }
    }

    pub(super) fn receive_grant_ack(
        &self,
        runtime: &ConnectRuntime,
        ack: wire::TransferGrantReady,
    ) -> Result<(), RuntimeFrameError> {
        let state = self.lock();
        let bound = state
            .bound
            .as_ref()
            .filter(|bound| bound.require_grant_ack && ready_matches(runtime, bound))
            .ok_or(RuntimeFrameError::UnsupportedRuntimeFrame)?;
        let scope = TransferScope {
            ready: bound.scope.clone(),
            owner: self.account.owner.clone(),
            runtime_id: RuntimeId::new(ack.runtime_id.unwrap_or_default().value)
                .map_err(|_| RuntimeFrameError::UnexpectedFrameBody)?,
            invocation_id: InvocationId::new(ack.invocation_id.unwrap_or_default().value)
                .map_err(|_| RuntimeFrameError::UnexpectedFrameBody)?,
        };
        let id = TransferId::new(ack.transfer_id.unwrap_or_default().value)
            .map_err(|_| RuntimeFrameError::UnexpectedFrameBody)?;
        // Delayed, duplicate, or wrong-scope acks never grant authority or
        // revive records. A valid delayed ack can race local cancellation.
        if active(runtime, &scope)
            && self
                .account
                .admission
                .acknowledge_offer(&id, &scope, self.account.now_ms())
                .is_ok()
        {
            self.changed.send_replace(());
        }
        Ok(())
    }

    pub(super) fn verify_reference(
        &self,
        runtime: &RuntimeId,
        invocation: &InvocationId,
        part: &wire::DataPart,
    ) -> bool {
        let state = self.lock();
        let Some(bound) = state.bound.as_ref().filter(|bound| bound.require_grant_ack) else {
            return false;
        };
        let Some(id) = part
            .transfer_id
            .as_ref()
            .and_then(|id| TransferId::new(&id.value).ok())
        else {
            return false;
        };
        let Some(digest) = part.digest.as_ref() else {
            return false;
        };
        // Open currently binds bytes and media type, not an encoding transform.
        if part.encoding != "identity" || part.expires_unix_ms <= 0 {
            return false;
        }
        let scope = TransferScope {
            ready: bound.scope.clone(),
            owner: self.account.owner.clone(),
            runtime_id: runtime.clone(),
            invocation_id: invocation.clone(),
        };
        self.account.admission.matches_completed(
            &id,
            &scope,
            (
                part.length,
                &part.media_type,
                &digest.algorithm,
                &digest.value,
            ),
            part.expires_unix_ms,
            self.account.now_ms(),
        )
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("transfer grants lock poisoned")
    }

    pub(super) fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        if let Some(bound) = state.bound.take() {
            self.account.admission.revoke_ready(&bound.scope);
            self.changed.send_replace(());
        }
    }

    pub(super) fn prune(&self, runtime: &ConnectRuntime) {
        let state = self.lock();
        if let Some(bound) = &state.bound {
            let admission = &self.account.admission;
            let removed = if ready_matches(runtime, bound) {
                admission.revoke_ineligible(&bound.scope, |scope, sent| {
                    active(runtime, scope) || sent && succeeded(runtime, scope)
                })
            } else {
                admission.revoke_ready(&bound.scope)
            };
            if removed != 0 {
                self.changed.send_replace(());
            }
        }
    }

    fn revoke_runtime(&self, runtime_id: &RuntimeId) {
        let state = self.lock();
        if let Some(bound) = &state.bound {
            if self
                .account
                .admission
                .revoke_ready_runtime(&bound.scope, runtime_id)
                != 0
            {
                self.changed.send_replace(());
            }
        }
    }

    pub(super) async fn sweep(&self) {
        loop {
            tokio::time::sleep(SWEEP_INTERVAL).await;
            self.account.admission.sweep(self.account.now_ms());
        }
    }
}

fn ready_matches(runtime: &ConnectRuntime, bound: &BoundReady) -> bool {
    runtime
        .admission()
        .ready_generation()
        .is_some_and(|ready| ready.same_admission(&bound.admitted))
}

fn succeeded(runtime: &ConnectRuntime, scope: &TransferScope) -> bool {
    runtime.invocation_runtime(&scope.invocation_id) == Some(&scope.runtime_id)
        && runtime
            .invocation_lifecycle(&scope.invocation_id)
            .is_some_and(|call| {
                call.cancellation_request().is_none()
                    && call.terminal().is_some_and(|terminal| {
                        terminal.outcome == router_core::OutcomeKind::Succeeded
                    })
            })
}

fn exact_profile(profiles: &[wire::ExtensionProfile], id: &str) -> bool {
    let mut matches = profiles.iter().filter(|profile| profile.id == id);
    matches
        .next()
        .is_some_and(|p| (p.major, p.minor) == VERSION)
        && matches.next().is_none()
}

fn active(runtime: &ConnectRuntime, scope: &TransferScope) -> bool {
    runtime.invocation_runtime(&scope.invocation_id) == Some(&scope.runtime_id)
        && runtime
            .invocation_lifecycle(&scope.invocation_id)
            .is_some_and(|call| {
                matches!(
                    call.stage(),
                    InvocationStage::Dispatched
                        | InvocationStage::Accepted
                        | InvocationStage::Running
                ) && call.cancellation_request().is_none()
                    && call
                        .timing()
                        .is_none_or(|timing| !timing.is_expired(Instant::now().into_std()))
            })
}

impl ConnectTransport {
    /// Enable grant issuance for explicitly offered and admitted `transfer-result/1.0`.
    pub fn with_transfer_grants(mut self, account: Arc<TransferGrants>) -> Self {
        self.transfer_grants = Some(account);
        self
    }
}

impl ConnectSession {
    /// Attest independent peer authentication on this exact Connect after Ready.
    /// A peer descriptor, endpoint or outbound authorization metadata is not proof.
    pub async fn bind_verified_transfer_peer(&self) -> Result<(), TransportError> {
        self.bind_transfer_peer(false).await
    }

    /// Bind an authenticated peer, requiring the grant-ready and commit barrier.
    pub async fn bind_verified_transfer_reference_peer(&self) -> Result<(), TransportError> {
        self.bind_transfer_peer(true).await
    }

    async fn bind_transfer_peer(&self, require_grant_ack: bool) -> Result<(), TransportError> {
        let sender = &self.sender;
        let grants = sender
            .transfer_grants
            .as_ref()
            .ok_or(TransportError::AdmissionRejected)?;
        let open = sender.outbound_open.lock().await;
        let runtime = sender.runtime.lock().await;
        let ready = runtime
            .admission()
            .ready_generation()
            .filter(|_| *open && sender.ready.load(Ordering::Acquire))
            .ok_or(TransportError::NotReady)?;
        let mut state = grants.lock();
        let descriptor = ready.handshake().descriptor();
        if state.closed
            || !state.selected
            || require_grant_ack && !state.selected_grant_ack
            || descriptor.module_id() != grants.configured_module.as_str()
            || descriptor.extensions().get(TRANSFER_RESULT_PROFILE) != Some(&VERSION)
            || state.selected_grant_ack
                && (!grants.offered_grant_ack
                    || descriptor.extensions().get(TRANSFER_GRANT_READY_PROFILE) != Some(&VERSION))
        {
            return Err(TransportError::AdmissionRejected);
        }
        if let Some(bound) = &state.bound {
            return ready
                .same_admission(&bound.admitted)
                .then_some(())
                .ok_or(TransportError::AdmissionRejected);
        }
        let module_id =
            ModuleId::new(descriptor.module_id()).map_err(|_| TransportError::AdmissionRejected)?;
        state.bound = Some(BoundReady {
            admitted: ready.clone(),
            require_grant_ack: state.selected_grant_ack,
            scope: ReadyScope {
                peer: Principal::new(module_id, ready.handshake().generation_id().clone()),
                connection_nonce: grants.session_nonce.clone(),
            },
        });
        Ok(())
    }

    /// Fence previously dispatched grants on this Connect before closing a host
    /// runtime. The owner must stop dispatching new work for that runtime first.
    pub async fn revoke_transfer_runtime(&self, runtime_id: &RuntimeId) {
        self.sender.revoke_transfer_runtime(runtime_id).await;
    }

    /// Reserve bounded capacity and enqueue a grant on this authenticated Connect.
    /// This is a non-waiting enqueue with respect to frame/byte capacity. Success
    /// does not mean the peer received the frame or that content can be read.
    pub async fn grant_transfer_result(
        &self,
        invocation: &InvocationId,
        max_bytes: u64,
    ) -> Result<TransferId, GrantError> {
        self.sender
            .grant_transfer_result(invocation, max_bytes)
            .await
    }
}

impl ConnectSender {
    /// Enqueue a result grant on the same bound Connect as this sender.
    pub async fn grant_transfer_result(
        &self,
        invocation: &InvocationId,
        max_bytes: u64,
    ) -> Result<TransferId, GrantError> {
        let sender = self;
        let grants = sender
            .transfer_grants
            .as_ref()
            .ok_or(TransportError::AdmissionRejected)?;
        let open = sender.outbound_open.lock().await;
        let runtime = sender.runtime.lock().await;
        let state = grants.lock();
        if !*open || state.closed || *sender.cancellation.borrow() || sender.sender.is_closed() {
            return Err(TransportError::QueueClosed.into());
        }
        let bound = state
            .bound
            .as_ref()
            .ok_or(TransportError::AdmissionRejected)?;
        let ready = runtime
            .admission()
            .ready_generation()
            .filter(|ready| ready.same_admission(&bound.admitted))
            .ok_or(TransportError::AdmissionRejected)?;
        let scope = TransferScope {
            ready: bound.scope.clone(),
            runtime_id: runtime
                .invocation_runtime(invocation)
                .ok_or(TransportError::AdmissionRejected)?
                .clone(),
            invocation_id: invocation.clone(),
            owner: grants.account.owner.clone(),
        };
        let op = runtime
            .invocation_operation(invocation)
            .ok_or(TransportError::AdmissionRejected)?;
        if !active(&runtime, &scope)
            || !ready.operation_media(op).iter().any(|media| {
                media.supports_transfer && media.extension_profile == TRANSFER_RESULT_PROFILE
            })
        {
            return Err(TransportError::AdmissionRejected.into());
        }

        let now = grants.account.now_ms();
        let reserved = grants
            .account
            .admission
            .reserve(&scope, max_bytes, now)
            .map_err(GrantError::Admission)?;
        let grant = wire::TransferGrant {
            transfer_id: Some(Id {
                value: reserved.id.to_string(),
            }),
            runtime_id: Some(Id {
                value: scope.runtime_id.to_string(),
            }),
            invocation_id: Some(Id {
                value: invocation.to_string(),
            }),
            max_bytes,
            remaining_ttl_ms: GRANT_TTL_MS as u32,
        };
        let frame = ClientFrame {
            protocol: Some(wire::ProtocolVersion {
                major: ready.handshake().selected_protocol().major,
                minor: ready.handshake().selected_protocol().minor,
            }),
            connection_generation: Some(Id {
                value: ready.handshake().generation_id().to_string(),
            }),
            message_id: Some(Id {
                value: format!(
                    "router-{}",
                    sender.next_message.fetch_add(1, Ordering::Relaxed)
                ),
            }),
            body: Some(ClientBody::TransferGrant(grant)),
        };
        let queued = PendingGrant {
            id: reserved.id.clone(),
            scope: scope.clone(),
        };
        if let Err(error) = sender.try_queue_transfer_control(frame, Some(queued)) {
            // No await between reservation and enqueue: cancellation cannot strand quota.
            let _ = grants
                .account
                .admission
                .abort(&reserved.id, &scope, grants.account.now_ms());
            return Err(error.into());
        }
        Ok(reserved.id)
    }
}

impl From<TransportError> for GrantError {
    fn from(error: TransportError) -> Self {
        Self::Connect(error)
    }
}

impl fmt::Display for GrantError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(error) => error.fmt(f),
            Self::Admission(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for GrantError {}

pub(super) struct PendingGrant {
    id: TransferId,
    scope: TransferScope,
}

impl ConnectSender {
    pub async fn revoke_transfer_runtime(&self, runtime_id: &RuntimeId) {
        if let Some(grants) = &self.transfer_grants {
            let mut runtime = self.runtime.lock().await;
            let active = self
                .active_permits
                .lock()
                .expect("active permits lock poisoned");
            for id in active.keys() {
                let id = InvocationId::new(id.as_str()).expect("registered invocation ID");
                runtime.revoke_invocation_runtime(&id, runtime_id);
            }
            grants.revoke_runtime(runtime_id);
        }
    }

    /// Transfer successful receipt eligibility before dropping the Core entry.
    /// The caller holds the runtime lock across both decisions.
    pub(crate) fn retire_transfer_invocation(
        &self,
        runtime: &mut ConnectRuntime,
        runtime_id: &RuntimeId,
        invocation: &InvocationId,
    ) -> Option<router_core::TerminalOutcome> {
        if let Some(grants) = &self.transfer_grants {
            let state = grants.lock();
            if let Some(bound) = state
                .bound
                .as_ref()
                .filter(|bound| ready_matches(runtime, bound))
            {
                let scope = TransferScope {
                    ready: bound.scope.clone(),
                    runtime_id: runtime_id.clone(),
                    invocation_id: invocation.clone(),
                    owner: grants.account.owner.clone(),
                };
                if succeeded(runtime, &scope) {
                    grants.account.admission.retire_success(&scope);
                }
            }
        }
        let terminal = runtime.retire_invocation(invocation);
        if let Some(grants) = &self.transfer_grants {
            grants.prune(runtime);
        }
        terminal
    }

    fn try_queue_transfer_control(
        &self,
        frame: ClientFrame,
        grant: Option<PendingGrant>,
    ) -> Result<(), TransportError> {
        let size = frame.encoded_len();
        if size > self.max_frame_bytes {
            return Err(TransportError::FrameTooLarge {
                encoded_bytes: size,
                limit: self.max_frame_bytes,
            });
        }
        let size = u32::try_from(size).map_err(|_| TransportError::QueueFull)?;
        let data = self
            .data_byte_quota
            .clone()
            .try_acquire_many_owned(size)
            .map_err(|_| TransportError::QueueFull)?;
        let global = self
            .byte_budget
            .clone()
            .try_acquire_many_owned(size)
            .map_err(|_| TransportError::QueueFull)?;
        let slot = self
            .data_frame_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| TransportError::QueueFull)?;
        self.sender
            .try_send(QueuedFrame {
                frame,
                _permits: vec![data, global],
                _frame_slot: slot,
                grant,
            })
            .map_err(|e| match e {
                mpsc::error::TrySendError::Full(_) => TransportError::QueueFull,
                mpsc::error::TrySendError::Closed(_) => TransportError::QueueClosed,
            })
    }
}

pub(super) struct GrantWriter {
    pub(super) grants: Arc<SessionGrants>,
    pub(super) runtime: Arc<tokio::sync::Mutex<ConnectRuntime>>,
    pub(super) closed: tokio::sync::watch::Receiver<bool>,
}

impl GrantWriter {
    pub(super) async fn filter(&self, queued: &mut QueuedFrame) -> bool {
        let Some(grant) = &queued.grant else {
            return true;
        };
        let grants = &self.grants;
        let runtime = self.runtime.lock().await;
        let state = grants.lock();
        let now = grants.account.now_ms();
        let admitted = state.bound.as_ref().is_some_and(|bound| {
            bound.scope == grant.scope.ready
                && runtime
                    .admission()
                    .ready_generation()
                    .is_some_and(|ready| ready.same_admission(&bound.admitted))
        });
        if !admitted || *self.closed.borrow() || !active(&runtime, &grant.scope) {
            let _ = grants.account.admission.abort(&grant.id, &grant.scope, now);
            return false;
        }
        let Ok(ttl) = grants.account.admission.offer(&grant.id, &grant.scope, now) else {
            return false;
        };
        let Some(ClientBody::TransferGrant(frame)) = &mut queued.frame.body else {
            unreachable!("grant frame")
        };
        frame.remaining_ttl_ms = ttl as u32;
        grants.changed.send_replace(());
        true
    }
}
