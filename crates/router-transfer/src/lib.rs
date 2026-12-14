#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;

use router_core::{GenerationId, InvocationId, ModuleId, RuntimeId, TransferId};
use sha2::{Digest, Sha256};

pub mod admission;

pub const DEFAULT_CHUNK_LIMIT: usize = 1024 * 1024;
pub const DEFAULT_MAX_TRANSFER_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const DEFAULT_GLOBAL_QUOTA_BYTES: u64 = 10 * 1024 * 1024 * 1024;
pub const DEFAULT_INCOMPLETE_TTL_MS: u64 = 10 * 60 * 1000;
pub const DEFAULT_COMPLETED_LEASE_MS: u64 = 60 * 60 * 1000;
pub const DEFAULT_MAX_TRANSFER_RECORDS: usize = 10_000;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Principal {
    pub module_id: ModuleId,
    pub generation_id: GenerationId,
}

impl Principal {
    pub fn new(module_id: ModuleId, generation_id: GenerationId) -> Self {
        Self {
            module_id,
            generation_id,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    RouterToModule,
    ModuleToRouter,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DigestSpec {
    pub algorithm: String,
    pub value: Vec<u8>,
}

impl DigestSpec {
    pub fn sha256(bytes: &[u8]) -> Self {
        Self {
            algorithm: "sha256".to_owned(),
            value: Sha256::digest(bytes).to_vec(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenRequest {
    pub id: TransferId,
    pub writer: Principal,
    pub reader: Principal,
    pub runtime_id: RuntimeId,
    pub related_invocation_id: Option<InvocationId>,
    pub direction: Direction,
    pub declared_length: u64,
    pub declared_digest: DigestSpec,
    pub media_type: String,
    pub chunk_limit: usize,
    pub now_ms: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferState {
    Receiving,
    Finished,
    Aborted,
    Expired,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Receipt {
    pub id: TransferId,
    pub state: TransferState,
    pub actual_length: u64,
    pub expires_at_ms: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CompletedData(Vec<u8>);

impl CompletedData {
    fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferMetadata {
    pub runtime_id: RuntimeId,
    pub related_invocation_id: Option<InvocationId>,
    pub direction: Direction,
    pub media_type: String,
    pub declared_length: u64,
    pub actual_length: u64,
    pub state: TransferState,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SweepReport {
    pub expired_incomplete: usize,
    pub removed_finished: usize,
    pub released_bytes: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TransferError {
    InvalidLimit,
    UnsupportedDigest,
    InvalidDigestLength,
    InvalidMetadata,
    DuplicateId,
    UnknownTransfer,
    WrongWriter,
    WrongReader,
    WrongDirection,
    NotReceiving,
    NotFinished,
    InvalidSequence { expected: u64, actual: u64 },
    EmptyChunk,
    ChunkTooLarge,
    DeclaredLengthExceeded,
    TransferLimitExceeded,
    QuotaExceeded,
    TooManyChunks,
    LengthMismatch,
    DigestMismatch,
    ArithmeticOverflow,
    TimeOverflow,
    Aborted,
    AllocationFailed,
    WrongScope,
    Expired,
    InvalidOffset,
}

impl fmt::Display for TransferError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{self:?}")
    }
}

impl std::error::Error for TransferError {}

#[derive(Clone, Debug)]
pub struct TransferConfig {
    pub max_chunk_bytes: usize,
    pub max_transfer_bytes: u64,
    pub global_quota_bytes: u64,
    pub incomplete_ttl_ms: u64,
    pub completed_lease_ms: u64,
    pub max_transfer_records: usize,
    pub max_chunks_per_transfer: usize,
}

impl Default for TransferConfig {
    fn default() -> Self {
        Self {
            max_chunk_bytes: DEFAULT_CHUNK_LIMIT,
            max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
            global_quota_bytes: DEFAULT_GLOBAL_QUOTA_BYTES,
            incomplete_ttl_ms: DEFAULT_INCOMPLETE_TTL_MS,
            completed_lease_ms: DEFAULT_COMPLETED_LEASE_MS,
            max_transfer_records: DEFAULT_MAX_TRANSFER_RECORDS,
            max_chunks_per_transfer: 4096,
        }
    }
}

#[derive(Debug)]
struct Transfer {
    writer: Principal,
    reader: Principal,
    runtime_id: RuntimeId,
    related_invocation_id: Option<InvocationId>,
    direction: Direction,
    declared_length: u64,
    declared_digest: DigestSpec,
    media_type: String,
    chunk_limit: usize,
    state: TransferState,
    buffer: ReceiveBuffer,
    completed_data: Option<CompletedData>,
    actual_length: u64,
    next_sequence: u64,
    created_at_ms: u64,
    expires_at_ms: Option<u64>,
}

#[derive(Debug)]
enum ReceiveBuffer {
    Chunks(Vec<Vec<u8>>),
    // The scoped admission path charges the full declared length before allocation.
    Fixed(Vec<u8>),
}

impl ReceiveBuffer {
    fn append(&mut self, chunk: &[u8]) {
        match self {
            Self::Chunks(chunks) => chunks.push(chunk.to_vec()),
            Self::Fixed(bytes) => bytes.extend_from_slice(chunk),
        }
    }

    fn digest(&self) -> Vec<u8> {
        match self {
            Self::Chunks(chunks) => digest_chunks(chunks),
            Self::Fixed(bytes) => Sha256::digest(bytes).to_vec(),
        }
    }

    fn take_completed(&mut self, length: u64) -> Result<Vec<u8>, TransferError> {
        let bytes = match self {
            Self::Chunks(chunks) => concatenate_chunks(chunks, length)?,
            Self::Fixed(bytes) => std::mem::take(bytes),
        };
        *self = Self::Chunks(Vec::new());
        Ok(bytes)
    }
}

#[derive(Default)]
struct State {
    transfers: HashMap<TransferId, Transfer>,
    stored_bytes: u64,
}

impl State {
    fn remove_transfer(&mut self, id: &TransferId) {
        if let Some(transfer) = self.transfers.remove(id) {
            self.stored_bytes -= transfer.actual_length;
        }
    }
}

pub struct TransferManager {
    config: TransferConfig,
    state: Mutex<State>,
}

impl TransferManager {
    pub fn new(config: TransferConfig) -> Result<Self, TransferError> {
        if config.max_chunk_bytes == 0
            || config.max_transfer_bytes == 0
            || config.global_quota_bytes == 0
            || config.incomplete_ttl_ms == 0
            || config.completed_lease_ms == 0
            || config.max_transfer_records == 0
            || config.max_chunks_per_transfer == 0
            || config.max_transfer_bytes > config.global_quota_bytes
        {
            return Err(TransferError::InvalidLimit);
        }
        Ok(Self {
            config,
            state: Mutex::new(State::default()),
        })
    }

    pub fn open(&self, request: OpenRequest) -> Result<Receipt, TransferError> {
        self.open_inner(request, false)
    }

    fn open_inner(
        &self,
        request: OpenRequest,
        fixed_buffer: bool,
    ) -> Result<Receipt, TransferError> {
        if request.media_type.is_empty()
            || request.media_type.len() > 256
            || request.media_type.chars().any(char::is_control)
            || request.chunk_limit == 0
            || request.chunk_limit > self.config.max_chunk_bytes
        {
            return Err(TransferError::InvalidMetadata);
        }
        Self::validate_digest(&request.declared_digest)?;
        if request.declared_length > self.config.max_transfer_bytes {
            return Err(TransferError::TransferLimitExceeded);
        }
        let expires_at_ms = request
            .now_ms
            .checked_add(self.config.incomplete_ttl_ms)
            .ok_or(TransferError::TimeOverflow)?;
        let mut state = self.lock();
        if state.transfers.contains_key(&request.id) {
            return Err(TransferError::DuplicateId);
        }
        if state.transfers.len() >= self.config.max_transfer_records {
            return Err(TransferError::QuotaExceeded);
        }
        let buffer = if fixed_buffer {
            let capacity = usize::try_from(request.declared_length)
                .map_err(|_| TransferError::ArithmeticOverflow)?;
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(capacity)
                .map_err(|_| TransferError::AllocationFailed)?;
            ReceiveBuffer::Fixed(bytes)
        } else {
            ReceiveBuffer::Chunks(Vec::new())
        };
        // The scoped path retains only the validated lengths, not any spare
        // capacity from caller-owned metadata buffers.
        let (declared_digest, media_type) = if fixed_buffer {
            (request.declared_digest.clone(), request.media_type.clone())
        } else {
            (request.declared_digest, request.media_type)
        };
        state.transfers.insert(
            request.id.clone(),
            Transfer {
                writer: request.writer,
                reader: request.reader,
                runtime_id: request.runtime_id,
                related_invocation_id: request.related_invocation_id,
                direction: request.direction,
                declared_length: request.declared_length,
                declared_digest,
                media_type,
                chunk_limit: request.chunk_limit,
                state: TransferState::Receiving,
                buffer,
                completed_data: None,
                actual_length: 0,
                next_sequence: 0,
                created_at_ms: request.now_ms,
                expires_at_ms: Some(expires_at_ms),
            },
        );
        Ok(Receipt {
            id: request.id,
            state: TransferState::Receiving,
            actual_length: 0,
            expires_at_ms: Some(expires_at_ms),
        })
    }

    pub fn append_chunk(
        &self,
        id: &TransferId,
        writer: &Principal,
        direction: Direction,
        sequence: u64,
        chunk: &[u8],
    ) -> Result<Receipt, TransferError> {
        if chunk.is_empty() {
            return Err(TransferError::EmptyChunk);
        }
        let mut state = self.lock();
        let transfer = state
            .transfers
            .get(id)
            .ok_or(TransferError::UnknownTransfer)?;
        Self::authorize_writer(transfer, writer, direction)?;
        if transfer.state != TransferState::Receiving {
            return Err(if transfer.state == TransferState::Aborted {
                TransferError::Aborted
            } else {
                TransferError::NotReceiving
            });
        }
        if sequence != transfer.next_sequence {
            return Err(TransferError::InvalidSequence {
                expected: transfer.next_sequence,
                actual: sequence,
            });
        }
        if chunk.len() > transfer.chunk_limit {
            return Err(TransferError::ChunkTooLarge);
        }
        if transfer.next_sequence >= self.config.max_chunks_per_transfer as u64 {
            return Err(TransferError::TooManyChunks);
        }
        let chunk_len =
            u64::try_from(chunk.len()).map_err(|_| TransferError::ArithmeticOverflow)?;
        let new_length = transfer
            .actual_length
            .checked_add(chunk_len)
            .ok_or(TransferError::ArithmeticOverflow)?;
        if new_length > transfer.declared_length {
            return Err(TransferError::DeclaredLengthExceeded);
        }
        if new_length > self.config.max_transfer_bytes {
            return Err(TransferError::TransferLimitExceeded);
        }
        if state
            .stored_bytes
            .checked_add(chunk_len)
            .filter(|total| *total <= self.config.global_quota_bytes)
            .is_none()
        {
            return Err(TransferError::QuotaExceeded);
        }
        let next_sequence = sequence
            .checked_add(1)
            .ok_or(TransferError::ArithmeticOverflow)?;
        let expires_at_ms = transfer
            .created_at_ms
            .checked_add(self.config.incomplete_ttl_ms)
            .ok_or(TransferError::TimeOverflow)?;
        let receipt = {
            let transfer = state
                .transfers
                .get_mut(id)
                .ok_or(TransferError::UnknownTransfer)?;
            transfer.buffer.append(chunk);
            transfer.actual_length = new_length;
            transfer.next_sequence = next_sequence;
            transfer.expires_at_ms = Some(expires_at_ms);
            Self::receipt(id, transfer)
        };
        state.stored_bytes += chunk_len;
        Ok(receipt)
    }

    pub fn finish(
        &self,
        id: &TransferId,
        writer: &Principal,
        direction: Direction,
        actual_length: u64,
        actual_digest: &DigestSpec,
        now_ms: u64,
    ) -> Result<Receipt, TransferError> {
        Self::validate_digest(actual_digest)?;
        let lease = now_ms
            .checked_add(self.config.completed_lease_ms)
            .ok_or(TransferError::TimeOverflow)?;
        let mut state = self.lock();
        let transfer = state
            .transfers
            .get(id)
            .ok_or(TransferError::UnknownTransfer)?;
        Self::authorize_writer(transfer, writer, direction)?;
        if transfer.state != TransferState::Receiving {
            return Err(if transfer.state == TransferState::Aborted {
                TransferError::Aborted
            } else {
                TransferError::NotReceiving
            });
        }
        if actual_length != transfer.actual_length || actual_length != transfer.declared_length {
            return Err(TransferError::LengthMismatch);
        }
        if actual_digest != &transfer.declared_digest {
            return Err(TransferError::DigestMismatch);
        }
        let calculated = transfer.buffer.digest();
        if calculated != actual_digest.value {
            return Err(TransferError::DigestMismatch);
        }
        let transfer = state
            .transfers
            .get_mut(id)
            .ok_or(TransferError::UnknownTransfer)?;
        let completed_data = CompletedData::new(transfer.buffer.take_completed(actual_length)?);
        transfer.state = TransferState::Finished;
        transfer.completed_data = Some(completed_data);
        transfer.expires_at_ms = Some(lease);
        Ok(Self::receipt(id, transfer))
    }

    pub fn abort(
        &self,
        id: &TransferId,
        writer: &Principal,
        direction: Direction,
    ) -> Result<Receipt, TransferError> {
        let mut state = self.lock();
        let transfer = state
            .transfers
            .get(id)
            .ok_or(TransferError::UnknownTransfer)?;
        Self::authorize_writer(transfer, writer, direction)?;
        if transfer.state != TransferState::Receiving {
            return Err(if transfer.state == TransferState::Aborted {
                TransferError::Aborted
            } else {
                TransferError::NotReceiving
            });
        }
        let released = transfer.actual_length;
        let receipt = {
            let transfer = state
                .transfers
                .get_mut(id)
                .ok_or(TransferError::UnknownTransfer)?;
            transfer.state = TransferState::Aborted;
            transfer.buffer = ReceiveBuffer::Chunks(Vec::new());
            transfer.completed_data = None;
            transfer.actual_length = 0;
            transfer.expires_at_ms = None;
            Self::receipt(id, transfer)
        };
        state.stored_bytes -= released;
        Ok(receipt)
    }

    pub fn read_completed(
        &self,
        id: &TransferId,
        reader: &Principal,
        now_ms: u64,
    ) -> Result<CompletedData, TransferError> {
        let mut state = self.lock();
        let transfer = state
            .transfers
            .get_mut(id)
            .ok_or(TransferError::UnknownTransfer)?;
        if &transfer.reader != reader {
            return Err(TransferError::WrongReader);
        }
        if transfer.state != TransferState::Finished {
            return Err(match transfer.state {
                TransferState::Aborted => TransferError::Aborted,
                TransferState::Expired => TransferError::UnknownTransfer,
                _ => TransferError::NotFinished,
            });
        }
        if transfer
            .expires_at_ms
            .is_some_and(|expires| now_ms >= expires)
        {
            let released = transfer.actual_length;
            transfer.state = TransferState::Expired;
            transfer.completed_data = None;
            transfer.actual_length = 0;
            transfer.expires_at_ms = None;
            state.stored_bytes -= released;
            return Err(TransferError::UnknownTransfer);
        }
        transfer
            .completed_data
            .clone()
            .ok_or(TransferError::NotFinished)
    }

    pub fn sweep(&self, now_ms: u64) -> SweepReport {
        let mut state = self.lock();
        let mut report = SweepReport {
            expired_incomplete: 0,
            removed_finished: 0,
            released_bytes: 0,
        };
        for transfer in state.transfers.values_mut() {
            let Some(expires_at_ms) = transfer.expires_at_ms else {
                continue;
            };
            if now_ms < expires_at_ms {
                continue;
            }
            match transfer.state {
                TransferState::Receiving => {
                    report.expired_incomplete += 1;
                    report.released_bytes += transfer.actual_length;
                    transfer.state = TransferState::Expired;
                    transfer.buffer = ReceiveBuffer::Chunks(Vec::new());
                    transfer.completed_data = None;
                    transfer.actual_length = 0;
                    transfer.expires_at_ms = None;
                }
                TransferState::Finished => {
                    report.removed_finished += 1;
                    report.released_bytes += transfer.actual_length;
                    transfer.state = TransferState::Expired;
                    transfer.completed_data = None;
                    transfer.actual_length = 0;
                    transfer.expires_at_ms = None;
                }
                TransferState::Aborted | TransferState::Expired => {}
            }
        }
        state.stored_bytes -= report.released_bytes;
        report
    }

    pub fn stored_bytes(&self) -> u64 {
        self.lock().stored_bytes
    }

    pub fn state(&self, id: &TransferId) -> Result<TransferState, TransferError> {
        self.lock()
            .transfers
            .get(id)
            .map(|transfer| transfer.state)
            .ok_or(TransferError::UnknownTransfer)
    }

    pub fn metadata(&self, id: &TransferId) -> Result<TransferMetadata, TransferError> {
        let state = self.lock();
        let transfer = state
            .transfers
            .get(id)
            .ok_or(TransferError::UnknownTransfer)?;
        Ok(TransferMetadata {
            runtime_id: transfer.runtime_id.clone(),
            related_invocation_id: transfer.related_invocation_id.clone(),
            direction: transfer.direction,
            media_type: transfer.media_type.clone(),
            declared_length: transfer.declared_length,
            actual_length: transfer.actual_length,
            state: transfer.state,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn validate_digest(digest: &DigestSpec) -> Result<(), TransferError> {
        if digest.algorithm != "sha256" {
            return Err(TransferError::UnsupportedDigest);
        }
        if digest.value.len() != 32 {
            return Err(TransferError::InvalidDigestLength);
        }
        Ok(())
    }

    fn authorize_writer(
        transfer: &Transfer,
        writer: &Principal,
        direction: Direction,
    ) -> Result<(), TransferError> {
        if &transfer.writer != writer {
            return Err(TransferError::WrongWriter);
        }
        if transfer.direction != direction {
            return Err(TransferError::WrongDirection);
        }
        Ok(())
    }

    fn receipt(id: &TransferId, transfer: &Transfer) -> Receipt {
        Receipt {
            id: id.clone(),
            state: transfer.state,
            actual_length: transfer.actual_length,
            expires_at_ms: transfer.expires_at_ms,
        }
    }
}

fn digest_chunks(chunks: &[Vec<u8>]) -> Vec<u8> {
    let mut hasher = Sha256::new();
    for chunk in chunks {
        hasher.update(chunk);
    }
    hasher.finalize().to_vec()
}

fn concatenate_chunks(chunks: &[Vec<u8>], total: u64) -> Result<Vec<u8>, TransferError> {
    let capacity = usize::try_from(total).map_err(|_| TransferError::ArithmeticOverflow)?;
    let mut bytes = Vec::with_capacity(capacity);
    for chunk in chunks {
        bytes.extend_from_slice(chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn principal(module: &str, generation: &str) -> Principal {
        Principal::new(
            ModuleId::new(module).unwrap(),
            GenerationId::new(generation).unwrap(),
        )
    }

    fn request(id: &str, data: &[u8], now_ms: u64) -> OpenRequest {
        OpenRequest {
            id: TransferId::new(id).unwrap(),
            writer: principal("writer", "gen-1"),
            reader: principal("reader", "gen-2"),
            runtime_id: RuntimeId::new("runtime-1").unwrap(),
            related_invocation_id: Some(InvocationId::new("invoke-1").unwrap()),
            direction: Direction::ModuleToRouter,
            declared_length: data.len() as u64,
            declared_digest: DigestSpec::sha256(data),
            media_type: "application/octet-stream".to_owned(),
            chunk_limit: 4,
            now_ms,
        }
    }

    fn manager(quota: u64) -> TransferManager {
        TransferManager::new(TransferConfig {
            max_chunk_bytes: 4,
            max_transfer_bytes: quota,
            global_quota_bytes: quota,
            incomplete_ttl_ms: 10,
            completed_lease_ms: 20,
            max_transfer_records: 100,
            max_chunks_per_transfer: 100,
        })
        .unwrap()
    }

    #[test]
    fn receives_verifies_and_reads_completed_bytes() {
        let manager = manager(32);
        let data = b"abcdef";
        let open = request("t-1", data, 100);
        let writer = open.writer.clone();
        let reader = open.reader.clone();
        manager.open(open).unwrap();
        assert_eq!(
            manager
                .append_chunk(
                    &TransferId::new("t-1").unwrap(),
                    &writer,
                    Direction::ModuleToRouter,
                    0,
                    b"abcd"
                )
                .unwrap()
                .actual_length,
            4
        );
        manager
            .append_chunk(
                &TransferId::new("t-1").unwrap(),
                &writer,
                Direction::ModuleToRouter,
                1,
                b"ef",
            )
            .unwrap();
        let receipt = manager
            .finish(
                &TransferId::new("t-1").unwrap(),
                &writer,
                Direction::ModuleToRouter,
                6,
                &DigestSpec::sha256(data),
                105,
            )
            .unwrap();
        assert_eq!(receipt.state, TransferState::Finished);
        assert_eq!(receipt.expires_at_ms, Some(125));
        assert_eq!(
            manager
                .read_completed(&TransferId::new("t-1").unwrap(), &reader, 110)
                .unwrap()
                .as_bytes(),
            data
        );
        assert_eq!(manager.stored_bytes(), 6);
    }

    #[test]
    fn rejects_duplicate_wrong_identity_direction_and_sequence() {
        let manager = manager(32);
        let open = request("t-1", b"ab", 0);
        let writer = open.writer.clone();
        manager.open(open.clone()).unwrap();
        assert_eq!(manager.open(open), Err(TransferError::DuplicateId));
        let id = TransferId::new("t-1").unwrap();
        assert_eq!(
            manager.append_chunk(
                &id,
                &principal("stranger", "gen-1"),
                Direction::ModuleToRouter,
                0,
                b"a"
            ),
            Err(TransferError::WrongWriter)
        );
        assert_eq!(
            manager.append_chunk(&id, &writer, Direction::RouterToModule, 0, b"a"),
            Err(TransferError::WrongDirection)
        );
        assert_eq!(
            manager.append_chunk(&id, &writer, Direction::ModuleToRouter, 1, b"a"),
            Err(TransferError::InvalidSequence {
                expected: 0,
                actual: 1
            })
        );
        assert_eq!(manager.stored_bytes(), 0);
    }

    #[test]
    fn rejects_length_digest_chunk_and_quota_before_mutation() {
        let manager = manager(4);
        let writer = principal("writer", "gen-1");
        let mut open = request("t-1", b"abcdef", 0);
        open.declared_length = 6;
        assert_eq!(
            manager.open(open),
            Err(TransferError::TransferLimitExceeded)
        );

        let mut open = request("t-1", b"abcd", 0);
        open.declared_length = 4;
        manager.open(open).unwrap();
        let id = TransferId::new("t-1").unwrap();
        assert_eq!(
            manager.append_chunk(&id, &writer, Direction::ModuleToRouter, 0, b"abcde"),
            Err(TransferError::ChunkTooLarge)
        );
        manager
            .append_chunk(&id, &writer, Direction::ModuleToRouter, 0, b"abc")
            .unwrap();
        assert_eq!(
            manager.finish(
                &id,
                &writer,
                Direction::ModuleToRouter,
                3,
                &DigestSpec::sha256(b"abc"),
                1
            ),
            Err(TransferError::LengthMismatch)
        );
        assert_eq!(
            manager.append_chunk(&id, &writer, Direction::ModuleToRouter, 1, b"xy"),
            Err(TransferError::DeclaredLengthExceeded)
        );
        manager
            .append_chunk(&id, &writer, Direction::ModuleToRouter, 1, b"d")
            .unwrap();
        let bad_digest = DigestSpec::sha256(b"xxxx");
        assert_eq!(
            manager.finish(&id, &writer, Direction::ModuleToRouter, 4, &bad_digest, 1),
            Err(TransferError::DigestMismatch)
        );
        assert_eq!(manager.stored_bytes(), 4);

        let mut other = request("t-2", b"a", 0);
        other.declared_length = 1;
        manager.open(other).unwrap();
        assert_eq!(
            manager.append_chunk(
                &TransferId::new("t-2").unwrap(),
                &writer,
                Direction::ModuleToRouter,
                0,
                b"a"
            ),
            Err(TransferError::QuotaExceeded)
        );
        assert_eq!(manager.stored_bytes(), 4);
    }

    #[test]
    fn abort_and_expiry_release_accounting_once() {
        let manager = manager(32);
        let open = request("abort", b"abc", 0);
        let writer = open.writer.clone();
        manager.open(open).unwrap();
        let abort_id = TransferId::new("abort").unwrap();
        manager
            .append_chunk(&abort_id, &writer, Direction::ModuleToRouter, 0, b"ab")
            .unwrap();
        manager
            .abort(&abort_id, &writer, Direction::ModuleToRouter)
            .unwrap();
        assert_eq!(manager.stored_bytes(), 0);
        assert_eq!(
            manager.append_chunk(&abort_id, &writer, Direction::ModuleToRouter, 1, b"c"),
            Err(TransferError::Aborted)
        );

        let open = request("incomplete", b"abc", 0);
        let writer = open.writer.clone();
        manager.open(open).unwrap();
        manager
            .append_chunk(
                &TransferId::new("incomplete").unwrap(),
                &writer,
                Direction::ModuleToRouter,
                0,
                b"ab",
            )
            .unwrap();
        let report = manager.sweep(10);
        assert_eq!(report.expired_incomplete, 1);
        assert_eq!(report.released_bytes, 2);
        assert_eq!(manager.stored_bytes(), 0);
        assert_eq!(manager.sweep(11).released_bytes, 0);
        assert_eq!(
            manager.state(&TransferId::new("incomplete").unwrap()),
            Ok(TransferState::Expired)
        );
    }

    #[test]
    fn finished_lease_expiry_and_unknown_id_are_typed() {
        let manager = manager(32);
        assert_eq!(
            manager.state(&TransferId::new("missing").unwrap()),
            Err(TransferError::UnknownTransfer)
        );
        let data = b"x";
        let open = request("lease", data, 0);
        let writer = open.writer.clone();
        let reader = open.reader.clone();
        manager.open(open).unwrap();
        let id = TransferId::new("lease").unwrap();
        manager
            .append_chunk(&id, &writer, Direction::ModuleToRouter, 0, data)
            .unwrap();
        manager
            .finish(
                &id,
                &writer,
                Direction::ModuleToRouter,
                1,
                &DigestSpec::sha256(data),
                1,
            )
            .unwrap();
        assert_eq!(
            manager.read_completed(&id, &reader, 21),
            Err(TransferError::UnknownTransfer)
        );
        assert_eq!(manager.stored_bytes(), 0);
        assert_eq!(manager.sweep(30).released_bytes, 0);
    }
}
