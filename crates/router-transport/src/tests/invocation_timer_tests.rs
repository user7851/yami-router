use super::*;
use router_core::{CauseCategory, ExecutionKnowledge, InvocationUpdate, OutcomeKind};
use std::time::Duration;
use tokio::time::{Instant, advance, pause, resume, timeout};

const WAIT: Duration = Duration::from_secs(3);
const GRACE: Duration = Duration::from_secs(5);
type Requests = mpsc::UnboundedReceiver<ClientFrame>;
type Responses = mpsc::Sender<Result<ServerFrame, Status>>;

async fn ready() -> (ConnectSession, Requests, Responses) {
    ready_with_updates(TransportLimits::default().inbound_updates).await
}

async fn ready_with_updates(inbound_updates: usize) -> (ConnectSession, Requests, Responses) {
    let (client, mut requests, responses) = in_process_client().await;
    let mut session = ConnectTransport::new(TransportLimits {
        active_invocations: 2,
        inbound_updates,
        ..TransportLimits::default()
    })
    .unwrap()
    .open(
        client,
        test_handshake(),
        "generation-1",
        test_runtime_pending(),
    );
    assert!(matches!(
        request(&mut requests).await,
        ClientBody::Handshake(_)
    ));
    responses
        .send(Ok(server_frame(
            wire::server_frame::Body::HandshakeAck(ready_ack()),
            "ack",
        )))
        .await
        .unwrap();
    for frame in ready_frames() {
        responses.send(Ok(frame)).await.unwrap();
    }
    for ready in [false, true] {
        assert!(
            matches!(timeout(WAIT, session.events.recv()).await.unwrap(),
            Some(SessionEvent::Runtime(update)) if *update == ConnectRuntimeUpdate::HandshakeProgress { ready })
        );
    }
    (session, requests, responses)
}

#[tokio::test]
async fn close_drains_core_with_terminal_delivery_blocked() {
    let (mut session, mut requests, responses) = ready_with_updates(1).await;
    let sender = session.sender.clone();
    let events = session.take_events();
    for id in ["completed", "unanswered"] {
        sender.send(invocation(id, None)).await.unwrap();
        assert!(
            matches!(request(&mut requests).await, ClientBody::Invocation(value)
            if value.invocation_id.as_ref().unwrap().value == id)
        );
    }
    // The Accepted update occupies the one delivery slot. Core applies the
    // terminal before it tries to deliver that terminal to the consumer.
    responses
        .send(Ok(server_frame(
            wire::server_frame::Body::Accepted(wire::Accepted {
                invocation_id: Some(Id {
                    value: "completed".into(),
                }),
            }),
            "accepted",
        )))
        .await
        .unwrap();
    success(&responses, "completed").await;
    let completed = InvocationId::new("completed").unwrap();
    let outcome = timeout(
        WAIT,
        crate::route_dispatch::terminal_or_closed(&sender, &completed),
    )
    .await
    .unwrap();
    assert_eq!(outcome.outcome, OutcomeKind::Succeeded);
    assert_eq!(events.receiver.capacity(), 0);

    // Close requests can race, and even the detached, unread consumer may
    // stay alive through join. No failure delivery may hold the driver open.
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|threads| {
        threads.spawn(|| {
            barrier.wait();
            session.request_close();
        });
        barrier.wait();
        session.request_close();
    });
    assert!(matches!(
        timeout(WAIT, session.join()).await.unwrap(),
        Ok(()) | Err(TransportError::QueueClosed)
    ));
    assert_eq!(events.receiver.capacity(), 0);
    let runtime = sender.runtime.lock().await;
    assert_eq!(
        runtime.invocation_lifecycle(&completed).unwrap().terminal(),
        Some(&outcome)
    );
    let unanswered = runtime
        .invocation_lifecycle(&InvocationId::new("unanswered").unwrap())
        .unwrap()
        .terminal()
        .unwrap();
    assert_eq!(unanswered.outcome, OutcomeKind::Unknown);
    assert_eq!(unanswered.cause, Some(CauseCategory::TransportLost));
    assert_eq!(unanswered.execution, ExecutionKnowledge::PossiblyStarted);
    assert_eq!(sender.invocation_slots.available_permits(), 2);
}

