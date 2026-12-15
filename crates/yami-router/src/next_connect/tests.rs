use std::collections::BTreeMap;

use serde_json::json;
use tokio::{sync::oneshot, task::JoinHandle, time::timeout};
use tokio_stream::wrappers::ReceiverStream;
use tonic::transport::Channel;

use super::*;
use wire::{CancelStatus, ErrorCode, router_link_client::RouterLinkClient};

const TOKEN: &str = "test-only-not-a-real-credential-0000";
const WAIT: Duration = Duration::from_secs(15);

struct Listener {
    channel: Channel,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
    #[cfg(unix)]
    _socket: crate::listener::SocketFile,
}

impl Listener {
    async fn start(part_bytes: usize) -> Self {
        Self::with_idle(part_bytes, WAIT).await
    }

    async fn with_idle(part_bytes: usize, idle: Duration) -> Self {
        Self::with_access(
            part_bytes,
            idle,
            BTreeMap::from([
                ("observer".into(), Access::owner()),
                ("publisher".into(), Access::owner()),
                ("worker".into(), Access::owner()),
            ]),
        )
        .await
    }

    async fn with_access(
        part_bytes: usize,
        idle: Duration,
        access: BTreeMap<String, Access>,
    ) -> Self {
        Self::serve(NextRouter::new(
            BTreeMap::from([
                ("observer".into(), TOKEN.into()),
                ("publisher".into(), format!("{TOKEN}1")),
                ("worker".into(), format!("{TOKEN}2")),
            ]),
            access,
            part_bytes,
            idle,
        ))
        .await
    }

    async fn serve(router: NextRouter) -> Self {
        #[cfg(windows)]
        let (incoming, endpoint) = {
            let (incoming, address) = crate::listener::bind().await.unwrap();
            (incoming, format!("http://{address}"))
        };
        #[cfg(unix)]
        let (incoming, endpoint, socket) = {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
            let socket = std::env::temp_dir().join(format!(
                "next-{}-{}.sock",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            let endpoint = format!("unix:{}", socket.display());
            let (incoming, socket) = crate::listener::bind(&socket).unwrap();
            (incoming, endpoint, socket)
        };
        let (shutdown, stop) = oneshot::channel();
        let task = tokio::spawn(async move {
            tonic::transport::Server::builder()
                .add_service(router.service())
                .serve_with_incoming_shutdown(incoming, async {
                    let _ = stop.await;
                })
                .await
                .unwrap();
        });
        let channel = tonic::transport::Endpoint::from_shared(endpoint)
            .unwrap()
            .connect()
            .await
            .unwrap();
        Self {
            channel,
            shutdown: Some(shutdown),
            task,
            #[cfg(unix)]
            _socket: socket,
        }
    }

    fn client(&self) -> RouterLinkClient<Channel> {
        RouterLinkClient::new(self.channel.clone())
            .max_decoding_message_size(FRAME_LIMIT)
            // Allow overlong frames to exercise the actual receiver limit.
            .max_encoding_message_size(FRAME_LIMIT + 1)
    }

    async fn connect(&self, name: &str) -> Result<(Client, wire::Ready), Status> {
        let token = match name {
            "publisher" => format!("{TOKEN}1"),
            "worker" => format!("{TOKEN}2"),
            _ => TOKEN.into(),
        };
        self.connect_as(name, token).await
    }

    async fn connect_as(&self, name: &str, token: String) -> Result<(Client, wire::Ready), Status> {
        let (tx, rx) = mpsc::channel(16);
        tx.send(request(
            0,
            Input::Hello(wire::Hello {
                participant: name.into(),
                token,
            }),
        ))
        .await
        .unwrap();
        let mut stream = timeout(WAIT, self.client().connect(ReceiverStream::new(rx)))
            .await
            .unwrap()?
            .into_inner();
        let first = timeout(WAIT, stream.message())
            .await
            .unwrap()?
            .expect("ready");
        let Body::Ready(ready) = first.body.unwrap() else {
            panic!("expected ready")
        };
        assert_eq!(first.request_id, 0);
        assert_ne!(ready.generation, 0);
        assert!(ready.peers.iter().any(|presence| {
            presence.phase == wire::Phase::Connected as i32
                && presence.operations.is_empty()
                && presence.peer.as_ref().is_some_and(|peer| {
                    peer.participant == name && peer.generation == ready.generation
                })
        }));
        Ok((Client { tx, stream }, ready))
    }
}

#[tokio::test]
async fn bootstrap_revokes_the_live_attempt_before_reusing_the_name() {
    use tonic::Code;
    use wire::{CallOutcome, CallReason, ChangeStatus, Phase};

    let router = NextRouter::bootstrap(
        "owner".into(),
        TOKEN.into(),
        BTreeMap::from([(
            "worker".into(),
            serde_json::from_value(json!({
                "provide": ["example.echo"],
            }))
            .unwrap(),
        )]),
    )
    .unwrap();
    let listener = Listener::serve(router.clone()).await;
    let (mut owner, _) = listener.connect("owner").await.unwrap();
    let old = format!("{TOKEN}2");
    assert!(
        router
            .launch_module("worker", old.clone(), || Err::<(), _>(io::Error::other(
                "spawn failed"
            )))
            .unwrap()
            .is_err()
    );
    assert!(
        matches!(listener.connect("worker").await, Err(e) if e.code() == Code::Unauthenticated)
    );
    router
        .launch_module("worker", old.clone(), || Ok(()))
        .unwrap()
        .unwrap();
    let (mut worker, ready) = listener.connect("worker").await.unwrap();
    owner
        .presence("worker", ready.generation, Phase::Connected)
        .await;
    worker.send(1, activate(&["example.echo"])).await;
    assert_eq!(worker.recv().await, (1, change_ack(ChangeStatus::Ok)));
    worker
        .presence("worker", ready.generation, Phase::Active)
        .await;
    owner
        .presence("worker", ready.generation, Phase::Active)
        .await;
    let target = peer_ref("worker", ready.generation);
    owner.send(1, call(Some(target.clone()), 30_000)).await;
    worker.invoke().await;

    router.revoke_module("worker");
    owner
        .presence("worker", ready.generation, Phase::Disconnected)
        .await;
    owner
        .terminal(
            1,
            CallOutcome::Unknown,
            CallReason::TargetDisconnected,
            Some(target),
        )
        .await;
    assert!(
        matches!(timeout(WAIT, worker.stream.message()).await.unwrap(), Err(e) if e.code() == Code::Unauthenticated)
    );
    let fresh = format!("{TOKEN}3");
    router
        .launch_module("worker", fresh.clone(), || Ok(()))
        .unwrap()
        .unwrap();
    assert!(
        matches!(listener.connect_as("worker", old).await, Err(e) if e.code() == Code::Unauthenticated)
    );
    let (mut replacement, next) = listener.connect_as("worker", fresh).await.unwrap();
    assert!(next.generation > ready.generation);
    owner
        .presence("worker", next.generation, Phase::Connected)
        .await;
    replacement.send(1, activate(&["other.operation"])).await;
    assert_eq!(
        replacement.recv().await,
        (1, error(ErrorCode::PermissionDenied))
    );

    let mut stopped = router.subscribe_stop();
    router.shutdown();
    stopped.changed().await.unwrap();
    assert!(
        router
            .launch_module::<()>("worker", format!("{TOKEN}4"), || panic!(
                "spawn after shutdown"
            ))
            .is_none()
    );
    assert!(
        matches!(timeout(WAIT, owner.stream.message()).await.unwrap(), Err(e) if e.code() == Code::Unavailable)
    );
    assert!(matches!(listener.connect("owner").await, Err(e) if e.code() == Code::Unauthenticated));
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.shutdown.take().unwrap().send(());
        self.task.abort();
    }
}

struct Client {
    tx: mpsc::Sender<wire::ClientFrame>,
    stream: Streaming<wire::ServerFrame>,
}

impl Client {
    async fn send(&self, id: u64, body: Input) {
        self.tx.send(request(id, body)).await.unwrap();
    }

