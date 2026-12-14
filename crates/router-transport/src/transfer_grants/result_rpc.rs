//! One module-to-Router result per RPC, bound to an existing Connect grant.

use std::future::Future;
use std::time::{SystemTime, UNIX_EPOCH};

use router_transfer::{DigestSpec, Receipt, admission::OpenMetadata};
use tokio::sync::oneshot;
use wire::{TransferFrame, transfer_frame::Body};

use super::*;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TransferResultError {
    Grant(GrantError),
    Rpc(tonic::Code),
    InvalidFrame,
    Incomplete,
}

impl fmt::Display for TransferResultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Grant(error) => error.fmt(f),
            Self::Rpc(code) => write!(f, "Transfer RPC: {code}"),
            Self::InvalidFrame => f.write_str("invalid Transfer frame"),
            Self::Incomplete => f.write_str("Transfer RPC ended before Finish"),
        }
    }
}

impl std::error::Error for TransferResultError {}

impl From<GrantError> for TransferResultError {
    fn from(error: GrantError) -> Self {
        Self::Grant(error)
    }
}

impl From<TransportError> for TransferResultError {
    fn from(error: TransportError) -> Self {
        Self::Grant(error.into())
    }
}

impl From<TransferError> for TransferResultError {
    fn from(error: TransferError) -> Self {
        Self::Grant(GrantError::Admission(error))
    }
}

type Result<T> = std::result::Result<T, TransferResultError>;

impl ConnectSession {
    /// Receive an invocation result against an existing one-shot Connect grant.
    /// Metadata is supplied by the trusted Rust host. With transfer-grant-ready/1.0,
    /// this waits for the exact peer ack. Legacy peers still require an external barrier.
    pub async fn receive_transfer_result(
        &self,
        owner: &RouterInstanceId,
        runtime_id: &RuntimeId,
        invocation: &InvocationId,
        id: &TransferId,
        metadata: OpenMetadata,
    ) -> Result<Receipt> {
        self.sender
            .receive_transfer_result(owner, runtime_id, invocation, id, metadata)
            .await
    }

    /// Resolve bytes only in the exact owner/runtime/invocation/Ready scope.
    pub async fn read_transfer_result(
        &self,
        owner: &RouterInstanceId,
        runtime_id: &RuntimeId,
        invocation: &InvocationId,
        id: &TransferId,
        offset: usize,
        out: &mut [u8],
    ) -> Result<usize> {
        self.sender
            .read_transfer_result(owner, runtime_id, invocation, id, offset, out)
            .await
    }
}

impl ConnectSender {
    /// Receive against a one-shot grant on this exact bound Connect.
    pub async fn receive_transfer_result(
        &self,
        owner: &RouterInstanceId,
        runtime_id: &RuntimeId,
        invocation: &InvocationId,
        id: &TransferId,
        metadata: OpenMetadata,
    ) -> Result<Receipt> {
        let grants = self.result_grants(owner)?;
        let mut changed = grants.changed.subscribe();
        let (mut transfer, open) = loop {
            let pending = self
                .with_result_scope(
                    grants,
                    runtime_id,
                    invocation,
                    None,
                    |runtime, scope, now, require_ack| {
                        let (deadline, offered) = if require_ack {
                            grants
                                .account
                                .admission
                                .pending_acknowledgment(id, &scope, now)?
                        } else {
                            grants.account.admission.pending_offer(id, &scope, now)?
                        };
                        let deadline = grants.account.clock + Duration::from_millis(deadline);
                        if !offered {
                            return Ok(Err(deadline));
                        }
                        let ready = runtime
                            .admission()
                            .ready_generation()
                            .expect("checked Ready");
                        let op = runtime
                            .invocation_operation(invocation)
                            .expect("active invocation");
                        if !ready.operation_media(op).iter().any(|media| {
                            media.supports_transfer
                                && media.extension_profile == TRANSFER_RESULT_PROFILE
                                && media.media_types.contains(&metadata.media_type)
                        }) {
                            return Err(TransportError::AdmissionRejected.into());
                        }
                        let limit = self.max_frame_bytes;
                        let open = scope_frame(
                            id,
                            &scope,
                            Body::Open(wire::TransferOpen {
                                direction: "module-to-router".into(),
                                declared_length: metadata.declared_length,
                                declared_digest: Some(wire::Digest {
                                    algorithm: metadata.declared_digest.algorithm.clone(),
                                    value: metadata.declared_digest.value.clone(),
                                }),
                                media_type: metadata.media_type.clone(),
                                chunk_limit: u32::try_from(metadata.chunk_limit)
                                    .map_err(|_| TransferError::InvalidLimit)?,
                            }),
                        );
                        // Check the worst chunk header (max varint sequence) plus its payload.
                        let mut chunk = scope_frame(id, &scope, Body::Chunk(Vec::new()));
                        chunk.sequence = u64::MAX;
                        if open.encoded_len() > limit
                            || chunk
                                .encoded_len()
                                .saturating_add(5)
                                .saturating_add(metadata.chunk_limit)
                                > limit
                        {
                            return Err(TransferError::InvalidLimit.into());
                        }
                        let slot = grants
                            .account
                            .rpc_slots
                            .clone()
                            .try_acquire_owned()
                            .map_err(|_| TransferError::QuotaExceeded)?;
                        grants
                            .account
                            .admission
                            .open(id, &scope, metadata.clone(), now)?;
                        Ok(Ok((
                            Receiving {
                                sender: self,
                                grants,
                                id,
                                scope,
                                deadline,
                                require_grant_ack: require_ack,
                                done: false,
                                _slot: slot,
                            },
                            open,
                        )))
                    },
                )
                .await?;
            match pending {
                Ok(pair) => break pair,
                Err(deadline) => {
                    tokio::time::timeout_at(deadline, changed.changed())
                        .await
                        .map_err(|_| TransferError::Expired)?
                        .map_err(|_| TransportError::QueueClosed)?;
                }
            }
        };
        transfer.run(open).await
    }

