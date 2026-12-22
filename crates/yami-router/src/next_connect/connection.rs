use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

use tokio::{
    task::JoinSet,
    time::{Instant, sleep_until},
};

use super::*;
use crate::{
    next_routing::{Change, ChangeError, ChangeStatus, PreparedChange},
    state_codec::{self, CommandError},
    upload_staging::{PartStatus, UploadError, UploadStaging},
};

use wire::{CancelStatus, ErrorCode};

#[cfg(all(test, windows))]
#[path = "scheduling_tests.rs"]
mod scheduling_tests;

type Small = Arc<wire::ServerFrame>;
const MAX_OPERATIONS: usize = 64;
const MAX_READ_SPOOL_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ACTIVE_READ_SPOOLS: usize = 2;
static NEXT_SPOOL: AtomicU64 = AtomicU64::new(1);

pub(super) struct Connection {
    router: NextRouter,
    accepted: Accepted,
    high_water: u64,
    pending: BTreeMap<u64, Operation>,
    results: VecDeque<u64>,
    prefer_result: bool,
    workers: JoinSet<Work>,
    active_spools: usize,
}

struct Operation {
    kind: Kind,
    deadline: Option<Instant>,
    result: Option<ResultParts>,
}

enum Kind {
    Read,
    Upload(UploadStaging),
    PreparingUpload,
    InlineWrite,
    Other,
    Committed { upload: bool },
}

struct ResultParts {
    spool: ReadSpool,
    index: u64,
    offset: u64,
    chunk: Option<wire::Chunk>,
}

struct ReadSpool {
    path: PathBuf,
    len: u64,
}
impl Drop for ReadSpool {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Clone)]
struct Edit {
    json: Arc<Vec<u8>>,
    delete: bool,
}

enum Work {
    Read(u64, Result<ReadSpool, CommandError>),
    ReadChunk(u64, Result<wire::Chunk, ErrorCode>),
    Edit(u64, Edit, (u64, u64), EditResult),
    Change(u64, Result<PreparedChange, ErrorCode>),
    Publish(u64, Result<(Arc<wire::ServerFrame>, Value), ErrorCode>),
    Match(u64, Arc<wire::ServerFrame>, Value, u64, Vec<Session>),
    Call(u64, Result<wire::Call, ErrorCode>),
    Complete(u64, Result<wire::Complete, ErrorCode>),
}

type EditResult = Result<(SharedState, Vec<u8>), CommandError>;

impl Connection {
    pub(super) fn new(router: NextRouter, accepted: Accepted) -> Self {
        Self {
            router,
            accepted,
            high_water: 0,
            pending: BTreeMap::new(),
            results: VecDeque::new(),
            prefer_result: false,
            workers: JoinSet::new(),
            active_spools: 0,
        }
    }

