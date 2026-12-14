use std::sync::Barrier;
use std::thread;

use router_core::{
    ConnectionNonce, GenerationId, InvocationId, ModuleId, RouterInstanceId, RuntimeId, TransferId,
};
use router_transfer::admission::{
    Grant, OpenMetadata, ReadyScope, TransferAdmission, TransferScope, Usage,
};
use router_transfer::{DigestSpec, Principal, TransferConfig, TransferError, TransferState};

fn admission(active: usize, total: usize) -> TransferAdmission {
    TransferAdmission::new(
        &RouterInstanceId::new("router-epoch").unwrap(),
        TransferConfig {
            max_chunk_bytes: 4,
            max_transfer_bytes: 8,
            global_quota_bytes: 8,
            incomplete_ttl_ms: 10,
            completed_lease_ms: 5,
            max_transfer_records: total,
            max_chunks_per_transfer: 2,
        },
        active,
    )
    .unwrap()
}

fn scope() -> TransferScope {
    TransferScope {
        ready: ReadyScope {
            peer: Principal::new(
                ModuleId::new("module").unwrap(),
                GenerationId::new("generation").unwrap(),
            ),
            connection_nonce: ConnectionNonce::new("connection").unwrap(),
        },
        runtime_id: RuntimeId::new("runtime").unwrap(),
        invocation_id: InvocationId::new("invocation").unwrap(),
        owner: RouterInstanceId::new("python-host").unwrap(),
    }
}

fn metadata(bytes: &[u8]) -> OpenMetadata {
    OpenMetadata {
        declared_length: bytes.len() as u64,
        declared_digest: DigestSpec::sha256(bytes),
        media_type: "application/octet-stream".to_owned(),
        chunk_limit: 4,
    }
}

fn complete(admission: &TransferAdmission, grant: &Grant, scope: &TransferScope, now_ms: u64) {
    admission
        .open(&grant.id, scope, metadata(b"bytes"), now_ms)
        .unwrap();
    admission
        .append_chunk(&grant.id, scope, 0, b"byte", now_ms)
        .unwrap();
    admission
        .append_chunk(&grant.id, scope, 1, b"s", now_ms)
        .unwrap();
    assert_eq!(
        admission
            .finish(&grant.id, scope, 5, &DigestSpec::sha256(b"bytes"), now_ms)
            .unwrap()
            .state,
        TransferState::Finished,
    );
}

#[test]
fn reserves_bytes_active_slots_and_total_slots_before_open() {
    let admission = admission(1, 2);
    let scope = scope();
    let first = admission.reserve(&scope, 8, 0).unwrap();
    assert_eq!(first.max_bytes, 8);
    assert_eq!(first.expires_at_ms, 10);
    assert_eq!(
        admission.reserve(&scope, 0, 0),
        Err(TransferError::QuotaExceeded)
    );
    complete(&admission, &first, &scope, 1);
    assert_eq!(
        admission.usage(),
        Usage {
            active_records: 0,
            retained_records: 1,
            charged_bytes: 5
        }
    );
    assert_eq!(
        admission.reserve(&scope, 4, 1),
        Err(TransferError::QuotaExceeded)
    );
    let second = admission.reserve(&scope, 3, 1).unwrap();
    assert_eq!(admission.usage().charged_bytes, 8);
    admission.abort(&second.id, &scope, 1).unwrap();
    assert_eq!(
        admission.abort(&second.id, &scope, 1),
        Err(TransferError::UnknownTransfer)
    );
    assert_eq!(admission.usage().charged_bytes, 5);

    // Empty completed results still occupy record slots.
    let empty = admission.reserve(&scope, 0, 2).unwrap();
    admission.open(&empty.id, &scope, metadata(b""), 2).unwrap();
    admission
        .finish(&empty.id, &scope, 0, &DigestSpec::sha256(b""), 2)
        .unwrap();
    assert_eq!(
        admission.reserve(&scope, 0, 5),
        Err(TransferError::QuotaExceeded)
    );
    let replacement = admission.reserve(&scope, 8, 7).unwrap();
    assert_ne!(first.id, replacement.id);
    assert_ne!(empty.id, replacement.id);
    assert_eq!(
        admission.usage(),
        Usage {
            active_records: 1,
            retained_records: 0,
            charged_bytes: 8
        }
    );
}

