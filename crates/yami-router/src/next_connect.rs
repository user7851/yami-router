use std::{
    collections::BTreeMap,
    future::Future,
    io,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use prost::Message;
use router_protocol::link_next::{self as wire, client_frame::Body as Input, server_frame::Body};
use serde_json::Value;
use tokio::{
    sync::{mpsc, watch},
    time::Instant,
};
use tokio_stream::Stream;
use tonic::{Request, Response, Status, Streaming};

use super::{
    next_access::{Access, Channel, classify_publication},
    next_routing::{Routing, Session},
    shared_state::SharedState,
};

mod connection;
mod runtime;
#[cfg(all(test, any(unix, windows)))]
mod tests;

const FRAME_LIMIT: usize = 8 * 1024 * 1024;
const SMALL_QUEUE: usize = 64;
const TRANSFER_IDLE: Duration = Duration::from_secs(30);

type Outbound = Result<wire::ServerFrame, Status>;
type Stop = watch::Sender<Option<Status>>;

#[derive(Clone)]
pub struct NextRouter {
    owner: Arc<Mutex<Owner>>,
    part_bytes: usize,
    idle: Duration,
}

struct Owner {
    stop: watch::Sender<bool>,
    credentials: BTreeMap<String, String>,
    generation: u64,
    peers: BTreeMap<String, Peer>,
    routing: Routing,
    routing_revision: u64,
    state: SharedState,
    state_revision: u64,
    invocation_id: u64,
    calls: BTreeMap<u64, runtime::Pending>,
    access: BTreeMap<String, Access>,
}

struct Peer {
    session: Session,
    generation: u64,
    small: mpsc::Sender<Arc<wire::ServerFrame>>,
    stop: Stop,
    operations: Option<Vec<String>>,
    access: Access,
}

#[derive(Clone)]
struct Accepted {
    session: Session,
    generation: u64,
}

struct StateVersion {
    state: SharedState,
    routing: Routing,
    revisions: (u64, u64),
}

impl StateVersion {
    fn materialize(mut self) -> SharedState {
        self.state.set_subscriptions(self.routing.subscriptions());
        self.state
    }
}

impl NextRouter {
    pub const DEFAULT_RESULT_PART_BYTES: usize = 64 * 1024;

    pub fn bootstrap(
        owner: String,
        token: String,
        modules: BTreeMap<String, Access>,
    ) -> io::Result<Self> {
        Self::bootstrap_with_result_part_bytes(
            owner,
            token,
            modules,
            Self::DEFAULT_RESULT_PART_BYTES,
        )
    }

    /// Set the preferred payload size; the scheduler still caps the full protobuf frame.
    pub fn bootstrap_with_result_part_bytes(
        owner: String,
        token: String,
        mut modules: BTreeMap<String, Access>,
        result_part_bytes: usize,
    ) -> io::Result<Self> {
        if !(1..=FRAME_LIMIT).contains(&result_part_bytes) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "result_part_bytes must be between 1 and 8388608",
            ));
        }
        let credentials = BTreeMap::from([(owner.clone(), token)]);
        if modules.len() >= 64
            || modules.contains_key(&owner)
            || !modules.keys().all(|id| super::valid_name(id))
            || !super::valid_credentials(&credentials)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid participant configuration",
            ));
        }
        modules.insert(owner, Access::owner());
        Ok(Self::new(
            credentials,
            modules,
            result_part_bytes,
            TRANSFER_IDLE,
        ))
    }

    fn new(
        credentials: BTreeMap<String, String>,
        access: BTreeMap<String, Access>,
        part_bytes: usize,
        idle: Duration,
    ) -> Self {
        assert!(part_bytes > 0 && !idle.is_zero());
        assert!(super::valid_credentials(&credentials));
        Self {
            owner: Arc::new(Mutex::new(Owner {
                stop: watch::Sender::new(false),
                credentials,
                generation: 0,
                peers: BTreeMap::new(),
                routing: Routing::default(),
                routing_revision: 0,
                state: SharedState::default(),
                state_revision: 0,
                invocation_id: 0,
                calls: BTreeMap::new(),
                access,
            })),
            part_bytes: part_bytes.min(FRAME_LIMIT),
            idle,
        }
    }

    pub fn service(self) -> wire::router_link_server::RouterLinkServer<Self> {
        wire::router_link_server::RouterLinkServer::new(self)
            .max_decoding_message_size(FRAME_LIMIT)
            .max_encoding_message_size(FRAME_LIMIT)
    }

    pub fn subscribe_stop(&self) -> watch::Receiver<bool> {
        self.owner.lock().unwrap().stop.subscribe()
    }

    pub fn launch_module<T>(
        &self,
        participant: &str,
        token: String,
        spawn: impl FnOnce() -> io::Result<T>,
    ) -> Option<io::Result<T>> {
        // Admission, spawn/credential installation and shutdown share this lock.
        let mut owner = self.owner.lock().unwrap();
        if *owner.stop.borrow() {
            return None;
        }
        if !owner
            .access
            .get(participant)
            .is_some_and(Access::is_managed)
            || owner.credentials.contains_key(participant)
            || !(32..=128).contains(&token.len())
            || owner.credentials.values().any(|current| current == &token)
        {
            return Some(Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid module credentials",
            )));
        }
        let result = spawn();
        if result.is_ok() {
            owner.credentials.insert(participant.into(), token);
        }
        Some(result)
    }

    pub fn revoke_module(&self, participant: &str) {
        let mut owner = self.owner.lock().unwrap();
        if !owner
            .access
            .get(participant)
            .is_some_and(Access::is_managed)
        {
            return;
        }
        owner.credentials.remove(participant);
        if let Some(peer) = owner.peers.get(participant) {
            let session = peer.session.clone();
            peer.stop
                .send_replace(Some(Status::unauthenticated("module credentials revoked")));
            owner.disconnect(&session);
        }
    }

    pub fn shutdown(&self) {
        let mut owner = self.owner.lock().unwrap();
        owner.stop.send_replace(true);
        owner.credentials.clear();
        owner.calls.clear();
        let sessions: Vec<_> = owner
            .peers
            .values()
            .map(|peer| {
                peer.stop
                    .send_replace(Some(Status::unavailable("router shutting down")));
                peer.session.clone()
            })
            .collect();
        for session in sessions {
            owner.remove(&session);
        }
    }
}