    pub(super) async fn run(
        mut self,
        mut incoming: Streaming<wire::ClientFrame>,
        mut small: mpsc::Receiver<Small>,
        out: mpsc::Sender<Outbound>,
        stop: Stop,
    ) {
        let mut stopped = stop.subscribe();
        let mut waiting_small = None;
        let mut yielded_at_limit = false;
        let outcome = loop {
            // Keep at most one lookahead small frame and one writer slot. The
            // result deque contains IDs, not encoded parts.
            if waiting_small.is_none() {
                waiting_small = small.try_recv().ok();
            }
            // Give a woken response task a chance to drain an occupied slot
            // before more local work overflows the small queue. Do this at
            // most once per slot; a stalled peer still hits the same limit.
            if !yielded_at_limit
                && waiting_small.is_some()
                && small.len() == SMALL_QUEUE
                && out.capacity() == 0
            {
                yielded_at_limit = true;
                tokio::task::yield_now().await;
            }
            let drain_full =
                waiting_small.is_some() && small.len() == SMALL_QUEUE && out.capacity() != 0;
            let call_deadline = self
                .router
                .owner
                .lock()
                .unwrap()
                .call_deadline(&self.accepted.session);
            let deadline = self
                .pending
                .values()
                .filter_map(|op| op.deadline)
                .chain(call_deadline)
                .min();
            let transition = tokio::select! {
                _ = out.closed() => break Ok(()),
                _ = stopped.wait_for(|value| value.is_some()) => break Ok(()),
                inbound = incoming.message(), if !drain_full => match inbound {
                    Ok(Some(frame)) => self.receive(frame),
                    Ok(None) => break Ok(()),
                    Err(error) => break Err(error),
                },
                work = self.workers.join_next(), if !drain_full && !self.workers.is_empty() => match work {
                    Some(Ok(work)) => self.complete(work),
                    _ => Err(Status::internal("request worker failed")),
                },
                _ = wait_deadline(deadline), if !drain_full => self.expire(),
                msg = small.recv(), if waiting_small.is_none() => {
                    waiting_small = msg;
                    Ok(())
                },
                slot = out.reserve(), if waiting_small.is_some() || !self.results.is_empty() => {
                    let Ok(slot) = slot else { break Ok(()); };
                    if let Some(frame) = self.next_outbound(&mut waiting_small) {
                        slot.send(Ok(frame));
                        yielded_at_limit = false;
                    }
                    Ok(())
                }
            };
            if let Err(error) = transition {
                break Err(error);
            }
        };
        // Forget this generation before releasing pending work. CPU workers
        // operate on detached inputs, and only this driver can commit.
        self.router
            .owner
            .lock()
            .unwrap()
            .disconnect(&self.accepted.session);
        if let Err(error) = outcome {
            stop.send_if_modified(|current| {
                if current.is_none() {
                    *current = Some(error);
                    true
                } else {
                    false
                }
            });
        }
    }

    fn receive(
        &mut self,
        wire::ClientFrame {
            request_id: id,
            body,
        }: wire::ClientFrame,
    ) -> Result<(), Status> {
        let body = body.ok_or_else(|| Status::invalid_argument("missing frame body"))?;
        if let Input::UploadPart(chunk) = body {
            return self.upload_part(id, chunk);
        }
        if id <= self.high_water || matches!(body, Input::Hello(_)) {
            return Err(Status::invalid_argument(
                "invalid new request ID or unexpected hello",
            ));
        }
        self.high_water = id;
        match body {
            Input::Cancel(cancel) => self.cancel(id, cancel.target_id),
            Input::Activate(activate) => {
                self.router.owner.lock().unwrap().activate(
                    &self.accepted.session,
                    id,
                    activate.operations,
                );
                Ok(())
            }
            _ if !self.admit_work()? => self.error(id, ErrorCode::ResourceExhausted),
            Input::Call(call) => {
                self.begin(id, Kind::Other, false);
                self.workers
                    .spawn_blocking(move || Work::Call(id, prepare_call(call)));
                Ok(())
            }
            Input::Complete(complete) => {
                self.begin(id, Kind::Other, false);
                self.workers
                    .spawn_blocking(move || Work::Complete(id, prepare_complete(complete)));
                Ok(())
            }
            Input::StateRead(read) => {
                if self.active_spools >= MAX_ACTIVE_READ_SPOOLS {
                    return self.error(id, ErrorCode::ResourceExhausted);
                }
                self.active_spools += 1;
                self.begin(id, Kind::Read, true);
                let version = self.router.owner.lock().unwrap().state_version();
                self.workers.spawn_blocking(move || {
                    Work::Read(
                        id,
                        read_to_spool(&version.materialize().snapshot(), &read.json),
                    )
                });
                Ok(())
            }
            Input::StateWrite(write) => match write.input {
                Some(wire::state_write::Input::Json(json)) => self.start_edit(id, json, false),
                Some(wire::state_write::Input::UploadBytes(bytes)) => {
                    match UploadStaging::new(bytes) {
                        Ok(staging) => {
                            self.begin(id, Kind::Upload(staging), true);
                            Ok(())
                        }
                        Err(error) => self.error(id, upload_error(error)),
                    }
                }
                None => self.error(id, ErrorCode::InvalidCommand),
            },
            Input::StateDelete(delete) => self.start_edit(id, delete.json, true),
            Input::SubscriptionChange(change) => {
                self.begin(id, Kind::Other, false);
                self.workers
                    .spawn_blocking(move || Work::Change(id, prepare_change(change)));
                Ok(())
            }
            Input::Publish(publish) => {
                self.begin(id, Kind::Other, false);
                let sender = self.accepted.clone();
                self.workers.spawn_blocking(move || {
                    Work::Publish(id, prepare_publish(&sender, publish.json))
                });
                Ok(())
            }
            Input::Hello(_) | Input::UploadPart(_) => unreachable!("handled above"),
        }
    }

