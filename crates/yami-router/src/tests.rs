use super::*;
use std::{sync::Barrier, thread};
use tokio_stream::StreamExt;

fn router(journal: impl Write + Send + 'static) -> Router {
    Router::new(
        "caller".into(),
        BTreeMap::from([
            ("caller".into(), "a".repeat(32)),
            ("executor".into(), "b".repeat(32)),
            ("healthy".into(), "c".repeat(32)),
        ]),
        ["caller", "executor", "healthy"]
            .into_iter()
            .map(|id| (id.into(), Access::all()))
            .collect(),
        Journal(Arc::new(Mutex::new(journal))),
    )
    .unwrap()
}

fn peer(
    state: &mut State,
    id: &str,
    capacity: usize,
    subscriptions: &[&str],
    operations: &[&str],
) -> ResponseStream {
    let (out, receiver) = mpsc::channel(capacity);
    let (close, closed) = watch::channel(false);
    state.sequence += 1;
    let generation = state.sequence;
    let participant = state.participants.get_mut(id).unwrap();
    participant.connected = true;
    participant.generation = generation;
    participant.operations = operations.iter().map(|op| (*op).into()).collect();
    state.peers.insert(
        id.into(),
        Peer {
            generation,
            subscriptions: subscriptions
                .iter()
                .map(|filter| (*filter).into())
                .collect(),
            out,
            close,
        },
    );
    ResponseStream::new(receiver, closed)
}

#[test]
fn shutdown_rejects_a_queued_launch_and_credential() {
    let router = router(io::sink());
    let stop = router.subscribe_stop();
    assert_eq!(
        router
            .launch_module("executor", "d".repeat(32), || Ok(17))
            .unwrap()
            .unwrap(),
        17
    );
    assert_eq!(router.0.lock().unwrap().tokens["executor"], "d".repeat(32));
    let retry_ready = Barrier::new(2);
    let finish_retry = Barrier::new(2);
    thread::scope(|scope| {
        let retry = scope.spawn(|| {
            retry_ready.wait();
            finish_retry.wait();
            router.launch_module::<()>("executor", "e".repeat(32), || {
                panic!("queued retry launched after shutdown")
            })
        });
        retry_ready.wait();
        router.shutdown();
        assert!(*stop.borrow());
        finish_retry.wait();
        assert!(retry.join().unwrap().is_none());
    });
    assert!(router.0.lock().unwrap().tokens.is_empty());
}

#[tokio::test]
async fn overflow_ends_the_slow_response_stream_without_draining_its_queue() {
    let router = router(io::sink());
    let (mut slow, mut healthy) = {
        let mut state = router.0.lock().unwrap();
        let slow = peer(&mut state, "executor", 1, &["event"], &[]);
        let healthy = peer(&mut state, "healthy", 4, &["event"], &[]);
        for (queued, skipped) in [(2, 0), (1, 1)] {
            let outcomes = state
                .publish(
                    "caller",
                    1,
                    wire::Publish {
                        messages: vec![wire::Publication {
                            r#type: "event".into(),
                            json: b"null".to_vec(),
                        }],
                    },
                )
                .unwrap();
            assert_eq!((outcomes[0].queued, outcomes[0].skipped), (queued, skipped));
        }
        (slow, healthy)
    };
    // The production response stream must stop even before the read task removes the peer.
    assert!(
        tokio::time::timeout(Duration::from_secs(1), slow.next())
            .await
            .expect("overflow must end the response stream")
            .is_none()
    );
    assert!(slow.next().await.is_none());
    for _ in 0..2 {
        assert!(matches!(
            healthy.next().await.unwrap().unwrap().body,
            Some(Body::Event(_))
        ));
    }
    {
        let mut state = router.0.lock().unwrap();
        state.disconnect("executor");
        assert!(state.send("healthy", frame("live", Body::Ack(wire::Ack::default()))));
    }
    assert!(matches!(
        healthy.next().await.unwrap().unwrap().body,
        Some(Body::Participant(participant)) if participant.id == "executor" && !participant.connected
    ));
    assert_eq!(healthy.next().await.unwrap().unwrap().id, "live");
}

