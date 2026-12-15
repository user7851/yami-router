use std::{
    collections::{BTreeMap, BTreeSet},
    fs::OpenOptions,
    future::Future,
    io::{self, Write},
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use prost::Message;
use router_protocol::link::{self as wire, client_frame, router_link_server, server_frame::Body};
use serde_json::json;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tokio_stream::Stream;
use tonic::{Request, Response, Status, Streaming};

// Next runs on its own RPC test listener until the coordinated cutover.
#[cfg(all(test, any(unix, windows)))]
mod listener;
#[cfg(test)]
mod next_access;
#[cfg(all(test, any(unix, windows)))]
mod next_connect;
#[cfg(test)]
mod next_routing;
#[cfg(test)]
mod shared_state;
#[cfg(test)]
mod state_codec;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod upload_staging;

pub const MAX_FRAME: usize = 1024 * 1024;
const MAX_VALUE: usize = 64 * 1024;
const MAX_STATE_BYTES: usize = 512 * 1024;
const MAX_PENDING: usize = 1024;

#[derive(Clone)]
pub struct Journal(Arc<Mutex<dyn Write + Send>>);

impl Journal {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        Ok(Self(Arc::new(Mutex::new(options.open(path)?))))
    }

    pub fn record(&self, outcome: &str, action: &str, details: serde_json::Value) {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let entry = json!({"time_unix_ms": timestamp.as_millis(), "outcome": outcome,
            "action": action, "details": details});
        let mut line = entry.to_string();
        line.push('\n');
        if let Err(error) = self.0.lock().unwrap().write_all(line.as_bytes()) {
            eprintln!("Yami journal write failed: {error}");
        }
    }
}

#[derive(Clone)]
pub struct Router(Arc<Mutex<State>>);

#[derive(Clone, Default, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Access {
    publish: Vec<String>,
    subscribe: Vec<String>,
    read_variables: Vec<String>,
    call: Vec<String>,
    provide: Vec<String>,
}

impl Access {
    pub fn all() -> Self {
        Self {
            publish: vec!["*".into()],
            subscribe: vec!["*".into()],
            read_variables: vec!["*".into()],
            call: vec!["*".into()],
            provide: vec!["*".into()],
        }
    }

    fn valid(&self) -> bool {
        [
            &self.publish,
            &self.subscribe,
            &self.read_variables,
            &self.call,
            &self.provide,
        ]
        .into_iter()
        .all(|filters| filters.len() <= 32 && filters.iter().all(|f| valid_filter(f)))
    }
}

struct State {
    stop: watch::Sender<bool>,
    owner: String,
    tokens: BTreeMap<String, String>,
    access: BTreeMap<String, Access>,
    participants: BTreeMap<String, wire::Participant>,
    peers: BTreeMap<String, Peer>,
    variables: BTreeMap<(String, String), wire::Variable>,
    pending: BTreeMap<String, Pending>,
    sequence: u64,
    journal: Journal,
}

struct Peer {
    generation: u64,
    subscriptions: BTreeSet<String>,
    out: mpsc::Sender<Result<wire::ServerFrame, Status>>,
    close: watch::Sender<bool>,
}

struct Pending {
    caller: String,
    caller_id: String,
    target: String,
    deadline: Instant,
}

fn frame(id: impl Into<String>, body: Body) -> wire::ServerFrame {
    wire::ServerFrame {
        id: id.into(),
        body: Some(body),
    }
}

fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        })
}

fn valid_filter(filter: &str) -> bool {
    filter == "*" || valid_name(filter.strip_suffix(".*").unwrap_or(filter))
}

fn matches(filter: &str, kind: &str) -> bool {
    filter == "*"
        || filter == kind
        || filter
            .strip_suffix('*')
            .is_some_and(|p| kind.starts_with(p))
}

fn allows(filters: &[String], kind: &str) -> bool {
    filters.iter().any(|filter| matches(filter, kind))
}