#[test]
fn open_is_atomic_and_exact_scope_is_required_for_write_and_read() {
    let admission = admission(2, 4);
    let scope = scope();
    let grant = admission.reserve(&scope, 5, 0).unwrap();
    let mut other_scopes = [
        scope.clone(),
        scope.clone(),
        scope.clone(),
        scope.clone(),
        scope.clone(),
        scope.clone(),
    ];
    other_scopes[0].ready.peer.module_id = ModuleId::new("other-module").unwrap();
    other_scopes[1].ready.peer.generation_id = GenerationId::new("new-generation").unwrap();
    other_scopes[2].ready.connection_nonce = ConnectionNonce::new("new-connection").unwrap();
    other_scopes[3].runtime_id = RuntimeId::new("other-runtime").unwrap();
    other_scopes[4].invocation_id = InvocationId::new("other-invocation").unwrap();
    other_scopes[5].owner = RouterInstanceId::new("other-owner").unwrap();
    for other in &other_scopes {
        assert_eq!(
            admission.open(&grant.id, other, metadata(b"bytes"), 0),
            Err(TransferError::WrongScope)
        );
    }
    let barrier = Barrier::new(2);
    let attempt = || {
        barrier.wait();
        admission.open(&grant.id, &scope, metadata(b"bytes"), 1)
    };
    thread::scope(|threads| {
        let first = threads.spawn(attempt);
        let second = threads.spawn(attempt);
        let results = [first.join().unwrap(), second.join().unwrap()];
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert!(results.contains(&Err(TransferError::DuplicateId)));
    });
    let mut out = [b'!'; 8];
    assert_eq!(
        admission.read_into(&grant.id, &scope, 0, &mut out, 1),
        Err(TransferError::NotFinished)
    );
    for other in &other_scopes {
        assert_eq!(
            admission.append_chunk(&grant.id, other, 0, b"byte", 1),
            Err(TransferError::WrongScope)
        );
        assert_eq!(
            admission.finish(&grant.id, other, 5, &DigestSpec::sha256(b"bytes"), 1),
            Err(TransferError::WrongScope)
        );
        assert_eq!(
            admission.abort(&grant.id, other, 1),
            Err(TransferError::WrongScope)
        );
    }
    admission
        .append_chunk(&grant.id, &scope, 0, b"byte", 1)
        .unwrap();
    admission
        .append_chunk(&grant.id, &scope, 1, b"s", 1)
        .unwrap();
    admission
        .finish(&grant.id, &scope, 5, &DigestSpec::sha256(b"bytes"), 1)
        .unwrap();
    for other in &other_scopes {
        assert_eq!(
            admission.read_into(&grant.id, other, 0, &mut out, 1),
            Err(TransferError::WrongScope)
        );
    }
    let path = TransferId::new("file:///untrusted-path").unwrap();
    assert_eq!(
        admission.read_into(&path, &scope, 0, &mut out, 1),
        Err(TransferError::UnknownTransfer)
    );
    assert_eq!(&out, b"!!!!!!!!");
    assert_eq!(
        admission.read_into(&grant.id, &scope, 0, &mut out, 5),
        Ok(4)
    );
    assert_eq!(&out, b"byte!!!!");
    assert_eq!(
        admission.read_into(&grant.id, &scope, 4, &mut out[..1], 5),
        Ok(1)
    );
    assert_eq!(out[0], b's');
    assert_eq!(
        admission.read_into(&grant.id, &scope, 5, &mut out, 5),
        Ok(0)
    );
    assert_eq!(
        admission.read_into(&grant.id, &scope, 6, &mut out, 5),
        Err(TransferError::InvalidOffset)
    );
    assert_eq!(
        admission.read_into(&grant.id, &scope, 0, &mut out, 6),
        Err(TransferError::Expired)
    );
    assert_eq!(admission.usage(), Usage::default());
}

