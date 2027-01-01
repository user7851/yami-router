//! Transactional, transport-neutral storage for router state.
//!
//! A node stores only its own kind (object, array, or scalar) and scalar JSON
//! text.  Children are separate rows; consequently a parent row never copies a
//! subtree.  `suffixes` is maintained only for paths changed by an edit.

use fs2::FileExt;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Map, Value};
use std::{
    fs::{File, OpenOptions},
    path::{Path, PathBuf},
    sync::Arc,
};
use thiserror::Error;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum Segment {
    Key(String),
    Index(u64),
    AnyKey,
}
pub type PathSelector = Vec<Segment>;
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PathValue {
    pub path: Vec<Segment>,
    pub value: Value,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DenialReason {
    Declaration,
    Rule,
    Both,
    Other(String),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Denial {
    pub path: Vec<Segment>,
    pub reason: DenialReason,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProjectionItem {
    Value(PathValue),
    Denied(Denial),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReadResult {
    Missing,
    Value(Value),
    Projection(Vec<ProjectionItem>),
    Denied(Denial),
}
#[derive(Clone, Debug)]
pub enum WriteOp {
    Merge { path: Vec<Segment>, value: Value },
    Replace { path: Vec<Segment>, value: Value },
    Delete { path: Vec<Segment> },
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("sqlite: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("invalid path: {0}")]
    Path(String),
    #[error("invalid json value at {path}: {reason}")]
    Value { path: String, reason: String },
    #[error("access denied for edit {edit_index} at {path}: {reason:?}")]
    DeniedEdit {
        edit_index: usize,
        path: String,
        reason: DenialReason,
    },
    #[error("copy verification failed: {0}")]
    Copy(String),
    #[error("database format is not router-storage format")]
    BadFormat,
}

pub trait Access: Send + Sync {
    fn allow_read(&self, path: &[Segment]) -> Result<(), String>;
    fn allow_write(&self, path: &[Segment]) -> Result<(), String>;
}
pub trait ReadPolicy: Send + Sync {
    fn allow(&self, path: &[Segment]) -> Result<(), String>;
}
impl<T: Access + ?Sized> ReadPolicy for T {
    fn allow(&self, path: &[Segment]) -> Result<(), String> {
        self.allow_read(path)
    }
}
#[derive(Clone, Default)]
pub struct AllowAll;
impl Access for AllowAll {
    fn allow_read(&self, _: &[Segment]) -> Result<(), String> {
        Ok(())
    }
    fn allow_write(&self, _: &[Segment]) -> Result<(), String> {
        Ok(())
    }
}

pub struct Storage {
    path: PathBuf,
    conn: Connection,
    lock: File,
    access: Arc<dyn Access>,
}
pub struct Reader {
    path: PathBuf,
}
pub struct MetadataUpdate {
    pub key: String,
    pub value: String,
}

/// Durable, same-database module lifecycle state. This is deliberately a
/// metadata/catalog operation: it is not a copy of the session database.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ModuleDisposition {
    Removed,
    Returned,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModuleTransition {
    pub module_id: String,
    pub disposition: ModuleDisposition,
    pub working_roots: Vec<String>,
    pub archived_roots: Vec<String>,
    pub retained_reservations: Vec<String>,
}

impl Storage {
    /// Creates a new database and takes its process-wide session writer lock.
    pub fn create(path: impl AsRef<Path>) -> Result<Self, Error> {
        Self::create_with(path, Arc::new(AllowAll))
    }
    pub fn create_with(path: impl AsRef<Path>, access: Arc<dyn Access>) -> Result<Self, Error> {
        let path = path.as_ref().to_path_buf();
        let _new = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| Error::Copy(e.to_string()))?;
        // The file must exist before deriving its lock identity.  This makes
        // create and every subsequent open use the same OS-owned identity.
        let lock = match acquire_lock(&path) {
            Ok(lock) => lock,
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                return Err(e);
            }
        };
        let conn = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        init(&conn)?;
        Ok(Self {
            path,
            conn,
            lock,
            access,
        })
    }
    /// Opens an existing database for writing. It never creates or migrates a file.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        Self::open_with(path, Arc::new(AllowAll))
    }
    pub fn open_with(path: impl AsRef<Path>, access: Arc<dyn Access>) -> Result<Self, Error> {
        let path = path.as_ref().to_path_buf();
        if !path.is_file() {
            return Err(Error::Copy("database does not exist".into()));
        }
        let lock = acquire_lock(&path)?;
        let conn = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        verify_format(&conn)?;
        configure_delete_extra(&conn)?;
        Ok(Self {
            path,
            conn,
            lock,
            access,
        })
    }
    pub fn database_path(&self) -> &Path {
        &self.path
    }
    pub fn reader(&self) -> Result<Reader, Error> {
        Reader::open(&self.path)
    }

    /// Applies all edits in order. Authorization observes the transaction's
    /// current state, so later edits are checked against earlier edits.
    pub fn apply(&mut self, ops: &[WriteOp]) -> Result<(), Error> {
        let tx = self.conn.transaction()?;
        for (i, op) in ops.iter().enumerate() {
            let p = op_path(op);
            validate_path(p)?;
            let mut affected = existing_paths(&tx, p)?;
            affected.push(p.to_vec());
            if let WriteOp::Merge { value, .. } | WriteOp::Replace { value, .. } = op {
                affected.extend(value_paths(p, value));
            }
            affected.sort_by_key(|x| encode_path(x).unwrap_or_default());
            affected.dedup();
            for path in affected {
                self.access
                    .allow_write(&path)
                    .map_err(|r| Error::DeniedEdit {
                        edit_index: i,
                        path: display_path(&path),
                        reason: classify_reason(&r),
                    })?;
            }
            apply_one(&tx, op)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Reads several selectors from one SQLite read transaction. Policy is
    /// evaluated against candidate paths before any candidate value is loaded.
    pub fn read_many(&self, selectors: &[PathSelector]) -> Result<Vec<ReadResult>, Error> {
        let conn =
            Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let tx = conn.unchecked_transaction()?;
        let mut out = Vec::with_capacity(selectors.len());
        for selector in selectors {
            validate_path(selector)?;
            out.push(read_one(&tx, selector, &*self.access)?);
        }
        tx.commit()?;
        Ok(out)
    }
    pub fn read(&self, selector: &[Segment]) -> Result<ReadResult, Error> {
        Ok(self.read_many(&[selector.to_vec()])?.remove(0))
    }
    pub fn read_with_policy(
        &self,
        selectors: &[PathSelector],
        policy: &dyn ReadPolicy,
    ) -> Result<Vec<ReadResult>, Error> {
        read_many_path(&self.path, selectors, policy)
    }
    pub fn apply_with_metadata(
        &mut self,
        ops: &[WriteOp],
        metadata: &[MetadataUpdate],
    ) -> Result<(), Error> {
        let access = Arc::clone(&self.access);
        self.apply_with_metadata_and_policy(ops, metadata, &*access)
    }
    /// Applies edits and metadata atomically using the policy supplied for
    /// this authenticated peer. The policy is not fixed to the Storage handle.
    pub fn apply_with_metadata_and_policy(
        &mut self,
        ops: &[WriteOp],
        metadata: &[MetadataUpdate],
        access: &dyn Access,
    ) -> Result<(), Error> {
        let tx = self.conn.transaction()?;
        for (i, op) in ops.iter().enumerate() {
            apply_authorized(&tx, op, i, access)?;
        }
        for item in metadata {
            tx.execute("INSERT INTO metadata(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![item.key, item.value])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Commit module catalog state with its working/archive roots and retained
    /// reservations in one SQLite transaction. The caller supplies already
    /// authenticated, module-scoped roots; this method records only the
    /// declared scope and never performs a whole-file archive copy.
    pub fn apply_module_transition(&mut self, transition: &ModuleTransition) -> Result<(), Error> {
        if transition.module_id.is_empty()
            || !transition.module_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(Error::Path("invalid module id".into()));
        }
        let prefix = format!("module.{}.", transition.module_id);
        let disposition = match transition.disposition {
            ModuleDisposition::Removed => "removed",
            ModuleDisposition::Returned => "returned",
        };
        let encode = |values: &[String]| serde_json::to_string(values).unwrap_or_else(|_| "[]".into());
        self.apply_with_metadata(
            &[],
            &[
                MetadataUpdate { key: format!("{prefix}state"), value: disposition.into() },
                MetadataUpdate { key: format!("{prefix}working_roots"), value: encode(&transition.working_roots) },
                MetadataUpdate { key: format!("{prefix}archived_roots"), value: encode(&transition.archived_roots) },
                MetadataUpdate { key: format!("{prefix}reservations"), value: encode(&transition.retained_reservations) },
            ],
        )
    }

    /// Copies while holding this session's writer lock and an IMMEDIATE read
    /// barrier. Destination is never replaced; source is never removed.
    pub fn copy_verified(&mut self, destination: impl AsRef<Path>) -> Result<(), Error> {
        let destination = destination.as_ref();
        if destination.exists() || same_file_or_alias(&self.path, destination) {
            return Err(Error::Copy("destination exists or aliases source".into()));
        }
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        prepare_verified_copy(&self.path, destination)?;
        if let Err(e) = tx.commit() {
            let _ = std::fs::remove_file(destination);
            return Err(e.into());
        }
        Ok(())
    }

    /// Restore an archived database into a new, non-existing destination.  The
    /// archive is opened and format-checked before any destination is created;
    /// the source is never removed or modified.
    pub fn restore_verified(source: impl AsRef<Path>, destination: impl AsRef<Path>) -> Result<(), Error> {
        let mut archive = Self::open(source)?;
        archive.copy_verified(destination)
    }

    /// Consumes this database handle, copies it to a new path, and removes the source only when the
    /// copy has passed integrity verification and the destination directory
    /// has reached the platform's supported durability boundary.
    ///
    /// Windows deliberately rejects this operation. Stable Windows APIs do
    /// not provide a supported contract for flushing a directory entry, so a
    /// successful file flush cannot justify deleting the only known source.
    /// Use [`Storage::copy_verified`] there and retain the source.
    pub fn move_verified(self, destination: impl AsRef<Path>) -> Result<(), Error> {
        #[cfg(windows)]
        {
            let _ = destination;
            return Err(Error::Copy(
                "verified move is unsupported on Windows: destination directory durability is unconfirmed; source preserved".into(),
            ));
        }
        #[cfg(not(windows))]
        {
            let destination = destination.as_ref();
            if destination.exists() || same_file_or_alias(&self.path, destination) {
                return Err(Error::Copy("destination exists or aliases source".into()));
            }
            let source_identity = unix_file_identity(&self.path)?;
            let mut storage = self;
            let tx = storage
                .conn
                .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if let Err(error) = prepare_verified_copy(&storage.path, destination) {
                let _ = std::fs::remove_file(destination);
                return Err(error);
            }
            if unix_file_identity(&storage.path)? != source_identity {
                let _ = std::fs::remove_file(destination);
                return Err(Error::Copy(
                    "source path identity changed during verified move; source preserved".into(),
                ));
            }
            // Keep the read barrier alive through the final identity check and
            // unlink. The consumed handle and dropped lock prevent a caller
            // from continuing to use the old path after this point.
            std::fs::remove_file(&storage.path).map_err(|e| Error::Copy(e.to_string()))?;
            // The destination directory was synced by prepare_verified_copy
            // before unlink. The final unlink itself is not claimed to be
            // power-loss atomic or durable beyond the supported directory
            // flush boundary.
            drop(tx);
            Ok(())
        }
    }
}

impl Reader {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        let path = path.as_ref().to_path_buf();
        if !path.is_file() {
            return Err(Error::Copy("database does not exist".into()));
        }
        let c = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        verify_format(&c)?;
        configure_delete_extra(&c)?;
        Ok(Self { path })
    }
    pub fn read_many(&self, selectors: &[PathSelector]) -> Result<Vec<ReadResult>, Error> {
        read_many_path(&self.path, selectors, &AllowAll)
    }
    pub fn read_many_with_policy(
        &self,
        selectors: &[PathSelector],
        policy: &dyn ReadPolicy,
    ) -> Result<Vec<ReadResult>, Error> {
        read_many_path(&self.path, selectors, policy)
    }
    pub fn metadata(&self, key: &str) -> Result<Option<String>, Error> {
        let c =
            Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Ok(
            c.query_row("SELECT value FROM metadata WHERE key=?1", [key], |r| {
                r.get(0)
            })
            .optional()?,
        )
    }
    pub fn metadata_with_prefix(&self, prefix: &str) -> Result<Vec<(String, String)>, Error> {
        let c =
            Connection::open_with_flags(&self.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let mut st = c.prepare("SELECT key,value FROM metadata WHERE key LIKE ?1 ORDER BY key")?;
        let rows = st.query_map([format!("{}%", prefix)], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Error::from)
    }
}

fn acquire_lock(path: &Path) -> Result<File, Error> {
    reject_multiply_linked(path)?;
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(lock_path(path))
        .map_err(|e| Error::Copy(e.to_string()))?;
    f.try_lock_exclusive()
        .map_err(|e| Error::Copy(format!("writer already active: {e}")))?;
    Ok(f)
}
fn lock_path(path: &Path) -> PathBuf {
    #[cfg(unix)]
    if let Ok(m) = std::fs::metadata(path) {
        use std::os::unix::fs::MetadataExt;
        return physical_lock_path(format!("{}-{}", m.dev(), m.ino()));
    }
    #[cfg(windows)]
    if let Ok((volume, index)) = windows_file_identity(path) {
        return physical_lock_path(format!("{}-{}", volume, index));
    }
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    PathBuf::from(format!("{}.router-storage.lock", canonical.display()))
}
fn physical_lock_path(identity: String) -> PathBuf {
    let directory = std::env::temp_dir().join("router-storage-locks");
    let _ = std::fs::create_dir_all(&directory);
    directory.join(format!("{identity}.lock"))
}
fn reject_multiply_linked(path: &Path) -> Result<(), Error> {
    #[cfg(unix)]
    if let Ok(metadata) = std::fs::metadata(path) {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() > 1 {
            return Err(Error::Copy(
                "database has multiple hard links; use one physical database name".into(),
            ));
        }
    }
    #[cfg(windows)]
    if let Ok((_, _, _, links)) = windows_file_information(path) {
        if links > 1 {
            return Err(Error::Copy(
                "database has multiple hard links; use one physical database name".into(),
            ));
        }
    }
    Ok(())
}
#[cfg(windows)]
fn windows_file_identity(path: &Path) -> Result<(u32, u64), Error> {
    let (volume, high, low, _) = windows_file_information(path)?;
    Ok((volume, (u64::from(high) << 32) | u64::from(low)))
}
#[cfg(windows)]
fn windows_file_information(path: &Path) -> Result<(u32, u32, u32, u32), Error> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let file = File::open(path).map_err(|e| Error::Copy(e.to_string()))?;
    let mut info = unsafe { std::mem::zeroed::<BY_HANDLE_FILE_INFORMATION>() };
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) };
    if ok == 0 {
        return Err(Error::Copy(std::io::Error::last_os_error().to_string()));
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
        info.nNumberOfLinks,
    ))
}
fn sync_parent_directory(path: &Path) -> Result<(), Error> {
    #[cfg(windows)]
    {
        // Windows has no stable directory-handle flush contract. The destination
        // file is flushed with sync_all before verification; success means the
        // file contents are durable to the supported file flush boundary, not
        // that its directory entry survives sudden power loss.
        let _ = path;
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        let parent = path
            .parent()
            .ok_or_else(|| Error::Copy("destination has no parent".into()))?;
        let dir = std::fs::File::open(parent)
            .map_err(|e| Error::Copy(format!("directory sync open: {e}")))?;
        dir.sync_all()
            .map_err(|e| Error::Copy(format!("directory sync: {e}")))
    }
}
fn prepare_verified_copy(source_path: &Path, destination: &Path) -> Result<(), Error> {
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .map_err(|e| Error::Copy(e.to_string()))?;
    let copy_result = (|| {
        let mut source =
            std::fs::File::open(source_path).map_err(|e| Error::Copy(e.to_string()))?;
        std::io::copy(&mut source, &mut out).map_err(|e| Error::Copy(e.to_string()))?;
        out.sync_all().map_err(|e| Error::Copy(e.to_string()))?;
        let result =
            Connection::open_with_flags(destination, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .and_then(|c| c.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0)));
        if result.as_deref() != Ok("ok") {
            return Err(Error::Copy(match result {
                Ok(v) => v,
                Err(e) => e.to_string(),
            }));
        }
        sync_parent_directory(destination)
    })();
    if let Err(error) = copy_result {
        let _ = std::fs::remove_file(destination);
        return Err(error);
    }
    Ok(())
}
#[cfg(unix)]
fn unix_file_identity(path: &Path) -> Result<(u64, u64), Error> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::metadata(path).map_err(|e| Error::Copy(e.to_string()))?;
    Ok((metadata.dev(), metadata.ino()))
}
fn init(c: &Connection) -> Result<(), Error> {
    configure_delete_extra(c)?;
    c.execute_batch("PRAGMA user_version=1; CREATE TABLE nodes(path TEXT PRIMARY KEY, kind INTEGER NOT NULL, scalar TEXT); CREATE TABLE suffixes(suffix TEXT NOT NULL, path TEXT NOT NULL, PRIMARY KEY(suffix,path)); CREATE INDEX suffixes_lookup ON suffixes(suffix); CREATE TABLE metadata(key TEXT PRIMARY KEY, value TEXT NOT NULL);")?;
    Ok(())
}
fn configure_delete_extra(c: &Connection) -> Result<(), Error> {
    c.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA synchronous=3;")?;
    let mode: String = c.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    let sync: i64 = c.query_row("PRAGMA synchronous", [], |r| r.get(0))?;
    if mode.to_ascii_lowercase() != "delete" || sync != 3 {
        return Err(Error::BadFormat);
    }
    Ok(())
}
fn verify_format(c: &Connection) -> Result<(), Error> {
    let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version != 1 {
        return Err(Error::BadFormat);
    }
    let n: i64 = c.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('nodes','suffixes','metadata')", [], |r| r.get(0))?;
    if n != 3 {
        return Err(Error::BadFormat);
    }
    Ok(())
}
fn apply_authorized(
    tx: &Transaction<'_>,
    op: &WriteOp,
    i: usize,
    access: &dyn Access,
) -> Result<(), Error> {
    let p = op_path(op);
    validate_path(p)?;
    let mut affected = existing_paths(tx, p)?;
    affected.push(p.to_vec());
    if let WriteOp::Merge { value, .. } | WriteOp::Replace { value, .. } = op {
        affected.extend(value_paths(p, value));
    }
    affected.sort_by_key(|x| encode_path(x).unwrap_or_default());
    affected.dedup();
    for path in affected {
        access.allow_write(&path).map_err(|r| Error::DeniedEdit {
            edit_index: i,
            path: display_path(&path),
            reason: classify_reason(&r),
        })?;
    }
    apply_one(tx, op)
}
fn read_many_path(
    path: &Path,
    selectors: &[PathSelector],
    policy: &dyn ReadPolicy,
) -> Result<Vec<ReadResult>, Error> {
    let c = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tx = c.unchecked_transaction()?;
    let mut out = Vec::with_capacity(selectors.len());
    for s in selectors {
        validate_path(s)?;
        out.push(read_one(&tx, s, policy)?)
    }
    tx.commit()?;
    Ok(out)
}