fn valid_json(bytes: &[u8]) -> bool {
    bytes.len() <= MAX_VALUE && serde_json::from_slice::<serde_json::Value>(bytes).is_ok()
}

fn outcome(accepted: bool, reason: &str) -> wire::ItemOutcome {
    wire::ItemOutcome {
        outcome: if accepted { "accepted" } else { "rejected" }.into(),
        reason: reason.into(),
        ..Default::default()
    }
}

fn valid_credentials(tokens: &BTreeMap<String, String>) -> bool {
    tokens.len() <= 64
        && tokens
            .iter()
            .all(|(id, token)| valid_name(id) && (32..=128).contains(&token.len()))
        && tokens.values().collect::<BTreeSet<_>>().len() == tokens.len()
}

impl Router {
    pub fn new(
        owner: String,
        tokens: BTreeMap<String, String>,
        access: BTreeMap<String, Access>,
        journal: Journal,
    ) -> io::Result<Self> {
        if !valid_credentials(&tokens)
            || !tokens.contains_key(&owner)
            || tokens.keys().ne(access.keys())
            || access.values().any(|access| !access.valid())
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid participant credentials",
            ));
        }
        let participants = tokens
            .keys()
            .map(|id| {
                (
                    id.clone(),
                    wire::Participant {
                        id: id.clone(),
                        ..Default::default()
                    },
                )
            })
            .collect();
        Ok(Self(Arc::new(Mutex::new(State {
            stop: watch::Sender::new(false),
            owner,
            tokens,
            access,
            participants,
            peers: BTreeMap::new(),
            variables: BTreeMap::new(),
            pending: BTreeMap::new(),
            sequence: 0,
            journal,
        }))))
    }

    pub fn revoke(&self, participant: &str) {
        let mut state = self.0.lock().unwrap();
        state.disconnect(participant);
        state.tokens.remove(participant);
    }

    #[cfg(any(target_os = "linux", windows, test))]
    pub fn subscribe_stop(&self) -> watch::Receiver<bool> {
        self.0.lock().unwrap().stop.subscribe()
    }

    #[cfg(any(target_os = "linux", windows, test))]
    pub fn launch_module<T>(
        &self,
        participant: &str,
        token: String,
        spawn: impl FnOnce() -> io::Result<T>,
    ) -> Option<io::Result<T>> {
        // Serialize the actual spawn and credential installation with shutdown.
        let mut state = self.0.lock().unwrap();
        if *state.stop.borrow() {
            return None;
        }
        let result = spawn();
        if result.is_ok() {
            state.tokens.insert(participant.into(), token);
        }
        Some(result)
    }

    pub fn shutdown(&self) {
        let mut state = self.0.lock().unwrap();
        state.stop.send_replace(true);
        state.tokens.clear();
        for id in state.peers.keys().cloned().collect::<Vec<_>>() {
            state.disconnect(&id);
        }
    }

    pub fn expire_calls(&self) {
        let mut state = self.0.lock().unwrap();
        let now = Instant::now();
        let expired: Vec<_> = state
            .pending
            .iter()
            .filter(|(_, p)| p.deadline <= now)
            .map(|(id, _)| id.clone())
            .collect();
        for id in expired {
            let pending = state.pending.remove(&id).unwrap();
            state.reply(&pending.caller, &pending.caller_id, "unknown", "deadline");
        }
    }
}

