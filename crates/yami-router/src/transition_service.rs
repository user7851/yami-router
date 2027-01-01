//! Development-only RouterTransition transport.
//!
//! This adapter intentionally does not replace the v2 service or claim release
//! compatibility.  It provides the first transition end-to-end path while the
//! process cutover and durable policy handoff are completed.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Instant,
};

#[cfg(test)]
use std::sync::OnceLock;

use crate::transition_transfer::{AdmissionQueue, BoundedStaging, TransferLimits};
use prost::Message;
use router_protocol::transition::{
    self as wire, client_frame::Body as In, server_frame::Body as Out,
};
use router_storage::{ProjectionItem, ReadPolicy, ReadResult, Segment, Storage, WriteOp};
#[cfg(test)]
use tokio::sync::Notify;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{sleep, timeout, Duration};
use tokio_stream::wrappers::ReceiverStream;
use tonic::{Request, Response, Status, Streaming};

const MAX_UPLOADS: usize = 16;

#[cfg(test)]
struct ReadBarrier {
    reached: Notify,
    release: Notify,
}

#[cfg(test)]
static READ_BARRIER: OnceLock<ReadBarrier> = OnceLock::new();

#[cfg(test)]
fn read_barrier() -> Option<&'static ReadBarrier> {
    READ_BARRIER.get()
}

#[derive(Clone)]
pub struct TransitionRouter {
    inner: Arc<Mutex<Inner>>,
}

struct Inner {
    credentials: HashMap<String, (Vec<u8>, i32)>,
    controller_id: String,
    storage: Storage,
    db_path: PathBuf,
    registrations: HashMap<String, Registration>,
    peers: HashMap<String, PeerChannel>,
    /// Monotonic generation per participant. A module reconnect must not
    /// invalidate the controller's current generation (or vice versa).
    participant_generations: HashMap<String, u64>,
    generation: u64,
    limits: TransferLimits,
    reads: AdmissionQueue<ReadJob>,
    active_reads: HashSet<(String, u64)>,
    cancelled_reads: HashSet<(String, u64)>,
    terminal_reserved: HashSet<(String, u64)>,
    ordinary_work_paused: bool,
    controller_state: wire::ControllerState,
    pending_checkpoints: HashMap<(String, String), oneshot::Sender<wire::CheckpointResponse>>,
    checkpoints: HashMap<String, (Option<Vec<u8>>, String)>,
    pending_restores: HashMap<(String, String), oneshot::Sender<wire::RestoreAck>>,
    pending_migrations: HashMap<String, PendingMigration>,
}

struct ReadJob {
    request_id: u64,
    peer: Peer,
    selectors: Vec<wire::Path>,
    tx: mpsc::Sender<Result<wire::ServerFrame, Status>>,
}

struct ReadSnapshot {
    bytes: Vec<u8>,
    values: Vec<crate::transition_transfer::SnapshotValue>,
}

fn cancelled(router: &TransitionRouter, peer: &Peer, request_id: u64) -> bool {
    router
        .inner
        .lock()
        .unwrap()
        .cancelled_reads
        .contains(&(peer.id.clone(), request_id))
}

fn clear_cancelled(router: &TransitionRouter, peer: &Peer, request_id: u64) {
    router
        .inner
        .lock()
        .unwrap()
        .cancelled_reads
        .remove(&(peer.id.clone(), request_id));
}

fn next_participant_generation(inner: &mut Inner, participant: &str) -> u64 {
    let generation = inner
        .participant_generations
        .entry(participant.to_owned())
        .or_insert(0);
    *generation += 1;
    *generation
}

fn release_read(router: &TransitionRouter, job: &ReadJob) -> Option<ReadJob> {
    let mut inner = router.inner.lock().unwrap();
    let key = (job.peer.id.clone(), job.request_id);
    inner.active_reads.remove(&key);
    inner.cancelled_reads.remove(&key);
    inner.terminal_reserved.remove(&key);
    let next = inner.reads.finish();
    if let Some(ref next_job) = next {
        inner
            .active_reads
            .insert((next_job.peer.id.clone(), next_job.request_id));
    }
    next
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Registration {
    roots: Vec<Vec<String>>,
    readable: Vec<Vec<String>>,
    subscriptions: Vec<Vec<String>>,
    ready: bool,
    #[serde(default)]
    versions: Vec<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ArchivedBranch {
    path: Vec<String>,
    value: serde_json::Value,
}

fn storage_segments(path: &[String]) -> Vec<Segment> {
    path.iter().cloned().map(Segment::Key).collect()
}

fn archive_module_locked(inner: &mut Inner, module_id: &str) -> Result<(), Status> {
    let registration = inner
        .registrations
        .get(module_id)
        .ok_or_else(|| Status::not_found("module is not registered"))?
        .clone();
    let mut branches = Vec::new();
    let mut deletes = Vec::new();
    for root in &registration.roots {
        let path = storage_segments(root);
        if let ReadResult::Value(value) = inner
            .storage
            .read(&path)
            .map_err(|e| Status::internal(e.to_string()))?
        {
            branches.push(ArchivedBranch {
                path: root.clone(),
                value,
            });
        }
        deletes.push(WriteOp::Delete { path });
    }
    let archive = serde_json::to_string(&branches)
        .map_err(|_| Status::internal("module archive encoding failed"))?;
    let metadata = [
        router_storage::MetadataUpdate {
            key: format!("module.{module_id}.state"),
            value: "removed".into(),
        },
        router_storage::MetadataUpdate {
            key: format!("module.{module_id}.archive"),
            value: archive,
        },
        router_storage::MetadataUpdate {
            key: format!("module.{module_id}.reservations"),
            value: serde_json::to_string(&registration.roots).unwrap_or_else(|_| "[]".into()),
        },
    ];
    inner
        .storage
        .apply_with_metadata(&deletes, &metadata)
        .map_err(|e| Status::internal(e.to_string()))
}

fn restore_module_locked(inner: &mut Inner, module_id: &str) -> Result<bool, Status> {
    let ops = restore_module_ops_locked(inner, module_id)?;
    if ops.is_empty() {
        return Ok(false);
    }
    inner
        .storage
        .apply_with_metadata(
            &ops,
            &[router_storage::MetadataUpdate {
                key: format!("module.{module_id}.state"),
                value: "returned".into(),
            }],
        )
        .map_err(|e| Status::internal(e.to_string()))?;
    Ok(true)
}

#[derive(Clone)]
struct PendingMigration {
    module_id: String,
    module_generation: u64,
    controller_issued: bool,
    proposal: wire::MigrationProposal,
}

/// Validate and prepare a removed module's branch restoration without changing
/// the database.  Registration uses these operations only after all return
/// admission checks have succeeded, and commits them with the metadata changes.
fn restore_module_ops_locked(inner: &Inner, module_id: &str) -> Result<Vec<WriteOp>, Status> {
    let reader = inner
        .storage
        .reader()
        .map_err(|e| Status::internal(e.to_string()))?;
    if reader
        .metadata(&format!("module.{module_id}.state"))
        .map_err(|e| Status::internal(e.to_string()))?
        .as_deref()
        != Some("removed")
    {
        return Ok(Vec::new());
    }
    let encoded = reader
        .metadata(&format!("module.{module_id}.archive"))
        .map_err(|e| Status::internal(e.to_string()))?
        .ok_or_else(|| Status::failed_precondition("module archive is missing"))?;
    let branches: Vec<ArchivedBranch> = serde_json::from_str(&encoded)
        .map_err(|_| Status::internal("module archive is invalid"))?;
    Ok(branches
        .into_iter()
        .map(|branch| WriteOp::Replace {
            path: storage_segments(&branch.path),
            value: branch.value,
        })
        .collect())
}

fn compatible_return(saved: &[String], offered: &wire::VersionSet) -> Option<Vec<String>> {
    if saved.is_empty() {
        // A first declaration advertises compatibility, but only its code
        // version becomes history. Compatibility is an admission predicate,
        // not persisted history.
        return Some(if offered.code_version.is_empty() {
            Vec::new()
        } else {
            vec![offered.code_version.clone()]
        });
    }
    // Old unversioned fixtures predate VersionSet. Keep them recoverable, but
    // never turn an empty offer into version history.
    if offered.code_version.is_empty() && offered.compatible_data_versions.is_empty() {
        return Some(saved.to_vec());
    }
    let compatible = saved
        .iter()
        .filter(|version| offered.compatible_data_versions.contains(version))
        .cloned()
        .collect::<Vec<_>>();
    if compatible.is_empty() && !saved.contains(&offered.code_version) {
        return None;
    }
    let mut accepted = saved.to_vec();
    if !offered.code_version.is_empty() && !accepted.contains(&offered.code_version) {
        accepted.push(offered.code_version.clone());
    }
    Some(accepted)
}
#[derive(Clone)]
struct PeerChannel {
    generation: u64,
    tx: mpsc::Sender<Result<wire::ServerFrame, Status>>,
}

impl TransitionRouter {
    /// Development bootstrap. The controller credential is never logged.
    pub fn development(controller: impl Into<Vec<u8>>) -> Self {
        let path = std::env::temp_dir().join(format!("yami-transition-{}.db", std::process::id()));
        Self::development_at(path, controller)
    }

    /// Public local development entry point. Credentials are trusted launch data;
    /// they are never accepted from Register and are bound to the handshake.
    pub fn development_at(path: impl AsRef<Path>, controller: impl Into<Vec<u8>>) -> Self {
        Self::try_development_at(path, "controller", controller).expect("transition SQLite")
    }

    pub fn try_development_at(
        path: impl AsRef<Path>,
        controller_id: impl Into<String>,
        controller: impl Into<Vec<u8>>,
    ) -> Result<Self, String> {
        let path = path.as_ref();
        let storage = if path.exists() {
            Storage::open(path).map_err(|e| format!("open transition SQLite: {e}"))?
        } else {
            Storage::create(path).map_err(|e| format!("create transition SQLite: {e}"))?
        };
        let controller_id = controller_id.into();
        let mut credentials = HashMap::new();
        credentials.insert(
            controller_id.clone(),
            (controller.into(), wire::ParticipantRole::Controller as i32),
        );
        Ok(Self {
            inner: Arc::new(Mutex::new(Inner {
                credentials,
                controller_id,
                storage,
                db_path: path.to_path_buf(),
                registrations: HashMap::new(),
                peers: HashMap::new(),
                participant_generations: HashMap::new(),
                generation: 0,
                limits: TransferLimits::default(),
                reads: AdmissionQueue::new(TransferLimits::default()),
                active_reads: HashSet::new(),
                cancelled_reads: HashSet::new(),
                terminal_reserved: HashSet::new(),
                ordinary_work_paused: false,
                controller_state: wire::ControllerState::ControllerRunning,
                pending_checkpoints: HashMap::new(),
                checkpoints: HashMap::new(),
                pending_restores: HashMap::new(),
                pending_migrations: HashMap::new(),
            })),
        })
    }

    pub fn with_limits(self, limits: TransferLimits) -> Self {
        let mut inner = self.inner.lock().unwrap();
        inner.limits = limits;
        inner.reads = AdmissionQueue::new(limits);
        drop(inner);
        self
    }

    /// Add a module credential from trusted bootstrap data before accepting connections.
    pub fn with_module_credential(
        self,
        id: impl Into<String>,
        credential: impl Into<Vec<u8>>,
    ) -> Self {
        self.inner.lock().unwrap().credentials.insert(
            id.into(),
            (credential.into(), wire::ParticipantRole::Module as i32),
        );
        self
    }

    /// Shared lifecycle admission seam. New ordinary reads and publishes are
    /// rejected while paused; already admitted transfers may finish.
    pub fn set_ordinary_work_paused(&self, paused: bool) {
        self.inner.lock().unwrap().ordinary_work_paused = paused;
    }

    pub fn ordinary_work_paused(&self) -> bool {
        self.inner.lock().unwrap().ordinary_work_paused
    }

    /// Archive the stopped session into a new file.  Verification happens
    /// before the archive catalog marker is written; existing targets and the
    /// source are preserved by `Storage::copy_verified`.
    pub fn archive_verified(&self, destination: impl AsRef<Path>) -> Result<(), String> {
        let generation = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| "router lock poisoned")?;
            // Keep the direct API usable for embedded callers that have not
            // opened a controller stream, while preferring the participant
            // generation once a live controller exists.
            inner
                .peers
                .get(&inner.controller_id)
                .map(|peer| peer.generation)
                .unwrap_or(inner.generation)
        };
        self.archive_verified_for(destination, generation, "1")
    }

    /// Controller-facing archive operation.  The caller must present the
    /// current connection generation and the storage format it reviewed.  A
    /// stale controller or format is rejected before any destination file is
    /// created.  This is a verified copy, not a power-loss atomicity claim.
    pub fn archive_verified_for(
        &self,
        destination: impl AsRef<Path>,
        connection_generation: u64,
        expected_format_version: &str,
    ) -> Result<(), String> {
        let mut inner = self.inner.lock().map_err(|_| "router lock poisoned")?;
        if inner.controller_state != wire::ControllerState::ControllerStopped {
            return Err("archive requires a stopped session".into());
        }
        let current_controller_generation = inner
            .peers
            .get(&inner.controller_id)
            .map(|peer| peer.generation)
            // Direct callers have no authenticated stream.  Retain the
            // existing direct-API generation contract for that case.
            .unwrap_or(inner.generation);
        if connection_generation == 0 || connection_generation != current_controller_generation {
            return Err("archive rejected: stale controller generation".into());
        }
        if expected_format_version != "1" {
            return Err("archive rejected: incompatible storage format".into());
        }
        let destination = destination.as_ref();
        inner
            .storage
            .copy_verified(destination)
            .map_err(|e| e.to_string())?;
        let result = router_storage::Storage::open(destination)
            .map_err(|e| e.to_string())?
            .apply_with_metadata(
                &[],
                &[
                    router_storage::MetadataUpdate {
                        key: "transition.archive_state".into(),
                        value: "archived".into(),
                    },
                    router_storage::MetadataUpdate {
                        key: "transition.storage_format".into(),
                        value: "1".into(),
                    },
                ],
            )
            .map_err(|e| e.to_string());
        // Windows cannot remove the temporary candidate directory while this
        // verification connection is still alive.  Release it before the
        // controller acknowledgement lets the caller clean up or reopen the
        // copied database.
        result
    }

    /// Restore an archive only after format and catalog compatibility checks.
    /// The archive remains untouched and the destination must not exist.
    pub fn restore_verified(
        &self,
        source: impl AsRef<Path>,
        destination: impl AsRef<Path>,
    ) -> Result<(), String> {
        let generation = self
            .inner
            .lock()
            .map_err(|_| "router lock poisoned")?
            .generation;
        self.restore_verified_for(source, destination, generation, "1")
    }

    /// Restore a verified archive while stopped.  The archive is opened and
    /// checked before the destination is created; neither source nor existing
    /// destination is modified on failure.
    pub fn restore_verified_for(
        &self,
        source: impl AsRef<Path>,
        destination: impl AsRef<Path>,
        connection_generation: u64,
        expected_format_version: &str,
    ) -> Result<(), String> {
        let state = self.inner.lock().map_err(|_| "router lock poisoned")?;
        if state.controller_state != wire::ControllerState::ControllerStopped {
            return Err("restore requires a stopped session".into());
        }
        if connection_generation == 0 || connection_generation != state.generation {
            return Err("restore rejected: stale controller generation".into());
        }
        if expected_format_version != "1" {
            return Err("restore rejected: incompatible storage format".into());
        }
        drop(state);
        let source = source.as_ref();
        let reader = router_storage::Storage::open(source)
            .map_err(|e| format!("restore source refused: {e}"))?
            .reader()
            .map_err(|e| e.to_string())?;
        if reader
            .metadata("transition.storage_format")
            .map_err(|e| e.to_string())?
            .as_deref()
            != Some("1")
        {
            return Err("restore source has incompatible storage format".into());
        }
        router_storage::Storage::restore_verified(source, destination).map_err(|e| e.to_string())
    }

    /// Construct from the protected development bootstrap. Unlike the test
    /// convenience constructor this never selects a process-temporary DB.
    pub fn development_at_with_modules(
        path: impl AsRef<Path>,
        controller: impl Into<Vec<u8>>,
        modules: impl IntoIterator<Item = (String, Vec<u8>)>,
    ) -> Self {
        let router = Self::development_at(path, controller);
        for (id, credential) in modules {
            router.clone().with_module_credential(id, credential);
        }
        router
    }

    pub fn try_development_at_with_modules(
        path: impl AsRef<Path>,
        controller_id: impl Into<String>,
        controller: impl Into<Vec<u8>>,
        modules: impl IntoIterator<Item = (String, Vec<u8>)>,
        limits: TransferLimits,
    ) -> Result<Self, String> {
        let router = Self::try_development_at(path, controller_id, controller)?.with_limits(limits);
        for (id, credential) in modules {
            router.clone().with_module_credential(id, credential);
        }
        Ok(router)
    }

    pub fn service(self) -> wire::router_transition_server::RouterTransitionServer<Self> {
        let frame = self.inner.lock().unwrap().limits.max_frame_bytes;
        wire::router_transition_server::RouterTransitionServer::new(self)
            .max_decoding_message_size(frame)
            .max_encoding_message_size(frame)
    }
}