    async fn recv(&mut self) -> (u64, Body) {
        let frame = timeout(WAIT, self.stream.message())
            .await
            .unwrap()
            .unwrap()
            .expect("server frame");
        assert!(frame.encoded_len() <= FRAME_LIMIT);
        (frame.request_id, frame.body.unwrap())
    }

    async fn presence(
        &mut self,
        name: &str,
        generation: u64,
        phase: wire::Phase,
    ) -> wire::Presence {
        let (id, body) = self.recv().await;
        let Body::PeerChanged(presence) = body else {
            panic!("expected presence, got {body:?}")
        };
        assert_eq!(id, 0);
        assert_eq!(presence.peer, Some(peer_ref(name, generation)));
        assert_eq!(presence.phase(), phase);
        presence
    }

    async fn result(&mut self, id: u64) -> Value {
        let mut result = Vec::new();
        for index in 0.. {
            let (actual, body) = self.recv().await;
            assert_eq!(actual, id);
            let Body::ResultPart(chunk) = body else {
                panic!("expected result, got {body:?}")
            };
            assert_eq!(chunk.index, index);
            assert!(!chunk.data.is_empty());
            result.extend(chunk.data);
            if chunk.last {
                return serde_json::from_slice(&result).unwrap();
            }
        }
        unreachable!();
    }