#[test]
fn deadlines_and_terminal_failures_reclaim_pending_and_receiving_records() {
    let admission = admission(3, 3);
    let scope = scope();
    let pending = admission.reserve(&scope, 1, 0).unwrap();
    let writing = admission.reserve(&scope, 3, 0).unwrap();
    let finishing = admission.reserve(&scope, 1, 0).unwrap();
    assert_eq!(
        admission
            .open(&writing.id, &scope, metadata(b"abc"), 9)
            .unwrap()
            .expires_at_ms,
        Some(10)
    );
    admission
        .append_chunk(&writing.id, &scope, 0, b"a", 9)
        .unwrap();
    admission
        .open(&finishing.id, &scope, metadata(b"x"), 9)
        .unwrap();
    admission
        .append_chunk(&finishing.id, &scope, 0, b"x", 9)
        .unwrap();
    assert_eq!(
        admission.open(&pending.id, &scope, metadata(b"x"), 10),
        Err(TransferError::Expired)
    );
    assert_eq!(
        admission.append_chunk(&writing.id, &scope, 1, b"bc", 10),
        Err(TransferError::Expired)
    );
    assert_eq!(
        admission.finish(&finishing.id, &scope, 1, &DigestSpec::sha256(b"x"), 10),
        Err(TransferError::Expired)
    );
    assert_eq!(admission.usage(), Usage::default());

    let malformed = admission.reserve(&scope, 1, 11).unwrap();
    assert_eq!(
        admission.open(&malformed.id, &scope, metadata(b"too large"), 11),
        Err(TransferError::DeclaredLengthExceeded)
    );
    assert_eq!(
        admission.open(&malformed.id, &scope, metadata(b"x"), 11),
        Err(TransferError::UnknownTransfer)
    );
    let mismatch = admission.reserve(&scope, 8, 11).unwrap();
    admission
        .open(&mismatch.id, &scope, metadata(b"expected"), 11)
        .unwrap();
    admission
        .append_chunk(&mismatch.id, &scope, 0, b"bad ", 11)
        .unwrap();
    admission
        .append_chunk(&mismatch.id, &scope, 1, b"data", 11)
        .unwrap();
    assert_eq!(
        admission.finish(
            &mismatch.id,
            &scope,
            8,
            &DigestSpec::sha256(b"expected"),
            11
        ),
        Err(TransferError::DigestMismatch)
    );
    assert_eq!(
        admission.read_into(&mismatch.id, &scope, 0, &mut [0], 11),
        Err(TransferError::UnknownTransfer)
    );
    assert_eq!(admission.usage(), Usage::default());
    let aborted = admission.reserve(&scope, 8, 12).unwrap();
    admission
        .open(&aborted.id, &scope, metadata(b"ab"), 12)
        .unwrap();
    admission
        .append_chunk(&aborted.id, &scope, 0, b"a", 12)
        .unwrap();
    admission.abort(&aborted.id, &scope, 12).unwrap();
    assert_eq!(admission.usage(), Usage::default());
    admission.reserve(&scope, 8, 12).unwrap();
    assert_eq!(admission.sweep(21), 0);
    assert_eq!(admission.sweep(22), 1);
    assert_eq!(admission.sweep(22), 0);
    assert_eq!(admission.usage(), Usage::default());
}

#[test]
fn lifecycle_revocation_is_scoped_and_removes_completed_and_pending_objects() {
    let admission = admission(4, 5);
    let scope = scope();
    let mut another_connection = scope.clone();
    another_connection.ready.connection_nonce = ConnectionNonce::new("new-connection").unwrap();
    let mut another_owner = another_connection.clone();
    another_owner.owner = RouterInstanceId::new("other-owner").unwrap();
    let done = admission.reserve(&scope, 5, 0).unwrap();
    complete(&admission, &done, &scope, 0);
    let pending = admission.reserve(&scope, 1, 0).unwrap();
    let next = admission.reserve(&another_connection, 1, 0).unwrap();
    let remaining = admission.reserve(&another_owner, 1, 0).unwrap();
    assert_eq!(admission.revoke_ready(&scope.ready), 2);
    assert_eq!(
        admission.read_into(&done.id, &scope, 0, &mut [0], 0),
        Err(TransferError::UnknownTransfer)
    );
    assert_eq!(
        admission.open(&pending.id, &scope, metadata(b"x"), 0),
        Err(TransferError::UnknownTransfer)
    );
    admission
        .open(&next.id, &another_connection, metadata(b"x"), 0)
        .unwrap();
    assert_eq!(admission.close_runtime(&scope.owner, &scope.runtime_id), 1);
    admission
        .open(&remaining.id, &another_owner, metadata(b"x"), 0)
        .unwrap();
    assert_eq!(admission.close_owner(&another_owner.owner), 1);
    assert_eq!(admission.usage(), Usage::default());
}