    fn admit_work(&mut self) -> Result<bool, Status> {
        // A ready inbound frame can win select over job completion. Reap
        // already finished work before rejecting at the admission boundary.
        // Bound the sweep even when completing one phase starts another.
        for _ in 0..self.workers.len() {
            if self.pending.len() < MAX_OPERATIONS && self.workers.len() < MAX_OPERATIONS {
                break;
            }
            let Some(work) = self.workers.try_join_next() else {
                break;
            };
            self.complete(work.map_err(|_| Status::internal("request worker failed"))?)?;
        }
        Ok(self.pending.len() < MAX_OPERATIONS && self.workers.len() < MAX_OPERATIONS)
    }

    fn begin(&mut self, id: u64, kind: Kind, timeout: bool) {
        self.pending.insert(
            id,
            Operation {
                kind,
                deadline: timeout.then(|| Instant::now() + self.router.idle),
                result: None,
            },
        );
    }

    fn start_edit(&mut self, id: u64, json: Vec<u8>, delete: bool) -> Result<(), Status> {
        self.begin(
            id,
            if delete {
                Kind::Other
            } else {
                Kind::InlineWrite
            },
            false,
        );
        self.edit(
            id,
            Edit {
                json: Arc::new(json),
                delete,
            },
        );
        Ok(())
    }

    fn edit(&mut self, id: u64, edit: Edit) {
        let version = self.router.owner.lock().unwrap().state_version();
        self.workers.spawn_blocking(move || {
            let revisions = version.revisions;
            let mut state = version.materialize();
            let json = if edit.delete {
                state_codec::delete(&mut state, &edit.json)
            } else {
                state_codec::write(&mut state, &edit.json)
            };
            Work::Edit(id, edit, revisions, json.map(|json| (state, json)))
        });
    }

    fn match_publication(&mut self, id: u64, frame: Arc<wire::ServerFrame>, document: Value) {
        let (routing, revision) = {
            let owner = self.router.owner.lock().unwrap();
            (owner.routing.clone(), owner.routing_revision)
        };
        self.workers.spawn_blocking(move || {
            let recipients = routing.recipients(&document);
            Work::Match(id, frame, document, revision, recipients)
        });
    }

    fn upload_part(&mut self, id: u64, chunk: wire::Chunk) -> Result<(), Status> {
        if id == 0 || id > self.high_water {
            return Err(Status::invalid_argument(
                "upload part without prior request",
            ));
        }
        let Some(op) = self.pending.get_mut(&id) else {
            return Ok(());
        };
        if op
            .deadline
            .is_some_and(|deadline| deadline <= Instant::now())
            && matches!(&op.kind, Kind::Upload(_) | Kind::PreparingUpload)
        {
            self.forget(id);
            return self.error(id, ErrorCode::TransferTimeout);
        }
        let staging = match &mut op.kind {
            Kind::Upload(staging) => staging,
            Kind::PreparingUpload => return self.failed(id, ErrorCode::InvalidMultipart),
            Kind::Committed { upload: true } => return Ok(()),
            _ => {
                return Err(Status::invalid_argument(
                    "upload part for another active operation",
                ));
            }
        };
        match staging.push(chunk.index, &chunk.data, chunk.last) {
            Ok(status) => {
                op.deadline = Some(Instant::now() + self.router.idle);
                if status == PartStatus::Complete {
                    let json = staging.take_document().expect("complete staging");
                    op.kind = Kind::PreparingUpload;
                    self.edit(
                        id,
                        Edit {
                            json: Arc::new(json),
                            delete: false,
                        },
                    );
                }
                Ok(())
            }
            Err(error) => self.failed(id, upload_error(error)),
        }
    }