    /// Resolve bytes only in the exact owner/runtime/invocation/Ready scope.
    /// Copies up to one configured chunk and rechecks the lease on every call.
    pub async fn read_transfer_result(
        &self,
        owner: &RouterInstanceId,
        runtime_id: &RuntimeId,
        invocation: &InvocationId,
        id: &TransferId,
        offset: usize,
        out: &mut [u8],
    ) -> Result<usize> {
        let grants = self.result_grants(owner)?;
        self.with_result_scope(
            grants,
            runtime_id,
            invocation,
            Some(id),
            |_, scope, now, _| {
                Ok(grants
                    .account
                    .admission
                    .read_into(id, &scope, offset, out, now)?)
            },
        )
        .await
    }
    fn result_grants(&self, owner: &RouterInstanceId) -> Result<&SessionGrants> {
        Ok(self
            .transfer_grants
            .as_deref()
            .filter(|grants| &grants.account.owner == owner)
            .ok_or(TransportError::AdmissionRejected)?)
    }

    async fn with_result_scope<T>(
        &self,
        grants: &SessionGrants,
        runtime_id: &RuntimeId,
        invocation: &InvocationId,
        receipt: Option<&TransferId>,
        action: impl FnOnce(&ConnectRuntime, TransferScope, u64, bool) -> Result<T>,
    ) -> Result<T> {
        let open = self.outbound_open.lock().await;
        let runtime = self.runtime.lock().await;
        let state = grants.lock();
        if !*open || state.closed || *self.cancellation.borrow() || self.sender.is_closed() {
            return Err(TransportError::QueueClosed.into());
        }
        let bound = state
            .bound
            .as_ref()
            .filter(|bound| ready_matches(&runtime, bound))
            .ok_or(TransportError::AdmissionRejected)?;
        let scope = TransferScope {
            ready: bound.scope.clone(),
            runtime_id: runtime_id.clone(),
            invocation_id: invocation.clone(),
            owner: grants.account.owner.clone(),
        };
        let now = grants.account.now_ms();
        if !active(&runtime, &scope) {
            let id = receipt.ok_or(TransportError::AdmissionRejected)?;
            if !succeeded(&runtime, &scope) {
                if runtime.invocation_lifecycle(invocation).is_some() {
                    return Err(TransportError::AdmissionRejected.into());
                }
                grants
                    .account
                    .admission
                    .check_retired_success(id, &scope, now)?;
            }
        }
        action(&runtime, scope, now, bound.require_grant_ack)
    }
}

struct Receiving<'a> {
    sender: &'a ConnectSender,
    grants: &'a SessionGrants,
    id: &'a TransferId,
    scope: TransferScope,
    deadline: Instant,
    require_grant_ack: bool,
    done: bool,
    _slot: OwnedSemaphorePermit,
}