#[tokio::test]
async fn close_interrupts_handshake_waiting_for_ack() {
    let (client, mut requests, _responses) = in_process_client().await;
    let session = ConnectTransport::new(TransportLimits::default())
        .unwrap()
        .open(
            client,
            test_handshake(),
            "generation-1",
            test_runtime_pending(),
        );
    assert!(matches!(
        request(&mut requests).await,
        ClientBody::Handshake(_)
    ));
    assert_eq!(
        timeout(WAIT, session.join()).await.unwrap(),
        Err(TransportError::QueueClosed)
    );
}

async fn request(requests: &mut Requests) -> ClientBody {
    timeout(WAIT, requests.recv())
        .await
        .unwrap()
        .unwrap()
        .body
        .unwrap()
}

fn invocation(id: &str, deadline: Option<Instant>) -> Command {
    let mut request = test_invocation(id);
    request.timing = InvocationTiming::new(deadline.map(Instant::into_std), GRACE);
    Command::Invoke(Box::new(request))
}

async fn success(responses: &Responses, id: &str) {
    responses
        .send(Ok(server_frame(
            wire::server_frame::Body::Terminal(wire::Terminal {
                invocation_id: Some(Id { value: id.into() }),
                outcome: Some(wire::TerminalOutcome {
                    outcome: wire::OutcomeKind::Succeeded as i32,
                    execution: wire::ExecutionKnowledge::Completed as i32,
                    result: test_invocation(id).invocation.input,
                    ..Default::default()
                }),
            }),
            &format!("success-{id}"),
        )))
        .await
        .unwrap();
}

async fn update(events: &mut ConnectReceiver) -> InvocationUpdate {
    match timeout(WAIT, events.recv()).await.unwrap() {
        Some(SessionEvent::Runtime(update)) => match *update {
            ConnectRuntimeUpdate::Invocation(update) => update,
            other => panic!("unexpected update: {other:?}"),
        },
        other => panic!("unexpected event: {other:?}"),
    }
}

async fn terminal(events: &mut ConnectReceiver, id: &str) -> router_core::TerminalOutcome {
    loop {
        match update(events).await {
            InvocationUpdate::Terminal {
                invocation_id,
                outcome,
                disposition,
            } => {
                assert_eq!(invocation_id.as_str(), id);
                assert_eq!(disposition, router_core::TerminalDisposition::Applied);
                return outcome;
            }
            InvocationUpdate::LifecycleAction { .. } => {}
            other => panic!("unexpected invocation update: {other:?}"),
        }
    }
}

#[tokio::test]
async fn deadline_in_queue_wait_never_registers_or_dispatches() {
    let (session, mut requests, _responses) = ready().await;
    pause();
    let data_slots = &session.sender.data_frame_slots;
    let blocked = data_slots
        .acquire_many(data_slots.available_permits().try_into().unwrap())
        .await
        .unwrap();
    let send = session
        .sender
        .send(invocation("expired", Some(Instant::now() + GRACE)));
    tokio::pin!(send);
    assert!(futures_util::poll!(&mut send).is_pending());
    advance(GRACE).await;
    assert_eq!(send.await, Err(TransportError::InvocationDeadline));
    drop(blocked);
    assert!(
        session
            .sender
            .runtime
            .lock()
            .await
            .invocation_lifecycle(&InvocationId::new("expired").unwrap())
            .is_none()
    );
    resume();
    session.sender.send(invocation("next", None)).await.unwrap();
    assert!(
        matches!(request(&mut requests).await, ClientBody::Invocation(value) if value.invocation_id.as_ref().unwrap().value == "next")
    );
}

