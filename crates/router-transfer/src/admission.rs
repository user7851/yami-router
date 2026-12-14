//! Local admission for module-to-Router invocation results.
//!
//! The caller supplies authenticated scope and a trusted, nondecreasing clock. It must
//! only reserve for a live Ready admission and active invocation, and serialize those
//! decisions with lifecycle revocation (or otherwise fence stale reservations). No
//! authority is derived from a transfer ID, frame, or reference.
//! The caller must bind writes to the stream whose Open was accepted.
//! Quotas cover managed payloads and record counts, not caller buffers or allocator
//! overhead. Revocation prevents future reads; it cannot recall bytes already copied.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use router_core::{ConnectionNonce, InvocationId, RouterInstanceId, RuntimeId, TransferId};
use sha2::{Digest, Sha256};

use crate::{
    DigestSpec, Direction, OpenRequest, Principal, Receipt, TransferConfig, TransferError,
    TransferManager, TransferState,
};

/// Authenticated identity of the exact Ready admission, independent of the RPC.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReadyScope {
    pub peer: Principal,
    pub connection_nonce: ConnectionNonce,
}

/// Trusted context for the writer and the originating Python host, the sole reader.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferScope {
    pub ready: ReadyScope,
    pub runtime_id: RuntimeId,
    pub invocation_id: InvocationId,
    pub owner: RouterInstanceId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Grant {
    pub id: TransferId,
    pub max_bytes: u64,
    pub expires_at_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenMetadata {
    pub declared_length: u64,
    pub declared_digest: DigestSpec,
    pub media_type: String,
    pub chunk_limit: usize,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Usage {
    /// Includes pending grants and receiving objects.
    pub active_records: usize,
    pub retained_records: usize,
    /// Reserved grant caps plus receiving and completed payload lengths.
    pub charged_bytes: u64,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Pending,
    Offered,
    Acknowledged,
    Receiving,
    Checked,
    ReceiptSent,
    Completed,
}

struct Record {
    scope: TransferScope,
    phase: Phase,
    retired_success: bool,
    charge: u64,
    expires_at_ms: u64,
    reference_expiry_unix_ms: Option<i64>,
}

struct State {
    // The manager is private so the legacy unscoped API cannot bypass admission.
    manager: TransferManager,
    records: HashMap<TransferId, Record>,
    last_id: u64,
    usage: Usage,
}

impl State {
    fn release(&mut self, id: &TransferId) {
        if let Some(record) = self.records.remove(id) {
            self.usage.release(&record);
            self.manager.lock().remove_transfer(id);
        }
    }

    fn release_matching(&mut self, mut matches: impl FnMut(&Record) -> bool) -> usize {
        let before = self.records.len();
        let mut manager = self.manager.lock();
        self.records.retain(|id, record| {
            if !matches(record) {
                return true;
            }
            self.usage.release(record);
            manager.remove_transfer(id);
            false
        });
        before - self.records.len()
    }

    fn authorize(
        &mut self,
        id: &TransferId,
        scope: &TransferScope,
        now_ms: u64,
    ) -> Result<&Record, TransferError> {
        let record = self.records.get(id).ok_or(TransferError::UnknownTransfer)?;
        if &record.scope != scope {
            return Err(TransferError::WrongScope);
        }
        if now_ms >= record.expires_at_ms {
            self.release(id);
            return Err(TransferError::Expired);
        }
        Ok(&self.records[id])
    }
}

impl Usage {
    fn release(&mut self, record: &Record) {
        match record.phase {
            Phase::Pending
            | Phase::Offered
            | Phase::Acknowledged
            | Phase::Receiving
            | Phase::Checked
            | Phase::ReceiptSent => {
                self.active_records -= 1;
            }
            Phase::Completed => self.retained_records -= 1,
        }
        self.charged_bytes -= record.charge;
    }
}

/// Bounded admission and completed leases in a single Router epoch.
pub struct TransferAdmission {
    config: TransferConfig,
    max_active_records: usize,
    epoch_prefix: String,
    state: Mutex<State>,
}

impl TransferAdmission {
    /// Supply a fresh epoch ID for each manager lifetime. `max_transfer_records`
    /// limits all grants and objects combined, including completed leases. Set
    /// `completed_lease_ms` explicitly for the desired short result lease.
    pub fn new(
        epoch: &RouterInstanceId,
        config: TransferConfig,
        max_active_records: usize,
    ) -> Result<Self, TransferError> {
        if max_active_records == 0 || max_active_records > config.max_transfer_records {
            return Err(TransferError::InvalidLimit);
        }
        let manager = TransferManager::new(config.clone())?;
        Ok(Self {
            config,
            max_active_records,
            epoch_prefix: format!("{:x}", Sha256::digest(epoch.as_str().as_bytes())),
            state: Mutex::new(State {
                manager,
                records: HashMap::new(),
                last_id: 0,
                usage: Usage::default(),
            }),
        })
    }

    /// Charge the entire cap before returning a grant. The same deadline covers
    /// both the pending grant and the incomplete object; opening cannot extend it.
    pub fn reserve(
        &self,
        scope: &TransferScope,
        max_bytes: u64,
        now_ms: u64,
    ) -> Result<Grant, TransferError> {
        if max_bytes > self.config.max_transfer_bytes {
            return Err(TransferError::TransferLimitExceeded);
        }
        let expires_at_ms = now_ms
            .checked_add(self.config.incomplete_ttl_ms)
            .ok_or(TransferError::TimeOverflow)?;
        let mut state = self.lock();
        let lacks_capacity = |state: &State| {
            state.usage.active_records >= self.max_active_records
                || state.records.len() >= self.config.max_transfer_records
                || max_bytes > self.config.global_quota_bytes - state.usage.charged_bytes
        };
        if lacks_capacity(&state) {
            state.release_matching(|record| now_ms >= record.expires_at_ms);
        }
        if lacks_capacity(&state) {
            return Err(TransferError::QuotaExceeded);
        }
        let serial = state
            .last_id
            .checked_add(1)
            .ok_or(TransferError::ArithmeticOverflow)?;
        let id = TransferId::new(format!("{}-{serial:x}", self.epoch_prefix))
            .expect("epoch hash and serial are bounded ASCII");
        state.last_id = serial;
        state.usage.active_records += 1;
        state.usage.charged_bytes += max_bytes;
        state.records.insert(
            id.clone(),
            Record {
                scope: scope.clone(),
                phase: Phase::Pending,
                retired_success: false,
                charge: max_bytes,
                expires_at_ms,
                reference_expiry_unix_ms: None,
            },
        );
        Ok(Grant {
            id,
            max_bytes,
            expires_at_ms,
        })
    }

    /// A correctly scoped Open consumes the grant even if its metadata is rejected.
    pub fn open(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        metadata: OpenMetadata,
        now_ms: u64,
    ) -> Result<Receipt, TransferError> {
        let mut state = self.lock();
        let record = state.authorize(id, scope, now_ms)?;
        if !matches!(
            record.phase,
            Phase::Pending | Phase::Offered | Phase::Acknowledged
        ) {
            return Err(TransferError::DuplicateId);
        }
        let charge = record.charge;
        let deadline = record.expires_at_ms;
        let length = metadata.declared_length;
        if length > charge {
            state.release(id);
            return Err(TransferError::DeclaredLengthExceeded);
        }
        let result = state.manager.open_inner(
            OpenRequest {
                id: id.clone(),
                writer: scope.ready.peer.clone(),
                // Never exposed to the legacy reader; owner authorization happens here.
                reader: scope.ready.peer.clone(),
                runtime_id: scope.runtime_id.clone(),
                related_invocation_id: Some(scope.invocation_id.clone()),
                direction: Direction::ModuleToRouter,
                declared_length: length,
                declared_digest: metadata.declared_digest,
                media_type: metadata.media_type,
                chunk_limit: metadata.chunk_limit,
                now_ms: deadline - self.config.incomplete_ttl_ms,
            },
            true,
        );
        match result {
            Ok(receipt) => {
                let record = state.records.get_mut(id).expect("authorized grant exists");
                record.phase = Phase::Receiving;
                record.charge = length;
                state.usage.charged_bytes -= charge - length;
                Ok(receipt)
            }
            Err(error) => {
                state.release(id);
                Err(error)
            }
        }
    }

    pub fn append_chunk(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        sequence: u64,
        chunk: &[u8],
        now_ms: u64,
    ) -> Result<Receipt, TransferError> {
        let mut state = self.lock();
        if state.authorize(id, scope, now_ms)?.phase != Phase::Receiving {
            return Err(TransferError::NotReceiving);
        }
        state.manager.append_chunk(
            id,
            &scope.ready.peer,
            Direction::ModuleToRouter,
            sequence,
            chunk,
        )
    }

    /// Only a successful finish makes content resolvable. A failed finish on a
    /// correctly scoped receiving record is terminal and releases its resources.
    /// The caller is responsible for sending the receipt before exposing a reference.
    pub fn finish(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        length: u64,
        digest: &DigestSpec,
        now_ms: u64,
    ) -> Result<Receipt, TransferError> {
        self.finish_inner(id, scope, length, digest, now_ms, Phase::Completed)
    }

    /// Seal checked bytes without making them readable.
    pub fn finish_for_receipt(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        length: u64,
        digest: &DigestSpec,
        now_ms: u64,
    ) -> Result<Receipt, TransferError> {
        self.finish_inner(id, scope, length, digest, now_ms, Phase::Checked)
    }

    fn finish_inner(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        length: u64,
        digest: &DigestSpec,
        now_ms: u64,
        phase: Phase,
    ) -> Result<Receipt, TransferError> {
        let mut state = self.lock();
        if state.authorize(id, scope, now_ms)?.phase != Phase::Receiving {
            return Err(TransferError::NotReceiving);
        }
        match state.manager.finish(
            id,
            &scope.ready.peer,
            Direction::ModuleToRouter,
            length,
            digest,
            now_ms,
        ) {
            Ok(receipt) => {
                let record = state
                    .records
                    .get_mut(id)
                    .expect("authorized transfer exists");
                record.phase = phase;
                if phase == Phase::Completed {
                    record.expires_at_ms =
                        receipt.expires_at_ms.expect("finished receipt has a lease");
                    state.usage.active_records -= 1;
                    state.usage.retained_records += 1;
                }
                Ok(receipt)
            }
            Err(error) => {
                state.release(id);
                Err(error)
            }
        }
    }

    /// The live request stream is taking the receipt. Reads still require confirmation.
    pub fn mark_receipt_sent(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        now_ms: u64,
    ) -> Result<(), TransferError> {
        let mut state = self.lock();
        if state.authorize(id, scope, now_ms)?.phase != Phase::Checked {
            return Err(TransferError::NotFinished);
        }
        state.records.get_mut(id).expect("authorized result").phase = Phase::ReceiptSent;
        Ok(())
    }

    pub fn confirm_receipt(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        now_ms: u64,
    ) -> Result<(), TransferError> {
        self.confirm_receipt_with_reference(id, scope, now_ms, None)
    }

    pub fn confirm_receipt_with_reference(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        now_ms: u64,
        reference_expiry_unix_ms: Option<i64>,
    ) -> Result<(), TransferError> {
        let mut state = self.lock();
        if state.authorize(id, scope, now_ms)?.phase != Phase::ReceiptSent {
            return Err(TransferError::NotFinished);
        }
        let lease = state.manager.lock().transfers[id]
            .expires_at_ms
            .expect("sealed result has a lease");
        let record = state.records.get_mut(id).expect("authorized result");
        record.phase = Phase::Completed;
        record.expires_at_ms = lease;
        record.reference_expiry_unix_ms = reference_expiry_unix_ms;
        state.usage.active_records -= 1;
        state.usage.retained_records += 1;
        Ok(())
    }

    /// Cancel a grant or receiving object, for example on stream disconnect.
    pub fn abort(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        now_ms: u64,
    ) -> Result<(), TransferError> {
        let mut state = self.lock();
        if state.authorize(id, scope, now_ms)?.phase == Phase::Completed {
            return Err(TransferError::NotReceiving);
        }
        state.release(id);
        Ok(())
    }

    /// Copy up to one configured chunk into caller storage. Every call, including
    /// at EOF, rechecks scope and lease. Only `out[..returned_count]` is written.
    pub fn read_into(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        offset: usize,
        out: &mut [u8],
        now_ms: u64,
    ) -> Result<usize, TransferError> {
        let mut state = self.lock();
        if state.authorize(id, scope, now_ms)?.phase != Phase::Completed {
            return Err(TransferError::NotFinished);
        }
        let manager = state.manager.lock();
        let transfer = &manager.transfers[id];
        debug_assert_eq!(transfer.state, TransferState::Finished);
        let bytes = transfer
            .completed_data
            .as_ref()
            .ok_or(TransferError::NotFinished)?
            .as_bytes();
        let tail = bytes.get(offset..).ok_or(TransferError::InvalidOffset)?;
        let count = tail.len().min(out.len()).min(self.config.max_chunk_bytes);
        out[..count].copy_from_slice(&tail[..count]);
        Ok(count)
    }

    /// Check metadata without copying the payload or exposing backing storage.
    pub fn matches_completed(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        expected: (u64, &str, &str, &[u8]),
        expires_unix_ms: i64,
        now_ms: u64,
    ) -> bool {
        let mut state = self.lock();
        if !state.authorize(id, scope, now_ms).is_ok_and(|r| {
            r.phase == Phase::Completed && r.reference_expiry_unix_ms == Some(expires_unix_ms)
        }) {
            return false;
        }
        let manager = state.manager.lock();
        let entry = &manager.transfers[id];
        expected
            == (
                entry.declared_length,
                entry.media_type.as_str(),
                entry.declared_digest.algorithm.as_str(),
                entry.declared_digest.value.as_slice(),
            )
    }

    pub fn discard_completed(&self, id: &TransferId, scope: &TransferScope, now_ms: u64) {
        let mut state = self.lock();
        if state
            .authorize(id, scope, now_ms)
            .is_ok_and(|r| r.phase == Phase::Completed)
        {
            state.release(id);
        }
    }

    /// Free all expired grants, incomplete objects and completed leases.
    pub fn sweep(&self, now_ms: u64) -> usize {
        self.lock()
            .release_matching(|record| now_ms >= record.expires_at_ms)
    }

    pub fn revoke_ready(&self, ready: &ReadyScope) -> usize {
        self.lock()
            .release_matching(|record| &record.scope.ready == ready)
    }

    /// Revoke records for this admission whose invocations are no longer eligible.
    pub fn revoke_inactive(
        &self,
        ready: &ReadyScope,
        mut is_active: impl FnMut(&TransferScope) -> bool,
    ) -> usize {
        self.lock()
            .release_matching(|record| &record.scope.ready == ready && !is_active(&record.scope))
    }

    /// Revoke records separately according to invocation and receipt eligibility.
    /// The flag says whether the receipt has left the local queue.
    pub fn revoke_ineligible(
        &self,
        ready: &ReadyScope,
        mut is_live: impl FnMut(&TransferScope, bool) -> bool,
    ) -> usize {
        self.lock().release_matching(|record| {
            &record.scope.ready == ready
                && !record.retired_success
                && !is_live(
                    &record.scope,
                    matches!(record.phase, Phase::ReceiptSent | Phase::Completed),
                )
        })
    }

    /// Retain only receipt-sent or confirmed records when successful tracking
    /// retirement removes the invocation. Keep each record's original deadline.
    pub fn retire_success(&self, scope: &TransferScope) {
        let mut state = self.lock();
        state.release_matching(|record| {
            &record.scope == scope && !matches!(record.phase, Phase::ReceiptSent | Phase::Completed)
        });
        for record in state
            .records
            .values_mut()
            .filter(|record| &record.scope == scope)
        {
            record.retired_success = true;
        }
    }

    pub fn check_retired_success(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        now_ms: u64,
    ) -> Result<(), TransferError> {
        if !self.lock().authorize(id, scope, now_ms)?.retired_success {
            return Err(TransferError::NotFinished);
        }
        Ok(())
    }

    /// Check a queued grant without consuming it or extending its lifetime.
    pub fn check_pending(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        now_ms: u64,
    ) -> Result<u64, TransferError> {
        let (deadline, offered) = self.pending_offer(id, scope, now_ms)?;
        if offered {
            return Err(TransferError::DuplicateId);
        }
        Ok(deadline - now_ms)
    }

    /// Mark a grant as offered when the Connect request stream takes its frame.
    pub fn offer(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        now_ms: u64,
    ) -> Result<u64, TransferError> {
        let mut state = self.lock();
        let record = state.authorize(id, scope, now_ms)?;
        if record.phase != Phase::Pending {
            return Err(TransferError::DuplicateId);
        }
        let remaining = record.expires_at_ms - now_ms;
        state.records.get_mut(id).expect("authorized grant").phase = Phase::Offered;
        Ok(remaining)
    }

    /// Returns the original grant deadline and whether Connect has taken its frame.
    pub fn pending_offer(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        now_ms: u64,
    ) -> Result<(u64, bool), TransferError> {
        let mut state = self.lock();
        let record = state.authorize(id, scope, now_ms)?;
        match record.phase {
            Phase::Pending => Ok((record.expires_at_ms, false)),
            Phase::Offered | Phase::Acknowledged => Ok((record.expires_at_ms, true)),
            _ => Err(TransferError::DuplicateId),
        }
    }

    /// Accept a peer acknowledgment only for a scoped, emitted grant.
    pub fn acknowledge_offer(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        now_ms: u64,
    ) -> Result<(), TransferError> {
        let mut state = self.lock();
        if state.authorize(id, scope, now_ms)?.phase != Phase::Offered {
            return Err(TransferError::DuplicateId);
        }
        state.records.get_mut(id).expect("authorized grant").phase = Phase::Acknowledged;
        Ok(())
    }

    pub fn pending_acknowledgment(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        now_ms: u64,
    ) -> Result<(u64, bool), TransferError> {
        let mut state = self.lock();
        let record = state.authorize(id, scope, now_ms)?;
        match record.phase {
            Phase::Pending | Phase::Offered => Ok((record.expires_at_ms, false)),
            Phase::Acknowledged => Ok((record.expires_at_ms, true)),
            _ => Err(TransferError::DuplicateId),
        }
    }

    pub fn check_rpc(
        &self,
        id: &TransferId,
        scope: &TransferScope,
        now_ms: u64,
        after_finish: bool,
    ) -> Result<(), TransferError> {
        let mut state = self.lock();
        let phase = state.authorize(id, scope, now_ms)?.phase;
        if !(phase == Phase::Receiving
            || after_finish && matches!(phase, Phase::Checked | Phase::ReceiptSent))
        {
            return Err(TransferError::NotReceiving);
        }
        Ok(())
    }

    pub fn revoke_ready_runtime(&self, ready: &ReadyScope, runtime: &RuntimeId) -> usize {
        self.lock().release_matching(|record| {
            &record.scope.ready == ready && &record.scope.runtime_id == runtime
        })
    }

    /// Invalidate a canceled/revoked invocation, including any completed results.
    pub fn revoke_invocation(&self, scope: &TransferScope) -> usize {
        self.lock()
            .release_matching(|record| &record.scope == scope)
    }

    pub fn close_runtime(&self, owner: &RouterInstanceId, runtime: &RuntimeId) -> usize {
        self.lock().release_matching(|record| {
            &record.scope.owner == owner && &record.scope.runtime_id == runtime
        })
    }

    pub fn close_owner(&self, owner: &RouterInstanceId) -> usize {
        self.lock()
            .release_matching(|record| &record.scope.owner == owner)
    }

    pub fn usage(&self) -> Usage {
        self.lock().usage
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