#[tokio::test]
async fn publish_batch_rejection_is_correlated_and_does_not_deliver_or_disconnect() {
    fn publication(value: usize) -> wire::Publication {
        wire::Publication {
            r#type: "event".into(),
            json: value.to_string().into_bytes(),
        }
    }

    let router = router(io::sink());
    let (mut caller, mut subscriber) = {
        let mut state = router.0.lock().unwrap();
        let caller = peer(&mut state, "caller", 64, &[], &[]);
        let subscriber = peer(&mut state, "healthy", 64, &["event"], &[]);
        let generation = state.peers["caller"].generation;
        let mixed = vec![
            publication(100),
            wire::Publication {
                json: b"not json".to_vec(),
                ..publication(101)
            },
            publication(102),
        ];
        for (id, messages, delivered) in [
            ("empty", vec![], 0),
            ("oversized", (0..33).map(publication).collect(), 0),
            ("max-size", (0..32).map(publication).collect(), 32),
            ("mixed", mixed, 2),
        ] {
            let capacity_before = state.peers["healthy"].out.capacity();
            assert!(state.handle(
                "caller",
                generation,
                wire::ClientFrame {
                    id: id.into(),
                    body: Some(client_frame::Body::Publish(wire::Publish { messages })),
                },
            ));
            assert_eq!(
                state.peers["healthy"].out.capacity(),
                capacity_before - delivered
            );
        }
        assert_eq!(state.peers["caller"].out.capacity(), 60);
        (caller, subscriber)
    };

    for id in ["empty", "oversized"] {
        let response = caller.next().await.unwrap().unwrap();
        assert_eq!(response.id, id);
        assert!(matches!(response.body, Some(Body::ProtocolError(error))
            if error.reason == "invalid_batch_size"));
    }
    for (id, expected) in [
        ("max-size", vec![("accepted", "", 1, 0); 32]),
        (
            "mixed",
            vec![
                ("accepted", "", 1, 0),
                ("rejected", "invalid_publication", 0, 0),
                ("accepted", "", 1, 0),
            ],
        ),
    ] {
        let response = caller.next().await.unwrap().unwrap();
        assert_eq!(response.id, id);
        let Some(Body::Ack(ack)) = response.body else {
            panic!("expected an Ack for {id}");
        };
        let actual: Vec<_> = ack
            .outcomes
            .iter()
            .map(|item| {
                (
                    item.outcome.as_str(),
                    item.reason.as_str(),
                    item.queued,
                    item.skipped,
                )
            })
            .collect();
        assert_eq!(actual, expected);
    }
    for value in (0..32).chain([100, 102]) {
        let response = subscriber.next().await.unwrap().unwrap();
        let Some(Body::Event(event)) = response.body else {
            panic!("expected a publication event");
        };
        assert_eq!(event.message.unwrap(), publication(value));
    }
}

struct ObserveJournal(Option<Box<dyn FnOnce() + Send>>);