#[tokio::test]
async fn deadline_cancel_is_correlated_and_late_success_cannot_replace_grace_terminal() {
    let (mut session, mut requests, responses) = ready().await;
    pause();
    session
        .sender
        .send(invocation("timed", Some(Instant::now() + GRACE)))
        .await
        .unwrap();
    session
        .sender
        .send(invocation("neighbor", None))
        .await
        .unwrap();
    resume();
    for expected in ["timed", "neighbor"] {
        assert!(
            matches!(request(&mut requests).await, ClientBody::Invocation(value) if value.invocation_id.as_ref().unwrap().value == expected)
        );
    }
    pause();
    advance(GRACE).await;
    // Keep virtual time from auto-advancing through grace while loopback IO waits.
    resume();
    assert!(
        matches!(request(&mut requests).await, ClientBody::Cancel(value) if value.invocation_id.as_ref().unwrap().value == "timed" && value.reason == "deadline")
    );
    success(&responses, "neighbor").await;
    assert_eq!(
        terminal(&mut session.events, "neighbor").await.outcome,
        OutcomeKind::Succeeded
    );
    pause();
    advance(GRACE).await;
    let outcome = terminal(&mut session.events, "timed").await;
    assert_eq!(outcome.outcome, OutcomeKind::Unknown);
    assert_eq!(outcome.cause, Some(CauseCategory::Deadline));
    assert_eq!(outcome.execution, ExecutionKnowledge::PossiblyStarted);
    assert_eq!(session.sender.invocation_slots.available_permits(), 2);
    resume();
    success(&responses, "timed").await;
    assert!(
        matches!(update(&mut session.events).await, InvocationUpdate::Diagnostic(diagnostic)
        if diagnostic.kind == router_core::RuntimeDiagnosticKind::ConflictingLateTerminal)
    );
    session
        .sender
        .send(invocation("replacement", None))
        .await
        .unwrap();
    assert!(
        matches!(request(&mut requests).await, ClientBody::Invocation(value) if value.invocation_id.as_ref().unwrap().value == "replacement")
    );
}

#[tokio::test]
async fn requested_grace_expires_with_control_lane_blocked_and_no_stale_cancel() {
    let (mut session, mut requests, _responses) = ready().await;
    session
        .sender
        .send(invocation("blocked", None))
        .await
        .unwrap();
    assert!(matches!(
        request(&mut requests).await,
        ClientBody::Invocation(_)
    ));
    pause();
    let blocked = session.sender.control_frame_slot.acquire().await.unwrap();
    let cancel = session.sender.send(Command::Cancel {
        invocation_id: InvocationId::new("blocked").unwrap(),
        reason: "requested".into(),
    });
    tokio::pin!(cancel);
    assert!(futures_util::poll!(&mut cancel).is_pending());
    advance(GRACE).await;
    let outcome = terminal(&mut session.events, "blocked").await;
    assert_eq!(outcome.outcome, OutcomeKind::Unknown);
    assert_eq!(outcome.cause, Some(CauseCategory::Cancelled));
    assert_eq!(outcome.execution, ExecutionKnowledge::PossiblyStarted);
    assert_eq!(
        cancel.await,
        Err(TransportError::Runtime(
            RuntimeFrameError::InvalidTransition
        ))
    );
    drop(blocked);
    resume();
    session.sender.send(invocation("next", None)).await.unwrap();
    assert!(
        matches!(request(&mut requests).await, ClientBody::Invocation(value) if value.invocation_id.as_ref().unwrap().value == "next")
    );
}

#[tokio::test]
async fn success_in_requested_grace_wins_and_close_stops_pending_timing() {
    let (mut session, mut requests, responses) = ready().await;
    session
        .sender
        .send(invocation("success", None))
        .await
        .unwrap();
    assert!(matches!(
        request(&mut requests).await,
        ClientBody::Invocation(_)
    ));
    session
        .sender
        .send(Command::Cancel {
            invocation_id: InvocationId::new("success").unwrap(),
            reason: "requested".into(),
        })
        .await
        .unwrap();
    assert!(
        matches!(request(&mut requests).await, ClientBody::Cancel(value)
        if value.invocation_id.as_ref().unwrap().value == "success")
    );
    success(&responses, "success").await;
    assert_eq!(
        terminal(&mut session.events, "success").await.outcome,
        OutcomeKind::Succeeded
    );

    pause();
    let sender = session.sender.clone();
    sender
        .send(invocation("closing", Some(Instant::now() + GRACE)))
        .await
        .unwrap();
    session.join().await.unwrap();
    advance(GRACE + GRACE).await;
    let runtime = sender.runtime.lock().await;
    let done = runtime
        .invocation_lifecycle(&InvocationId::new("success").unwrap())
        .unwrap();
    assert_eq!(done.terminal().unwrap().outcome, OutcomeKind::Succeeded);
    let closing = runtime
        .invocation_lifecycle(&InvocationId::new("closing").unwrap())
        .unwrap();
    assert!(closing.cancellation_request().is_none());
}