    fn cancel(&mut self, id: u64, target: u64) -> Result<(), Status> {
        if target == 0 || target >= id {
            return self.error(id, ErrorCode::InvalidCommand);
        }
        {
            let mut owner = self.router.owner.lock().unwrap();
            owner.expire_calls(&self.accepted.session, Instant::now());
            if owner.has_call(&self.accepted.session, target) {
                owner.send(
                    &self.accepted.session,
                    id,
                    Body::CancelAck(wire::CancelAck {
                        status: CancelStatus::NotCancellable as i32,
                    }),
                );
                return Ok(());
            }
        }
        let timed_out = self.pending.get(&target).is_some_and(|op| {
            op.deadline
                .is_some_and(|deadline| deadline <= Instant::now())
        });
        if timed_out {
            self.failed(target, ErrorCode::TransferTimeout)?;
        }
        let status = match self.pending.get(&target).map(|op| &op.kind) {
            None | Some(Kind::Committed { .. }) => CancelStatus::NotActive,
            Some(Kind::Other) => CancelStatus::NotCancellable,
            Some(_) => {
                self.forget(target);
                self.error(target, ErrorCode::Cancelled)?;
                CancelStatus::Cancelled
            }
        };
        self.send_small(
            id,
            Body::CancelAck(wire::CancelAck {
                status: status as i32,
            }),
        )
    }

    fn expire(&mut self) -> Result<(), Status> {
        let now = Instant::now();
        self.router
            .owner
            .lock()
            .unwrap()
            .expire_calls(&self.accepted.session, now);
        let expired: Vec<_> = self
            .pending
            .iter()
            .filter_map(|(&id, op)| op.deadline.filter(|deadline| *deadline <= now).map(|_| id))
            .collect();
        for id in expired {
            self.forget(id);
            self.error(id, ErrorCode::TransferTimeout)?;
        }
        Ok(())
    }

    fn forget(&mut self, id: u64) {
        if self
            .pending
            .remove(&id)
            .is_some_and(|op| matches!(op.kind, Kind::Read))
        {
            self.active_spools = self.active_spools.saturating_sub(1);
        }
        self.results.retain(|queued| *queued != id);
    }

