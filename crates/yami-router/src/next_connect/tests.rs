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
        let router = NextRouter::new(
            BTreeMap::from([
                ("observer".into(), TOKEN.into()),
                ("publisher".into(), format!("{TOKEN}1")),
            ]),
            part_bytes,
            idle,
        );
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
        let (tx, rx) = mpsc::channel(16);
        let token = if name == "publisher" {
            format!("{TOKEN}1")
        } else {
            TOKEN.into()
        };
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
    let (mut writer, _) = listener.connect("publisher").await.unwrap();
    let (mut reader, _) = listener.connect("observer").await.unwrap();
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
    reader.send(1, read(address.clone())).await;
    assert_eq!(reader.result(1).await, ok(json!("old")));

    let (mut writer, _) = listener.connect("publisher").await.unwrap();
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
    let (mut receiver, _) = listener.connect("observer").await.unwrap();
    receiver
        .send(
            1,
            change(wire::subscription_change::Change::Add(b"true".to_vec())),
        )
        .await;
    receiver.recv().await;

    fn with_size(target: usize, measure: impl Fn(Vec<u8>) -> usize) -> Vec<u8> {
        let seed = vec![b' '; FRAME_LIMIT - 128];
        let size = seed.len() + target - measure(seed);
        let mut json = vec![b'x'; size];
        json[0] = b'"';
        json[size - 1] = b'"';
        assert_eq!(measure(json.clone()), target);
        json
    }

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
    client
        .send(4, Input::Activate(wire::Activate { operations: vec![] }))
        .await;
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
    let (mut b, _) = listener.connect("observer").await.unwrap();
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
