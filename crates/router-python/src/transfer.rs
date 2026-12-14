use router_core::{RouterInstanceId, RuntimeId, TransferId};
use router_transfer::{DigestSpec, TransferConfig, admission::OpenMetadata};
use router_transport::transfer_grants::{
    TRANSFER_GRANT_READY_PROFILE, TRANSFER_RESULT_PROFILE, TransferGrants,
};

use super::*;

pub(super) struct Expected {
    length: u64,
    sha256: Vec<u8>,
    media_type: String,
}

impl TryFrom<(u64, Vec<u8>, String)> for Expected {
    type Error = PyErr;

    fn try_from((length, sha256, media_type): (u64, Vec<u8>, String)) -> PyResult<Self> {
        if length == 0 || sha256.len() != 32 {
            return Err(PyValueError::new_err(
                "Transfer requires a positive length and a 32-byte SHA-256 digest",
            ));
        }
        validate_config_value("media_type", &media_type, 255)?;
        Ok(Self {
            length,
            sha256,
            media_type,
        })
    }
}

#[derive(Clone)]
pub(super) struct Owner {
    id: RouterInstanceId,
    chunk: usize,
    max_bytes: u64,
    reads: Arc<tokio::sync::Semaphore>,
}

impl Owner {
    pub(super) fn offer(
        handshake: &mut wire::Handshake,
        limits: &startup_config::Limits,
    ) -> PyResult<(Self, Arc<TransferGrants>)> {
        let id = RouterInstanceId::new(&handshake.router_instance_id.as_ref().unwrap().value)
            .map_err(to_py_err)?;
        let chunk = usize::try_from(limits.transfer_chunk_bytes).map_err(to_py_err)?;
        let grants = TransferGrants::new(
            id.clone(),
            TransferConfig {
                max_chunk_bytes: chunk,
                max_transfer_bytes: limits.transfer_bytes,
                global_quota_bytes: limits.transfer_storage_bytes,
                max_transfer_records: MAX_IN_FLIGHT_INVOCATIONS,
                ..TransferConfig::default()
            },
            MAX_IN_FLIGHT_INVOCATIONS,
        )
        .map_err(to_py_err)?;
        handshake
            .extensions
            .extend(
                [TRANSFER_RESULT_PROFILE, TRANSFER_GRANT_READY_PROFILE].map(|id| {
                    wire::ExtensionProfile {
                        id: id.to_owned(),
                        major: 1,
                        minor: 0,
                        required: true,
                    }
                }),
            );
        Ok((
            Self {
                id,
                chunk,
                max_bytes: limits.transfer_bytes,
                reads: Arc::new(tokio::sync::Semaphore::new(MAX_IN_FLIGHT_INVOCATIONS)),
            },
            Arc::new(grants),
        ))
    }

    pub(super) fn call(
        &self,
        sender: ConnectSender,
        invocation: InvocationId,
        expected: &Expected,
        media: &[wire::MediaCapability],
    ) -> PyResult<Arc<CallTransfer>> {
        if expected.length > self.max_bytes
            || !media.iter().any(|entry| {
                entry.supports_transfer
                    && entry.extension_profile == TRANSFER_RESULT_PROFILE
                    && entry.media_types.contains(&expected.media_type)
                    && entry
                        .encodings
                        .iter()
                        .any(|encoding| encoding == "identity")
            })
        {
            return Err(PyValueError::new_err(
                "Transfer result exceeds limits or media type is not admitted",
            ));
        }
        Ok(Arc::new(CallTransfer {
            owner: self.clone(),
            sender,
            invocation,
            runtime: RuntimeId::new(format!("py-transfer-{}", uuid_v4()?)).map_err(to_py_err)?,
            access: Mutex::new(Access::default()),
        }))
    }
}

#[derive(Default)]
struct Access {
    revoked: bool,
    delivered: Option<TransferId>,
}

pub(super) struct CallTransfer {
    owner: Owner,
    sender: ConnectSender,
    invocation: InvocationId,
    runtime: RuntimeId,
    access: Mutex<Access>,
}