    fn complete(&mut self, work: Work) -> Result<(), Status> {
        let id = match &work {
            Work::Read(id, _)
            | Work::ReadChunk(id, _)
            | Work::Edit(id, ..)
            | Work::Change(id, _)
            | Work::Publish(id, _)
            | Work::Call(id, _)
            | Work::Complete(id, _)
            | Work::Match(id, ..) => *id,
        };
        let Some(op) = self.pending.get(&id) else {
            return Ok(());
        };
        if op
            .deadline
            .is_some_and(|deadline| deadline <= Instant::now())
        {
            self.forget(id);
            return self.error(id, ErrorCode::TransferTimeout);
        }
        match work {
            Work::Call(_, result) => match result {
                Ok(call) => {
                    self.forget(id);
                    self.router
                        .owner
                        .lock()
                        .unwrap()
                        .call(&self.accepted.session, id, call);
                }
                Err(error) => self.failed(id, error)?,
            },
            Work::Complete(_, result) => match result {
                Ok(complete) => {
                    self.forget(id);
                    self.router.owner.lock().unwrap().complete_call(
                        &self.accepted.session,
                        id,
                        complete,
                    );
                }
                Err(error) => self.failed(id, error)?,
            },
            Work::Read(_, result) => match result {
                Ok(spool) => self.ready_result(id, spool),
                Err(error) => self.failed(id, command_error(error))?,
            },
            Work::ReadChunk(_, result) => match result {
                Ok(chunk) => {
                    if let Some(parts) = self.pending.get_mut(&id).and_then(|op| op.result.as_mut())
                    {
                        parts.chunk = Some(chunk);
                        self.results.push_back(id);
                    }
                }
                Err(error) => self.failed(id, error)?,
            },
            Work::Edit(_, edit, revisions, result) => match result {
                Ok((state, json)) => {
                    let mut owner = self.router.owner.lock().unwrap();
                    if !owner.active(&self.accepted.session) {
                        return Err(Status::aborted("session no longer active"));
                    }
                    if revisions != owner.revisions() {
                        drop(owner);
                        drop(state);
                        self.edit(id, edit);
                        return Ok(());
                    }
                    let previous = std::mem::replace(&mut owner.state, state);
                    owner.state_revision += 1;
                    let op = self.pending.get_mut(&id).unwrap();
                    op.kind = Kind::Committed {
                        upload: matches!(op.kind, Kind::PreparingUpload),
                    };
                    op.deadline = None;
                    drop(owner);
                    drop(previous);
                    match spool_bytes(&json) {
                        Ok(spool) => self.ready_result(id, spool),
                        Err(error) => self.failed(id, command_error(error))?,
                    }
                }
                Err(error) => self.failed(id, command_error(error))?,
            },
            Work::Change(_, result) => match result {
                Ok(change) => {
                    let status = {
                        let mut owner = self.router.owner.lock().unwrap();
                        if !owner.active(&self.accepted.session) {
                            return Ok(());
                        }
                        if change.incoming_selector().is_some_and(|selector| {
                            !owner.peers[self.accepted.session.participant()]
                                .access
                                .allows_subscribe(selector)
                        }) {
                            drop(owner);
                            return self.failed(id, ErrorCode::PermissionDenied);
                        }
                        let status = owner.routing.apply(&self.accepted.session, change);
                        if status == Ok(ChangeStatus::Ok) {
                            owner.routing_revision += 1;
                        }
                        status
                    };
                    match status {
                        Ok(status) => {
                            self.forget(id);
                            let status = match status {
                                ChangeStatus::Ok => wire::ChangeStatus::Ok,
                                ChangeStatus::NoChange => wire::ChangeStatus::NoChange,
                                ChangeStatus::NotFound => wire::ChangeStatus::NotFound,
                            };
                            self.send_small(
                                id,
                                Body::ChangeAck(wire::ChangeAck {
                                    status: status as i32,
                                }),
                            )?;
                        }
                        Err(error) => self.failed(id, change_error(error))?,
                    }
                }
                Err(error) => self.failed(id, error)?,
            },
            Work::Publish(_, result) => match result {
                Ok((frame, document)) => self.match_publication(id, frame, document),
                Err(error) => self.failed(id, error)?,
            },
            Work::Match(_, delivery, document, revision, recipients) => {
                let mut owner = self.router.owner.lock().unwrap();
                if !owner.active(&self.accepted.session) {
                    return Err(Status::aborted("session no longer active"));
                }
                if revision != owner.routing_revision {
                    drop(owner);
                    self.match_publication(id, delivery, document);
                    return Ok(());
                }
                let channel = classify_publication(&document);
                if !owner.peers[self.accepted.session.participant()]
                    .access
                    .allows_publish(channel)
                {
                    drop(owner);
                    return self.failed(id, ErrorCode::PermissionDenied);
                }
                let ack = owner.publish(recipients, delivery, channel);
                drop(owner);
                self.forget(id);
                self.send_small(id, Body::PublishAck(ack))?;
            }
        }
        Ok(())
    }