    async fn close(self) {
        let Self { tx, mut stream } = self;
        drop(tx);
        assert!(
            timeout(WAIT, stream.message())
                .await
                .unwrap()
                .unwrap()
                .is_none()
        );
    }
}

fn request(id: u64, body: Input) -> wire::ClientFrame {
    wire::ClientFrame {
        request_id: id,
        body: Some(body),
    }
}

fn peer_ref(name: &str, generation: u64) -> wire::PeerRef {
    wire::PeerRef {
        participant: name.into(),
        generation,
    }
}

#[tokio::test]
async fn full_executor_queue_distinguishes_handoff_and_cleans_up() {
    use wire::{CallOutcome, CallReason, Phase};
    let router = NextRouter::new(
        BTreeMap::from([
            ("publisher".into(), TOKEN.into()),
            ("worker".into(), format!("{TOKEN}1")),
        ]),
        BTreeMap::from([
            ("publisher".into(), Access::owner()),
            ("worker".into(), Access::owner()),
        ]),
        1024,
        WAIT,
    );
    let mut owner = router.owner.lock().unwrap();
    let mut admit = |name: &str, token: String, slots| {
        let (send, receive) = mpsc::channel(slots);
        let (stop, stopped) = watch::channel(None);
        let (accepted, _) = owner
            .admit(
                wire::Hello {
                    participant: name.into(),
                    token,
                },
                send,
                stop,
            )
            .unwrap();
        (accepted, receive, stopped)
    };
    let (caller, mut caller_rx, _) = admit("publisher", TOKEN.into(), SMALL_QUEUE);
    let (executor, mut executor_rx, stopped) = admit("worker", format!("{TOKEN}1"), 2);
    let target = peer_ref("worker", executor.generation);
    assert!(
        matches!(caller_rx.try_recv().unwrap().body, Some(Body::PeerChanged(ref p)) if p.phase() == Phase::Connected)
    );
    owner.activate(&executor.session, 1, vec!["example.echo".into()]);
    assert!(matches!(
        executor_rx.try_recv().unwrap().body,
        Some(Body::ChangeAck(_))
    ));
    assert!(
        matches!(executor_rx.try_recv().unwrap().body, Some(Body::PeerChanged(ref p)) if p.phase() == Phase::Active)
    );
    assert!(
        matches!(caller_rx.try_recv().unwrap().body, Some(Body::PeerChanged(ref p)) if p.phase() == Phase::Active)
    );

    for id in 1..=3 {
        let Input::Call(call) = call(Some(target.clone()), 5000) else {
            unreachable!()
        };
        owner.call(&caller.session, id, call);
    }
    assert!(
        matches!(&*stopped.borrow(), Some(status) if status.code() == tonic::Code::ResourceExhausted)
    );
    assert!(
        matches!(caller_rx.try_recv().unwrap().body, Some(Body::PeerChanged(ref p)) if p.phase() == Phase::Disconnected)
    );
    for id in 1..=3 {
        let terminal = caller_rx.try_recv().unwrap();
        assert_eq!(terminal.request_id, id);
        let Some(Body::CallResult(result)) = &terminal.body else {
            panic!("expected terminal")
        };
        if id < 3 {
            assert_eq!(
                (result.outcome(), result.reason(), &result.executor),
                (
                    CallOutcome::Unknown,
                    CallReason::TargetDisconnected,
                    &Some(target.clone())
                )
            );
        } else {
            assert_eq!(
                (result.outcome(), result.reason(), &result.executor),
                (
                    CallOutcome::Unavailable,
                    CallReason::TargetQueueClosed,
                    &None
                )
            );
        }
    }
    assert!(owner.calls.is_empty());
    assert!(!owner.active(&executor.session));

    // A terminal that cannot be queued evicts the caller as well, without
    // carrying its pending work into a replacement connection.
    let (send, mut replacement_rx) = mpsc::channel(2);
    let (stop, _) = watch::channel(None);
    let (replacement, _) = owner
        .admit(
            wire::Hello {
                participant: "worker".into(),
                token: format!("{TOKEN}1"),
            },
            send,
            stop,
        )
        .unwrap();
    owner.disconnect(&executor.session);
    owner.activate(&replacement.session, 1, vec!["example.echo".into()]);
    replacement_rx.try_recv().unwrap();
    replacement_rx.try_recv().unwrap();
    let target = peer_ref("worker", replacement.generation);
    let Input::Call(call) = call(Some(target), 5000) else {
        unreachable!()
    };
    owner.call(&caller.session, 4, call);
    let invoke = replacement_rx.try_recv().unwrap();
    let Some(Body::Invoke(invoke)) = &invoke.body else {
        panic!("expected invoke")
    };
    for id in 0..(SMALL_QUEUE - 2) as u64 {
        assert!(owner.send(&caller.session, id, error(ErrorCode::InvalidCommand)));
    }
    let Input::Complete(complete) = complete(invoke.invocation_id, true, b"null") else {
        unreachable!()
    };
    owner.complete_call(&replacement.session, 2, complete);
    assert!(!owner.active(&caller.session));
    assert!(owner.calls.is_empty());
    assert!(
        matches!(replacement_rx.try_recv().unwrap().body, Some(Body::PeerChanged(ref p)) if p.phase() == Phase::Disconnected)
    );
    assert!(
        matches!(replacement_rx.try_recv().unwrap().body, Some(Body::ChangeAck(ref ack)) if ack.status() == wire::ChangeStatus::Ok)
    );
}

#[tokio::test]
async fn rpc_uses_grants_on_authenticated_participants() {
    use wire::subscription_change::Change::{Add, Replace};
    use wire::{ChangeStatus, Phase};
    let managed = serde_json::from_value(json!({
        "subscribe": [{"example":{"request":true}}],
        "publish": [{"example":{"ready":true}}],
        "provide": ["example.echo"],
    }))
    .unwrap();
    let listener = Listener::with_access(
        1024,
        WAIT,
        BTreeMap::from([
            ("publisher".into(), Access::owner()),
            ("worker".into(), managed),
        ]),
    )
    .await;
    let (mut owner, _) = listener.connect("publisher").await.unwrap();
    let (mut worker, ready) = listener.connect("worker").await.unwrap();
    owner
        .presence("worker", ready.generation, Phase::Connected)
        .await;
    let exact = br#"{"example":{"request":true}}"#.to_vec();
    worker.send(1, change(Add(exact.clone()))).await;
    assert_eq!(worker.recv().await, (1, change_ack(ChangeStatus::Ok)));
    worker
        .send(
            2,
            change(Replace(wire::Replacement {
                old: exact,
                new: b"true".to_vec(),
            })),
        )
        .await;
    assert_eq!(worker.recv().await, (2, error(ErrorCode::PermissionDenied)));
    worker
        .send(3, activate(&["example.echo", "other.operation"]))
        .await;
    assert_eq!(worker.recv().await, (3, error(ErrorCode::PermissionDenied)));
    worker.send(4, call(None, 1000)).await;
    assert_eq!(worker.recv().await, (4, error(ErrorCode::PermissionDenied)));
    worker
        .send(5, publish(br#"{"example":{"request":{}}}"#.as_slice()))
        .await;
    assert_eq!(worker.recv().await, (5, error(ErrorCode::PermissionDenied)));
    owner
        .send(
            1,
            publish(br#"{"example":{"request":{},"private":true}}"#.as_slice()),
        )
        .await;
    assert_eq!(owner.recv().await, (1, ack(0, 0)));
    let document = br#"{"example":{"request":{"preserve":"all"}}}"#;
    owner.send(2, publish(document.as_slice())).await;
    assert_eq!(owner.recv().await, (2, ack(1, 0)));
    assert!(matches!(worker.recv().await, (0, Body::Delivery(d)) if d.json == document));
    worker.send(6, activate(&["example.echo"])).await;
    assert_eq!(worker.recv().await, (6, change_ack(ChangeStatus::Ok)));
    worker
        .presence("worker", ready.generation, Phase::Active)
        .await;
    owner
        .presence("worker", ready.generation, Phase::Active)
        .await;
}

#[tokio::test]
async fn rpc_pending_capacity_is_released_when_the_caller_disconnects() {
    use wire::{CallOutcome, CallReason, ChangeStatus, Phase};
    let listener = Listener::start(1024).await;
    let (mut worker, ready) = listener.connect("worker").await.unwrap();
    let target = peer_ref("worker", ready.generation);
    worker.send(1, activate(&["example.echo"])).await;
    assert_eq!(worker.recv().await, (1, change_ack(ChangeStatus::Ok)));
    worker
        .presence("worker", target.generation, Phase::Active)
        .await;
    let (caller, ready) = listener.connect("publisher").await.unwrap();
    worker
        .presence("publisher", ready.generation, Phase::Connected)
        .await;
    let mut last = 0;
    for id in 1..=1024 {
        caller.send(id, call(Some(target.clone()), 300_000)).await;
        let invoke = worker.invoke().await;
        assert!(invoke.invocation_id > last);
        last = invoke.invocation_id;
    }
    let mut caller = caller;
    caller.send(1025, call(Some(target.clone()), 300_000)).await;
    assert!(
        caller
            .terminal(
                1025,
                CallOutcome::ResourceExhausted,
                CallReason::PendingCapacity,
                None
            )
            .await
            .is_empty()
    );
    caller.close().await;
    worker
        .presence("publisher", ready.generation, Phase::Disconnected)
        .await;
    let (caller, replacement) = listener.connect("publisher").await.unwrap();
    worker
        .presence("publisher", replacement.generation, Phase::Connected)
        .await;
    caller.send(1, call(Some(target), 300_000)).await;
    let invoke = worker.invoke().await;
    assert!(invoke.invocation_id > last);
    assert_eq!(
        invoke.caller,
        Some(peer_ref("publisher", replacement.generation))
    );
    worker.send(2, complete(last, true, b"null")).await;
    assert_eq!(worker.recv().await, (2, change_ack(ChangeStatus::NotFound)));
}

fn activate(names: &[&str]) -> Input {
    Input::Activate(wire::Activate {
        operations: names.iter().map(ToString::to_string).collect(),
    })
}

fn call(target: Option<wire::PeerRef>, timeout_ms: u32) -> Input {
    Input::Call(wire::Call {
        operation: "example.echo".into(),
        json: b"{}".to_vec(),
        timeout_ms,
        target,
    })
}

fn complete(invocation_id: u64, succeeded: bool, json: &[u8]) -> Input {
    Input::Complete(wire::Complete {
        invocation_id,
        succeeded,
        json: json.to_vec(),
    })
}

fn change_ack(status: wire::ChangeStatus) -> Body {
    Body::ChangeAck(wire::ChangeAck {
        status: status as i32,
    })
}

impl Client {
    async fn invoke(&mut self) -> wire::Invoke {
        let (id, body) = self.recv().await;
        let Body::Invoke(invoke) = body else {
            panic!("expected invoke, got {body:?}")
        };
        assert_eq!(id, 0);
        invoke
    }

    async fn terminal(
        &mut self,
        id: u64,
        outcome: wire::CallOutcome,
        reason: wire::CallReason,
        executor: Option<wire::PeerRef>,
    ) -> Vec<u8> {
        let (actual, body) = self.recv().await;
        let Body::CallResult(result) = body else {
            panic!("expected terminal, got {body:?}")
        };
        assert_eq!(actual, id);
        assert_eq!(result.outcome(), outcome);
        assert_eq!(result.reason(), reason);
        assert_eq!(result.executor, executor);
        result.json
    }
}

#[tokio::test]
async fn rpc_activate_correlates_exact_connections_and_rejects_stale_completions() {
    use wire::{CallOutcome::*, CallReason::*, ChangeStatus, Phase::*};

    let listener = Listener::start(1024).await;
    let (mut worker, worker_ready) = listener.connect("worker").await.unwrap();
    let target = peer_ref("worker", worker_ready.generation);
    worker
        .send(1, activate(&["example.echo", "example.echo"]))
        .await;
    assert_eq!(worker.recv().await, (1, change_ack(ChangeStatus::Ok)));
    assert_eq!(
        worker
            .presence("worker", target.generation, Active)
            .await
            .operations,
        ["example.echo"]
    );
    worker.send(2, activate(&["example.echo"])).await;
    assert_eq!(worker.recv().await, (2, change_ack(ChangeStatus::NoChange)));
    worker.send(3, activate(&[])).await;
    assert_eq!(worker.recv().await, (3, error(ErrorCode::InvalidCommand)));

    let (mut caller, ready) = listener.connect("publisher").await.unwrap();
    assert!(
        ready
            .peers
            .iter()
            .any(|p| p.peer.as_ref() == Some(&target) && p.phase() == Active)
    );
    let origin = peer_ref("publisher", ready.generation);
    worker
        .presence("publisher", origin.generation, Connected)
        .await;
    let (mut outsider, ready) = listener.connect("observer").await.unwrap();
    caller
        .presence("observer", ready.generation, Connected)
        .await;
    worker
        .presence("observer", ready.generation, Connected)
        .await;

    caller.send(1, call(Some(target.clone()), 10_000)).await;
    let invoke = worker.invoke().await;
    assert_eq!(invoke.caller, Some(origin));
    assert_eq!(
        (
            invoke.operation.as_str(),
            invoke.timeout_ms,
            invoke.json.as_slice()
        ),
        ("example.echo", 10_000, b"{}".as_slice())
    );
    outsider
        .send(1, complete(invoke.invocation_id, true, b"null"))
        .await;
    assert_eq!(
        outsider.recv().await,
        (1, change_ack(ChangeStatus::NotFound))
    );
    worker
        .send(4, complete(invoke.invocation_id, true, b"{} {}"))
        .await;
    assert_eq!(worker.recv().await, (4, error(ErrorCode::InvalidJson)));
    worker
        .send(5, complete(invoke.invocation_id, false, b"null"))
        .await;
    assert_eq!(
        caller
            .terminal(1, Failed, wire::CallReason::None, Some(target.clone()))
            .await,
        b"null"
    );
    assert_eq!(worker.recv().await, (5, change_ack(ChangeStatus::Ok)));

    caller.send(2, call(Some(target.clone()), 10_000)).await;
    let interrupted = worker.invoke().await.invocation_id;
    worker.close().await;
    caller
        .presence("worker", target.generation, Disconnected)
        .await;
    outsider
        .presence("worker", target.generation, Disconnected)
        .await;
    assert!(
        caller
            .terminal(2, Unknown, TargetDisconnected, Some(target.clone()))
            .await
            .is_empty()
    );
    let (mut replacement, ready) = listener.connect("worker").await.unwrap();
    assert!(ready.generation > target.generation);
    caller.presence("worker", ready.generation, Connected).await;
    replacement.send(1, activate(&["example.echo"])).await;
    assert_eq!(replacement.recv().await, (1, change_ack(ChangeStatus::Ok)));
    replacement
        .presence("worker", ready.generation, Active)
        .await;
    caller.presence("worker", ready.generation, Active).await;
    caller.send(3, call(Some(target), 10_000)).await;
    assert!(
        caller
            .terminal(3, Unavailable, NoExecutor, Option::None)
            .await
            .is_empty()
    );
    replacement
        .send(2, complete(interrupted, true, b"null"))
        .await;
    assert_eq!(
        replacement.recv().await,
        (2, change_ack(ChangeStatus::NotFound))
    );
}

#[tokio::test]
async fn rpc_deadline_ambiguity_and_cancel_do_not_retry() {
    use wire::{
        CallOutcome::*,
        CallReason::{Deadline, MultipleExecutors, NoExecutor},
        ChangeStatus,
        Phase::*,
    };
    let listener = Listener::start(1024).await;
    let (mut worker, worker_ready) = listener.connect("worker").await.unwrap();
    let target = peer_ref("worker", worker_ready.generation);
    let (mut caller, caller_ready) = listener.connect("publisher").await.unwrap();
    worker
        .presence("publisher", caller_ready.generation, Connected)
        .await;
    caller.send(1, call(None, 0)).await;
    assert_eq!(caller.recv().await, (1, error(ErrorCode::InvalidCommand)));
    caller.send(2, call(None, 5000)).await;
    assert!(
        caller
            .terminal(2, Unavailable, NoExecutor, None)
            .await
            .is_empty()
    );
    worker.send(1, activate(&["example.echo"])).await;
    assert_eq!(worker.recv().await, (1, change_ack(ChangeStatus::Ok)));
    worker.presence("worker", target.generation, Active).await;
    caller.presence("worker", target.generation, Active).await;
    caller.send(3, activate(&["example.echo"])).await;
    assert_eq!(caller.recv().await, (3, change_ack(ChangeStatus::Ok)));
    caller
        .presence("publisher", caller_ready.generation, Active)
        .await;
    worker
        .presence("publisher", caller_ready.generation, Active)
        .await;
    caller.send(4, call(None, 5000)).await;
    assert!(
        caller
            .terminal(4, Ambiguous, MultipleExecutors, None)
            .await
            .is_empty()
    );
    caller.send(5, call(Some(target.clone()), 10_000)).await;
    let invoke = worker.invoke().await;
    caller
        .send(6, Input::Cancel(wire::Cancel { target_id: 5 }))
        .await;
    assert_eq!(
        caller.recv().await,
        (
            6,
            Body::CancelAck(wire::CancelAck {
                status: CancelStatus::NotCancellable as i32
            })
        )
    );
    worker
        .send(2, complete(invoke.invocation_id, true, b"{}"))
        .await;
    assert_eq!(worker.recv().await, (2, change_ack(ChangeStatus::Ok)));
    assert_eq!(
        caller
            .terminal(5, Succeeded, wire::CallReason::None, Some(target.clone()))
            .await,
        b"{}"
    );

    caller.send(7, call(Some(target.clone()), 20)).await;
    let late = worker.invoke().await;
    assert!(
        caller
            .terminal(7, Unknown, Deadline, Some(target))
            .await
            .is_empty()
    );
    worker
        .send(3, complete(late.invocation_id, true, b"{}"))
        .await;
    assert_eq!(worker.recv().await, (3, change_ack(ChangeStatus::NotFound)));
    caller
        .send(8, Input::Cancel(wire::Cancel { target_id: 7 }))
        .await;
    assert_eq!(
        caller.recv().await,
        (
            8,
            Body::CancelAck(wire::CancelAck {
                status: CancelStatus::NotActive as i32
            })
        )
    );
}

fn publish(json: impl Into<Vec<u8>>) -> Input {
    Input::Publish(wire::Publish { json: json.into() })
}

fn read(address: Value) -> Input {
    Input::StateRead(wire::StateRead {
        json: encode(json!({"addresses":[address]})),
    })
}

fn encode(value: Value) -> Vec<u8> {
    serde_json::to_vec(&value).unwrap()
}

fn edit(address: Value, value: Value) -> Vec<u8> {
    encode(json!({"edits":[{"address":address,"value":value}]}))
}

fn write(input: wire::state_write::Input) -> Input {
    Input::StateWrite(wire::StateWrite { input: Some(input) })
}

fn inline(address: Value, value: Value) -> Input {
    write(wire::state_write::Input::Json(edit(address, value)))
}

fn upload(bytes: usize) -> Input {
    write(wire::state_write::Input::UploadBytes(bytes as u64))
}

fn part(index: u64, data: &[u8], last: bool) -> Input {
    Input::UploadPart(wire::Chunk {
        index,
        data: data.to_vec(),
        last,
    })
}

fn change(change: wire::subscription_change::Change) -> Input {
    Input::SubscriptionChange(wire::SubscriptionChange {
        change: Some(change),
    })
}

fn ack(queued: u64, skipped: u64) -> Body {
    Body::PublishAck(wire::PublishAck { queued, skipped })
}

fn error(code: ErrorCode) -> Body {
    Body::RequestError(wire::RequestError { code: code as i32 })
}

fn ok(value: Value) -> Value {
    json!({"results":[{"status":"ok","value":value}]})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mirror_and_delivery_are_session_scoped() {
    use wire::subscription_change::Change::{Add, Replace};
    let listener = Listener::start(1024).await;
    let (mut sender, sender_ready) = listener.connect("publisher").await.unwrap();
    let (mut observer, ready) = listener.connect("observer").await.unwrap();
    sender
        .presence("observer", ready.generation, wire::Phase::Connected)
        .await;
    assert_eq!(ready.peers.len(), 2);
    assert!(
        matches!(listener.connect("observer").await, Err(e) if e.code() == tonic::Code::AlreadyExists)
    );
    assert!(
        matches!(listener.connect("stranger").await, Err(e) if e.code() == tonic::Code::Unauthenticated)
    );

    let old = br#"{"app":{"*":true}}"#.to_vec();
    let new = br#"{"app":{"leaf":true}}"#.to_vec();
    for (id, selector) in [(1, old.clone()), (2, new.clone())] {
        observer.send(id, change(Add(selector))).await;
        assert_eq!(
            observer.recv().await,
            (id, Body::ChangeAck(wire::ChangeAck { status: 1 }))
        );
    }
    observer
        .send(3, change(Replace(wire::Replacement { old, new })))
        .await;
    assert_eq!(
        observer.recv().await,
        (3, Body::ChangeAck(wire::ChangeAck { status: 1 }))
    );

    let mirror = json!({"router":{"subscriptions":true}});
    sender.send(1, read(mirror.clone())).await;
    assert_eq!(
        sender.result(1).await,
        ok(json!({"observer":[{"app":{"leaf":true}}]}))
    );
    sender
        .send(2, publish(br#"{"app":{"other":null}}"#.as_slice()))
        .await;
    assert_eq!(sender.recv().await, (2, ack(0, 0)));
    let document = b"\n{\"app\":{\"leaf\":null}, \"extra\":1}\t";
    sender.send(3, publish(document.as_slice())).await;
    assert_eq!(sender.recv().await, (3, ack(1, 0)));
    assert_eq!(
        observer.recv().await,
        (
            0,
            Body::Delivery(wire::Delivery {
                sender: "publisher".into(),
                sender_generation: sender_ready.generation,
                json: document.to_vec(),
            })
        )
    );
    sender
        .send(4, inline(json!({"app":true}), json!({"value":13})))
        .await;
    assert_eq!(sender.result(4).await, json!({"results":[{"status":"ok"}]}));
    assert!(
        timeout(Duration::from_millis(80), observer.stream.message())
            .await
            .is_err()
    );
    observer.close().await;
    sender
        .presence("observer", ready.generation, wire::Phase::Disconnected)
        .await;
    sender.send(5, read(mirror)).await;
    assert_eq!(sender.result(5).await, ok(json!({})));
    let (mut observer, reconnected) = listener.connect("observer").await.unwrap();
    assert!(reconnected.generation > ready.generation);
    observer.send(1, read(json!({"app":true}))).await;
    assert_eq!(observer.result(1).await, ok(json!({"value":13})));
    let restarted = Listener::start(1024).await;
    let (mut fresh, _) = restarted.connect("observer").await.unwrap();
    fresh.send(1, read(json!(true))).await;
    assert_eq!(
        fresh.result(1).await,
        ok(json!({"router":{"subscriptions":{}}}))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn multipart_commit_abort_and_read_consistency_with_small_commands() {
    use wire::subscription_change::Change::Add;
    const PART: usize = 4096;
    let listener = Listener::start(PART).await;
    let (mut writer, writer_ready) = listener.connect("publisher").await.unwrap();
    let (mut reader, reader_ready) = listener.connect("observer").await.unwrap();
    writer
        .presence("observer", reader_ready.generation, wire::Phase::Connected)
        .await;
    let address = json!({"item":true});
    writer.send(1, inline(address.clone(), json!("old"))).await;
    writer.result(1).await;
    let large = "é".repeat(2 * FRAME_LIMIT / 3);
    let document = edit(address.clone(), json!(large));
    assert!(document.len() > FRAME_LIMIT);
    let split = document.iter().position(|byte| !byte.is_ascii()).unwrap() + 1;

    writer.send(2, upload(document.len())).await;
    writer.send(2, part(0, &document[..split], false)).await;
    writer
        .send(3, Input::Cancel(wire::Cancel { target_id: 2 }))
        .await;
    assert_eq!(writer.recv().await, (2, error(ErrorCode::Cancelled)));
    assert_eq!(
        writer.recv().await,
        (
            3,
            Body::CancelAck(wire::CancelAck {
                status: CancelStatus::Cancelled as i32
            })
        )
    );
    writer.send(2, part(1, b"obsolete", false)).await;
    writer.send(4, upload(document.len())).await;
    writer.send(4, part(0, &document[..split], false)).await;
    writer.close().await;
    reader
        .presence(
            "publisher",
            writer_ready.generation,
            wire::Phase::Disconnected,
        )
        .await;
    reader.send(1, read(address.clone())).await;
    assert_eq!(reader.result(1).await, ok(json!("old")));

    let (mut writer, reconnected) = listener.connect("publisher").await.unwrap();
    reader
        .presence("publisher", reconnected.generation, wire::Phase::Connected)
        .await;
    writer.send(1, upload(document.len())).await;
    writer.send(1, part(0, &document[..split], false)).await;
    writer.send(2, publish(b"null".as_slice())).await;
    assert_eq!(writer.recv().await, (2, ack(0, 0)));
    reader.send(2, read(address.clone())).await;
    assert_eq!(reader.result(2).await, ok(json!("old")));
    let rest = document[split..].chunks(1024 * 1024);
    let count = rest.len();
    for (index, chunk) in rest.enumerate() {
        writer
            .send(1, part((index + 1) as u64, chunk, index + 1 == count))
            .await;
    }
    assert_eq!(writer.result(1).await, json!({"results":[{"status":"ok"}]}));

    reader.send(3, change(Add(b"true".to_vec()))).await;
    assert_eq!(
        reader.recv().await,
        (3, Body::ChangeAck(wire::ChangeAck { status: 1 }))
    );
    reader.send(4, read(address.clone())).await;
    let (id, body) = reader.recv().await;
    let Body::ResultPart(first) = body else {
        panic!("expected first part")
    };
    assert_eq!(id, 4);
    assert_eq!(first.index, 0);
    assert!(!first.last);
    let mut bytes = first.data;
    writer.send(3, inline(address.clone(), json!("new"))).await;
    writer.result(3).await;
    writer.send(4, publish(b"true".as_slice())).await;
    assert_eq!(writer.recv().await, (4, ack(1, 0)));
    reader.send(5, read(address)).await;
    let mut next_index = 1;
    let (mut delivered, mut latest, mut completed) = (false, false, false);
    while !(delivered && latest && completed) {
        match reader.recv().await {
            (0, Body::Delivery(delivery)) => {
                assert!(
                    !completed,
                    "delivery must make progress before the large read ends"
                );
                assert_eq!(delivery.json, b"true");
                delivered = true;
            }
            (4, Body::ResultPart(chunk)) => {
                assert_eq!(chunk.index, next_index);
                next_index += 1;
                bytes.extend(chunk.data);
                completed = chunk.last;
            }
            (5, Body::ResultPart(chunk)) => {
                assert!(
                    !completed,
                    "a second result ID must progress during the first"
                );
                assert!(chunk.last);
                assert_eq!(
                    serde_json::from_slice::<Value>(&chunk.data).unwrap(),
                    ok(json!("new"))
                );
                latest = true;
            }
            actual => panic!("unexpected frame {actual:?}"),
        }
    }
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        ok(json!(large))
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frame_limits_use_full_protobuf_in_both_directions() {
    let listener = Listener::start(FRAME_LIMIT).await;
    let (mut sender, _) = listener.connect("publisher").await.unwrap();
    let (mut receiver, ready) = listener.connect("observer").await.unwrap();
    sender
        .presence("observer", ready.generation, wire::Phase::Connected)
        .await;
    receiver
        .send(
            1,
            change(wire::subscription_change::Change::Add(b"true".to_vec())),
        )
        .await;
    receiver.recv().await;

    let ready_generation = 1;
    let delivery_size = |json| {
        frame(
            0,
            Body::Delivery(wire::Delivery {
                sender: "publisher".into(),
                sender_generation: ready_generation,
                json,
            }),
        )
        .encode_to_vec()
        .len()
    };
    for (id, length) in [(1, FRAME_LIMIT - 1), (2, FRAME_LIMIT), (3, FRAME_LIMIT + 1)] {
        let json = with_size(length, delivery_size);
        assert!(request(id, publish(json.clone())).encoded_len() <= FRAME_LIMIT);
        sender.send(id, publish(json.clone())).await;
        if length > FRAME_LIMIT {
            assert_eq!(sender.recv().await, (id, error(ErrorCode::FrameTooLarge)));
        } else {
            assert_eq!(sender.recv().await, (id, ack(1, 0)));
            assert!(matches!(receiver.recv().await, (0, Body::Delivery(d)) if d.json == json));
        }
    }
    receiver.close().await;
    sender
        .presence("observer", ready.generation, wire::Phase::Disconnected)
        .await;
    let full_input = with_size(FRAME_LIMIT, |json| {
        request(4, publish(json)).encode_to_vec().len()
    });
    sender.send(4, publish(full_input)).await;
    assert_eq!(sender.recv().await, (4, error(ErrorCode::FrameTooLarge)));
    let oversize = with_size(FRAME_LIMIT + 1, |json| {
        request(5, publish(json)).encode_to_vec().len()
    });
    sender.send(5, publish(oversize)).await;
    let status = timeout(WAIT, sender.stream.message())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(status.code(), tonic::Code::OutOfRange);
}

fn with_size(target: usize, measure: impl Fn(Vec<u8>) -> usize) -> Vec<u8> {
    let seed = vec![b' '; FRAME_LIMIT - 128];
    let size = seed.len() + target - measure(seed);
    let mut json = vec![b'x'; size];
    json[0] = b'"';
    json[size - 1] = b'"';
    assert_eq!(measure(json.clone()), target);
    json
}

#[tokio::test]
async fn rpc_checks_transformed_invoke_and_result_sizes() {
    use wire::{CallOutcome, CallReason, ChangeStatus, Phase};
    let listener = Listener::start(1024).await;
    let (mut worker, ready) = listener.connect("worker").await.unwrap();
    let target = peer_ref("worker", ready.generation);
    worker.send(1, activate(&["example.echo"])).await;
    assert_eq!(worker.recv().await, (1, change_ack(ChangeStatus::Ok)));
    worker
        .presence("worker", target.generation, Phase::Active)
        .await;
    let (mut caller, ready) = listener.connect("publisher").await.unwrap();
    worker
        .presence("publisher", ready.generation, Phase::Connected)
        .await;

    let command = |json| {
        Input::Call(wire::Call {
            operation: "example.echo".into(),
            json,
            timeout_ms: 30_000,
            target: None,
        })
    };
    let json = with_size(FRAME_LIMIT, |json| request(1, command(json)).encoded_len());
    caller.send(1, command(json)).await;
    assert_eq!(caller.recv().await, (1, error(ErrorCode::FrameTooLarge)));
    caller.send(2, call(Some(target.clone()), 30_000)).await;
    let invoke = worker.invoke().await;
    assert_eq!(invoke.invocation_id, 1);
    let json = with_size(FRAME_LIMIT, |json| {
        request(2, complete(invoke.invocation_id, true, &json)).encoded_len()
    });
    worker
        .send(2, complete(invoke.invocation_id, true, &json))
        .await;
    assert_eq!(worker.recv().await, (2, error(ErrorCode::FrameTooLarge)));
    worker
        .send(3, complete(invoke.invocation_id, false, b"null"))
        .await;
    assert_eq!(worker.recv().await, (3, change_ack(ChangeStatus::Ok)));
    assert_eq!(
        caller
            .terminal(2, CallOutcome::Failed, CallReason::None, Some(target))
            .await,
        b"null"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_upload_and_idle_timeout_leave_no_state_change() {
    let listener = Listener::with_idle(1024, Duration::from_millis(300)).await;
    let (mut client, _) = listener.connect("publisher").await.unwrap();
    let address = json!({"item":true});
    client.send(1, upload(10)).await;
    client.send(1, part(1, b"bad", false)).await;
    assert_eq!(client.recv().await, (1, error(ErrorCode::InvalidMultipart)));
    client.send(2, upload(10)).await;
    assert_eq!(client.recv().await, (2, error(ErrorCode::TransferTimeout)));
    client.send(2, part(0, b"ignored", false)).await;
    client.send(3, read(address)).await;
    assert_eq!(
        client.result(3).await,
        json!({"results":[{"status":"not_found"}]})
    );
    client.send(4, activate(&["invalid operation"])).await;
    assert_eq!(client.recv().await, (4, error(ErrorCode::InvalidCommand)));
    client.send(4, publish(b"true".as_slice())).await;
    assert_eq!(
        timeout(WAIT, client.stream.message())
            .await
            .unwrap()
            .unwrap_err()
            .code(),
        tonic::Code::InvalidArgument
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wildcard_delete_uses_the_current_mirror_and_preserves_other_edits() {
    let listener = Listener::start(1024).await;
    let (mut a, _) = listener.connect("publisher").await.unwrap();
    let (mut b, ready) = listener.connect("observer").await.unwrap();
    a.presence("observer", ready.generation, wire::Phase::Connected)
        .await;
    a.send(
        1,
        inline(
            json!({"app":true}),
            json!({"subscriptions":{"observer":[true]},"other":37}),
        ),
    )
    .await;
    a.result(1).await;
    b.send(
        1,
        change(wire::subscription_change::Change::Add(b"true".to_vec())),
    )
    .await;
    b.recv().await;
    a.send(
        2,
        Input::StateDelete(wire::StateDelete {
            json: encode(json!({"edits":[
                {"address":{"*":{"subscriptions":{"observer":true}}}},
                {"address":{"app":{"other":true}}}
            ]})),
        }),
    )
    .await;
    assert_eq!(
        a.result(2).await,
        json!({"results":[{"status":"protected_path"},{"status":"ok"}]})
    );
    a.send(3, read(json!({"app":true}))).await;
    assert_eq!(
        a.result(3).await,
        ok(json!({"subscriptions":{"observer":[true]}}))
    );
    b.close().await;
    a.presence("observer", ready.generation, wire::Phase::Disconnected)
        .await;
    a.send(
        4,
        Input::StateDelete(wire::StateDelete {
            json: encode(json!({"edits":[
                {"address":{"*":{"subscriptions":{"observer":true}}}}
            ]})),
        }),
    )
    .await;
    assert_eq!(a.result(4).await, json!({"results":[{"status":"ok"}]}));
}