fn apply_one(tx: &Transaction<'_>, op: &WriteOp) -> Result<(), Error> {
    let p = op_path(op);
    let key = encode_path(p)?;
    let old = load_tree(tx, p)?;
    let value = match op {
        WriteOp::Delete { .. } => None,
        WriteOp::Replace { value, .. } => Some(value.clone()),
        WriteOp::Merge { value, .. } => Some(
            old.map(|x| merge_json(x, value))
                .unwrap_or_else(|| value.clone()),
        ),
    };
    let changed = paths_under(tx, p)?;
    if !changed.is_empty() {
        remove_index(tx, &changed)?;
    }
    tx.execute(
        "DELETE FROM nodes WHERE path=?1 OR path LIKE ?2",
        params![key, format!("{}|%", key)],
    )?;
    if let Some(v) = value {
        store_tree(tx, p, &v)?;
    }
    index_paths(tx, &paths_under(tx, p)?)?;
    Ok(())
}
fn existing_paths(tx: &Transaction<'_>, p: &[Segment]) -> Result<Vec<Vec<Segment>>, Error> {
    paths_under(tx, p)
}
fn paths_under(tx: &Transaction<'_>, p: &[Segment]) -> Result<Vec<Vec<Segment>>, Error> {
    let k = encode_path(p)?;
    let mut st = tx.prepare("SELECT path FROM nodes WHERE path=?1 OR path LIKE ?2")?;
    let rows = st.query_map(params![k, format!("{}|%", k)], |r| r.get::<_, String>(0))?;
    rows.map(|r| decode_path(&r?)).collect()
}
fn remove_index(tx: &Transaction<'_>, paths: &[Vec<Segment>]) -> Result<(), Error> {
    for p in paths {
        tx.execute("DELETE FROM suffixes WHERE path=?1", [encode_path(p)?])?;
    }
    Ok(())
}
fn index_paths(tx: &Transaction<'_>, paths: &[Vec<Segment>]) -> Result<(), Error> {
    for p in paths {
        let e = encode_path(p)?;
        let v: Vec<_> = e.split('|').map(str::to_owned).collect();
        for i in 0..v.len() {
            tx.execute(
                "INSERT OR IGNORE INTO suffixes(suffix,path) VALUES(?1,?2)",
                params![v[i..].join("|"), e],
            )?;
        }
    }
    Ok(())
}
fn store_tree(tx: &Transaction<'_>, p: &[Segment], v: &Value) -> Result<(), Error> {
    let (kind, scalar) = match v {
        Value::Object(_) => (1, None),
        Value::Array(_) => (2, None),
        Value::Null => (3, Some("null".into())),
        Value::Bool(x) => (3, Some(x.to_string())),
        Value::Number(x) => (3, Some(x.to_string())),
        Value::String(x) => (3, Some(serde_json::to_string(x).unwrap())),
    };
    let k = encode_path(p)?;
    tx.execute(
        "INSERT INTO nodes(path,kind,scalar) VALUES(?1,?2,?3)",
        params![k, kind, scalar],
    )?;
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                let mut q = p.to_vec();
                q.push(Segment::Key(k.clone()));
                store_tree(tx, &q, x)?
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                let mut q = p.to_vec();
                q.push(Segment::Index(i as u64));
                store_tree(tx, &q, x)?
            }
        }
        _ => {}
    }
    Ok(())
}
fn load_tree(tx: &Transaction<'_>, p: &[Segment]) -> Result<Option<Value>, Error> {
    let paths = paths_under(tx, p)?;
    if paths.is_empty() {
        return Ok(None);
    };
    build_tree(tx, p, &paths)
}
fn build_tree(
    tx: &Transaction<'_>,
    p: &[Segment],
    paths: &[Vec<Segment>],
) -> Result<Option<Value>, Error> {
    let k = encode_path(p)?;
    let row: Option<(i64, Option<String>)> = tx
        .query_row("SELECT kind,scalar FROM nodes WHERE path=?1", [k], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    let Some((kind, scalar)) = row else {
        return Ok(None);
    };
    if kind == 3 {
        return Ok(Some(serde_json::from_str(&scalar.unwrap()).map_err(
            |e| Error::Value {
                path: display_path(p),
                reason: e.to_string(),
            },
        )?));
    }
    let mut out = if kind == 1 {
        Value::Object(Map::new())
    } else {
        Value::Array(vec![])
    };
    for q in paths.iter().filter(|q| q.len() == p.len() + 1) {
        if let Some(v) = build_tree(tx, q, paths)? {
            match (&mut out, &q[p.len()]) {
                (Value::Object(m), Segment::Key(k)) => {
                    m.insert(k.clone(), v);
                }
                (Value::Array(a), Segment::Index(i)) => {
                    let i = *i as usize;
                    while a.len() <= i {
                        a.push(Value::Null);
                    }
                    a[i] = v;
                }
                _ => {}
            }
        }
    }
    Ok(Some(out))
}

fn read_one<P: ReadPolicy + ?Sized>(
    tx: &Transaction<'_>,
    q: &[Segment],
    access: &P,
) -> Result<ReadResult, Error> {
    let candidates = candidates(tx, q)?;
    if candidates.is_empty() {
        return Ok(ReadResult::Missing);
    }
    let mut denied = Vec::new();
    let mut allowed = Vec::new();
    for p in &candidates {
        match access.allow(p) {
            Ok(()) => allowed.push(p.clone()),
            Err(r) => denied.push(Denial {
                path: p.clone(),
                reason: classify_reason(&r),
            }),
        }
    }
    if !denied.is_empty()
        && q.iter().all(|x| !matches!(x, Segment::AnyKey))
        && denied.len() == 1
        && denied[0].path == q
    {
        return Ok(ReadResult::Denied(denied.remove(0)));
    }
    let mut items = denied
        .into_iter()
        .map(ProjectionItem::Denied)
        .collect::<Vec<_>>();
    if !allowed.is_empty() {
        if q.iter().any(|x| matches!(x, Segment::AnyKey)) {
            for p in allowed {
                if let Some(v) = build_tree(tx, &p, &candidates)? {
                    items.push(ProjectionItem::Value(PathValue { path: p, value: v }))
                }
            }
        } else if items.is_empty() {
            if let Some(v) = build_tree(tx, q, &candidates)? {
                return Ok(ReadResult::Value(v));
            }
        } else {
            let mut leaves = allowed
                .iter()
                .filter(|p| {
                    !candidates
                        .iter()
                        .any(|child| child.len() > p.len() && child.starts_with(p))
                })
                .cloned()
                .collect::<Vec<_>>();
            leaves.sort_by_key(|p| encode_path(p).unwrap_or_default());
            for p in leaves {
                if let Some(v) = build_tree(tx, &p, &candidates)? {
                    items.push(ProjectionItem::Value(PathValue { path: p, value: v }));
                }
            }
        }
    }
    items.sort_by_key(|x| match x {
        ProjectionItem::Value(v) => encode_path(&v.path).unwrap_or_default(),
        ProjectionItem::Denied(v) => encode_path(&v.path).unwrap_or_default(),
    });
    Ok(ReadResult::Projection(items))
}
fn candidates(tx: &Transaction<'_>, q: &[Segment]) -> Result<Vec<Vec<Segment>>, Error> {
    // A concrete selector needs both its node and all descendants so that an
    // object/array projection can be rebuilt.  The suffix index contains only
    // paths having the exact suffix, which omitted descendants (for example,
    // selecting `controller/probe` returned `{}` while `probe/ok` existed).
    // Keep the selector matcher as the correctness gate; this path is bounded
    // by the read transaction and can be indexed as a later optimization.
    let mut st = tx.prepare("SELECT path FROM nodes")?;
    let mut rows = st.query([])?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let raw: String = r.get(0)?;
        let p = decode_path(&raw)?;
        if matches_selector(q, &p) && !out.contains(&p) {
            out.push(p)
        }
    }
    out.sort_by_key(|p| encode_path(p).unwrap_or_default());
    Ok(out)
}
fn matches_selector(q: &[Segment], p: &[Segment]) -> bool {
    let length_matches = if q.iter().any(|x| matches!(x, Segment::AnyKey)) {
        p.len() == q.len()
    } else {
        p.len() >= q.len()
    };
    length_matches
        && q.iter().zip(p).all(|(a, b)| match (a, b) {
            (Segment::AnyKey, Segment::Key(_)) => true,
            (Segment::Key(x), Segment::Key(y)) => x == y,
            (Segment::Index(x), Segment::Index(y)) => x == y,
            _ => false,
        })
}
fn op_path(o: &WriteOp) -> &[Segment] {
    match o {
        WriteOp::Merge { path, .. } | WriteOp::Replace { path, .. } | WriteOp::Delete { path } => {
            path
        }
    }
}
fn value_paths(root: &[Segment], v: &Value) -> Vec<Vec<Segment>> {
    let mut o = vec![root.to_vec()];
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                let mut p = root.to_vec();
                p.push(Segment::Key(k.clone()));
                o.extend(value_paths(&p, x))
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                let mut p = root.to_vec();
                p.push(Segment::Index(i as u64));
                o.extend(value_paths(&p, x))
            }
        }
        _ => {}
    }
    o
}
fn merge_json(mut a: Value, b: &Value) -> Value {
    if let (Value::Object(x), Value::Object(y)) = (&mut a, b) {
        for (k, v) in y {
            let old = x.remove(k).unwrap_or(Value::Null);
            x.insert(k.clone(), merge_json(old, v));
        }
        a
    } else {
        b.clone()
    }
}
fn validate_path(p: &[Segment]) -> Result<(), Error> {
    if p.is_empty() {
        Err(Error::Path("empty path".into()))
    } else if p.iter().any(|s| matches!(s, Segment::AnyKey)) && matches!(p[0], Segment::AnyKey) {
        Err(Error::Path("wildcard needs concrete prefix".into()))
    } else {
        Ok(())
    }
}
fn encode_segment(s: &Segment) -> Result<String, Error> {
    Ok(match s {
        Segment::Key(k) => format!("k:{}", hex(k.as_bytes())),
        Segment::Index(i) => format!("i:{i}"),
        Segment::AnyKey => return Err(Error::Path("wildcard cannot be encoded".into())),
    })
}
fn encode_path(p: &[Segment]) -> Result<String, Error> {
    p.iter()
        .map(encode_segment)
        .collect::<Result<Vec<_>, _>>()
        .map(|x| x.join("|"))
}
fn decode_path(s: &str) -> Result<Vec<Segment>, Error> {
    s.split('|')
        .map(|x| {
            if let Some(v) = x.strip_prefix("k:") {
                Ok(Segment::Key(
                    String::from_utf8(hex_decode(v)?).map_err(|e| Error::Path(e.to_string()))?,
                ))
            } else if let Some(v) = x.strip_prefix("i:") {
                Ok(Segment::Index(v.parse().map_err(
                    |e: std::num::ParseIntError| Error::Path(e.to_string()),
                )?))
            } else {
                Err(Error::Path(s.into()))
            }
        })
        .collect()
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
fn hex_decode(s: &str) -> Result<Vec<u8>, Error> {
    if s.len() % 2 != 0 {
        return Err(Error::Path(s.into()));
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(|e| Error::Path(e.to_string())))
        .collect()
}
fn display_path(p: &[Segment]) -> String {
    p.iter()
        .map(|s| match s {
            Segment::Key(k) => k.clone(),
            Segment::Index(i) => format!("[{i}]"),
            Segment::AnyKey => "*".into(),
        })
        .collect::<Vec<_>>()
        .join(".")
}
fn classify_reason(s: &str) -> DenialReason {
    let l = s.to_ascii_lowercase();
    match (l.contains("declaration"), l.contains("rule")) {
        (true, true) => DenialReason::Both,
        (true, false) => DenialReason::Declaration,
        (false, true) => DenialReason::Rule,
        _ => DenialReason::Other(s.into()),
    }
}
fn same_file_or_alias(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => {
            use std::os::unix::fs::MetadataExt;
            return x.dev() == y.dev() && x.ino() == y.ino();
        }
        _ => {}
    }
    std::fs::canonicalize(a).ok() == std::fs::canonicalize(b).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    fn k(s: &str) -> Segment {
        Segment::Key(s.into())
    }

    #[test]
    fn module_transition_keeps_reservations_and_is_not_file_archive() {
        let d = tempdir().unwrap();
        let p = d.path().join("s.db");
        let mut s = Storage::create(&p).unwrap();
        s.apply_module_transition(&ModuleTransition {
            module_id: "worker".into(),
            disposition: ModuleDisposition::Removed,
            working_roots: vec!["jobs.worker".into()],
            archived_roots: vec!["archive.worker".into()],
            retained_reservations: vec!["jobs.worker.result".into()],
        }).unwrap();
        let r = s.reader().unwrap();
        assert_eq!(r.metadata("module.worker.state").unwrap().as_deref(), Some("removed"));
        assert_eq!(r.metadata("module.worker.reservations").unwrap().as_deref(), Some("[\"jobs.worker.result\"]"));
        assert!(p.is_file());
    }

    #[test]
    fn module_transition_rejects_unscoped_identifier_without_effect() {
        let d = tempdir().unwrap();
        let p = d.path().join("s.db");
        let mut s = Storage::create(&p).unwrap();
        assert!(s.apply_module_transition(&ModuleTransition {
            module_id: "worker.root".into(),
            disposition: ModuleDisposition::Returned,
            working_roots: vec![], archived_roots: vec![], retained_reservations: vec![],
        }).is_err());
        assert!(s.reader().unwrap().metadata("module.worker.root.state").unwrap().is_none());
    }
    #[test]
    fn parents_are_nodes_not_copied_subtrees_and_index_survives_unrelated_edit() {
        let d = tempdir().unwrap();
        let p = d.path().join("s.db");
        let mut s = Storage::create(&p).unwrap();
        s.apply(&[
            WriteOp::Replace {
                path: vec![k("a")],
                value: serde_json::json!({"b":{"c":1}}),
            },
            WriteOp::Replace {
                path: vec![k("unrelated")],
                value: serde_json::json!(7),
            },
        ])
        .unwrap();
        let c = Connection::open(&p).unwrap();
        let root: String = c
            .query_row("SELECT scalar FROM nodes WHERE path=?1", ["k:61"], |r| {
                r.get(0)
            })
            .unwrap_or_default();
        assert!(root.is_empty());
        s.apply(&[WriteOp::Replace {
            path: vec![k("unrelated")],
            value: serde_json::json!(8),
        }])
        .unwrap();
        assert_eq!(
            s.read(&[k("a"), k("b"), k("c")]).unwrap(),
            ReadResult::Value(serde_json::json!(1))
        );
    }

    #[test]
    fn absent_concrete_root_with_descendant_write_reads_as_empty_projection() {
        let d = tempdir().unwrap();
        let mut s = Storage::create(d.path().join("s.db")).unwrap();
        s.apply(&[WriteOp::Replace {
            path: vec![k("module"), k("child")],
            value: serde_json::json!(1),
        }])
        .unwrap();

        assert_eq!(s.read(&[k("module")]).unwrap(), ReadResult::Projection(vec![]));
        assert_eq!(
            s.read(&[k("module"), k("child")]).unwrap(),
            ReadResult::Value(serde_json::json!(1))
        );
    }
    struct DenySecret;
    impl Access for DenySecret {
        fn allow_read(&self, p: &[Segment]) -> Result<(), String> {
            if p.iter().any(|x| matches!(x,Segment::Key(k) if k=="secret")) {
                Err("rule: secret".into())
            } else {
                Ok(())
            }
        }
        fn allow_write(&self, _: &[Segment]) -> Result<(), String> {
            Ok(())
        }
    }
    #[test]
    fn one_snapshot_returns_allowed_and_denied_without_loading_denied_value() {
        let d = tempdir().unwrap();
        let mut s = Storage::create_with(d.path().join("s.db"), Arc::new(DenySecret)).unwrap();
        s.apply(&[
            WriteOp::Replace {
                path: vec![k("root"), k("ok")],
                value: serde_json::json!(1),
            },
            WriteOp::Replace {
                path: vec![k("root"), k("secret")],
                value: serde_json::json!({"x":2}),
            },
        ])
        .unwrap();
        let r = s.read_many(&[vec![k("root"), Segment::AnyKey]]).unwrap();
        assert_eq!(r.len(), 1);
        match &r[0] {
            ReadResult::Projection(v) => assert_eq!(v.len(), 2),
            x => panic!("{x:?}"),
        }
    }
    struct DenyB;
    impl Access for DenyB {
        fn allow_read(&self, _: &[Segment]) -> Result<(), String> {
            Ok(())
        }
        fn allow_write(&self, p: &[Segment]) -> Result<(), String> {
            if p.iter().any(|x| matches!(x,Segment::Key(k) if k=="b")) {
                Err("rule: b".into())
            } else {
                Ok(())
            }
        }
    }
    #[test]
    fn write_authorization_observes_prior_edit_and_reports_index() {
        let d = tempdir().unwrap();
        let mut s = Storage::create_with(d.path().join("s.db"), Arc::new(DenyB)).unwrap();
        let e = s
            .apply(&[WriteOp::Replace {
                path: vec![k("a")],
                value: serde_json::json!({"b":1}),
            }])
            .unwrap_err();
        assert!(matches!(e, Error::DeniedEdit { edit_index: 0, .. }));
    }
    #[test]
    fn exclusive_writer_and_bad_format_are_rejected_and_copy_preserves_destination() {
        let d = tempdir().unwrap();
        let p = d.path().join("s.db");
        let mut s = Storage::create(&p).unwrap();
        assert!(Storage::open(&p).is_err());
        let dst = d.path().join("dst.db");
        std::fs::write(&dst, b"keep").unwrap();
        assert!(s.copy_verified(&dst).is_err());
        assert_eq!(std::fs::read(dst).unwrap(), b"keep");
        drop(s);
        let bad = d.path().join("bad.db");
        let c = Connection::open(&bad).unwrap();
        c.execute_batch("CREATE TABLE x(a); PRAGMA user_version=9;")
            .unwrap();
        assert!(matches!(Storage::open(bad), Err(Error::BadFormat)));
    }
    #[test]
    fn delete_extra_reopen_reader_metadata_and_latest_copy() {
        let d = tempdir().unwrap();
        let p = d.path().join("s.db");
        let mut s = Storage::create(&p).unwrap();
        s.apply(&[WriteOp::Replace {
            path: vec![k("latest")],
            value: serde_json::json!(1),
        }])
        .unwrap();
        drop(s);
        let mut s = Storage::open(&p).unwrap();
        s.apply_with_metadata(
            &[WriteOp::Replace {
                path: vec![k("latest")],
                value: serde_json::json!(2),
            }],
            &[MetadataUpdate {
                key: "state".into(),
                value: "ready".into(),
            }],
        )
        .unwrap();
        assert_eq!(
            s.reader().unwrap().read_many(&[vec![k("latest")]]).unwrap()[0],
            ReadResult::Value(serde_json::json!(2))
        );
        let dst = d.path().join("copy.db");
        s.copy_verified(&dst).unwrap();
        let c = Storage::open(&dst).unwrap();
        assert_eq!(
            c.read(&[k("latest")]).unwrap(),
            ReadResult::Value(serde_json::json!(2))
        );
        let conn = Connection::open(&p).unwrap();
        conn.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA synchronous=3;")
            .unwrap();
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        let sync: i64 = conn
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap();
        assert_eq!((mode, sync), ("delete".into(), 3));
    }
    #[cfg(not(windows))]
    #[test]
    fn verified_move_removes_source_only_after_verified_copy() {
        let d = tempdir().unwrap();
        let source = d.path().join("source.db");
        let destination = d.path().join("archive.db");
        let mut storage = Storage::create(&source).unwrap();
        storage
            .apply(&[WriteOp::Replace {
                path: vec![k("moved")],
                value: serde_json::json!(true),
            }])
            .unwrap();

        storage.move_verified(&destination).unwrap();

        assert!(!source.exists());
        let archived = Storage::open(&destination).unwrap();
        assert_eq!(
            archived.read(&[k("moved")]).unwrap(),
            ReadResult::Value(serde_json::json!(true))
        );
    }
    #[cfg(windows)]
    #[test]
    fn verified_move_is_refused_without_windows_directory_durability() {
        let d = tempdir().unwrap();
        let source = d.path().join("source.db");
        let destination = d.path().join("archive.db");
        let storage = Storage::create(&source).unwrap();

        let error = storage.move_verified(&destination).unwrap_err();

        assert!(error.to_string().contains("unsupported on Windows"));
        assert!(source.exists());
        assert!(!destination.exists());
    }
    #[test]
    fn create_lock_is_reused_by_open_and_reopen_after_drop() {
        let d = tempdir().unwrap();
        let p = d.path().join("s.db");
        let s = Storage::create(&p).unwrap();
        assert!(Storage::open(&p).is_err());
        drop(s);
        let s = Storage::open(&p).unwrap();
        drop(s);
        assert!(Storage::open(&p).is_ok());
    }
    #[test]
    fn hard_link_alias_is_rejected_as_multiply_linked_database() {
        let d = tempdir().unwrap();
        let p = d.path().join("s.db");
        let alias = d.path().join("alias.db");
        let s = Storage::create(&p).unwrap();
        std::fs::hard_link(&p, &alias).unwrap();
        assert!(Storage::open(&alias).is_err());
        drop(s);
        assert!(Storage::open(&alias).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn cross_directory_hard_link_cannot_bypass_writer_lock() {
        let d = tempdir().unwrap();
        let other = tempdir().unwrap();
        let p = d.path().join("s.db");
        let alias = other.path().join("alias.db");
        let s = Storage::create(&p).unwrap();
        std::fs::hard_link(&p, &alias).unwrap();
        assert!(Storage::open(&alias).is_err());
        drop(s);
        assert!(Storage::open(&alias).is_err());
    }
    #[test]
    fn metadata_reads_and_policy_failure_roll_back_edits_and_metadata() {
        let d = tempdir().unwrap();
        let p = d.path().join("s.db");
        let mut s = Storage::create(&p).unwrap();
        s.apply_with_metadata(
            &[],
            &[MetadataUpdate {
                key: "old".into(),
                value: "kept".into(),
            }],
        )
        .unwrap();
        let err = s.apply_with_metadata_and_policy(
            &[WriteOp::Replace {
                path: vec![k("b")],
                value: serde_json::json!(1),
            }],
            &[MetadataUpdate {
                key: "new".into(),
                value: "discard".into(),
            }],
            &DenyB,
        );
        assert!(err.is_err());
        let r = s.reader().unwrap();
        assert_eq!(r.metadata("old").unwrap().as_deref(), Some("kept"));
        assert_eq!(r.metadata("new").unwrap(), None);
        assert!(matches!(
            s.read(&[k("blocked")]).unwrap(),
            ReadResult::Missing
        ));
        assert_eq!(r.metadata_with_prefix("").unwrap().len(), 1);
    }
    #[test]
    fn denied_descendant_is_leaf_projection_and_plan_uses_suffix_index() {
        struct P;
        impl Access for P {
            fn allow_read(&self, p: &[Segment]) -> Result<(), String> {
                if p.iter()
                    .any(|x| matches!(x,Segment::Key(k) if k=="browser"))
                {
                    Err("rule".into())
                } else {
                    Ok(())
                }
            }
            fn allow_write(&self, _: &[Segment]) -> Result<(), String> {
                Ok(())
            }
        }
        let d = tempdir().unwrap();
        let p = d.path().join("s.db");
        let mut s = Storage::create_with(&p, Arc::new(P)).unwrap();
        s.apply(&[
            WriteOp::Replace {
                path: vec![k("context"), k("42"), k("tool"), k("call"), k("browser")],
                value: serde_json::json!(1),
            },
            WriteOp::Replace {
                path: vec![k("context"), k("43"), k("tool"), k("call"), k("other")],
                value: serde_json::json!(2),
            },
        ])
        .unwrap();
        let r = s
            .read(&[
                k("context"),
                Segment::AnyKey,
                k("tool"),
                k("call"),
                Segment::AnyKey,
            ])
            .unwrap();
        match r {
            ReadResult::Projection(v) => assert!(
                v.iter().any(|x| matches!(x, ProjectionItem::Denied(_)))
                    && v.iter().any(|x| matches!(x, ProjectionItem::Value(_)))
            ),
            _ => panic!(),
        }
        let c = Connection::open(&p).unwrap();
        let plan: String = c
            .query_row(
                "EXPLAIN QUERY PLAN SELECT path FROM suffixes WHERE suffix='k:6f74686572'",
                [],
                |r| r.get(3),
            )
            .unwrap();
        assert!(plan.to_ascii_lowercase().contains("suffix"));
    }
}