impl State {
    fn send(&self, recipient: &str, message: wire::ServerFrame) -> bool {
        let Some(peer) = self.peers.get(recipient) else {
            return false;
        };
        if *peer.close.borrow() {
            return false;
        }
        match peer.out.try_send(Ok(message)) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_)) => {
                peer.close.send_replace(true);
                self.journal
                    .record("error", "queue.overflow", json!({"participant": recipient}));
                false
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                peer.close.send_replace(true);
                false
            }
        }
    }

    fn broadcast(&self, body: Body) {
        for recipient in self.peers.keys() {
            self.send(recipient, frame("", body.clone()));
        }
    }

    fn can_read_variable(&self, recipient: &str, variable: &wire::Variable) -> bool {
        recipient == variable.owner
            || allows(&self.access[recipient].read_variables, &variable.name)
    }

    fn broadcast_variable(&self, variable: wire::Variable) {
        for recipient in self
            .peers
            .keys()
            .filter(|id| self.can_read_variable(id, &variable))
        {
            self.send(recipient, frame("", Body::Variable(variable.clone())));
        }
    }

    fn disconnect(&mut self, id: &str) {
        let Some(peer) = self.peers.remove(id) else {
            return;
        };
        let participant = self.participants.get_mut(id).unwrap();
        participant.connected = false;
        participant.operations.clear();
        let participant = participant.clone();
        self.broadcast(Body::Participant(participant));
        let keys: Vec<_> = self
            .variables
            .iter()
            .filter(|(_, v)| v.owner == id && !v.instance_lifetime)
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            let mut variable = self.variables.remove(&key).unwrap();
            variable.json.clear();
            variable.removed = true;
            self.broadcast_variable(variable);
            self.journal
                .record("ok", "variable.expire", json!({"owner": id, "name": key.0}));
        }
        let calls: Vec<_> = self
            .pending
            .iter()
            .filter(|(_, p)| p.target == id || p.caller == id)
            .map(|(key, _)| key.clone())
            .collect();
        for key in calls {
            let pending = self.pending.remove(&key).unwrap();
            if pending.caller != id {
                self.reply(
                    &pending.caller,
                    &pending.caller_id,
                    "unknown",
                    "target_disconnected",
                );
            } else {
                self.journal.record(
                    "unknown",
                    "call.abandoned",
                    json!({"invocation": key, "caller": id}),
                );
            }
        }
        self.journal.record(
            "ok",
            "participant.disconnect",
            json!({"id": id, "generation": peer.generation}),
        );
    }

    fn reply(&self, recipient: &str, id: &str, result: &str, reason: &str) {
        self.send(
            recipient,
            frame(
                id,
                Body::Reply(wire::Reply {
                    outcome: result.into(),
                    reason: reason.into(),
                    ..Default::default()
                }),
            ),
        );
        self.journal.record(
            result,
            "call.reply",
            json!({"participant": recipient, "id": id, "reason": reason}),
        );
    }

    fn ack(&self, sender: &str, id: &str, outcomes: Vec<wire::ItemOutcome>) {
        self.send(sender, frame(id, Body::Ack(wire::Ack { outcomes })));
    }

    fn publish(
        &self,
        sender: &str,
        generation: u64,
        batch: wire::Publish,
    ) -> Result<Vec<wire::ItemOutcome>, wire::ProtocolError> {
        if batch.messages.is_empty() || batch.messages.len() > 32 {
            self.journal.record(
                "rejected",
                "publish.batch",
                json!({"sender": sender, "reason": "invalid_batch_size"}),
            );
            return Err(wire::ProtocolError {
                reason: "invalid_batch_size".into(),
            });
        }
        Ok(batch
            .messages
            .into_iter()
            .map(|message| {
                if !valid_name(&message.r#type) || !valid_json(&message.json) {
                    self.journal.record(
                        "rejected",
                        "publish",
                        json!({"sender": sender, "reason": "invalid_publication"}),
                    );
                    return outcome(false, "invalid_publication");
                }
                let kind = message.r#type.clone();
                if !allows(&self.access[sender].publish, &kind) {
                    self.journal.record(
                        "rejected",
                        "publish",
                        json!({"sender": sender, "type": kind, "reason": "permission_denied"}),
                    );
                    return outcome(false, "permission_denied");
                }
                let event = frame(
                    "",
                    Body::Event(wire::Event {
                        sender: sender.into(),
                        generation,
                        message: Some(message),
                    }),
                );
                let mut result = outcome(true, "");
                for (id, peer) in &self.peers {
                    if allows(&self.access[id].subscribe, &kind)
                        && peer
                            .subscriptions
                            .iter()
                            .any(|filter| matches(filter, &kind))
                    {
                        if self.send(id, event.clone()) {
                            result.queued += 1;
                        } else {
                            result.skipped += 1;
                        }
                    }
                }
                self.journal.record(
                    "accepted",
                    "publish",
                    json!({"sender": sender, "type": kind,
                "queued": result.queued, "skipped": result.skipped}),
                );
                result
            })
            .collect())
    }

    fn variable(
        &mut self,
        sender: &str,
        generation: u64,
        update: wire::SetVariable,
    ) -> wire::ItemOutcome {
        if !valid_name(&update.name) || (!update.remove && !valid_json(&update.json)) {
            return outcome(false, "invalid_variable");
        }
        if update.instance_lifetime && sender != self.owner {
            return outcome(false, "instance_lifetime_denied");
        }
        let key = (update.name.clone(), sender.to_owned());
        if update.remove {
            if let Some(mut old) = self.variables.remove(&key) {
                old.json.clear();
                old.removed = true;
                self.broadcast_variable(old);
            }
        } else {
            let variable = wire::Variable {
                name: update.name,
                owner: sender.into(),
                generation,
                json: update.json,
                instance_lifetime: update.instance_lifetime,
                removed: false,
            };
            let other_bytes: usize = self
                .variables
                .iter()
                .filter(|(k, _)| *k != &key)
                .map(|(_, value)| value.encoded_len() + 5)
                .sum();
            if other_bytes + variable.encoded_len() + 5 > MAX_STATE_BYTES
                || (self.variables.len() >= 256 && !self.variables.contains_key(&key))
            {
                return outcome(false, "state_capacity");
            }
            self.variables.insert(key, variable.clone());
            self.broadcast_variable(variable);
        }
        outcome(true, "")
    }

    fn call(&mut self, sender: &str, id: &str, call: wire::Call) {
        if !valid_name(&call.operation)
            || !valid_json(&call.json)
            || !(1..=300_000).contains(&call.timeout_ms)
        {
            self.reply(sender, id, "failed", "invalid_call");
            return;
        }
        if !allows(&self.access[sender].call, &call.operation) {
            self.reply(sender, id, "failed", "permission_denied");
            return;
        }
        if self.pending.len() >= MAX_PENDING {
            self.reply(sender, id, "resource_exhausted", "pending_capacity");
            return;
        }
        let mut targets = self.participants.values().filter(|p| {
            p.connected
                && p.operations.contains(&call.operation)
                && !*self.peers[&p.id].close.borrow()
        });
        let Some(target) = targets.next().map(|p| p.id.clone()) else {
            self.reply(sender, id, "unavailable", "no_executor");
            return;
        };
        if targets.next().is_some() {
            self.reply(sender, id, "ambiguous", "multiple_executors");
            return;
        }
        self.sequence += 1;
        let invocation = format!("invoke-{}", self.sequence);
        let operation = call.operation.clone();
        let message = frame(
            &invocation,
            Body::Invoke(wire::Invoke {
                sender: sender.into(),
                operation: call.operation,
                json: call.json,
                timeout_ms: call.timeout_ms,
            }),
        );
        // The handoff is the nonblocking enqueue, before the synchronous journal write.
        let deadline = Instant::now() + Duration::from_millis(call.timeout_ms.into());
        if !self.send(&target, message) {
            self.reply(sender, id, "unavailable", "target_queue_closed");
            return;
        }
        self.journal.record(
            "queued",
            "call",
            json!({"sender": sender, "id": id, "target": target,
            "operation": operation, "invocation": invocation}),
        );
        self.pending.insert(
            invocation,
            Pending {
                caller: sender.into(),
                caller_id: id.into(),
                target,
                deadline,
            },
        );
    }

    fn handle(&mut self, sender: &str, generation: u64, input: wire::ClientFrame) -> bool {
        use client_frame::Body as Input;
        if !valid_name(&input.id) {
            return false;
        }
        let id = &input.id;
        let subscribe = matches!(&input.body, Some(Input::Subscribe(_)));
        if !matches!(&input.body, Some(Input::Reply(_)))
            && self
                .pending
                .values()
                .any(|p| p.caller == sender && p.caller_id == *id)
        {
            self.journal.record(
                "rejected",
                "request",
                json!({"sender": sender, "id": id, "reason": "duplicate_in_flight_id"}),
            );
            return false;
        }
        let result = match input.body {
            Some(Input::Publish(batch)) => {
                match self.publish(sender, generation, batch) {
                    Ok(outcomes) => self.ack(sender, id, outcomes),
                    Err(error) => {
                        self.send(sender, frame(id, Body::ProtocolError(error)));
                    }
                }
                return true;
            }
            Some(Input::Subscribe(sub) | Input::Unsubscribe(sub)) if valid_filter(&sub.filter) => {
                let subscriptions = &mut self.peers.get_mut(sender).unwrap().subscriptions;
                let status = if !subscribe {
                    subscriptions.remove(&sub.filter);
                    outcome(true, "")
                } else if subscriptions.len() < 32 || subscriptions.contains(&sub.filter) {
                    subscriptions.insert(sub.filter.clone());
                    outcome(true, "")
                } else {
                    outcome(false, "subscription_capacity")
                };
                self.journal.record(
                    &status.outcome,
                    if subscribe {
                        "subscribe"
                    } else {
                        "unsubscribe"
                    },
                    json!({"sender": sender, "filter": sub.filter}),
                );
                status
            }
            Some(Input::SetVariable(update)) => {
                let name = valid_name(&update.name).then(|| update.name.clone());
                let result = self.variable(sender, generation, update);
                self.journal.record(
                    &result.outcome,
                    "variable.update",
                    json!({"owner": sender, "name": name, "reason": result.reason}),
                );
                result
            }
            Some(Input::Call(call)) => {
                self.call(sender, id, call);
                return true;
            }
            Some(Input::Reply(mut reply)) => {
                if !matches!(reply.outcome.as_str(), "succeeded" | "failed")
                    || (!reply.json.is_empty() && !valid_json(&reply.json))
                    || !self.pending.get(id).is_some_and(|p| p.target == sender)
                {
                    self.journal.record(
                        "rejected",
                        "call.executor_reply",
                        json!({"sender": sender, "invocation": id}),
                    );
                    return true;
                }
                let pending = self.pending.remove(id).unwrap();
                if pending.deadline <= Instant::now() {
                    self.reply(&pending.caller, &pending.caller_id, "unknown", "deadline");
                    return true;
                }
                reply.reason.clear();
                self.journal.record(
                    &reply.outcome,
                    "call.reply",
                    json!({"sender": sender, "invocation": id,
                    "recipient": pending.caller, "id": pending.caller_id}),
                );
                self.send(
                    &pending.caller,
                    frame(pending.caller_id, Body::Reply(reply)),
                );
                return true;
            }
            _ => outcome(false, "invalid_frame"),
        };
        self.ack(sender, id, vec![result]);
        true
    }
}