pub(super) fn unavailable() -> PyErr {
    PyRuntimeError::new_err("Transfer result is unavailable on this call handle")
}

impl CallTransfer {
    pub(super) fn causal(&self) -> wire::CausalContext {
        wire::CausalContext {
            runtime_id: Some(wire::Id {
                value: self.runtime.to_string(),
            }),
            ..Default::default()
        }
    }

    fn access(&self) -> std::sync::MutexGuard<'_, Access> {
        self.access
            .lock()
            .expect("call Transfer access lock poisoned")
    }

    pub(super) fn deliver(&self, id: TransferId) {
        let mut access = self.access();
        if !access.revoked {
            access.delivered = Some(id);
        }
    }

    pub(super) async fn revoke(&self) {
        self.access().revoked = true;
        self.sender.revoke_transfer_runtime(&self.runtime).await;
    }

    pub(super) fn schedule_revoke(self: Arc<Self>) {
        self.access().revoked = true;
        pyo3_async_runtimes::tokio::get_runtime().spawn(async move { self.revoke().await });
    }

    fn authorizes(&self, id: &TransferId) -> bool {
        let access = self.access();
        !access.revoked && access.delivered.as_ref() == Some(id)
    }

    pub(super) async fn read(
        &self,
        id: &str,
        offset: usize,
        max_bytes: usize,
    ) -> PyResult<(Vec<u8>, tokio::sync::SemaphorePermit<'_>)> {
        if !(1..=self.owner.chunk).contains(&max_bytes) {
            return Err(PyValueError::new_err(format!(
                "max_bytes must be between 1 and {}",
                self.owner.chunk
            )));
        }
        let id = TransferId::new(id).map_err(|_| unavailable())?;
        if !self.authorizes(&id) {
            return Err(unavailable());
        }
        let slot = self.owner.reads.try_acquire().map_err(|_| unavailable())?;
        let mut out = vec![0; max_bytes];
        let size = self
            .sender
            .read_transfer_result(
                &self.owner.id,
                &self.runtime,
                &self.invocation,
                &id,
                offset,
                &mut out,
            )
            .await
            .map_err(|_| unavailable())?;
        if !self.authorizes(&id) {
            return Err(unavailable());
        }
        out.truncate(size);
        Ok((out, slot))
    }

    pub(super) fn spawn_receive(
        self: &Arc<Self>,
        state: Arc<Mutex<RouterInstanceState>>,
        expected: Expected,
    ) {
        let call = self.clone();
        tokio::spawn(async move {
            if call.receive(expected).await.is_err() && call.mark_revoked() {
                call.sender.revoke_transfer_runtime(&call.runtime).await;
                let id = call.invocation.to_string();
                if let Ok(mut state) = state.lock() {
                    if state.call_senders.remove(&id).is_some() {
                        state
                            .update_errors
                            .insert(id, CallUpdateError::TransferFailed);
                    }
                }
                let _ = tokio::time::timeout(
                    Duration::from_secs(5),
                    call.sender.send(Command::Cancel {
                        invocation_id: call.invocation.clone(),
                        reason: "transfer_result_failed".to_owned(),
                    }),
                )
                .await;
            }
        });
    }

    fn mark_revoked(&self) -> bool {
        !std::mem::replace(&mut self.access().revoked, true)
    }

    async fn receive(
        &self,
        expected: Expected,
    ) -> Result<(), router_transport::transfer_grants::TransferResultError> {
        let id = self
            .sender
            .grant_transfer_result(&self.invocation, expected.length)
            .await?;
        self.sender
            .receive_transfer_result(
                &self.owner.id,
                &self.runtime,
                &self.invocation,
                &id,
                OpenMetadata {
                    declared_length: expected.length,
                    declared_digest: DigestSpec {
                        algorithm: "sha256".to_owned(),
                        value: expected.sha256,
                    },
                    media_type: expected.media_type,
                    chunk_limit: self.owner.chunk,
                },
            )
            .await?;
        Ok(())
    }
}