#[derive(Clone)]
struct Peer {
    id: String,
    role: i32,
    generation: u64,
}

struct Upload {
    expected: u64,
    next: u64,
    staging: BoundedStaging,
}

fn apply_write_envelope(
    inner: &mut Inner,
    peer: &Peer,
    envelope: wire::WriteEnvelope,
) -> Result<(wire::OperationTerminal, Vec<wire::TerminalFailure>), Status> {
    let mut failures = Vec::new();
    let mut ops = Vec::new();
    if !inner.terminal_reserved.is_empty() {
        failures.push(wire::TerminalFailure {
            status: wire::StatusCode::Conflict as i32,
            edit_index: 0,
            detail: "read terminal reservation in progress".into(),
        });
    }
    for edit in envelope.edits {
        let edit_path = edit
            .path
            .as_ref()
            .ok_or_else(|| Status::invalid_argument("missing edit path"))?;
        let p = path(edit_path)?;
        if peer.role != wire::ParticipantRole::Controller as i32
            && p.first().is_some_and(|key| key == "router")
        {
            failures.push(wire::TerminalFailure {
                status: wire::StatusCode::PermissionDenied as i32,
                edit_index: edit.edit_index,
                detail: "router-owned path is reserved".into(),
            });
            continue;
        }
        if peer.role != wire::ParticipantRole::Controller as i32 {
            let owned = inner
                .registrations
                .get(&peer.id)
                .is_some_and(|r| under(&p, &r.roots));
            if !owned {
                failures.push(wire::TerminalFailure {
                    status: wire::StatusCode::PermissionDenied as i32,
                    edit_index: edit.edit_index,
                    detail: "write outside ownership".into(),
                });
                continue;
            }
        }
        let value = match serde_json::from_slice(&edit.json) {
            Ok(value) => value,
            Err(_) => {
                failures.push(wire::TerminalFailure {
                    status: wire::StatusCode::InvalidArgument as i32,
                    edit_index: edit.edit_index,
                    detail: "invalid JSON".into(),
                });
                continue;
            }
        };
        ops.push(match edit.kind {
            x if x == wire::WriteKind::Delete as i32 => WriteOp::Delete {
                path: storage_path(edit_path)?,
            },
            x if x == wire::WriteKind::Merge as i32 => WriteOp::Merge {
                path: storage_path(edit_path)?,
                value,
            },
            _ => WriteOp::Replace {
                path: storage_path(edit_path)?,
                value,
            },
        });
    }
    let terminal = if failures.is_empty() {
        if let Err(error) = inner.storage.apply(&ops) {
            failures.push(wire::TerminalFailure {
                status: wire::StatusCode::ValidationFailed as i32,
                edit_index: 0,
                detail: error.to_string(),
            });
        }
        if failures.is_empty() {
            wire::OperationTerminal {
                kind: wire::TerminalKind::Succeeded as i32,
                status: wire::StatusCode::Ok as i32,
                attempt: 0,
                detail: String::new(),
                rejected_edits: vec![],
            }
        } else {
            status(wire::StatusCode::ValidationFailed, "atomic write rejected")
        }
    } else {
        status(wire::StatusCode::ValidationFailed, "atomic write rejected")
    };
    Ok((terminal, failures))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StopDisposition {
    StartDraining,
    AlreadyDraining,
    AlreadyStopped,
}

fn begin_stop(inner: &mut Inner) -> StopDisposition {
    match inner.controller_state {
        wire::ControllerState::ControllerStopped => StopDisposition::AlreadyStopped,
        wire::ControllerState::ControllerPausing => StopDisposition::AlreadyDraining,
        _ => {
            inner.ordinary_work_paused = true;
            inner.controller_state = wire::ControllerState::ControllerPausing;
            StopDisposition::StartDraining
        }
    }
}

fn resume_if_stopped(inner: &mut Inner) -> Result<(), &'static str> {
    match inner.controller_state {
        wire::ControllerState::ControllerStopped => {
            inner.ordinary_work_paused = false;
            inner.controller_state = wire::ControllerState::ControllerRunning;
            Ok(())
        }
        wire::ControllerState::ControllerRunning => Ok(()),
        wire::ControllerState::ControllerPausing => Err("stop is still draining admitted reads"),
        _ => Err("router is not stopped"),
    }
}