type OutboundFrame = Result<wire::ServerFrame, Status>;

struct ResponseStream {
    receiver: Option<mpsc::Receiver<OutboundFrame>>,
    abort: Option<Pin<Box<dyn Future<Output = bool> + Send>>>,
}

impl ResponseStream {
    fn new(receiver: mpsc::Receiver<OutboundFrame>, mut close: watch::Receiver<bool>) -> Self {
        Self {
            receiver: Some(receiver),
            abort: Some(Box::pin(async move {
                close.wait_for(|closed| *closed).await.is_ok()
            })),
        }
    }
}

impl Stream for ResponseStream {
    type Item = OutboundFrame;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if let Some(Poll::Ready(aborted)) = self.abort.as_mut().map(|abort| abort.as_mut().poll(cx))
        {
            self.abort = None;
            if aborted {
                // On overflow, discard the backlog. If the peer was removed without
                // setting the flag, drain as before.
                self.receiver = None;
            }
        }
        match &mut self.receiver {
            Some(receiver) => receiver.poll_recv(cx),
            None => Poll::Ready(None),
        }
    }
}

#[tonic::async_trait]
impl router_link_server::RouterLink for Router {
    type ConnectStream = Pin<Box<dyn Stream<Item = OutboundFrame> + Send>>;

    async fn connect(
        &self,
        request: Request<Streaming<wire::ClientFrame>>,
    ) -> Result<Response<Self::ConnectStream>, Status> {
        let mut incoming = request.into_inner();
        let first = tokio::time::timeout(Duration::from_secs(5), incoming.message())
            .await
            .map_err(|_| Status::deadline_exceeded("hello timeout"))??;
        let Some(wire::ClientFrame {
            body: Some(client_frame::Body::Hello(hello)),
            ..
        }) = first
        else {
            return Err(Status::invalid_argument("hello required"));
        };
        if hello.operations.len() > 32
            || hello.subscriptions.len() > 32
            || !hello.operations.iter().all(|name| valid_name(name))
            || !hello
                .subscriptions
                .iter()
                .all(|filter| valid_filter(filter))
        {
            return Err(Status::invalid_argument("invalid declarations"));
        }
        let id = hello.participant;
        let (out, receiver) = mpsc::channel(64);
        let (close, mut closed) = watch::channel(false);
        let responses = ResponseStream::new(receiver, closed.clone());
        let generation = {
            let mut state = self.0.lock().unwrap();
            if *state.stop.borrow() {
                return Err(Status::unavailable("router stopping"));
            }
            if !state
                .tokens
                .get(&id)
                .is_some_and(|token| token == &hello.token)
            {
                state.journal.record(
                    "rejected",
                    "participant.connect",
                    json!({"reason": "authentication"}),
                );
                return Err(Status::unauthenticated("invalid participant credentials"));
            }
            if state.peers.contains_key(&id) {
                return Err(Status::already_exists("participant connected"));
            }
            if !hello
                .operations
                .iter()
                .all(|operation| allows(&state.access[&id].provide, operation))
            {
                return Err(Status::permission_denied("operation declaration denied"));
            }
            state.sequence += 1;
            let generation = state.sequence;
            let participant = wire::Participant {
                id: id.clone(),
                connected: true,
                generation,
                operations: hello.operations,
            };
            state.participants.insert(id.clone(), participant.clone());
            let snapshot = wire::Snapshot {
                participants: state.participants.values().cloned().collect(),
                variables: state
                    .variables
                    .values()
                    .filter(|variable| state.can_read_variable(&id, variable))
                    .cloned()
                    .collect(),
            };
            state.broadcast(Body::Participant(participant));
            out.try_send(Ok(frame("", Body::Snapshot(snapshot))))
                .expect("empty connection queue");
            state.peers.insert(
                id.clone(),
                Peer {
                    generation,
                    subscriptions: hello.subscriptions.into_iter().collect(),
                    out,
                    close,
                },
            );
            state.journal.record(
                "ok",
                "participant.connect",
                json!({"id": id, "generation": generation}),
            );
            generation
        };
        let router = self.clone();
        tokio::spawn(async move {
            loop {
                let input = tokio::select! {
                    biased;
                    _ = closed.changed() => break,
                    input = incoming.message() => input,
                };
                let Ok(Some(input)) = input else { break };
                let mut state = router.0.lock().unwrap();
                if !state
                    .peers
                    .get(&id)
                    .is_some_and(|peer| peer.generation == generation && !*peer.close.borrow())
                {
                    break;
                }
                if !state.handle(&id, generation, input) {
                    state.send(
                        &id,
                        frame(
                            "",
                            Body::ProtocolError(wire::ProtocolError {
                                reason: "invalid_or_duplicate_request_id".into(),
                            }),
                        ),
                    );
                    break;
                }
            }
            let mut state = router.0.lock().unwrap();
            if state
                .peers
                .get(&id)
                .is_some_and(|peer| peer.generation == generation)
            {
                state.disconnect(&id);
            }
        });
        Ok(Response::new(Box::pin(responses)))
    }
}