    fn ready_result(&mut self, id: u64, spool: ReadSpool) {
        self.pending.get_mut(&id).unwrap().result = Some(ResultParts {
            spool,
            index: 0,
            offset: 0,
            chunk: None,
        });
        self.read_chunk(id);
    }

    fn read_chunk(&mut self, id: u64) {
        let Some(parts) = self.pending.get(&id).and_then(|op| op.result.as_ref()) else {
            return;
        };
        let path = parts.spool.path.clone();
        let len = parts.spool.len;
        let index = parts.index;
        let offset = parts.offset;
        let preferred = self.router.part_bytes;
        self.workers.spawn_blocking(move || {
            Work::ReadChunk(
                id,
                read_spool_chunk(path, len, offset, index, id, preferred),
            )
        });
    }

    fn failed(&mut self, id: u64, error: ErrorCode) -> Result<(), Status> {
        self.forget(id);
        self.error(id, error)
    }

    fn error(&self, id: u64, error: ErrorCode) -> Result<(), Status> {
        self.send_small(
            id,
            Body::RequestError(wire::RequestError { code: error as i32 }),
        )
    }

    fn send_small(&self, id: u64, body: Body) -> Result<(), Status> {
        self.router
            .owner
            .lock()
            .unwrap()
            .send(&self.accepted.session, id, body);
        Ok(())
    }

    fn next_outbound(&mut self, small: &mut Option<Small>) -> Option<wire::ServerFrame> {
        if (!self.prefer_result || self.results.is_empty())
            && let Some(frame) = small.take()
        {
            self.prefer_result = true;
            return Some(Arc::unwrap_or_clone(frame));
        }
        let id = self.results.pop_front()?;
        let op = self.pending.get_mut(&id).unwrap();
        if op
            .deadline
            .is_some_and(|deadline| deadline <= Instant::now())
        {
            self.forget(id);
            return Some(frame(
                id,
                Body::RequestError(wire::RequestError {
                    code: ErrorCode::TransferTimeout as i32,
                }),
            ));
        }
        let parts = op.result.as_mut().unwrap();
        let chunk = parts.chunk.take()?;
        parts.offset += chunk.data.len() as u64;
        parts.index += 1;
        if chunk.last {
            self.forget(id);
        } else {
            if op.deadline.is_some() {
                op.deadline = Some(Instant::now() + self.router.idle);
            }
            self.results.push_back(id);
            self.read_chunk(id);
        }
        self.prefer_result = false;
        Some(frame(id, Body::ResultPart(chunk)))
    }
}