impl Owner {
    fn admit(
        &mut self,
        hello: wire::Hello,
        small: mpsc::Sender<Arc<wire::ServerFrame>>,
        stop: Stop,
    ) -> Result<(Accepted, wire::Ready), Status> {
        let wire::Hello { participant, token } = hello;
        if !super::valid_name(&participant) || self.credentials.get(&participant) != Some(&token) {
            return Err(Status::unauthenticated("invalid participant credentials"));
        }
        if self.peers.contains_key(&participant) {
            return Err(Status::already_exists("participant connected"));
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or_else(|| Status::resource_exhausted("session generations exhausted"))?;
        let session = self
            .routing
            .connect(&participant)
            .expect("peer and routing agree");
        self.generation = generation;
        self.routing_revision += 1;
        let access = self.access.get(&participant).cloned().unwrap_or_default();
        self.peers.insert(
            participant,
            Peer {
                session: session.clone(),
                generation,
                small,
                stop,
                operations: None,
                access,
            },
        );
        let peers = self.peers.values().map(Peer::presence).collect();
        let ready = wire::Ready { generation, peers };
        if frame(0, Body::Ready(ready.clone())).encoded_len() > FRAME_LIMIT {
            self.remove(&session);
            return Err(Status::resource_exhausted("ready frame exceeds limit"));
        }
        let presence = self.peers[session.participant()].presence();
        let failed = self.broadcast(Body::PeerChanged(presence), Some(&session));
        self.evict(failed);
        Ok((
            Accepted {
                session,
                generation,
            },
            ready,
        ))
    }

    fn active(&self, session: &Session) -> bool {
        self.peers
            .get(session.participant())
            .is_some_and(|peer| peer.session.is_same(session))
    }

    fn remove(&mut self, session: &Session) -> Option<Peer> {
        if !self.routing.disconnect(session) {
            return None;
        }
        self.routing_revision += 1;
        self.peers.remove(session.participant())
    }

    fn revisions(&self) -> (u64, u64) {
        (self.state_revision, self.routing_revision)
    }

    fn state_version(&self) -> StateVersion {
        StateVersion {
            state: self.state.clone(),
            routing: self.routing.clone(),
            revisions: self.revisions(),
        }
    }

    fn publish(
        &mut self,
        recipients: Vec<Session>,
        delivery: Arc<wire::ServerFrame>,
        channel: Option<Channel<'_>>,
    ) -> wire::PublishAck {
        let mut ack = wire::PublishAck::default();
        let mut failed = Vec::new();
        for recipient in recipients {
            if !self.peers[recipient.participant()]
                .access
                .allows_delivery(channel)
            {
                continue;
            }
            if self.enqueue(&recipient, Arc::clone(&delivery)) {
                ack.queued += 1;
            } else {
                ack.skipped += 1;
                failed.push(recipient);
            }
        }
        self.evict(failed);
        ack
    }
}

fn frame(id: u64, body: Body) -> wire::ServerFrame {
    wire::ServerFrame {
        request_id: id,
        body: Some(body),
    }
}

/// Fatal shutdown takes priority over a buffered outbound frame. Ordinary EOF
/// closes the producer; dropping the response also wakes the connection driver.
pub struct Responses {
    out: mpsc::Receiver<Outbound>,
    stop: Option<Pin<Box<dyn Future<Output = Option<Status>> + Send>>>,
    ended: bool,
}

impl Stream for Responses {
    type Item = Outbound;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Outbound>> {
        if self.ended {
            return Poll::Ready(None);
        }
        if let Some(Poll::Ready(status)) = self.stop.as_mut().map(|stop| stop.as_mut().poll(cx)) {
            self.stop = None;
            if let Some(status) = status {
                self.ended = true;
                self.out.close();
                return Poll::Ready(Some(Err(status)));
            }
        }
        self.out.poll_recv(cx)
    }
}

#[tonic::async_trait]
impl wire::router_link_server::RouterLink for NextRouter {
    type ConnectStream = Responses;