impl Write for ObserveJournal {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(observe) = self.0.take() {
            observe();
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn deadline_includes_the_call_journal_write_and_rejects_late_replies() {
    let (journal_entered, entered) = tokio::sync::oneshot::channel();
    let (release_journal, released) = std::sync::mpsc::channel();
    let router = router(ObserveJournal(Some(Box::new(move || {
        journal_entered.send(Instant::now()).unwrap();
        released.recv().unwrap();
    }))));
    let (mut caller, mut executor) = {
        let mut state = router.0.lock().unwrap();
        let caller = peer(&mut state, "caller", 4, &[], &[]);
        let executor = peer(&mut state, "executor", 4, &[], &["operation"]);
        (caller, executor)
    };
    let dispatch = tokio::task::spawn_blocking(move || {
        router.0.lock().unwrap().call(
            "caller",
            "request",
            wire::Call {
                operation: "operation".into(),
                json: b"null".to_vec(),
                timeout_ms: 50,
            },
        );
        router
    });
    let queued_at = entered.await.unwrap();
    let invoke = executor.next().await.unwrap().unwrap();
    assert!(matches!(invoke.body, Some(Body::Invoke(_))));
    tokio::time::advance(Duration::from_millis(50)).await;
    release_journal.send(()).unwrap();
    let router = dispatch.await.unwrap();
    assert_eq!(
        router.0.lock().unwrap().pending[&invoke.id].deadline,
        queued_at + Duration::from_millis(50)
    );
    let reply = wire::ClientFrame {
        id: invoke.id,
        body: Some(client_frame::Body::Reply(wire::Reply {
            outcome: "succeeded".into(),
            ..Default::default()
        })),
    };
    {
        let mut state = router.0.lock().unwrap();
        let generation = state.peers["executor"].generation;
        assert!(state.handle("executor", generation, reply.clone()));
        assert!(state.handle("executor", generation, reply));
        assert!(state.pending.is_empty());
    }
    router.expire_calls();
    let response = caller.next().await.unwrap().unwrap();
    assert_eq!(response.id, "request");
    let Some(Body::Reply(reply)) = response.body else {
        panic!("expected a reply");
    };
    assert_eq!(
        (reply.outcome.as_str(), reply.reason.as_str()),
        ("unknown", "deadline")
    );
    let state = router.0.lock().unwrap();
    assert_eq!(state.peers["caller"].out.capacity(), 4);
    assert_eq!(state.peers["executor"].out.capacity(), 4);
}

struct FailingJournal(Arc<Mutex<Vec<String>>>);

impl Write for FailingJournal {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let entry: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        let mut actions = self.0.lock().unwrap();
        actions.push(entry["action"].as_str().unwrap().into());
        if actions.len() == 1 {
            Ok(bytes.len())
        } else {
            Err(io::Error::other("injected journal write failure"))
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn journal_write_failure_preserves_call_reply_and_subsequent_publish() {
    use client_frame::Body as Input;

    async fn next_frame(stream: &mut ResponseStream) -> wire::ServerFrame {
        tokio::time::timeout(Duration::from_secs(1), stream.next())
            .await
            .expect("expected an outbound frame")
            .expect("response stream closed")
            .unwrap()
    }

    let actions = Arc::new(Mutex::new(Vec::new()));
    let router = router(FailingJournal(actions.clone()));
    let (mut caller, mut executor, mut subscriber) = {
        let mut state = router.0.lock().unwrap();
        state.journal.record("ok", "router.start", json!({}));
        (
            peer(&mut state, "caller", 4, &[], &[]),
            peer(&mut state, "executor", 4, &[], &["operation"]),
            peer(&mut state, "healthy", 4, &["event"], &[]),
        )
    };
    let handle = |sender: &str, id: &str, body: Input| {
        let mut state = router.0.lock().unwrap();
        let generation = state.peers[sender].generation;
        assert!(state.handle(
            sender,
            generation,
            wire::ClientFrame {
                id: id.into(),
                body: Some(body),
            },
        ));
    };

    handle(
        "caller",
        "request",
        Input::Call(wire::Call {
            operation: "operation".into(),
            json: b"null".to_vec(),
            timeout_ms: 5_000,
        }),
    );
    let invoke = next_frame(&mut executor).await;
    assert!(matches!(invoke.body, Some(Body::Invoke(request)) if request.operation == "operation"));

    let reply = wire::Reply {
        outcome: "succeeded".into(),
        json: b"42".to_vec(),
        reason: String::new(),
    };
    handle("executor", &invoke.id, Input::Reply(reply.clone()));
    let response = next_frame(&mut caller).await;
    assert_eq!(response.id, "request");
    assert_eq!(response.body, Some(Body::Reply(reply)));

    let message = wire::Publication {
        r#type: "event".into(),
        json: b"true".to_vec(),
    };
    handle(
        "caller",
        "publication",
        Input::Publish(wire::Publish {
            messages: vec![message.clone()],
        }),
    );
    let response = next_frame(&mut caller).await;
    assert_eq!(response.id, "publication");
    assert_eq!(
        response.body,
        Some(Body::Ack(wire::Ack {
            outcomes: vec![wire::ItemOutcome {
                outcome: "accepted".into(),
                reason: String::new(),
                queued: 1,
                skipped: 0,
            }],
        })),
    );
    let event = next_frame(&mut subscriber).await;
    assert!(matches!(event.body, Some(Body::Event(event))
        if event.sender == "caller" && event.message == Some(message)));

    let state = router.0.lock().unwrap();
    assert!(state.pending.is_empty());
    assert_eq!(state.peers["caller"].out.capacity(), 4);
    assert_eq!(state.peers["executor"].out.capacity(), 4);
    assert_eq!(
        *actions.lock().unwrap(),
        ["router.start", "call", "call.reply", "publish"]
    );
}