#[cfg(test)]
#[tokio::test]
async fn admission_reaps_finished_publications_before_rejecting() {
    let router = NextRouter::new(
        BTreeMap::from([(
            "publisher".into(),
            "test-only-token-for-admission-0000".into(),
        )]),
        BTreeMap::from([("publisher".into(), Access::owner())]),
        1024,
        Duration::from_secs(15),
    );
    let (small, mut replies) = mpsc::channel(SMALL_QUEUE);
    let (stop, _) = watch::channel(None);
    let (accepted, _) = router
        .owner
        .lock()
        .unwrap()
        .admit(
            wire::Hello {
                participant: "publisher".into(),
                token: "test-only-token-for-admission-0000".into(),
            },
            small,
            stop,
        )
        .unwrap();
    let revision = router.owner.lock().unwrap().routing_revision;
    let mut connection = Connection::new(router, accepted);
    let (release, released) = watch::channel(false);
    let mut tasks = Vec::new();
    for id in 1..=MAX_OPERATIONS as u64 {
        connection.begin(id, Kind::Other, false);
        let mut released = released.clone();
        let document = serde_json::json!({"sample": true});
        let delivery = Arc::new(delivery(
            &connection.accepted,
            b"{\"sample\":true}".to_vec(),
        ));
        tasks.push(connection.workers.spawn(async move {
            released.wait_for(|ready| *ready).await.unwrap();
            Work::Match(id, delivery, document, revision, Vec::new())
        }));
    }
    let publish = |request_id| wire::ClientFrame {
        request_id,
        body: Some(Input::Publish(wire::Publish {
            json: b"{\"sample\":true}".to_vec(),
        })),
    };
    connection.high_water = MAX_OPERATIONS as u64;
    connection
        .receive(publish(MAX_OPERATIONS as u64 + 1))
        .unwrap();
    assert!(matches!(replies.try_recv().unwrap().body,
        Some(Body::RequestError(error)) if error.code() == ErrorCode::ResourceExhausted));

    release.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while tasks.iter().any(|task| !task.is_finished()) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(connection.workers.len(), MAX_OPERATIONS);
    let next_id = MAX_OPERATIONS as u64 + 2;
    connection.receive(publish(next_id)).unwrap();
    assert!(connection.pending.contains_key(&next_id));
    let ack = replies.try_recv().unwrap();
    assert!(matches!(ack.body, Some(Body::PublishAck(_))));
    assert!((1..=MAX_OPERATIONS as u64).contains(&ack.request_id));
    assert!(!connection.pending.contains_key(&ack.request_id));
    assert_eq!(connection.pending.len(), MAX_OPERATIONS);
    assert_eq!(connection.workers.len(), MAX_OPERATIONS);
}