fn status(code: wire::StatusCode, detail: impl Into<String>) -> wire::OperationTerminal {
    wire::OperationTerminal {
        kind: wire::TerminalKind::Failed as i32,
        status: code as i32,
        attempt: 0,
        detail: detail.into(),
        rejected_edits: vec![],
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::{
        begin_stop, next_participant_generation, resume_if_stopped, StopDisposition,
        TransitionRouter,
    };
    use router_protocol::transition::ControllerState;
    use router_storage::{ReadResult, Segment, WriteOp};

    #[test]
    fn stop_is_pausing_then_stopped_and_idempotent_while_draining() {
        let path = std::env::temp_dir().join(format!(
            "yami-transition-lifecycle-{}-1.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let router = TransitionRouter::development_at(path.clone(), vec![1]);
        let mut inner = router.inner.lock().unwrap();
        assert_eq!(begin_stop(&mut inner), StopDisposition::StartDraining);
        assert!(inner.ordinary_work_paused);
        assert_eq!(inner.controller_state, ControllerState::ControllerPausing);
        assert_eq!(begin_stop(&mut inner), StopDisposition::AlreadyDraining);
        inner.controller_state = ControllerState::ControllerStopped;
        assert_eq!(begin_stop(&mut inner), StopDisposition::AlreadyStopped);
        drop(inner);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn resume_only_reopens_stopped_router() {
        let path = std::env::temp_dir().join(format!(
            "yami-transition-lifecycle-{}-2.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let router = TransitionRouter::development_at(path.clone(), vec![2]);
        let mut inner = router.inner.lock().unwrap();
        inner.controller_state = ControllerState::ControllerPausing;
        inner.ordinary_work_paused = true;
        assert!(resume_if_stopped(&mut inner).is_err());
        inner.controller_state = ControllerState::ControllerStopped;
        assert!(resume_if_stopped(&mut inner).is_ok());
        assert!(!inner.ordinary_work_paused);
        assert_eq!(inner.controller_state, ControllerState::ControllerRunning);
        drop(inner);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn compatible_return_intersects_saved_versions_and_appends_new_version() {
        let offered = router_protocol::transition::VersionSet {
            code_version: "0.0.3".into(),
            compatible_data_versions: vec!["0.0.2".into()],
            migratable_data_versions: vec![],
        };
        assert_eq!(
            super::compatible_return(&["0.0.1".into(), "0.0.2".into()], &offered),
            Some(vec!["0.0.1".into(), "0.0.2".into(), "0.0.3".into()])
        );
        assert_eq!(super::compatible_return(&["0.0.1".into()], &offered), None);
    }

    #[test]
    fn participant_generations_are_independent_and_monotonic() {
        let path = std::env::temp_dir().join(format!(
            "yami-transition-generation-{}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let router = TransitionRouter::development_at(path.clone(), vec![1]);
        let mut inner = router.inner.lock().unwrap();
        assert_eq!(next_participant_generation(&mut inner, "controller"), 1);
        assert_eq!(next_participant_generation(&mut inner, "module-a"), 1);
        assert_eq!(next_participant_generation(&mut inner, "controller"), 2);
        assert_eq!(next_participant_generation(&mut inner, "module-a"), 2);
        assert_eq!(inner.participant_generations.len(), 2);
        drop(inner);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn archive_requires_stopped_and_restore_keeps_verified_source() {
        let dir =
            std::env::temp_dir().join(format!("yami-transition-archive-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let source = dir.join("session.db");
        let archive = dir.join("archive.db");
        let restored = dir.join("restored.db");
        let router = TransitionRouter::development_at(&source, vec![3]);
        router
            .inner
            .lock()
            .unwrap()
            .storage
            .apply(&[WriteOp::Replace {
                path: vec![Segment::Key("value".into())],
                value: serde_json::json!(7),
            }])
            .unwrap();
        assert!(router.archive_verified(&archive).is_err());
        router.inner.lock().unwrap().controller_state = ControllerState::ControllerStopped;
        router.inner.lock().unwrap().generation = 1;
        router.archive_verified_for(&archive, 1, "1").unwrap();
        router
            .restore_verified_for(&archive, &restored, 1, "1")
            .unwrap();
        assert!(archive.exists());
        assert_eq!(
            router_storage::Storage::open(&restored)
                .unwrap()
                .read(&[Segment::Key("value".into())])
                .unwrap(),
            ReadResult::Value(serde_json::json!(7))
        );
        drop(router);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn archive_and_restore_reject_stale_generation_and_format_without_destination() {
        let dir = std::env::temp_dir().join(format!(
            "yami-transition-archive-check-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let source = dir.join("session.db");
        let archive = dir.join("archive.db");
        let restored = dir.join("restored.db");
        let router = TransitionRouter::development_at(&source, vec![4]);
        {
            let mut inner = router.inner.lock().unwrap();
            inner.generation = 9;
            inner.controller_state = ControllerState::ControllerStopped;
        }
        assert!(router.archive_verified_for(&archive, 8, "1").is_err());
        assert!(!archive.exists());
        assert!(router.archive_verified_for(&archive, 9, "2").is_err());
        assert!(!archive.exists());
        assert!(router
                .restore_verified_for(&source, &restored, 8, "1")
            .is_err());
        assert!(!restored.exists());
        assert!(router
                .restore_verified_for(&source, &restored, 9, "2")
            .is_err());
        assert!(!restored.exists());
        drop(router);
        let _ = std::fs::remove_dir_all(dir);
    }
}

fn path(p: &wire::Path) -> Result<Vec<String>, Status> {
    p.steps
        .iter()
        .map(|s| match wire::PathKind::try_from(s.kind).ok() {
            Some(wire::PathKind::Key) if !s.key.is_empty() => Ok(s.key.clone()),
            Some(wire::PathKind::ArrayIndex) => Ok(s.index.to_string()),
            _ => Err(Status::invalid_argument("invalid transition path")),
        })
        .collect()
}

fn storage_path(p: &wire::Path) -> Result<Vec<Segment>, Status> {
    p.steps
        .iter()
        .map(|s| match wire::PathKind::try_from(s.kind).ok() {
            Some(wire::PathKind::Key) if !s.key.is_empty() => Ok(Segment::Key(s.key.clone())),
            Some(wire::PathKind::ArrayIndex) => Ok(Segment::Index(s.index)),
            Some(wire::PathKind::AnyKey) if s.key.is_empty() && s.index == 0 => Ok(Segment::AnyKey),
            _ => Err(Status::invalid_argument("invalid transition path")),
        })
        .collect()
}

// Read results are compared after the database lock is released. Do not use
// `path` here: exact-operation paths reject AnyKey, while read selectors may
// contain it. Tags keep a literal "*" key and an array index distinct from the
// wildcard marker during freshness checks.
fn snapshot_identity(path: &[Segment]) -> Vec<String> {
    path.iter()
        .map(|segment| match segment {
            Segment::Key(key) => format!("k:{}:{}", key.len(), key),
            Segment::Index(index) => format!("i:{index}"),
            Segment::AnyKey => "a".into(),
        })
        .collect()
}

fn wire_key_path(path: &[String]) -> wire::Path {
    wire::Path {
        steps: path
            .iter()
            .map(|key| wire::PathStep {
                kind: wire::PathKind::Key as i32,
                key: key.clone(),
                index: 0,
            })
            .collect(),
    }
}

fn router_input_locked(
    inner: &Inner,
    registration: &Registration,
) -> Result<Vec<wire::InitialValue>, Status> {
    registration
        .roots
        .iter()
        .map(|root| {
            let path = storage_segments(root);
            let json = match inner
                .storage
                .read(&path)
                .map_err(|e| Status::internal(e.to_string()))?
            {
                router_storage::ReadResult::Value(value) => {
                    serde_json::to_vec(&value).map_err(|e| Status::internal(e.to_string()))?
                }
                router_storage::ReadResult::Missing => b"null".to_vec(),
                _ => {
                    return Err(Status::failed_precondition(
                        "ownership root is not a concrete value",
                    ))
                }
            };
            Ok(wire::InitialValue {
                path: Some(wire_key_path(root)),
                json,
            })
        })
        .collect()
}

fn candidate_snapshot_status(error: &Status) -> wire::StatusCode {
    if error.code() == tonic::Code::FailedPrecondition {
        wire::StatusCode::NotReady
    } else {
        wire::StatusCode::StorageError
    }
}

fn under(path: &[String], roots: &[Vec<String>]) -> bool {
    roots
        .iter()
        .any(|root| path.len() >= root.len() && path.starts_with(root))
}

fn registration(reg: &wire::Register) -> Result<Registration, Status> {
    let own = reg
        .ownership
        .as_ref()
        .ok_or_else(|| Status::invalid_argument("missing ownership"))?;
    Ok(Registration {
        roots: own.roots.iter().map(path).collect::<Result<_, _>>()?,
        readable: own.readable.iter().map(path).collect::<Result<_, _>>()?,
        subscriptions: own
            .subscriptions
            .iter()
            .map(path)
            .collect::<Result<_, _>>()?,
        ready: false,
        versions: reg
            .versions
            .as_ref()
            .map(|versions| {
                if versions.code_version.is_empty() {
                    Vec::new()
                } else {
                    vec![versions.code_version.clone()]
                }
            })
            .unwrap_or_default(),
    })
}

struct ModulePolicy {
    readable: Vec<Vec<String>>,
}
impl ReadPolicy for ModulePolicy {
    fn allow(&self, path: &[Segment]) -> Result<(), String> {
        let concrete: Vec<String> = path
            .iter()
            .map(|s| match s {
                Segment::Key(k) => k.clone(),
                Segment::Index(i) => i.to_string(),
                Segment::AnyKey => "*".into(),
            })
            .collect();
        if self
            .readable
            .iter()
            .any(|r| concrete.len() >= r.len() && concrete.starts_with(r))
        {
            Ok(())
        } else {
            Err("read declaration denies path".into())
        }
    }
}

#[tonic::async_trait]
impl wire::router_transition_server::RouterTransition for TransitionRouter {
    type ConnectStream = ReceiverStream<Result<wire::ServerFrame, Status>>;

    async fn connect(
        &self,
        request: Request<Streaming<wire::ClientFrame>>,
    ) -> Result<Response<Self::ConnectStream>, Status> {
        let mut input = request.into_inner();
        let (tx, rx) = mpsc::channel(64);
        let router = self.clone();
        tokio::spawn(async move {
            let _ = run_connection(router, &mut input, tx).await;
        });
        Ok(Response::new(ReceiverStream::new(rx)))
    }
}

async fn run_connection(
    router: TransitionRouter,
    input: &mut Streaming<wire::ClientFrame>,
    tx: mpsc::Sender<Result<wire::ServerFrame, Status>>,
) -> Result<(), Status> {
    let Some(first) = input.message().await? else {
        return Ok(());
    };
    let (id, hello) = match first.body {
        Some(In::Handshake(h)) => (first.request_id, h),
        _ => return Err(Status::unauthenticated("handshake required")),
    };
    let peer = {
        let mut inner = router.inner.lock().unwrap();
        let Some((credential, role)) = inner.credentials.get(&hello.participant_id) else {
            return Err(Status::unauthenticated("invalid credentials"));
        };
        if credential != &hello.credential || *role != hello.role {
            return Err(Status::unauthenticated("invalid credentials or role"));
        }
        inner.generation += 1;
        let generation = next_participant_generation(&mut inner, &hello.participant_id);
        Peer {
            id: hello.participant_id,
            role: hello.role,
            generation,
        }
    };
    send(
        &tx,
        id,
        Out::Handshake(wire::HandshakeAck {
            connection_generation: peer.generation,
            status: wire::StatusCode::Ok as i32,
            detail: String::new(),
        }),
    )
    .await?;
    {
        let mut inner = router.inner.lock().unwrap();
        inner.peers.insert(
            peer.id.clone(),
            PeerChannel {
                generation: peer.generation,
                tx: tx.clone(),
            },
        );
    }
    let mut uploads: HashMap<u64, Upload> = HashMap::new();
    while let Some(frame) = input.message().await? {
        let request_id = frame.request_id;
        match frame.body {
            Some(In::Register(reg)) => {
                if peer.role != wire::ParticipantRole::Module as i32 {
                    send(
                        &tx,
                        request_id,
                        Out::Registration(wire::RegistrationResult {
                            status: wire::StatusCode::PermissionDenied as i32,
                            state: 0,
                            detail: "module role required".into(),
                            archived_json: vec![],
                            data_versions: vec![],
                        }),
                    )
                    .await?;
                    continue;
                }
                if reg.module_id != peer.id {
                    send(
                        &tx,
                        request_id,
                        Out::Registration(wire::RegistrationResult {
                            status: wire::StatusCode::PermissionDenied as i32,
                            state: 0,
                            detail: "module identity is fixed by handshake".into(),
                            archived_json: vec![],
                            data_versions: vec![],
                        }),
                    )
                    .await?;
                    continue;
                }
                let offered_declaration = registration(&reg)?;
                let mut declaration = offered_declaration;
                let mut return_denied = false;
                {
                    let mut inner = router.inner.lock().unwrap();
                    let reader = inner
                        .storage
                        .reader()
                        .map_err(|e| Status::internal(e.to_string()))?;
                    let removed = reader
                        .metadata(&format!("module.{}.state", peer.id))
                        .map_err(|e| Status::internal(e.to_string()))?
                        .as_deref()
                        == Some("removed");
                    if removed {
                        let allowed = reader
                            .metadata(&format!("module.{}.return_allowed", peer.id))
                            .map_err(|e| Status::internal(e.to_string()))?
                            .as_deref()
                            == Some("true");
                        if !allowed {
                            return_denied = true;
                        }
                    }
                    // A denied return is a pure rejection. In particular, do
                    // not install the transient declaration in the in-memory
                    // catalog or consume controller admission.
                    if return_denied {
                        // The response is sent below after releasing the lock.
                    } else if let Some(saved) = reader
                        .metadata(&format!("versions:{}", peer.id))
                        .map_err(|e| Status::internal(e.to_string()))?
                    {
                        let saved_versions: Vec<String> = serde_json::from_str(&saved)
                            .map_err(|_| Status::internal("invalid persisted data versions"))?;
                        let offered = reg.versions.clone().unwrap_or_default();
                        let Some(intersection) = compatible_return(&saved_versions, &offered)
                        else {
                            return Err(Status::failed_precondition(
                                "module data version is incompatible with saved versions",
                            ));
                        };
                        declaration.versions = intersection;
                    }
                    if !return_denied {
                        if let Some(saved) = reader
                            .metadata(&format!("registration:{}", peer.id))
                            .map_err(|e| Status::internal(e.to_string()))?
                        {
                            let accepted_versions = declaration.versions.clone();
                            declaration = serde_json::from_str(&saved)
                                .map_err(|_| Status::internal("invalid persisted registration"))?;
                            declaration.versions = accepted_versions;
                            // Readiness belongs to this authenticated connection,
                            // not to the durable declaration. Reconnect requires
                            // a fresh ModuleReady after recovery.
                            declaration.ready = false;
                        }

                        let mut ops = if removed {
                            // All compatibility and persisted-declaration parsing
                            // above is deliberately before this preparation.
                            restore_module_ops_locked(&inner, &peer.id)?
                        } else {
                            Vec::new()
                        };
                        if !removed
                            && reader
                                .metadata(&format!("registration:{}", peer.id))
                                .map_err(|e| Status::internal(e.to_string()))?
                                .is_none()
                        {
                            for initial in &reg.initial_values {
                                let initial_path = initial.path.as_ref().ok_or_else(|| {
                                    Status::invalid_argument("missing initial path")
                                })?;
                                if !under(&path(initial_path)?, &declaration.roots) {
                                    return Err(Status::permission_denied(
                                        "initial value outside ownership",
                                    ));
                                }
                                ops.push(WriteOp::Replace {
                                    path: storage_path(initial_path)?,
                                    value: serde_json::from_slice(&initial.json).map_err(|_| {
                                        Status::invalid_argument("invalid initial JSON")
                                    })?,
                                });
                            }
                        }
                        let json = serde_json::to_string(&declaration)
                            .map_err(|_| Status::internal("registration encoding"))?;
                        let mut metadata = vec![
                            router_storage::MetadataUpdate {
                                key: format!("registration:{}", peer.id),
                                value: json,
                            },
                            router_storage::MetadataUpdate {
                                key: format!("versions:{}", peer.id),
                                value: serde_json::to_string(&declaration.versions)
                                    .map_err(|_| Status::internal("version encoding"))?,
                            },
                        ];
                        if removed {
                            metadata.extend([
                                router_storage::MetadataUpdate {
                                    key: format!("module.{}.state", peer.id),
                                    value: "returned".into(),
                                },
                                router_storage::MetadataUpdate {
                                    key: format!("module.{}.return_allowed", peer.id),
                                    value: "false".into(),
                                },
                            ]);
                        }
                        inner
                            .storage
                            .apply_with_metadata_and_policy(
                                &ops,
                                &metadata,
                                &router_storage::AllowAll,
                            )
                            .map_err(|e| Status::internal(e.to_string()))?;
                    }
                    if !return_denied {
                        inner.registrations.insert(peer.id.clone(), declaration);
                    }
                }
                if return_denied {
                    send(
                        &tx,
                        request_id,
                        Out::Registration(wire::RegistrationResult {
                            status: wire::StatusCode::NotReady as i32,
                            state: wire::RegistrationState::Unspecified as i32,
                            detail: "module return has not been admitted by the controller".into(),
                            archived_json: vec![],
                            data_versions: vec![],
                        }),
                    )
                    .await?;
                    continue;
                }
                send(
                    &tx,
                    request_id,
                    Out::Registration(wire::RegistrationResult {
                        status: wire::StatusCode::Ok as i32,
                        state: wire::RegistrationState::Registered as i32,
                        detail: String::new(),
                        archived_json: vec![],
                        data_versions: {
                            let versions = router
                                .inner
                                .lock()
                                .unwrap()
                                .registrations
                                .get(&peer.id)
                                .map(|registration| registration.versions.clone())
                                .unwrap_or_default();
                            versions
                        },
                    }),
                )
                .await?;
            }
            Some(In::ModuleReady(_)) => {
                let ready = {
                    let mut inner = router.inner.lock().unwrap();
                    if let Some(registration) = inner.registrations.get_mut(&peer.id) {
                        registration.ready = true;
                        true
                    } else {
                        false
                    }
                };
                if !ready {
                    send(
                        &tx,
                        request_id,
                        Out::ModuleReady(wire::ModuleReadyAck {
                            status: wire::StatusCode::NotReady as i32,
                            state: wire::RegistrationState::Unspecified as i32,
                        }),
                    )
                    .await?;
                    continue;
                }
                send(
                    &tx,
                    request_id,
                    Out::ModuleReady(wire::ModuleReadyAck {
                        status: wire::StatusCode::Ok as i32,
                        state: wire::RegistrationState::Ready as i32,
                    }),
                )
                .await?
            }
            Some(In::Read(read)) => {
                let job = ReadJob {
                    request_id,
                    peer: peer.clone(),
                    selectors: read.selectors,
                    tx: tx.clone(),
                };
                let admitted = {
                    let mut inner = router.inner.lock().unwrap();
                    if inner.ordinary_work_paused {
                        None
                    } else {
                        let admitted = inner
                            .reads
                            .enqueue(job)
                            .map_err(|_| Status::resource_exhausted("read queue full"))?;
                        if let Some(ref active) = admitted {
                            inner
                                .active_reads
                                .insert((active.peer.id.clone(), active.request_id));
                        }
                        Some(admitted)
                    }
                };
                match admitted {
                    None => {
                        send(
                            &tx,
                            request_id,
                            Out::Terminal(status(
                                wire::StatusCode::NotReady,
                                "ordinary work paused",
                            )),
                        )
                        .await?
                    }
                    Some(Some(job)) => start_read(router.clone(), job),
                    Some(None) => {}
                }
            }
            Some(In::Write(write)) => {
                // Older SDKs populate the deprecated `edits` field while
                // newer ones populate `envelope`.  Generated protobufs may
                // materialize an empty envelope, so presence alone is not a
                // sufficient discriminator.
                let envelope = match write.envelope {
                    Some(envelope) if !envelope.edits.is_empty() => envelope,
                    _ => wire::WriteEnvelope { edits: write.edits },
                };
                let (mut terminal, failures) = {
                    let mut inner = router.inner.lock().unwrap();
                    if inner.ordinary_work_paused {
                        (
                            status(wire::StatusCode::NotReady, "ordinary work paused"),
                            Vec::new(),
                        )
                    } else {
                        apply_write_envelope(&mut inner, &peer, envelope)?
                    }
                };
                terminal.rejected_edits = failures;
                send(&tx, request_id, Out::Terminal(terminal)).await?;
            }
            Some(In::UploadPart(part)) => {
                if router.ordinary_work_paused() {
                    send(
                        &tx,
                        request_id,
                        Out::Terminal(status(wire::StatusCode::NotReady, "ordinary work paused")),
                    )
                    .await?;
                    continue;
                }
                if part.data.is_empty() || uploads.len() >= MAX_UPLOADS {
                    send(
                        &tx,
                        request_id,
                        Out::Terminal(status(
                            wire::StatusCode::ValidationFailed,
                            "invalid upload part",
                        )),
                    )
                    .await?;
                    continue;
                }
                let up = uploads.entry(part.upload_id).or_insert_with(|| Upload {
                    expected: part.total_bytes,
                    next: 0,
                    staging: BoundedStaging::new(
                        router.inner.lock().unwrap().limits.max_staged_bytes,
                    ),
                });
                if part.index != up.next || up.expected != part.total_bytes {
                    uploads.remove(&part.upload_id);
                    send(
                        &tx,
                        request_id,
                        Out::Terminal(status(
                            wire::StatusCode::ValidationFailed,
                            "non-contiguous upload",
                        )),
                    )
                    .await?;
                    continue;
                }
                if up.expected as usize > router.inner.lock().unwrap().limits.max_staged_bytes
                    || up.staging.push(&part.data).is_err()
                {
                    uploads.remove(&part.upload_id);
                    send(
                        &tx,
                        request_id,
                        Out::Terminal(status(
                            wire::StatusCode::ResourceExhausted,
                            "upload staging limit exceeded",
                        )),
                    )
                    .await?;
                    continue;
                }
                up.next += 1;
                if part.last {
                    if up.staging.len() as u64 != up.expected {
                        uploads.remove(&part.upload_id);
                        send(
                            &tx,
                            request_id,
                            Out::Terminal(status(
                                wire::StatusCode::ValidationFailed,
                                "upload ended before declared length",
                            )),
                        )
                        .await?;
                        continue;
                    }
                    let upload = uploads.remove(&part.upload_id).expect("upload exists");
                    let (mut terminal, failures) =
                        match wire::WriteEnvelope::decode(upload.staging.into_bytes().as_slice()) {
                            Ok(envelope) => {
                                let mut inner = router.inner.lock().unwrap();
                                if inner.ordinary_work_paused {
                                    (
                                        status(wire::StatusCode::NotReady, "ordinary work paused"),
                                        Vec::new(),
                                    )
                                } else {
                                    apply_write_envelope(&mut inner, &peer, envelope)?
                                }
                            }
                            Err(_) => (
                                status(
                                    wire::StatusCode::InvalidArgument,
                                    "invalid upload envelope",
                                ),
                                Vec::new(),
                            ),
                        };
                    terminal.rejected_edits = failures;
                    send(&tx, request_id, Out::Terminal(terminal)).await?;
                }
            }
            Some(In::ReadCancel(cancel)) => {
                let target = cancel.target_request_id;
                let cancelled = {
                    let mut inner = router.inner.lock().unwrap();
                    let queued = inner
                        .reads
                        .cancel(|job| job.request_id == target && job.peer.id == peer.id);
                    if queued.is_none()
                        && inner.active_reads.contains(&(peer.id.clone(), target))
                        && !inner.terminal_reserved.contains(&(peer.id.clone(), target))
                    {
                        inner.cancelled_reads.insert((peer.id.clone(), target));
                    } else {
                        inner.cancelled_reads.remove(&(peer.id.clone(), target));
                    }
                    queued
                };
                if let Some(job) = cancelled {
                    let _ = send(
                        &job.tx,
                        target,
                        Out::Terminal(wire::OperationTerminal {
                            kind: wire::TerminalKind::Failed as i32,
                            status: wire::StatusCode::Cancelled as i32,
                            attempt: 1,
                            detail: "read cancelled while queued".into(),
                            rejected_edits: vec![],
                        }),
                    )
                    .await;
                }
                send(
                    &tx,
                    request_id,
                    Out::ReadCancel(wire::ReadCancelAck {
                        status: wire::StatusCode::Cancelled as i32,
                    }),
                )
                .await?
            }
            Some(In::Publish(publish)) => {
                if router.ordinary_work_paused() {
                    send(
                        &tx,
                        request_id,
                        Out::Publish(wire::PublishResult {
                            status: wire::StatusCode::NotReady as i32,
                            queued: 0,
                        }),
                    )
                    .await?;
                    continue;
                }
                let queued = {
                    let inner = router.inner.lock().unwrap();
                    let name = publish
                        .path
                        .as_ref()
                        .map(path)
                        .transpose()?
                        .unwrap_or_default();
                    let mut queued = 0;
                    for (id, registration) in &inner.registrations {
                        if id != &peer.id
                            && registration.ready
                            && under(&name, &registration.subscriptions)
                        {
                            if let Some(channel) = inner.peers.get(id) {
                                let _ = channel.tx.try_send(Ok(wire::ServerFrame {
                                    request_id: 0,
                                    body: Some(Out::Delivery(wire::Delivery {
                                        sender: Some(wire::PeerRef {
                                            participant_id: peer.id.clone(),
                                            connection_generation: peer.generation,
                                        }),
                                        subscription: publish.path.clone(),
                                        json: publish.json.clone(),
                                    })),
                                }));
                                queued += 1;
                            }
                        }
                    }
                    queued
                };
                send(
                    &tx,
                    request_id,
                    Out::Publish(wire::PublishResult {
                        status: wire::StatusCode::Ok as i32,
                        queued,
                    }),
                )
                .await?;
            }
            Some(In::MigrationProposal(proposal)) => {
                let (status, detail) = if peer.role != wire::ParticipantRole::Module as i32 {
                    (
                        wire::StatusCode::PermissionDenied,
                        "module role required".into(),
                    )
                } else if proposal.module_id != peer.id || proposal.proposal_id.is_empty() {
                    (
                        wire::StatusCode::PermissionDenied,
                        "proposal identity is not authenticated".into(),
                    )
                } else {
                    let mut inner = router.inner.lock().unwrap();
                    if inner.controller_state != wire::ControllerState::ControllerStopped {
                        (
                            wire::StatusCode::NotReady,
                            "candidate requires a stopped session".into(),
                        )
                    } else if inner
                        .pending_migrations
                        .get(&proposal.proposal_id)
                        .is_some_and(|pending| !pending.controller_issued)
                    {
                        (
                            wire::StatusCode::Conflict,
                            "proposal id is not controller-issued".into(),
                        )
                    } else if inner.registrations.get(&peer.id).is_none() {
                        (
                            wire::StatusCode::NotReady,
                            "module is not registered".into(),
                        )
                    } else if proposal.module_generation != 0
                        && proposal.module_generation != peer.generation
                    {
                        (
                            wire::StatusCode::Conflict,
                            "proposal module generation is stale".into(),
                        )
                    } else {
                        let registration = inner.registrations.get(&peer.id).cloned();
                        let input = registration
                            .as_ref()
                            .and_then(|r| router_input_locked(&inner, r).ok())
                            .unwrap_or_default();
                        let checkpoint = inner.checkpoints.get(&peer.id).cloned().map(
                            |(json, format_version)| wire::CheckpointData {
                                value: json
                                    .map(wire::checkpoint_data::Value::CheckpointJson)
                                    .or(Some(wire::checkpoint_data::Value::NoCheckpoint(true))),
                                format_version,
                            },
                        );
                        let mut candidate = wire::MigrationCandidate {
                            proposal_id: proposal.proposal_id.clone(),
                            module_id: peer.id.clone(),
                            state: wire::CandidateState::WaitingApproval as i32,
                            source_versions: registration
                                .as_ref()
                                .map(|r| r.versions.clone())
                                .unwrap_or_default(),
                            router_input: input,
                            router_checkpoint: Vec::new(),
                            checkpoint,
                        };
                        if let Some(ref checkpoint) = candidate.checkpoint {
                            candidate.router_checkpoint = checkpoint.encode_to_vec();
                        }
                        let controller_generation = inner
                            .peers
                            .get("controller")
                            .map(|channel| channel.generation)
                            .unwrap_or_default();
                        let mut bound_proposal = proposal.clone();
                        bound_proposal.current_values = candidate.router_input.clone();
                        bound_proposal.module_generation = peer.generation;
                        bound_proposal.controller_generation = controller_generation;
                        if let Some(pending) =
                            inner.pending_migrations.get_mut(&proposal.proposal_id)
                        {
                            if pending.module_id != peer.id
                                || pending.module_generation != peer.generation
                            {
                                return Err(Status::aborted("candidate binding is stale"));
                            }
                            pending.proposal = bound_proposal;
                        } else {
                            inner.pending_migrations.insert(
                                proposal.proposal_id.clone(),
                                PendingMigration {
                                    module_id: peer.id.clone(),
                                    module_generation: peer.generation,
                                    controller_issued: false,
                                    proposal: bound_proposal,
                                },
                            );
                        }
                        if let Some(controller) = inner.peers.get("controller") {
                            let _ = controller.tx.try_send(Ok(wire::ServerFrame {
                                request_id: 0,
                                body: Some(Out::MigrationReview(wire::MigrationReview {
                                    proposal_id: proposal.proposal_id.clone(),
                                    proposed_ownership: proposal.proposed_ownership.clone(),
                                    proposed_versions: proposal.proposed_versions.clone(),
                                    proposed_values: proposal.proposed_values.clone(),
                                    proposed_checkpoint: proposal.proposed_checkpoint.clone(),
                                    checkpoint: proposal.checkpoint.clone(),
                                })),
                            }));
                        }
                        if let Some(controller) = inner.peers.get("controller") {
                            let _ = controller.tx.try_send(Ok(wire::ServerFrame {
                                request_id: 0,
                                body: Some(Out::Migration(candidate)),
                            }));
                        }
                        (
                            wire::StatusCode::Ok,
                            "candidate submitted for controller approval".into(),
                        )
                    }
                };
                let controller_state = router.inner.lock().unwrap().controller_state as i32;
                send(
                    &tx,
                    request_id,
                    Out::Controller(wire::ControllerEvent {
                        status: status as i32,
                        state: wire::RegistrationState::Unspecified as i32,
                        module_id: peer.id.clone(),
                        detail,
                        checkpoint_json: vec![],
                        controller_state,
                    }),
                )
                .await?;
            }
            Some(In::CheckpointResponse(response)) | Some(In::Checkpoint(response)) => {
                let key = (peer.id.clone(), response.checkpoint_id.clone());
                let sender = {
                    let mut inner = router.inner.lock().unwrap();
                    if !inner
                        .peers
                        .get(&peer.id)
                        .is_some_and(|p| p.generation == peer.generation)
                    {
                        None
                    } else {
                        inner.pending_checkpoints.remove(&key)
                    }
                };
                if let Some(sender) = sender {
                    let _ = sender.send(response);
                }
            }
            Some(In::Restore(response)) => {
                let key = (peer.id.clone(), response.checkpoint_id.clone());
                let sender = {
                    let mut inner = router.inner.lock().unwrap();
                    if !inner
                        .peers
                        .get(&peer.id)
                        .is_some_and(|p| p.generation == peer.generation)
                        || response.connection_generation != peer.generation
                    {
                        None
                    } else {
                        inner.pending_restores.remove(&key)
                    }
                };
                if let Some(sender) = sender {
                    let _ = sender.send(response);
                }
            }
            Some(In::Controller(command)) => {
                if peer.role != wire::ParticipantRole::Controller as i32 {
                    send(
                        &tx,
                        request_id,
                        Out::Controller(wire::ControllerEvent {
                            status: wire::StatusCode::PermissionDenied as i32,
                            state: wire::RegistrationState::Unspecified as i32,
                            module_id: String::new(),
                            detail: "controller role required".into(),
                            checkpoint_json: vec![],
                            controller_state: wire::ControllerState::Unspecified as i32,
                        }),
                    )
                    .await?;
                    continue;
                }
                match wire::ControllerCommandKind::try_from(command.kind)
                    .unwrap_or(wire::ControllerCommandKind::Unspecified)
                {
                    wire::ControllerCommandKind::Stop => {
                        let disposition = {
                            let mut inner = router.inner.lock().unwrap();
                            begin_stop(&mut inner)
                        };
                        let (detail, state) = match disposition {
                            StopDisposition::AlreadyStopped => {
                                ("stopped", wire::ControllerState::ControllerStopped)
                            }
                            StopDisposition::AlreadyDraining => {
                                ("stopping", wire::ControllerState::ControllerPausing)
                            }
                            StopDisposition::StartDraining => {
                                ("stopping", wire::ControllerState::ControllerPausing)
                            }
                        };
                        send(
                            &tx,
                            request_id,
                            Out::Controller(wire::ControllerEvent {
                                status: wire::StatusCode::Ok as i32,
                                state: wire::RegistrationState::Paused as i32,
                                module_id: String::new(),
                                detail: detail.into(),
                                checkpoint_json: vec![],
                                controller_state: state as i32,
                            }),
                        )
                        .await?;
                        if disposition != StopDisposition::StartDraining {
                            continue;
                        }
                        loop {
                            let drained = {
                                let inner = router.inner.lock().unwrap();
                                inner.active_reads.is_empty() && inner.reads.queued() == 0
                            };
                            if drained {
                                break;
                            }
                            sleep(Duration::from_millis(5)).await;
                        }
                        let checkpoint_id = format!("cp-{}", peer.generation);
                        let waiters = {
                            let mut inner = router.inner.lock().unwrap();
                            let modules = inner
                                .registrations
                                .keys()
                                .filter_map(|id| {
                                    inner
                                        .peers
                                        .get(id)
                                        .map(|channel| (id.clone(), channel.clone()))
                                })
                                .collect::<Vec<_>>();
                            let mut waiters = Vec::new();
                            for (module_id, channel) in modules {
                                let (response_tx, response_rx) = oneshot::channel();
                                inner.pending_checkpoints.insert(
                                    (module_id.clone(), checkpoint_id.clone()),
                                    response_tx,
                                );
                                let _ = channel.tx.try_send(Ok(wire::ServerFrame {
                                    request_id: 0,
                                    body: Some(Out::Checkpoint(wire::CheckpointRequest {
                                        checkpoint_id: checkpoint_id.clone(),
                                        connection_generation: channel.generation,
                                    })),
                                }));
                                waiters.push((module_id, response_rx));
                            }
                            waiters
                        };
                        let router_for_stop = router.clone();
                        let tx_for_stop = tx.clone();
                        tokio::spawn(async move {
                            let mut failed = false;
                            for (module_id, response) in waiters {
                                match timeout(Duration::from_secs(2), response).await {
                                    Ok(Ok(value)) => {
                                        let data = match value.response {
                                            Some(
                                                wire::checkpoint_response::Response::CheckpointJson(
                                                    json,
                                                ),
                                            ) => (Some(json), value.format_version),
                                            Some(
                                                wire::checkpoint_response::Response::NoCheckpoint(
                                                    true,
                                                ),
                                            ) => (None, value.format_version),
                                            _ => {
                                                failed = true;
                                                continue;
                                            }
                                        };
                                        let mut inner = router_for_stop.inner.lock().unwrap();
                                        let encoded = serde_json::json!({"checkpoint_json": data.0, "format_version": data.1}).to_string();
                                        if inner
                                            .storage
                                            .apply_with_metadata(
                                                &[],
                                                &[router_storage::MetadataUpdate {
                                                    key: format!("checkpoint:{}", module_id),
                                                    value: encoded,
                                                }],
                                            )
                                            .is_err()
                                        {
                                            failed = true;
                                        }
                                        inner.checkpoints.insert(module_id, data);
                                    }
                                    _ => {
                                        failed = true;
                                    }
                                }
                            }
                            let (status, state, detail) = if failed {
                                let mut inner = router_for_stop.inner.lock().unwrap();
                                inner.controller_state =
                                    wire::ControllerState::ControllerPauseFailed;
                                (
                                    wire::StatusCode::UnknownOutcome,
                                    wire::ControllerState::ControllerPauseFailed,
                                    "checkpoint collection failed",
                                )
                            } else {
                                let mut inner = router_for_stop.inner.lock().unwrap();
                                inner.controller_state = wire::ControllerState::ControllerStopped;
                                (
                                    wire::StatusCode::Ok,
                                    wire::ControllerState::ControllerStopped,
                                    "stopped",
                                )
                            };
                            let _ = send(
                                &tx_for_stop,
                                request_id,
                                Out::Controller(wire::ControllerEvent {
                                    status: status as i32,
                                    state: wire::RegistrationState::Stopped as i32,
                                    module_id: String::new(),
                                    detail: detail.into(),
                                    checkpoint_json: vec![],
                                    controller_state: state as i32,
                                }),
                            )
                            .await;
                        });
                    }
                    wire::ControllerCommandKind::Resume => {
                        let restore_waiters = {
                            let mut inner = router.inner.lock().unwrap();
                            // RESUME is the existing controller admission point
                            // for eligible removed modules. Registration performs
                            // the authenticated restore before readiness.
                            let archived_modules = inner
                                .storage
                                .reader()
                                .ok()
                                .and_then(|reader| reader.metadata_with_prefix("module.").ok())
                                .unwrap_or_default()
                                .into_iter()
                                .filter_map(|(key, value)| {
                                    key.strip_prefix("module.")
                                        .and_then(|key| key.strip_suffix(".state"))
                                        .filter(|_| value == "removed")
                                        .map(str::to_owned)
                                })
                                .collect::<Vec<_>>();
                            for module_id in archived_modules {
                                inner
                                    .storage
                                    .apply_with_metadata(
                                        &[],
                                        &[router_storage::MetadataUpdate {
                                            key: format!("module.{module_id}.return_allowed"),
                                            value: "true".into(),
                                        }],
                                    )
                                    .map_err(|e| Status::internal(e.to_string()))?;
                            }
                            let mut waiters = Vec::new();
                            for (module_id, (json, format_version)) in inner.checkpoints.clone() {
                                if let Some(channel) = inner.peers.get(&module_id).cloned() {
                                    let (ack_tx, ack_rx) = oneshot::channel();
                                    let checkpoint_id = format!("cp-{}", peer.generation);
                                    inner
                                        .pending_restores
                                        .insert((module_id.clone(), checkpoint_id.clone()), ack_tx);
                                    let checkpoint = match json {
                                        Some(json) => wire::CheckpointData {
                                            value: Some(
                                                wire::checkpoint_data::Value::CheckpointJson(json),
                                            ),
                                            format_version,
                                        },
                                        None => wire::CheckpointData {
                                            value: Some(
                                                wire::checkpoint_data::Value::NoCheckpoint(true),
                                            ),
                                            format_version,
                                        },
                                    };
                                    let _ = channel.tx.try_send(Ok(wire::ServerFrame {
                                        request_id: 0,
                                        body: Some(Out::Restore(wire::RestoreOffer {
                                            checkpoint_id: checkpoint_id.clone(),
                                            connection_generation: channel.generation,
                                            checkpoint_json: vec![],
                                            checkpoint: Some(checkpoint),
                                        })),
                                    }));
                                    waiters.push(ack_rx);
                                }
                            }
                            waiters
                        };
                        let mut restore_failed = false;
                        for waiter in restore_waiters {
                            match timeout(Duration::from_secs(2), waiter).await {
                                Ok(Ok(ack)) if ack.status == wire::StatusCode::Ok as i32 => {}
                                _ => restore_failed = true,
                            }
                        }
                        let resumed = if restore_failed {
                            Err("restore acknowledgement failed")
                        } else {
                            let mut inner = router.inner.lock().unwrap();
                            resume_if_stopped(&mut inner)
                        };
                        let current_state = router.inner.lock().unwrap().controller_state as i32;
                        match resumed {
                            Ok(()) => {
                                send(
                                    &tx,
                                    request_id,
                                    Out::Controller(wire::ControllerEvent {
                                        status: wire::StatusCode::Ok as i32,
                                        state: wire::RegistrationState::Ready as i32,
                                        module_id: String::new(),
                                        detail: "ready".into(),
                                        checkpoint_json: vec![],
                                        controller_state: wire::ControllerState::ControllerRunning
                                            as i32,
                                    }),
                                )
                                .await?
                            }
                            Err(detail) => {
                                send(
                                    &tx,
                                    request_id,
                                    Out::Controller(wire::ControllerEvent {
                                        status: wire::StatusCode::NotReady as i32,
                                        state: wire::RegistrationState::Paused as i32,
                                        module_id: String::new(),
                                        detail: detail.into(),
                                        checkpoint_json: vec![],
                                        controller_state: current_state,
                                    }),
                                )
                                .await?
                            }
                        }
                    }
                    wire::ControllerCommandKind::Copy => {
                        let result = if command.copy_target.is_empty() {
                            Err("copy target is required".to_string())
                        } else {
                            router.archive_verified_for(&command.copy_target, peer.generation, "1")
                        };
                        let (status_code, detail) = match result {
                            Ok(()) => (wire::StatusCode::Ok, "archive copied and verified".into()),
                            Err(detail) => (wire::StatusCode::StorageError, detail),
                        };
                        send(
                            &tx,
                            request_id,
                            Out::Controller(wire::ControllerEvent {
                                status: status_code as i32,
                                state: wire::RegistrationState::Stopped as i32,
                                module_id: String::new(),
                                detail,
                                checkpoint_json: vec![],
                                controller_state: wire::ControllerState::ControllerStopped as i32,
                            }),
                        )
                        .await?;
                    }
                    wire::ControllerCommandKind::RemoveModule => {
                        let module_id = command.module_id.clone();
                        let (status_code, detail) = if peer.role
                            != wire::ParticipantRole::Controller as i32
                        {
                            (
                                wire::StatusCode::PermissionDenied,
                                "controller role required".into(),
                            )
                        } else if module_id.is_empty() {
                            (
                                wire::StatusCode::InvalidArgument,
                                "module id is required".into(),
                            )
                        } else {
                            let mut inner = router.inner.lock().unwrap();
                            match archive_module_locked(&mut inner, &module_id) {
                                Ok(()) => {
                                    inner.registrations.remove(&module_id);
                                    let _ = inner.storage.apply_with_metadata(
                                        &[],
                                        &[router_storage::MetadataUpdate {
                                            key: format!("module.{module_id}.return_allowed"),
                                            value: "false".into(),
                                        }],
                                    );
                                    (
                                        wire::StatusCode::Ok,
                                        "module removed; return requires controller admission"
                                            .into(),
                                    )
                                }
                                Err(error) => (wire::StatusCode::StorageError, error.to_string()),
                            }
                        };
                        let controller_state = router.inner.lock().unwrap().controller_state as i32;
                        send(
                            &tx,
                            request_id,
                            Out::Controller(wire::ControllerEvent {
                                status: status_code as i32,
                                state: wire::RegistrationState::Unspecified as i32,
                                module_id,
                                detail,
                                checkpoint_json: vec![],
                                controller_state,
                            }),
                        )
                        .await?;
                    }
                    wire::ControllerCommandKind::RequestCandidate => {
                        let (status_code, detail) = if command.module_id.is_empty()
                            || command.proposal_id.is_empty()
                        {
                            (
                                wire::StatusCode::InvalidArgument,
                                "module and proposal ids are required".into(),
                            )
                        } else if router.inner.lock().unwrap().controller_state
                            != wire::ControllerState::ControllerStopped
                        {
                            (
                                wire::StatusCode::NotReady,
                                "candidate requires a stopped session".into(),
                            )
                        } else {
                            let mut inner = router.inner.lock().unwrap();
                            let module = inner.peers.get(&command.module_id).cloned();
                            match (module, inner.registrations.get(&command.module_id).cloned()) {
                                (Some(module), Some(registration))
                                    if !inner
                                        .pending_migrations
                                        .contains_key(&command.proposal_id) =>
                                {
                                    match router_input_locked(&inner, &registration) {
                                        Ok(input) => {
                                            let checkpoint = inner
                                                .checkpoints
                                                .get(&command.module_id)
                                                .cloned()
                                                .map(|(json, format_version)| wire::CheckpointData {
                                                    value: json
                                                        .map(wire::checkpoint_data::Value::CheckpointJson)
                                                        .or(Some(
                                                            wire::checkpoint_data::Value::NoCheckpoint(
                                                                true,
                                                            ),
                                                        )),
                                                    format_version,
                                                });
                                            let candidate = wire::MigrationCandidate {
                                                proposal_id: command.proposal_id.clone(),
                                                module_id: command.module_id.clone(),
                                                state: wire::CandidateState::WaitingApproval as i32,
                                                source_versions: registration.versions.clone(),
                                                router_input: input.clone(),
                                                router_checkpoint: checkpoint
                                                    .as_ref()
                                                    .map(Message::encode_to_vec)
                                                    .unwrap_or_default(),
                                                checkpoint,
                                            };
                                            inner.pending_migrations.insert(
                                                command.proposal_id.clone(),
                                                PendingMigration {
                                                    module_id: command.module_id.clone(),
                                                    module_generation: module.generation,
                                                    controller_issued: true,
                                                    proposal: wire::MigrationProposal {
                                                        proposal_id: command.proposal_id.clone(),
                                                        module_id: command.module_id.clone(),
                                                        current_values: input,
                                                        proposed_values: Vec::new(),
                                                        proposed_versions: None,
                                                        proposed_checkpoint: Vec::new(),
                                                        checkpoint: None,
                                                        proposed_ownership: None,
                                                        module_generation: module.generation,
                                                        controller_generation: peer.generation,
                                                    },
                                                },
                                            );
                                            let _ = module.tx.try_send(Ok(wire::ServerFrame {
                                                request_id: 0,
                                                body: Some(Out::Migration(candidate)),
                                            }));
                                            (
                                                wire::StatusCode::Ok,
                                                "candidate requested from module".into(),
                                            )
                                        }
                                        Err(error) => {
                                            let status = candidate_snapshot_status(&error);
                                            (status, format!("candidate snapshot failed: {error}"))
                                        }
                                    }
                                }
                                _ => (
                                    wire::StatusCode::Conflict,
                                    "module or proposal is already pending".into(),
                                ),
                            }
                        };
                        let controller_state = router.inner.lock().unwrap().controller_state as i32;
                        send(
                            &tx,
                            request_id,
                            Out::Controller(wire::ControllerEvent {
                                status: status_code as i32,
                                state: wire::RegistrationState::Unspecified as i32,
                                module_id: command.module_id,
                                detail,
                                checkpoint_json: vec![],
                                controller_state,
                            }),
                        )
                        .await?;
                    }
                    wire::ControllerCommandKind::AdmitCandidate
                    | wire::ControllerCommandKind::RejectCandidate => {
                        let approved = matches!(
                            wire::ControllerCommandKind::try_from(command.kind),
                            Ok(wire::ControllerCommandKind::AdmitCandidate)
                        );
                        let (status_code, detail) = if peer.role
                            != wire::ParticipantRole::Controller as i32
                        {
                            (
                                wire::StatusCode::PermissionDenied,
                                "controller role required".into(),
                            )
                        } else if command.proposal_id.is_empty() {
                            (
                                wire::StatusCode::InvalidArgument,
                                "proposal id is required".into(),
                            )
                        } else {
                            let mut inner = router.inner.lock().unwrap();
                            let pending =
                                inner.pending_migrations.get(&command.proposal_id).cloned();
                            match pending {
                                Some(pending)
                                    if pending.proposal.proposal_id == command.proposal_id
                                        && pending.module_id == command.module_id
                                        && (command.module_generation == 0
                                            || command.module_generation
                                                == pending.module_generation)
                                        && (command.controller_generation == 0
                                            || command.controller_generation
                                                == peer.generation)
                                        && inner.peers.get(&pending.module_id).is_some_and(
                                            |channel| {
                                                channel.generation == pending.module_generation
                                            },
                                        ) =>
                                {
                                    if !approved {
                                        inner.pending_migrations.remove(&command.proposal_id);
                                        (wire::StatusCode::Ok, "candidate rejected".into())
                                    } else {
                                        let current_registration = inner
                                            .registrations
                                            .get(&pending.module_id)
                                            .cloned()
                                            .expect("registered module checked before approval");
                                        let versions =
                                            pending.proposal.proposed_versions.as_ref().and_then(
                                                |offered| {
                                                    compatible_return(
                                                        &current_registration.versions,
                                                        offered,
                                                    )
                                                    .map(|_| {
                                                        if offered.code_version.is_empty() {
                                                        Vec::new()
                                                    } else {
                                                        vec![offered.code_version.clone()]
                                                        }
                                                    })
                                                },
                                            );
                                        let proposed = pending
                                            .proposal
                                            .proposed_ownership
                                            .as_ref()
                                            .map(|ownership| {
                                            registration(&wire::Register {
                                                module_id: pending.module_id.clone(),
                                                ownership: Some(ownership.clone()),
                                                    versions: pending
                                                        .proposal
                                                        .proposed_versions
                                                        .clone(),
                                                initial_values: Vec::new(),
                                            })
                                            })
                                            .transpose()?;
                                        let target_roots = proposed
                                            .as_ref()
                                            .map(|r| &r.roots)
                                            .unwrap_or(&current_registration.roots);
                                        let values = pending
                                            .proposal
                                            .proposed_values
                                            .iter()
                                            .map(|value| {
                                                let p = value.path.as_ref().ok_or_else(|| {
                                                    Status::invalid_argument(
                                                        "proposal value is missing path",
                                                    )
                                                })?;
                                                let segments = storage_path(p)?;
                                                if !under(&path(p)?, target_roots) {
                                                    return Err(Status::permission_denied(
                                                        "proposal value outside ownership",
                                                    ));
                                                }
                                                Ok(WriteOp::Replace {
                                                    path: segments,
                                                    value: serde_json::from_slice(&value.json)
                                                        .map_err(|_| {
                                                            Status::invalid_argument(
                                                                "proposal value has invalid JSON",
                                                            )
                                                        })?,
                                                })
                                            })
                                            .collect::<Result<Vec<_>, Status>>();
                                        match (versions, values) {
                                            (Some(versions), Ok(ops)) => {
                                                let checkpoint = pending
                                                    .proposal
                                                    .checkpoint
                                                    .as_ref()
                                                    .ok_or_else(|| {
                                                        Status::invalid_argument(
                                                            "proposal checkpoint is missing",
                                                        )
                                                    });
                                                match checkpoint {
                                                    Ok(checkpoint) => {
                                                        let checkpoint_value = match &checkpoint.value {
                                                            Some(wire::checkpoint_data::Value::CheckpointJson(json)) =>
                                                                Ok(serde_json::json!({"checkpoint_json": json, "format_version": checkpoint.format_version}).to_string()),
                                                            Some(wire::checkpoint_data::Value::NoCheckpoint(true)) =>
                                                                Ok(serde_json::json!({"checkpoint_json": null, "format_version": checkpoint.format_version}).to_string()),
                                                            _ => Err(Status::invalid_argument("candidate checkpoint is invalid")),
                                                        };
                                                        match checkpoint_value {
                                                            Ok(checkpoint_value) => {
                                                                let declaration = match proposed {
                                                                    Some(mut declaration) => {
                                                                        declaration.versions =
                                                                            versions.clone();
                                                                        declaration
                                                                    }
                                                                    None => {
                                                                        let mut declaration =
                                                                            current_registration
                                                                                .clone();
                                                                        declaration.versions =
                                                                            versions.clone();
                                                                        declaration
                                                                    }
                                                                };
                                                                let metadata = vec![
                                                                    router_storage::MetadataUpdate {
                                                                        key: format!("registration:{}", pending.module_id),
                                                                        value: serde_json::to_string(&declaration).unwrap(),
                                                                    },
                                                                    router_storage::MetadataUpdate {
                                                                        key: format!("versions:{}", pending.module_id),
                                                                        value: serde_json::to_string(&versions).unwrap(),
                                                                    },
                                                                    router_storage::MetadataUpdate {
                                                                        key: format!("checkpoint:{}", pending.module_id),
                                                                        value: checkpoint_value,
                                                                    },
                                                                ];
                                                                match inner.storage.apply_with_metadata(&ops, &metadata) {
                                                                    Ok(()) => {
                                                                        inner.registrations.insert(pending.module_id.clone(), declaration);
                                                                        inner.pending_migrations.remove(&command.proposal_id);
                                                                        (wire::StatusCode::Ok, "candidate approved and committed".into())
                                                                    }
                                                                    Err(error) => (wire::StatusCode::StorageError, error.to_string()),
                                                                }
                                                            }
                                                            Err(error) => (
                                                                wire::StatusCode::StorageError,
                                                                error.to_string(),
                                                            ),
                                                        }
                                                    }
                                                    Err(error) => (
                                                        wire::StatusCode::InvalidArgument,
                                                        error.to_string(),
                                                    ),
                                                }
                                            }
                                            (None, _) => (
                                                wire::StatusCode::ValidationFailed,
                                                "candidate versions are incompatible".into(),
                                            ),
                                            (_, Err(error)) => (
                                                wire::StatusCode::InvalidArgument,
                                                error.to_string(),
                                            ),
                                        }
                                    }
                                }
                                Some(_) => (
                                    wire::StatusCode::Conflict,
                                    "proposal binding is stale or ambiguous".into(),
                                ),
                                None => (
                                    wire::StatusCode::Conflict,
                                    "proposal is unknown, stale, or already decided".into(),
                                ),
                            }
                        };
                        let controller_state = router.inner.lock().unwrap().controller_state as i32;
                        send(
                            &tx,
                            request_id,
                            Out::Controller(wire::ControllerEvent {
                                status: status_code as i32,
                                state: wire::RegistrationState::Unspecified as i32,
                                module_id: command.module_id,
                                detail,
                                checkpoint_json: vec![],
                                controller_state,
                            }),
                        )
                        .await?;
                    }
                    _ => {
                        send(
                            &tx,
                            request_id,
                            Out::Controller(wire::ControllerEvent {
                                status: wire::StatusCode::InvalidArgument as i32,
                                state: wire::RegistrationState::Unspecified as i32,
                                module_id: String::new(),
                                detail: "only stop and resume are implemented".into(),
                                checkpoint_json: vec![],
                                controller_state: wire::ControllerState::Unspecified as i32,
                            }),
                        )
                        .await?
                    }
                }
            }
            _ => {
                send(
                    &tx,
                    request_id,
                    Out::Terminal(status(
                        wire::StatusCode::InvalidArgument,
                        "unsupported transition operation",
                    )),
                )
                .await?
            }
        }
    }
    let dropped = {
        let mut inner = router.inner.lock().unwrap();
        if inner
            .peers
            .get(&peer.id)
            .is_some_and(|channel| channel.generation == peer.generation)
        {
            inner.peers.remove(&peer.id);
        }
        if peer.role == wire::ParticipantRole::Module as i32 {
            if let Some(registration) = inner.registrations.get_mut(&peer.id) {
                registration.ready = false;
            }
        }
        let mut dropped = Vec::new();
        while let Some(job) = inner.reads.cancel(|job| job.peer.id == peer.id) {
            dropped.push(job);
        }
        dropped
    };
    {
        for job in dropped {
            let _ = send(
                &job.tx,
                job.request_id,
                Out::Terminal(status(wire::StatusCode::Cancelled, "connection closed")),
            )
            .await;
        }
    }
    Ok(())
}

fn read_snapshot_inner(inner: &Inner, job: &ReadJob) -> Result<ReadSnapshot, Status> {
    let result = (|| -> Result<ReadSnapshot, Status> {
        let mut results = Vec::new();
        let mut values = Vec::new();
        for (i, selector) in job.selectors.iter().enumerate() {
            let p = storage_path(selector)?;
            let result = if job.peer.role == wire::ParticipantRole::Controller as i32
                && p.as_slice()
                    == [
                        Segment::Key("router".into()),
                        Segment::Key("settings".into()),
                    ] {
                ReadResult::Value(serde_json::json!({
                    "controller_id": inner.controller_id,
                    "max_queued_commands": inner.limits.max_queued,
                    "max_active_commands": inner.limits.max_active,
                    "max_active_bytes": inner.limits.max_staged_bytes,
                    "max_active_reads": inner.limits.max_active,
                    "max_frame_bytes": inner.limits.max_frame_bytes,
                    "max_retries": inner.limits.max_retries,
                    "progress_timeout_ms": inner.limits.progress_timeout_ms,
                }))
            } else if job.peer.role == wire::ParticipantRole::Controller as i32 {
                inner
                    .storage
                    .read(&p)
                    .map_err(|e| Status::internal(e.to_string()))?
            } else {
                let policy = ModulePolicy {
                    readable: inner
                        .registrations
                        .get(&job.peer.id)
                        .ok_or_else(|| Status::failed_precondition("module not registered"))?
                        .readable
                        .clone(),
                };
                inner
                    .storage
                    .read_with_policy(std::slice::from_ref(&p), &policy)
                    .map_err(|e| Status::permission_denied(e.to_string()))?
                    .remove(0)
            };
            let selected_path = snapshot_identity(&p);
            let values_before = values.len();
            let mut out = match result {
                ReadResult::Value(v) => {
                    let json = serde_json::to_vec(&v).unwrap();
                    values.push(crate::transition_transfer::SnapshotValue {
                        selector: selected_path.clone(),
                        path: selected_path,
                        json: Some(json.clone()),
                        denied: false,
                        reason: 0,
                    });
                    wire::SelectorResult {
                        selector_index: i as u64,
                        selector: Some(selector.clone()),
                        json,
                        absent: false,
                        denial: vec![],
                        sparse_array: vec![],
                    }
                }
                ReadResult::Missing => {
                    values.push(crate::transition_transfer::SnapshotValue {
                        selector: selected_path.clone(),
                        path: selected_path,
                        json: None,
                        denied: false,
                        reason: 0,
                    });
                    wire::SelectorResult {
                        selector_index: i as u64,
                        selector: Some(selector.clone()),
                        json: vec![],
                        absent: true,
                        denial: vec![],
                        sparse_array: vec![],
                    }
                }
                ReadResult::Denied(denial) => {
                    values.push(crate::transition_transfer::SnapshotValue {
                        selector: selected_path.clone(),
                        path: snapshot_identity(&denial.path),
                        json: None,
                        denied: true,
                        reason: wire::DenialReason::RuleForbids as i32,
                    });
                    wire::SelectorResult {
                        selector_index: i as u64,
                        selector: Some(selector.clone()),
                        json: vec![],
                        absent: false,
                        denial: vec![wire::Denial {
                            path: Some(selector.clone()),
                            reason: wire::DenialReason::RuleForbids as i32,
                        }],
                        sparse_array: vec![],
                    }
                }
                ReadResult::Projection(items) => {
                    let mut denials = Vec::new();
                    for item in items {
                        match item {
                            ProjectionItem::Value(value) => {
                                values.push(crate::transition_transfer::SnapshotValue {
                                    selector: selected_path.clone(),
                                    path: snapshot_identity(&value.path),
                                    json: Some(serde_json::to_vec(&value.value).unwrap()),
                                    denied: false,
                                    reason: 0,
                                });
                            }
                            ProjectionItem::Denied(denial) => {
                                let denied_path = snapshot_identity(&denial.path);
                                values.push(crate::transition_transfer::SnapshotValue {
                                    selector: selected_path.clone(),
                                    path: denied_path,
                                    json: None,
                                    denied: true,
                                    reason: wire::DenialReason::RuleForbids as i32,
                                });
                                denials.push(wire::Denial {
                                    path: Some(selector.clone()),
                                    reason: wire::DenialReason::RuleForbids as i32,
                                });
                            }
                        }
                    }
                    if values.len() == values_before {
                        values.push(crate::transition_transfer::SnapshotValue {
                            selector: selected_path.clone(),
                            path: selected_path,
                            json: None,
                            denied: !denials.is_empty(),
                            reason: if denials.is_empty() {
                                0
                            } else {
                                wire::DenialReason::RuleForbids as i32
                            },
                        });
                    }
                    wire::SelectorResult {
                        selector_index: i as u64,
                        selector: Some(selector.clone()),
                        json: vec![],
                        absent: false,
                        denial: denials,
                        sparse_array: vec![],
                    }
                }
            };
            if p.iter().any(|segment| matches!(segment, Segment::AnyKey)) {
                // The wire contract has one result slot per selector. Keep
                // the full matched set in that slot (and retain each typed
                // identity in `values` for freshness comparison).
                let projected = values[values_before..]
                    .iter()
                    .filter_map(|value| value.json.as_deref())
                    .filter_map(|json| serde_json::from_slice::<serde_json::Value>(json).ok())
                    .collect::<Vec<_>>();
                if !projected.is_empty() {
                    out.json = serde_json::to_vec(&projected).unwrap();
                }
            }
            results.push(out);
        }
        Ok(ReadSnapshot {
            bytes: wire::ReadEnvelope { results }.encode_to_vec(),
            values,
        })
    })();
    result
}

fn read_snapshot(router: &TransitionRouter, job: &ReadJob) -> Result<ReadSnapshot, Status> {
    let inner = router.inner.lock().unwrap();
    read_snapshot_inner(&inner, job)
}

async fn run_read(router: TransitionRouter, job: ReadJob) {
    let max_retries = router.inner.lock().unwrap().limits.max_retries;
    let progress_timeout =
        Duration::from_millis(router.inner.lock().unwrap().limits.progress_timeout_ms as u64);
    let started = Instant::now();
    let mut attempt = 1u64;
    loop {
        if started.elapsed() > progress_timeout {
            let _ = send(
                &job.tx,
                job.request_id,
                Out::Terminal(status(
                    wire::StatusCode::ResourceExhausted,
                    "read progress timeout",
                )),
            )
            .await;
            let promoted = release_read(&router, &job);
            if let Some(next) = promoted {
                start_read(router.clone(), next);
            }
            return;
        }
        if cancelled(&router, &job.peer, job.request_id) {
            clear_cancelled(&router, &job.peer, job.request_id);
            let _ = send(
                &job.tx,
                job.request_id,
                Out::Terminal(status(wire::StatusCode::Cancelled, "read cancelled")),
            )
            .await;
            let promoted = release_read(&router, &job);
            if let Some(next) = promoted {
                start_read(router.clone(), next);
            }
            return;
        }
        let before = match read_snapshot(&router, &job) {
            Ok(value) => value,
            Err(error) => {
                let _ = job.tx.send(Err(error)).await;
                release_read(&router, &job);
                return;
            }
        };
        let bytes = before.bytes.clone();
        let total = bytes.len().div_ceil(64 * 1024).max(1) as u64;
        for (part, chunk) in bytes.chunks(64 * 1024).enumerate() {
            if started.elapsed() > progress_timeout {
                let _ = send(
                    &job.tx,
                    job.request_id,
                    Out::Terminal(status(
                        wire::StatusCode::ResourceExhausted,
                        "read progress timeout",
                    )),
                )
                .await;
                let promoted = release_read(&router, &job);
                if let Some(next) = promoted {
                    start_read(router.clone(), next);
                }
                return;
            }
            if cancelled(&router, &job.peer, job.request_id) {
                clear_cancelled(&router, &job.peer, job.request_id);
                let _ = send(
                    &job.tx,
                    job.request_id,
                    Out::Terminal(status(
                        wire::StatusCode::Cancelled,
                        "read cancelled during output",
                    )),
                )
                .await;
                let promoted = release_read(&router, &job);
                if let Some(next) = promoted {
                    start_read(router.clone(), next);
                }
                return;
            }
            if send(
                &job.tx,
                job.request_id,
                Out::ReadPart(wire::ReadPart {
                    attempt,
                    part: part as u64 + 1,
                    total_parts: total,
                    results: vec![],
                    result_bytes: chunk.to_vec(),
                    result_offset: (part * 64 * 1024) as u64,
                    result_total: bytes.len() as u64,
                }),
            )
            .await
            .is_err()
            {
                let promoted = release_read(&router, &job);
                if let Some(next) = promoted {
                    start_read(router.clone(), next);
                }
                return;
            }
        }
        #[cfg(test)]
        if let Some(barrier) = read_barrier() {
            barrier.reached.notify_one();
            barrier.release.notified().await;
        }
        tokio::task::yield_now().await;
        let final_result = {
            let mut inner = router.inner.lock().unwrap();
            read_snapshot_inner(&inner, &job)
        };
        let final_result = match final_result {
            Ok(value) => value,
            Err(error) => {
                let _ = job.tx.send(Err(error)).await;
                let promoted = release_read(&router, &job);
                if let Some(next) = promoted {
                    start_read(router.clone(), next);
                }
                return;
            }
        };
        let final_result = {
            let mut inner = router.inner.lock().unwrap();
            let changed = crate::transition_transfer::changed(&before.values, &final_result.values);
            if changed {
                Some(final_result)
            } else if inner
                .cancelled_reads
                .contains(&(job.peer.id.clone(), job.request_id))
            {
                None
            } else {
                inner
                    .terminal_reserved
                    .insert((job.peer.id.clone(), job.request_id));
                Some(final_result)
            }
        };
        if final_result.is_none() {
            clear_cancelled(&router, &job.peer, job.request_id);
            let _ = send(
                &job.tx,
                job.request_id,
                Out::Terminal(status(
                    wire::StatusCode::Cancelled,
                    "read cancelled before terminal",
                )),
            )
            .await;
            let promoted = release_read(&router, &job);
            if let Some(next) = promoted {
                start_read(router.clone(), next);
            }
            return;
        }
        let final_result = final_result.unwrap();
        if crate::transition_transfer::changed(&before.values, &final_result.values) {
            if attempt > max_retries as u64 {
                let _ = send(
                    &job.tx,
                    job.request_id,
                    Out::Terminal(wire::OperationTerminal {
                        kind: wire::TerminalKind::Failed as i32,
                        status: wire::StatusCode::Conflict as i32,
                        attempt,
                        detail: "selected value changed during read retries".into(),
                        rejected_edits: vec![],
                    }),
                )
                .await;
                let promoted = release_read(&router, &job);
                if let Some(next) = promoted {
                    start_read(router.clone(), next);
                }
                return;
            }
            let _ = send(
                &job.tx,
                job.request_id,
                Out::ReadStale(wire::ReadStale {
                    attempt,
                    detail: "selected value or denial changed".into(),
                }),
            )
            .await;
            attempt += 1;
            continue;
        }
        if cancelled(&router, &job.peer, job.request_id) {
            clear_cancelled(&router, &job.peer, job.request_id);
            let _ = send(
                &job.tx,
                job.request_id,
                Out::Terminal(status(
                    wire::StatusCode::Cancelled,
                    "read cancelled before terminal",
                )),
            )
            .await;
        } else {
            // This reservation is the terminal linearization point: final
            // selected-result validation and terminal admission share the
            // writer/admission mutex. No network operation is awaited here.
            let _ = send(
                &job.tx,
                job.request_id,
                Out::Terminal(wire::OperationTerminal {
                    kind: wire::TerminalKind::Succeeded as i32,
                    status: wire::StatusCode::Ok as i32,
                    attempt,
                    detail: String::new(),
                    rejected_edits: vec![],
                }),
            )
            .await;
            clear_cancelled(&router, &job.peer, job.request_id);
        }
        let promoted = release_read(&router, &job);
        if let Some(next) = promoted {
            start_read(router.clone(), next);
        }
        return;
    }
}

fn start_read(router: TransitionRouter, job: ReadJob) {
    tokio::spawn(async move {
        run_read(router, job).await;
    });
}

async fn send(
    tx: &mpsc::Sender<Result<wire::ServerFrame, Status>>,
    request_id: u64,
    body: Out,
) -> Result<(), Status> {
    tx.send(Ok(wire::ServerFrame {
        request_id,
        body: Some(body),
    }))
    .await
    .map_err(|_| Status::cancelled("connection closed"))
}

#[cfg(test)]
mod transfer_regression_tests {
    use super::*;
    use prost::Message;
    use tokio::net::TcpListener;
    use tokio_stream::wrappers::{ReceiverStream, TcpListenerStream};
    use tonic::transport::{Endpoint, Server};
    use wire::{client_frame::Body as In, router_transition_client::RouterTransitionClient};

    #[test]
    fn candidate_snapshot_maps_precondition_to_not_ready() {
        let error = Status::failed_precondition("ownership root is not a concrete value");
        assert_eq!(
            candidate_snapshot_status(&error),
            wire::StatusCode::NotReady
        );
        let error = Status::internal("sqlite: disk I/O error");
        assert_eq!(
            candidate_snapshot_status(&error),
            wire::StatusCode::StorageError
        );
    }

    fn test_path() -> wire::Path {
        wire::Path {
            steps: vec![wire::PathStep {
                kind: wire::PathKind::Key as i32,
                key: "transfer-regression".into(),
                index: 0,
            }],
        }
    }

    async fn frame(
        rx: &mut mpsc::Receiver<wire::ServerFrame>,
        request_id: u64,
    ) -> wire::ServerFrame {
        loop {
            let frame = rx.recv().await.expect("server stream");
            if frame.request_id == request_id {
                return frame;
            }
        }
    }

    async fn upload(
        tx: &mpsc::Sender<wire::ClientFrame>,
        rx: &mut mpsc::Receiver<wire::ServerFrame>,
        request_id: u64,
        upload_id: u64,
        envelope: &[u8],
    ) -> wire::OperationTerminal {
        let split = envelope.len() / 2;
        for (index, data) in [envelope[..split].to_vec(), envelope[split..].to_vec()]
            .into_iter()
            .enumerate()
        {
            tx.send(wire::ClientFrame {
                request_id,
                body: Some(In::UploadPart(wire::UploadPart {
                    upload_id,
                    index: index as u64,
                    data,
                    last: index == 1,
                    total_bytes: envelope.len() as u64,
                })),
            })
            .await
            .unwrap();
        }
        match frame(rx, request_id).await.body.unwrap() {
            wire::server_frame::Body::Terminal(terminal) => terminal,
            other => panic!("expected upload terminal, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn real_tonic_sqlite_multipart_and_stale_retry_regression() {
        let _ = READ_BARRIER.set(ReadBarrier {
            reached: Notify::new(),
            release: Notify::new(),
        });
        let directory =
            std::env::temp_dir().join(format!("yami-transfer-regression-{}", std::process::id(),));
        let _ = std::fs::create_dir_all(&directory);
        let router = TransitionRouter::development_at(directory.join("session.db"), b"token");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server_router = router.clone();
        tokio::spawn(async move {
            Server::builder()
                .add_service(server_router.service())
                .serve_with_incoming(TcpListenerStream::new(listener))
                .await
                .unwrap();
        });

        let channel = Endpoint::from_shared(format!("http://{address}"))
            .unwrap()
            .connect()
            .await
            .unwrap();
        let (tx, input) = mpsc::channel(16);
        let mut client = RouterTransitionClient::new(channel);
        let mut stream = client
            .connect(ReceiverStream::new(input))
            .await
            .unwrap()
            .into_inner();
        let (frames, mut rx) = mpsc::channel(32);
        tokio::spawn(async move {
            while let Ok(Some(value)) = stream.message().await {
                if frames.send(value).await.is_err() {
                    break;
                }
            }
        });

        tx.send(wire::ClientFrame {
            request_id: 1,
            body: Some(In::Handshake(wire::Handshake {
                participant_id: "controller".into(),
                credential: b"token".to_vec(),
                role: wire::ParticipantRole::Controller as i32,
            })),
        })
        .await
        .unwrap();
        assert!(matches!(
            frame(&mut rx, 1).await.body,
            Some(wire::server_frame::Body::Handshake(_))
        ));

        let path = test_path();
        let large_a = serde_json::json!({"value": "A".repeat(160_000)});
        tx.send(wire::ClientFrame {
            request_id: 2,
            body: Some(In::Write(wire::AtomicWrite {
                edits: vec![],
                upload_bytes: 0,
                upload_id: 0,
                envelope: Some(wire::WriteEnvelope {
                    edits: vec![wire::AtomicEdit {
                        kind: wire::WriteKind::Replace as i32,
                        path: Some(path.clone()),
                        json: serde_json::to_vec(&large_a).unwrap(),
                        edit_index: 0,
                    }],
                }),
            })),
        })
        .await
        .unwrap();
        let initial_terminal = match frame(&mut rx, 2).await.body.unwrap() {
            wire::server_frame::Body::Terminal(terminal) => terminal,
            other => panic!("expected initial terminal, got {other:?}"),
        };
        assert_eq!(initial_terminal.status, wire::StatusCode::Ok as i32);

        tx.send(wire::ClientFrame {
            request_id: 3,
            body: Some(In::Read(wire::StateRead {
                selectors: vec![path.clone()],
            })),
        })
        .await
        .unwrap();
        READ_BARRIER.get().unwrap().reached.notified().await;

        let large_b = serde_json::json!({"value": "B".repeat(160_000)});
        let envelope = wire::WriteEnvelope {
            edits: vec![wire::AtomicEdit {
                kind: wire::WriteKind::Replace as i32,
                path: Some(path.clone()),
                json: serde_json::to_vec(&large_b).unwrap(),
                edit_index: 0,
            }],
        };
        let encoded = envelope.encode_to_vec();
        let uploaded = upload(&tx, &mut rx, 4, 77, &encoded).await;
        assert_eq!(uploaded.status, wire::StatusCode::Ok as i32);
        READ_BARRIER.get().unwrap().release.notify_one();
        assert!(matches!(
            frame(&mut rx, 3).await.body,
            Some(wire::server_frame::Body::ReadStale(_))
        ));
        READ_BARRIER.get().unwrap().reached.notified().await;
        READ_BARRIER.get().unwrap().release.notify_one();

        let mut result_bytes = Vec::new();
        loop {
            match frame(&mut rx, 3).await.body.unwrap() {
                wire::server_frame::Body::ReadPart(part) => result_bytes.extend(part.result_bytes),
                wire::server_frame::Body::Terminal(terminal) => {
                    assert_eq!(terminal.status, wire::StatusCode::Ok as i32);
                    assert_eq!(terminal.attempt, 2);
                    break;
                }
                other => panic!("unexpected retry frame: {other:?}"),
            }
        }
        let read = wire::ReadEnvelope::decode(result_bytes.as_slice()).unwrap();
        assert_eq!(read.results[0].json, serde_json::to_vec(&large_b).unwrap());

        let failed = tx
            .send(wire::ClientFrame {
                request_id: 5,
                body: Some(In::UploadPart(wire::UploadPart {
                    upload_id: 78,
                    index: 0,
                    data: vec![1],
                    last: true,
                    total_bytes: 2,
                })),
            })
            .await;
        assert!(failed.is_ok());
        let terminal = match frame(&mut rx, 5).await.body.unwrap() {
            wire::server_frame::Body::Terminal(terminal) => terminal,
            other => panic!("expected aborted-upload terminal, got {other:?}"),
        };
        assert_eq!(terminal.status, wire::StatusCode::ValidationFailed as i32);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[tokio::test]
    async fn real_tonic_controller_selected_migration_is_correlated_and_atomic() {
        let directory =
            std::env::temp_dir().join(format!("yami-migration-wire-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&directory);
        let router = TransitionRouter::development_at_with_modules(
            directory.join("session.db"),
            b"token",
            [
                ("worker-a".into(), b"a-token".to_vec()),
                ("worker-b".into(), b"b-token".to_vec()),
            ],
        );
        {
            let mut inner = router.inner.lock().unwrap();
            inner
                .storage
                .apply(&[
                    WriteOp::Replace {
                        path: vec![Segment::Key("worker-a".into())],
                        value: serde_json::json!({"before": 1}),
                    },
                    WriteOp::Replace {
                        path: vec![Segment::Key("worker-b".into())],
                        value: serde_json::json!({"keep": 2}),
                    },
                ])
                .unwrap();
            inner.registrations.insert(
                "worker-b".into(),
                Registration {
                    roots: vec![vec!["worker-b".into()]],
                    readable: vec![],
                    subscriptions: vec![],
                    ready: true,
                    versions: vec!["b-v1".into()],
                },
            );
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server_router = router.clone();
        tokio::spawn(async move {
            Server::builder()
                .add_service(server_router.service())
                .serve_with_incoming(TcpListenerStream::new(listener))
                .await
                .unwrap();
        });
        async fn connect(
            address: std::net::SocketAddr,
            id: &str,
            credential: &[u8],
            role: i32,
        ) -> (
            mpsc::Sender<wire::ClientFrame>,
            mpsc::Receiver<wire::ServerFrame>,
        ) {
            let channel = Endpoint::from_shared(format!("http://{address}"))
                .unwrap()
                .connect()
                .await
                .unwrap();
            let (tx, input) = mpsc::channel(32);
            let mut client = RouterTransitionClient::new(channel);
            let mut stream = client
                .connect(ReceiverStream::new(input))
                .await
                .unwrap()
                .into_inner();
            let (frames, rx) = mpsc::channel(64);
            tokio::spawn(async move {
                while let Ok(Some(value)) = stream.message().await {
                    if frames.send(value).await.is_err() {
                        break;
                    }
                }
            });
            tx.send(wire::ClientFrame {
                request_id: 1,
                body: Some(In::Handshake(wire::Handshake {
                    participant_id: id.into(),
                    credential: credential.to_vec(),
                    role,
                })),
            })
            .await
            .unwrap();
            (tx, rx)
        }
        let (controller_tx, mut controller_rx) = connect(
            address,
            "controller",
            b"token",
            wire::ParticipantRole::Controller as i32,
        )
        .await;
        let (module_tx, mut module_rx) = connect(
            address,
            "worker-a",
            b"a-token",
            wire::ParticipantRole::Module as i32,
        )
        .await;
        assert!(matches!(
            frame(&mut controller_rx, 1).await.body,
            Some(wire::server_frame::Body::Handshake(_))
        ));
        assert!(matches!(
            frame(&mut module_rx, 1).await.body,
            Some(wire::server_frame::Body::Handshake(_))
        ));
        module_tx
            .send(wire::ClientFrame {
                request_id: 2,
                body: Some(In::Register(wire::Register {
            module_id: "worker-a".into(),
                    ownership: Some(wire::Ownership {
                        roots: vec![wire::Path {
                            steps: vec![wire::PathStep {
                                kind: wire::PathKind::Key as i32,
                                key: "worker-a".into(),
                                index: 0,
                            }],
                        }],
                        ..Default::default()
                    }),
                    versions: Some(wire::VersionSet {
                        code_version: "a-v1".into(),
                        ..Default::default()
                    }),
                    initial_values: vec![],
                })),
            })
            .await
            .unwrap();
        assert!(matches!(
            frame(&mut module_rx, 2).await.body,
            Some(wire::server_frame::Body::Registration(_))
        ));
        module_tx
            .send(wire::ClientFrame {
                request_id: 3,
                body: Some(In::ModuleReady(wire::ModuleReady {})),
            })
            .await
            .unwrap();
        assert!(matches!(
            frame(&mut module_rx, 3).await.body,
            Some(wire::server_frame::Body::ModuleReady(_))
        ));
        controller_tx
            .send(wire::ClientFrame {
                request_id: 2,
                body: Some(In::Controller(wire::ControllerCommand {
                    kind: wire::ControllerCommandKind::Stop as i32,
                    ..Default::default()
                })),
            })
            .await
            .unwrap();
        let _ = frame(&mut controller_rx, 2).await;
        let checkpoint = frame(&mut module_rx, 0).await;
        let checkpoint_id = match checkpoint.body.unwrap() {
            wire::server_frame::Body::Checkpoint(request) => request.checkpoint_id,
            other => panic!("expected checkpoint request, got {other:?}"),
        };
        module_tx
            .send(wire::ClientFrame {
                request_id: 0,
                body: Some(In::CheckpointResponse(wire::CheckpointResponse {
                    checkpoint_id,
                    response: Some(wire::checkpoint_response::Response::CheckpointJson(
                        br#"{"cp":1}"#.to_vec(),
                    )),
                    format_version: "cp-v1".into(),
                })),
            })
            .await
            .unwrap();
        let stopped = frame(&mut controller_rx, 2).await;
        assert!(
            matches!(stopped.body, Some(wire::server_frame::Body::Controller(event)) if event.controller_state == wire::ControllerState::ControllerStopped as i32)
        );
        controller_tx
            .send(wire::ClientFrame {
                request_id: 3,
                body: Some(In::Controller(wire::ControllerCommand {
                    kind: wire::ControllerCommandKind::RequestCandidate as i32,
                    module_id: "worker-a".into(),
                    proposal_id: "p-1".into(),
                    ..Default::default()
                })),
            })
            .await
            .unwrap();
        let requested = frame(&mut controller_rx, 3).await;
        assert!(
            matches!(requested.body, Some(wire::server_frame::Body::Controller(event)) if event.status == wire::StatusCode::Ok as i32)
        );
        let candidate = frame(&mut module_rx, 0).await;
        let candidate = match candidate.body.unwrap() {
            wire::server_frame::Body::Migration(candidate) => candidate,
            other => panic!("expected candidate, got {other:?}"),
        };
        assert_eq!(candidate.router_input[0].json, br#"{"before":1}"#);
        module_tx
            .send(wire::ClientFrame {
                request_id: 4,
                body: Some(In::MigrationProposal(wire::MigrationProposal {
                    proposal_id: candidate.proposal_id.clone(),
                    module_id: "worker-a".into(),
                    current_values: vec![wire::InitialValue {
                        path: candidate.router_input[0].path.clone(),
                        json: br#"{"forged":true}"#.to_vec(),
                    }],
                    proposed_values: vec![wire::InitialValue {
                        path: candidate.router_input[0].path.clone(),
                        json: br#"{"after":3}"#.to_vec(),
                    }],
                    proposed_versions: Some(wire::VersionSet {
                        code_version: "a-v2".into(),
                        compatible_data_versions: vec!["a-v1".into()],
                        ..Default::default()
                    }),
                    proposed_checkpoint: vec![],
                    checkpoint: candidate.checkpoint.clone(),
                    proposed_ownership: Some(wire::Ownership {
                        roots: vec![candidate.router_input[0].path.clone().unwrap()],
                        ..Default::default()
                    }),
                    module_generation: 0,
                    controller_generation: 0,
                })),
            })
            .await
            .unwrap();
        let review = frame(&mut controller_rx, 0).await;
        assert!(matches!(
            review.body,
            Some(wire::server_frame::Body::MigrationReview(_))
        ));
        let _ = frame(&mut controller_rx, 0).await;
        let (module_generation, controller_generation) = {
            let inner = router.inner.lock().unwrap();
            (
                inner.peers["worker-a"].generation,
                inner.peers["controller"].generation,
            )
        };
        controller_tx
            .send(wire::ClientFrame {
                request_id: 5,
                body: Some(In::Controller(wire::ControllerCommand {
                    kind: wire::ControllerCommandKind::AdmitCandidate as i32,
                    module_id: "worker-b".into(),
                    proposal_id: "p-1".into(),
                    module_generation,
                    controller_generation,
                    ..Default::default()
                })),
            })
            .await
            .unwrap();
        let rejected = frame(&mut controller_rx, 5).await;
        assert!(
            matches!(rejected.body, Some(wire::server_frame::Body::Controller(event)) if event.status == wire::StatusCode::Conflict as i32)
        );
        {
            let inner = router.inner.lock().unwrap();
            assert!(inner.pending_migrations.contains_key("p-1"));
            assert!(
                matches!(inner.storage.read(&[Segment::Key("worker-a".into())]).unwrap(), ReadResult::Value(value) if value == serde_json::json!({"before": 1}))
            );
        }
        controller_tx
            .send(wire::ClientFrame {
                request_id: 6,
                body: Some(In::Controller(wire::ControllerCommand {
                    kind: wire::ControllerCommandKind::AdmitCandidate as i32,
                    module_id: "worker-a".into(),
                    proposal_id: "p-1".into(),
                    module_generation: module_generation + 1,
                    controller_generation,
                    ..Default::default()
                })),
            })
            .await
            .unwrap();
        let rejected = frame(&mut controller_rx, 6).await;
        assert!(
            matches!(rejected.body, Some(wire::server_frame::Body::Controller(event)) if event.status == wire::StatusCode::Conflict as i32)
        );
        controller_tx
            .send(wire::ClientFrame {
                request_id: 7,
                body: Some(In::Controller(wire::ControllerCommand {
                    kind: wire::ControllerCommandKind::AdmitCandidate as i32,
                    module_id: "worker-a".into(),
                    proposal_id: "p-1".into(),
                    module_generation,
                    controller_generation,
                    ..Default::default()
                })),
            })
            .await
            .unwrap();
        let approved = frame(&mut controller_rx, 7).await;
        assert!(
            matches!(approved.body, Some(wire::server_frame::Body::Controller(event)) if event.status == wire::StatusCode::Ok as i32)
        );
        {
            let inner = router.inner.lock().unwrap();
            assert!(!inner.pending_migrations.contains_key("p-1"));
            assert_eq!(inner.registrations["worker-a"].versions, vec!["a-v2"]);
            assert!(
                matches!(inner.storage.read(&[Segment::Key("worker-a".into())]).unwrap(), ReadResult::Value(value) if value == serde_json::json!({"after": 3}))
            );
            assert!(
                matches!(inner.storage.read(&[Segment::Key("worker-b".into())]).unwrap(), ReadResult::Value(value) if value == serde_json::json!({"keep": 2}))
            );
            let checkpoint = inner
                .storage
                .reader()
                .unwrap()
                .metadata("checkpoint:worker-a")
                .unwrap()
                .unwrap();
            assert!(checkpoint.contains("cp-v1"));
        }
        controller_tx
            .send(wire::ClientFrame {
                request_id: 8,
                body: Some(In::Controller(wire::ControllerCommand {
                    kind: wire::ControllerCommandKind::AdmitCandidate as i32,
                    module_id: "worker-a".into(),
                    proposal_id: "p-1".into(),
                    module_generation,
                    controller_generation,
                    ..Default::default()
                })),
            })
            .await
            .unwrap();
        let replay = frame(&mut controller_rx, 8).await;
        assert!(
            matches!(replay.body, Some(wire::server_frame::Body::Controller(event)) if event.status == wire::StatusCode::Conflict as i32)
        );
        let _ = std::fs::remove_dir_all(directory);
    }

    #[tokio::test]
    async fn real_tonic_stop_copy_reopens_checkpointed_data() {
        let directory =
            std::env::temp_dir().join(format!("yami-copy-generation-wire-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&directory);
        let source = directory.join("session.db");
        let archive_after_module_reconnect = directory.join("archive-module-reconnect.db");
        let archive_after_controller_reconnect = directory.join("archive-controller-reconnect.db");
        let router = TransitionRouter::development_at_with_modules(
            &source,
            b"controller-token",
            [("worker".into(), b"worker-token".to_vec())],
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server_router = router.clone();
        tokio::spawn(async move {
            Server::builder()
                .add_service(server_router.service())
                .serve_with_incoming(TcpListenerStream::new(listener))
                .await
                .unwrap();
        });

        async fn connect(
            address: std::net::SocketAddr,
            id: &str,
            credential: &[u8],
            role: i32,
        ) -> (
            mpsc::Sender<wire::ClientFrame>,
            mpsc::Receiver<wire::ServerFrame>,
        ) {
            let channel = Endpoint::from_shared(format!("http://{address}"))
                .unwrap()
                .connect()
                .await
                .unwrap();
            let (tx, input) = mpsc::channel(32);
            let mut client = RouterTransitionClient::new(channel);
            let mut stream = client
                .connect(ReceiverStream::new(input))
                .await
                .unwrap()
                .into_inner();
            let (frames, rx) = mpsc::channel(64);
            tokio::spawn(async move {
                while let Ok(Some(value)) = stream.message().await {
                    if frames.send(value).await.is_err() {
                        break;
                    }
                }
            });
            tx.send(wire::ClientFrame {
                request_id: 1,
                body: Some(In::Handshake(wire::Handshake {
                    participant_id: id.into(),
                    credential: credential.to_vec(),
                    role,
                })),
            })
            .await
            .unwrap();
            (tx, rx)
        }

        let (controller_tx, mut controller_rx) = connect(
            address,
            "controller",
            b"controller-token",
            wire::ParticipantRole::Controller as i32,
        )
        .await;
        let (module_tx, mut module_rx) = connect(
            address,
            "worker",
            b"worker-token",
            wire::ParticipantRole::Module as i32,
        )
        .await;
        assert!(matches!(
            frame(&mut controller_rx, 1).await.body,
            Some(wire::server_frame::Body::Handshake(_))
        ));
        assert!(matches!(
            frame(&mut module_rx, 1).await.body,
            Some(wire::server_frame::Body::Handshake(_))
        ));

        module_tx
            .send(wire::ClientFrame {
                request_id: 2,
                body: Some(In::Register(wire::Register {
                    module_id: "worker".into(),
                    ownership: Some(wire::Ownership {
                        roots: vec![wire::Path {
                            steps: vec![wire::PathStep {
                                kind: wire::PathKind::Key as i32,
                                key: "worker".into(),
                                index: 0,
                            }],
                        }],
                        ..Default::default()
                    }),
                    initial_values: vec![wire::InitialValue {
                        path: Some(wire::Path {
                            steps: vec![wire::PathStep {
                                kind: wire::PathKind::Key as i32,
                                key: "worker".into(),
                                index: 0,
                            }],
                        }),
                        json: br#"{"value":42}"#.to_vec(),
                    }],
                    ..Default::default()
                })),
            })
            .await
            .unwrap();
        assert!(matches!(
            frame(&mut module_rx, 2).await.body,
            Some(wire::server_frame::Body::Registration(result))
                if result.status == wire::StatusCode::Ok as i32
        ));
        module_tx
            .send(wire::ClientFrame {
                request_id: 3,
                body: Some(In::ModuleReady(wire::ModuleReady {})),
            })
            .await
            .unwrap();
        assert!(matches!(
            frame(&mut module_rx, 3).await.body,
            Some(wire::server_frame::Body::ModuleReady(_))
        ));

        controller_tx
            .send(wire::ClientFrame {
                request_id: 2,
                body: Some(In::Controller(wire::ControllerCommand {
                    kind: wire::ControllerCommandKind::Stop as i32,
                    ..Default::default()
                })),
            })
            .await
            .unwrap();
        let _ = frame(&mut controller_rx, 2).await;
        let checkpoint = frame(&mut module_rx, 0).await;
        let checkpoint_id = match checkpoint.body.unwrap() {
            wire::server_frame::Body::Checkpoint(request) => request.checkpoint_id,
            other => panic!("expected checkpoint request, got {other:?}"),
        };
        module_tx
            .send(wire::ClientFrame {
                request_id: 0,
                body: Some(In::CheckpointResponse(wire::CheckpointResponse {
                    checkpoint_id,
                    response: Some(wire::checkpoint_response::Response::CheckpointJson(
                        br#"{"checkpoint":7}"#.to_vec(),
                    )),
                    format_version: "cp-v1".into(),
                })),
            })
            .await
            .unwrap();
        let stopped = frame(&mut controller_rx, 2).await;
        assert!(matches!(
            stopped.body,
            Some(wire::server_frame::Body::Controller(event))
                if event.status == wire::StatusCode::Ok as i32
                    && event.controller_state == wire::ControllerState::ControllerStopped as i32
        ));

        // A module reconnect changes only that participant's generation.  The
        // original controller stream remains current and may still COPY.
        let (module_reconnect_tx, mut module_reconnect_rx) = connect(
            address,
            "worker",
            b"worker-token",
            wire::ParticipantRole::Module as i32,
        )
        .await;
        assert!(matches!(
            frame(&mut module_reconnect_rx, 1).await.body,
            Some(wire::server_frame::Body::Handshake(_))
        ));
        module_reconnect_tx
            .send(wire::ClientFrame {
                request_id: 2,
                body: Some(In::Register(wire::Register {
                    module_id: "worker".into(),
                    ownership: Some(wire::Ownership {
                        roots: vec![wire::Path {
                            steps: vec![wire::PathStep {
                                kind: wire::PathKind::Key as i32,
                                key: "worker".into(),
                                index: 0,
                            }],
                        }],
                        ..Default::default()
                    }),
                    ..Default::default()
                })),
            })
            .await
            .unwrap();
        assert!(matches!(
            frame(&mut module_reconnect_rx, 2).await.body,
            Some(wire::server_frame::Body::Registration(result))
                if result.status == wire::StatusCode::Ok as i32
        ));
        module_reconnect_tx
            .send(wire::ClientFrame {
                request_id: 3,
                body: Some(In::ModuleReady(wire::ModuleReady {})),
            })
            .await
            .unwrap();
        assert!(matches!(
            frame(&mut module_reconnect_rx, 3).await.body,
            Some(wire::server_frame::Body::ModuleReady(ack))
                if ack.status == wire::StatusCode::Ok as i32
        ));

        controller_tx
            .send(wire::ClientFrame {
                request_id: 3,
                body: Some(In::Controller(wire::ControllerCommand {
                    kind: wire::ControllerCommandKind::Copy as i32,
                    copy_target: archive_after_module_reconnect.to_string_lossy().into_owned(),
                    ..Default::default()
                })),
            })
            .await
            .unwrap();
        let copied = frame(&mut controller_rx, 3).await;
        assert!(matches!(
            copied.body,
            Some(wire::server_frame::Body::Controller(event))
                if event.status == wire::StatusCode::Ok as i32
        ));
        let reopened = Storage::open(&archive_after_module_reconnect).unwrap();
        assert_eq!(
            reopened.read(&[Segment::Key("worker".into())]).unwrap(),
            ReadResult::Value(serde_json::json!({"value": 42}))
        );
        drop(reopened);

        // A reconnect supersedes the old controller stream.  The stale stream
        // must fail before Storage::copy_verified can create its destination.
        let (replacement_tx, mut replacement_rx) = connect(
            address,
            "controller",
            b"controller-token",
            wire::ParticipantRole::Controller as i32,
        )
        .await;
        assert!(matches!(
            frame(&mut replacement_rx, 1).await.body,
            Some(wire::server_frame::Body::Handshake(_))
        ));

        controller_tx
            .send(wire::ClientFrame {
                request_id: 3,
                body: Some(In::Controller(wire::ControllerCommand {
                    kind: wire::ControllerCommandKind::Copy as i32,
                    copy_target: archive_after_controller_reconnect.to_string_lossy().into_owned(),
                    ..Default::default()
                })),
            })
            .await
            .unwrap();
        let copied = frame(&mut controller_rx, 3).await;
        assert!(matches!(
            copied.body,
            Some(wire::server_frame::Body::Controller(event))
                if event.status == wire::StatusCode::StorageError as i32
        ));
        assert!(!archive_after_controller_reconnect.exists());
        replacement_tx
            .send(wire::ClientFrame {
                request_id: 2,
                body: Some(In::Controller(wire::ControllerCommand {
                    kind: wire::ControllerCommandKind::Copy as i32,
                    copy_target: archive_after_controller_reconnect.to_string_lossy().into_owned(),
                    ..Default::default()
                })),
            })
            .await
            .unwrap();
        let copied = frame(&mut replacement_rx, 2).await;
        assert!(matches!(
            copied.body,
            Some(wire::server_frame::Body::Controller(event))
                if event.status == wire::StatusCode::Ok as i32
        ));
        let reopened = Storage::open(&archive_after_controller_reconnect).unwrap();
        assert_eq!(
            reopened
                .read(&[Segment::Key("worker".into())])
                .unwrap(),
            ReadResult::Value(serde_json::json!({"value": 42}))
        );
        assert!(reopened
            .reader()
            .unwrap()
            .metadata("checkpoint:worker")
            .unwrap()
            .is_some());
        drop(reopened);
        drop(router);
        let _ = std::fs::remove_dir_all(directory);
    }
}

#[cfg(test)]
mod module_transition_tests {
    use super::*;
    #[test]
    fn authenticated_module_removal_archive_keeps_other_module_branch() {
        let dir = std::env::temp_dir().join(format!("yami-module-remove-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let router = TransitionRouter::development_at_with_modules(
            dir.join("session.db"),
            b"controller",
            [
                (
                    "worker-a".into(),
                    b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_vec(),
                ),
                (
                    "worker-b".into(),
                    b"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_vec(),
                ),
            ],
        );
        let mut inner = router.inner.lock().unwrap();
        inner
            .storage
            .apply(&[
                WriteOp::Replace {
                    path: vec![Segment::Key("worker-a".into())],
                    value: serde_json::json!({"a": 1}),
                },
                WriteOp::Replace {
                    path: vec![Segment::Key("worker-b".into())],
                    value: serde_json::json!({"b": 2}),
                },
            ])
            .unwrap();
        inner.registrations.insert(
            "worker-a".into(),
            Registration {
                roots: vec![vec!["worker-a".into()]],
                readable: vec![],
                subscriptions: vec![],
                ready: true,
                versions: vec![],
            },
        );
        inner.registrations.insert(
            "worker-b".into(),
            Registration {
                roots: vec![vec!["worker-b".into()]],
                readable: vec![],
                subscriptions: vec![],
                ready: true,
                versions: vec![],
            },
        );
        archive_module_locked(&mut inner, "worker-a").unwrap();
        assert!(matches!(
            inner
                .storage
                .read(&[Segment::Key("worker-a".into())])
                .unwrap(),
            ReadResult::Missing
        ));
        assert!(matches!(
            inner
                .storage
                .read(&[Segment::Key("worker-b".into())])
                .unwrap(),
            ReadResult::Value(_)
        ));
        assert_eq!(
            inner
                .storage
                .reader()
                .unwrap()
                .metadata("module.worker-a.state")
                .unwrap()
                .as_deref(),
            Some("removed")
        );
        assert!(restore_module_locked(&mut inner, "worker-a").unwrap());
        assert!(matches!(
            inner
                .storage
                .read(&[Segment::Key("worker-a".into())])
                .unwrap(),
            ReadResult::Value(_)
        ));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn incompatible_return_prepares_no_restore_or_admission_mutation() {
        let dir =
            std::env::temp_dir().join(format!("yami-module-return-reject-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let router = TransitionRouter::development_at_with_modules(
            dir.join("session.db"),
            b"controller",
            [(
                "worker-a".into(),
                b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_vec(),
            )],
        );
        let mut inner = router.inner.lock().unwrap();
        inner
            .storage
            .apply(&[WriteOp::Replace {
                path: vec![Segment::Key("worker-a".into())],
                value: serde_json::json!({"before": true}),
            }])
            .unwrap();
        inner.registrations.insert(
            "worker-a".into(),
            Registration {
                roots: vec![vec!["worker-a".into()]],
                readable: vec![],
                subscriptions: vec![],
                ready: true,
                versions: vec!["data-1".into()],
            },
        );
        archive_module_locked(&mut inner, "worker-a").unwrap();
        inner
            .storage
            .apply_with_metadata(
                &[],
                &[
                    router_storage::MetadataUpdate {
                        key: "module.worker-a.return_allowed".into(),
                        value: "true".into(),
                    },
                    router_storage::MetadataUpdate {
                        key: "versions:worker-a".into(),
                        value: "[\"data-1\"]".into(),
                    },
                ],
            )
            .unwrap();
        inner.registrations.remove("worker-a");

        let offered = wire::VersionSet {
            code_version: "code-2".into(),
            compatible_data_versions: vec!["data-2".into()],
            migratable_data_versions: vec![],
        };
        assert!(compatible_return(&["data-1".into()], &offered).is_none());
        assert!(restore_module_ops_locked(&inner, "worker-a").unwrap().len() == 1);
        assert_eq!(
            inner
                .storage
                .reader()
                .unwrap()
                .metadata("module.worker-a.state")
                .unwrap()
                .as_deref(),
            Some("removed")
        );
        assert_eq!(
            inner
                .storage
                .reader()
                .unwrap()
                .metadata("module.worker-a.return_allowed")
                .unwrap()
                .as_deref(),
            Some("true")
        );
        assert_eq!(
            inner
                .storage
                .reader()
                .unwrap()
                .metadata("versions:worker-a")
                .unwrap()
                .as_deref(),
            Some("[\"data-1\"]")
        );
        assert!(matches!(
            inner
                .storage
                .read(&[Segment::Key("worker-a".into())])
                .unwrap(),
            ReadResult::Missing
        ));
        assert!(!inner.registrations.contains_key("worker-a"));
        drop(inner);
        let _ = std::fs::remove_dir_all(dir);
    }
}