impl Drop for Receiving<'_> {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.grants.account.admission.abort(
                self.id,
                &self.scope,
                self.grants.account.now_ms(),
            );
        }
    }
}

impl Receiving<'_> {
    async fn scoped<T>(
        &self,
        after_finish: bool,
        action: impl FnOnce(u64) -> Result<T>,
    ) -> Result<T> {
        self.sender
            .with_result_scope(
                self.grants,
                &self.scope.runtime_id,
                &self.scope.invocation_id,
                after_finish.then_some(self.id),
                |_, scope, now, _| {
                    if scope != self.scope {
                        return Err(TransferError::WrongScope.into());
                    }
                    action(now)
                },
            )
            .await
    }

    async fn while_live<T>(
        &self,
        after_finish: bool,
        future: impl Future<Output = Result<T>>,
    ) -> Result<T> {
        let mut changed = self.grants.changed.subscribe();
        let mut future = std::pin::pin!(future);
        tokio::time::timeout_at(self.deadline, async {
            loop {
                self.scoped(after_finish, |now| {
                    Ok(self.grants.account.admission.check_rpc(
                        self.id,
                        &self.scope,
                        now,
                        after_finish,
                    )?)
                })
                .await?;
                tokio::select! {
                    biased;
                    _ = changed.changed() => {},
                    result = &mut future => return result,
                }
            }
        })
        .await
        .map_err(|_| TransferError::Expired)?
    }

    async fn run(&mut self, open: TransferFrame) -> Result<Receipt> {
        let (receipt_tx, receipt_rx) = oneshot::channel();
        let sender = self.sender.clone();
        let grants = sender
            .transfer_grants
            .clone()
            .expect("bound Transfer grants");
        let id = self.id.clone();
        let scope = self.scope.clone();
        let open_stream = futures_util::stream::once({
            let sender = sender.clone();
            let grants = grants.clone();
            let id = id.clone();
            let scope = scope.clone();
            async move {
                sender
                    .with_result_scope(
                        &grants,
                        &scope.runtime_id,
                        &scope.invocation_id,
                        None,
                        |_, verified, now, _| {
                            grants
                                .account
                                .admission
                                .check_rpc(&id, &verified, now, false)?;
                            Ok(open)
                        },
                    )
                    .await
                    .ok()
            }
        })
        .filter_map(std::future::ready);
        // A single receipt can wait behind Open, and only the live request
        // stream can mark it sent. Clean response trailers confirm the exchange.
        let stream = open_stream.chain(
            futures_util::stream::once(async move {
                let frame = receipt_rx.await.ok()?;
                sender
                    .with_result_scope(
                        &grants,
                        &scope.runtime_id,
                        &scope.invocation_id,
                        None,
                        |_, verified, now, _| {
                            grants
                                .account
                                .admission
                                .mark_receipt_sent(&id, &verified, now)?;
                            Ok(frame)
                        },
                    )
                    .await
                    .ok()
            })
            .filter_map(std::future::ready),
        );
        let mut request = Request::new(stream);
        if let Some(authorization) = &self.grants.authorization {
            request
                .metadata_mut()
                .insert("authorization", authorization.clone());
        }
        request.set_timeout(self.deadline.saturating_duration_since(Instant::now()));
        let mut client = self
            .grants
            .client
            .clone()
            .max_decoding_message_size(self.sender.max_frame_bytes)
            .max_encoding_message_size(self.sender.max_frame_bytes);
        let mut stream = self
            .while_live(false, async {
                Ok(client
                    .transfer(request)
                    .await
                    .map_err(rpc_status)?
                    .into_inner())
            })
            .await?;
        let admission = &self.grants.account.admission;
        let receipt = loop {
            let frame = self
                .while_live(false, async {
                    stream
                        .message()
                        .await
                        .map_err(rpc_status)?
                        .ok_or(TransferResultError::Incomplete)
                })
                .await?;
            if !matches_scope(&frame, self.id, &self.scope) {
                return Err(TransferResultError::InvalidFrame);
            }
            match frame.body {
                Some(Body::Chunk(bytes)) => {
                    self.scoped(false, |now| {
                        admission.append_chunk(
                            self.id,
                            &self.scope,
                            frame.sequence,
                            &bytes,
                            now,
                        )?;
                        Ok(())
                    })
                    .await?
                }
                Some(Body::Finish(finish)) => {
                    let digest = finish
                        .actual_digest
                        .ok_or(TransferResultError::InvalidFrame)?;
                    break self
                        .scoped(false, |now| {
                            Ok(admission.finish_for_receipt(
                                self.id,
                                &self.scope,
                                finish.actual_length,
                                &DigestSpec {
                                    algorithm: digest.algorithm,
                                    value: digest.value,
                                },
                                now,
                            )?)
                        })
                        .await?;
                }
                Some(Body::Abort(_)) => return Err(TransferError::Aborted.into()),
                _ => return Err(TransferResultError::InvalidFrame),
            }
        };
        let expires_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|now| i64::try_from(now.as_millis()).ok())
            .and_then(|now| {
                now.checked_add(
                    receipt
                        .expires_at_ms?
                        .saturating_sub(self.grants.account.now_ms())
                        .try_into()
                        .ok()?,
                )
            })
            .unwrap_or_default();
        receipt_tx
            .send(scope_frame(
                self.id,
                &self.scope,
                Body::Receipt(wire::TransferReceipt {
                    complete: true,
                    failure: 0,
                    expires_unix_ms,
                }),
            ))
            .map_err(|_| TransferResultError::Rpc(tonic::Code::Cancelled))?;
        self.while_live(true, async {
            if stream.message().await.map_err(rpc_status)?.is_some() {
                return Err(TransferResultError::InvalidFrame);
            }
            Ok(())
        })
        .await?;
        self.scoped(true, |now| {
            // Hold the exact admission through confirmation and the bounded
            // Connect enqueue. An event cannot race this notification.
            let references = self.require_grant_ack;
            let reference_expiry = (references && expires_unix_ms > 0).then_some(expires_unix_ms);
            admission.confirm_receipt_with_reference(
                self.id,
                &self.scope,
                now,
                reference_expiry,
            )?;
            if reference_expiry.is_some() {
                let sender = self.sender;
                let protocol = *sender.protocol.read().expect("protocol lock poisoned");
                let frame = ClientFrame {
                    protocol: Some(wire::ProtocolVersion {
                        major: protocol.major,
                        minor: protocol.minor,
                    }),
                    connection_generation: Some(Id {
                        value: sender
                            .generation_id
                            .read()
                            .expect("generation lock poisoned")
                            .clone(),
                    }),
                    message_id: Some(Id {
                        value: format!(
                            "router-{}",
                            sender.next_message.fetch_add(1, Ordering::Relaxed)
                        ),
                    }),
                    body: Some(ClientBody::TransferResultCommitted(
                        wire::TransferResultCommitted {
                            transfer_id: Some(Id {
                                value: self.id.to_string(),
                            }),
                            runtime_id: Some(Id {
                                value: self.scope.runtime_id.to_string(),
                            }),
                            invocation_id: Some(Id {
                                value: self.scope.invocation_id.to_string(),
                            }),
                        },
                    )),
                };
                if let Err(error) = sender.try_queue_transfer_control(frame, None) {
                    admission.discard_completed(self.id, &self.scope, now);
                    return Err(error.into());
                }
            }
            Ok(())
        })
        .await?;
        self.done = true;
        Ok(receipt)
    }
}

fn rpc_status(status: Status) -> TransferResultError {
    TransferResultError::Rpc(status.code())
}

fn scope_frame(id: &TransferId, scope: &TransferScope, body: Body) -> TransferFrame {
    TransferFrame {
        transfer_id: Some(Id {
            value: id.to_string(),
        }),
        runtime_id: Some(Id {
            value: scope.runtime_id.to_string(),
        }),
        related_invocation_id: Some(Id {
            value: scope.invocation_id.to_string(),
        }),
        sequence: 0,
        body: Some(body),
    }
}

fn matches_scope(frame: &TransferFrame, id: &TransferId, scope: &TransferScope) -> bool {
    frame
        .transfer_id
        .as_ref()
        .is_some_and(|wire| wire.value == id.as_str())
        && frame
            .runtime_id
            .as_ref()
            .is_some_and(|wire| wire.value == scope.runtime_id.as_str())
        && frame
            .related_invocation_id
            .as_ref()
            .is_some_and(|wire| wire.value == scope.invocation_id.as_str())
}