async fn wait_deadline(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn read_to_spool(
    snapshot: &crate::shared_state::Snapshot,
    json: &[u8],
) -> Result<ReadSpool, CommandError> {
    let path = std::env::temp_dir().join(format!(
        "yami-read-spool-{}",
        NEXT_SPOOL.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|_| CommandError::ResourceExhausted)?;
    let result = state_codec::read_into(snapshot, json, &mut file).and_then(|()| {
        file.flush().map_err(|_| CommandError::ResourceExhausted)?;
        let len = file
            .metadata()
            .map_err(|_| CommandError::ResourceExhausted)?
            .len();
        if len > MAX_READ_SPOOL_BYTES {
            return Err(CommandError::ResourceExhausted);
        }
        Ok(ReadSpool {
            path: path.clone(),
            len,
        })
    });
    if result.is_err() {
        let _ = fs::remove_file(&path);
    }
    result
}

fn spool_bytes(json: &[u8]) -> Result<ReadSpool, CommandError> {
    let path = std::env::temp_dir().join(format!(
        "yami-read-spool-{}",
        NEXT_SPOOL.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| CommandError::ResourceExhausted)?;
        if json.len() as u64 > MAX_READ_SPOOL_BYTES {
            return Err(CommandError::ResourceExhausted);
        }
        file.write_all(json)
            .map_err(|_| CommandError::ResourceExhausted)?;
        file.flush().map_err(|_| CommandError::ResourceExhausted)?;
        Ok(ReadSpool {
            path: path.clone(),
            len: json.len() as u64,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(&path);
    }
    result
}

fn read_spool_chunk(
    path: PathBuf,
    len: u64,
    offset: u64,
    index: u64,
    id: u64,
    preferred: usize,
) -> Result<wire::Chunk, ErrorCode> {
    let mut file = File::open(path).map_err(|_| ErrorCode::Internal)?;
    if offset >= len {
        return Err(ErrorCode::Internal);
    }
    file.seek(SeekFrom::Start(offset))
        .map_err(|_| ErrorCode::Internal)?;
    let remaining = (len - offset) as usize;
    let mut size = remaining.min(preferred).min(FRAME_LIMIT);
    while size > 1 && result_size(id, index, size, size == remaining) > FRAME_LIMIT {
        size -= 1;
    }
    let mut data = vec![0; size];
    file.read_exact(&mut data)
        .map_err(|_| ErrorCode::Internal)?;
    Ok(wire::Chunk {
        index,
        data,
        last: offset + size as u64 == len,
    })
}

fn result_size(id: u64, index: u64, size: usize, last: bool) -> usize {
    // Measure the real envelope with a one-byte placeholder; substitute the
    // payload length and account for both changed length varints.
    use prost::encoding::encoded_len_varint;
    let chunk = wire::Chunk {
        index,
        data: vec![0],
        last,
    };
    let inner = chunk.encoded_len();
    let updated = inner - 2 + size + encoded_len_varint(size as u64);
    frame(id, Body::ResultPart(chunk)).encoded_len() - inner - encoded_len_varint(inner as u64)
        + updated
        + encoded_len_varint(updated as u64)
}

fn prepare_publish(
    sender: &Accepted,
    json: Vec<u8>,
) -> Result<(Arc<wire::ServerFrame>, Value), ErrorCode> {
    let document = state_codec::decode_json(&json).map_err(command_error)?;
    let delivery = delivery(sender, json);
    if delivery.encoded_len() > FRAME_LIMIT {
        return Err(ErrorCode::FrameTooLarge);
    }
    Ok((Arc::new(delivery), document))
}

fn prepare_call(call: wire::Call) -> Result<wire::Call, ErrorCode> {
    if !crate::valid_name(&call.operation)
        || !(1..=300_000).contains(&call.timeout_ms)
        || call
            .target
            .as_ref()
            .is_some_and(|peer| peer.generation == 0 || !crate::valid_name(&peer.participant))
    {
        return Err(ErrorCode::InvalidCommand);
    }
    state_codec::decode_json(&call.json).map_err(command_error)?;
    Ok(call)
}

fn prepare_complete(complete: wire::Complete) -> Result<wire::Complete, ErrorCode> {
    if complete.invocation_id == 0 {
        return Err(ErrorCode::InvalidCommand);
    }
    state_codec::decode_json(&complete.json).map_err(command_error)?;
    Ok(complete)
}

fn prepare_change(change: wire::SubscriptionChange) -> Result<PreparedChange, ErrorCode> {
    use wire::subscription_change::Change as WireChange;
    let change = match change.change.as_ref() {
        Some(WireChange::Add(json)) => Change::Add(json),
        Some(WireChange::Remove(json)) => Change::Remove(json),
        Some(WireChange::Replace(replace)) => Change::Replace {
            old: &replace.old,
            new: &replace.new,
        },
        None => return Err(ErrorCode::InvalidCommand),
    };
    change.prepare().map_err(change_error)
}

fn change_error(error: ChangeError) -> ErrorCode {
    match error {
        ChangeError::InvalidAddress => ErrorCode::InvalidAddress,
        ChangeError::Document(error) => command_error(error),
        ChangeError::InactiveSession => ErrorCode::Internal,
    }
}

fn command_error(error: CommandError) -> ErrorCode {
    match error {
        CommandError::InvalidJson => ErrorCode::InvalidJson,
        CommandError::InvalidCommand => ErrorCode::InvalidCommand,
        CommandError::ResourceExhausted => ErrorCode::ResourceExhausted,
    }
}

fn upload_error(error: UploadError) -> ErrorCode {
    match error {
        UploadError::InvalidMultipart | UploadError::Inactive => ErrorCode::InvalidMultipart,
        UploadError::ResourceExhausted => ErrorCode::ResourceExhausted,
    }
}

#[test]
fn result_part_sizing_matches_prost_and_uses_the_full_budget() {
    for (id, index) in [(1, 0), (128, 127), (u64::MAX, 128)] {
        for size in [1, 127, 128, 16_383, 16_384, FRAME_LIMIT - 32] {
            for last in [false, true] {
                let actual = frame(
                    id,
                    Body::ResultPart(wire::Chunk {
                        index,
                        data: vec![0; size],
                        last,
                    }),
                )
                .encoded_len();
                assert_eq!(result_size(id, index, size, last), actual);
            }
        }
    }
}