    async fn connect(
        &self,
        request: Request<Streaming<wire::ClientFrame>>,
    ) -> Result<Response<Responses>, Status> {
        let mut incoming = request.into_inner();
        let first = tokio::time::timeout(Duration::from_secs(5), incoming.message())
            .await
            .map_err(|_| Status::deadline_exceeded("hello timeout"))??;
        let Some(wire::ClientFrame {
            request_id: 0,
            body: Some(Input::Hello(hello)),
        }) = first
        else {
            return Err(Status::invalid_argument(
                "hello with request ID zero required",
            ));
        };
        let (small, small_rx) = mpsc::channel(SMALL_QUEUE);
        let (out, out_rx) = mpsc::channel(1);
        let (stop, mut stopped) = watch::channel(None);
        let (accepted, ready) = self
            .owner
            .lock()
            .unwrap()
            .admit(hello, small, stop.clone())?;
        let ready = frame(0, Body::Ready(ready));
        out.try_send(Ok(ready)).expect("empty response queue");
        let connection = connection::Connection::new(self.clone(), accepted);
        tokio::spawn(connection.run(incoming, small_rx, out, stop));
        Ok(Response::new(Responses {
            out: out_rx,
            stop: Some(Box::pin(async move {
                stopped
                    .wait_for(|status| status.is_some())
                    .await
                    .ok()
                    .and_then(|status| status.clone())
            })),
            ended: false,
        }))
    }
}

fn delivery(sender: &Accepted, json: Vec<u8>) -> wire::ServerFrame {
    frame(
        0,
        Body::Delivery(wire::Delivery {
            sender: sender.session.participant().into(),
            sender_generation: sender.generation,
            json,
        }),
    )
}
