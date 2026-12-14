use super::*;
use crate::route_owner::{
    SourceRouteOrdering, SourceRouteReport, SourceRouteReports, SourceRoutingOptions,
};
use crate::session_registry::SessionRegistration;
use router_core::{CauseCategory, OutcomeKind};
use wire::CauseCategory::{CauseUnspecified, PermissionDenied, ProtocolError, ResourceExhausted};

#[path = "source_routing_crash_tests.rs"]
mod crash;

#[path = "ordered_source_grpc_tests.rs"]
mod grpc;

fn owner(snapshot: &ValidatedSnapshot) -> (RouteOwner, SourceRouteReports) {
    owner_with_queue(snapshot, 1)
}

fn owner_with_queue(
    snapshot: &ValidatedSnapshot,
    queue_count: usize,
) -> (RouteOwner, SourceRouteReports) {
    RouteOwner::new_with_source_routing(
        snapshot.clone(),
        RouteOwnerLimits {
            max_sessions: 3,
            max_scopes: 1,
            max_requests: 1,
            max_dispatches: 1,
            timeout: DISPATCH_TIMEOUT,
        },
        config_generation(),
        SourceRoutingOptions {
            source: VolatileSourceOptions {
                module_id: "module-a".into(),
                allowed_operations: ["lookup".into(), "other-event".into()]
                    .into_iter()
                    .collect(),
                limits: SourceEventLimits {
                    queue_count,
                    queue_bytes: 4096,
                    dedup_count: 16,
                    dedup_bytes: 4096,
                    dedup_retention: Duration::from_secs(60),
                },
            },
            routes: [
                (ROUTE.into(), SourceRouteOrdering::Ordered),
                (INDEPENDENT.into(), SourceRouteOrdering::AcceptanceOrder),
            ]
            .into_iter()
            .collect(),
            report_capacity: 8,
        },
    )
    .unwrap()
}

async fn attach_source(
    owner: &RouteOwner,
    snapshot: &ValidatedSnapshot,
) -> (SessionRegistration, Peer) {
    let (mut session, mut source) =
        Peer::open_with_ordering(snapshot, "module-a", "generation-a", Some(owner), true).await;
    source.send_ready("module-a", &mut session, true).await;
    (owner.attach_volatile_source(session).await.unwrap(), source)
}

async fn report(
    reports: &mut SourceRouteReports,
    event_id: &str,
    route_id: &str,
) -> SourceRouteReport {
    let report = timeout(WAIT, reports.recv()).await.unwrap().unwrap();
    assert_eq!(report.event_id.as_str(), event_id);
    assert_eq!(report.route_id, route_id);
    assert_eq!(report.config_generation, config_generation());
    report
}

#[tokio::test]
async fn source_routing_ack_dedup_capacity_and_ordered_gap_are_independent() {
    let snapshot = snapshot_with_independent_operation(None, "other-event");
    let (mut owner, mut reports) = owner(&snapshot);
    let (mut b, mut c) = attach_other_modules(&owner, &snapshot).await;
    let (registration, mut source) = attach_source(&owner, &snapshot).await;
    source
        .source_ack(event("preflight"), wire::CauseCategory::Unavailable)
        .await;
    owner.admit_startup(config_generation()).await.unwrap();
    assert!(owner.take_ordered_source_events().is_none());

    let mut forbidden = event("forbidden");
    forbidden.operation_id = "not-configured".into();
    source.source_ack(forbidden, PermissionDenied).await;
    source
        .source_ack(source_event("bad-schema", br#"{"name":42}"#), ProtocolError)
        .await;

    let mut first = event("first");
    first.causal = Some(wire::CausalContext {
        runtime_id: Some(id(RUNTIME)),
        parent_invocation_id: Some(id(PARENT)),
        remaining_budget_ms: 1,
        ..Default::default()
    });
    source.source_ack(first.clone(), CauseUnspecified).await;
    let invocation = b.invocation().await;
    let causal = invocation.causal.as_ref().unwrap();
    assert!(causal.runtime_id.is_none());
    assert!(causal.parent_invocation_id.is_none());
    assert_eq!(
        invocation.input.as_ref().unwrap().utf8_json,
        first.payload.as_ref().unwrap().utf8_json
    );

    // Hold the first target open while the sole pending FIFO slot fills.
    let mut second = event("second");
    second.source_sequence = Some(11);
    source.source_ack(second.clone(), CauseUnspecified).await;
    source.source_ack(first, CauseUnspecified).await;
    source.source_ack(second, CauseUnspecified).await;
    source
        .source_ack(
            source_event("second", br#"{"name":"different"}"#),
            ProtocolError,
        )
        .await;
    let mut gap = event("gap");
    gap.source_sequence = Some(13);
    source.source_ack(gap.clone(), ResourceExhausted).await;

    b.finish(invocation.clone()).await;
    let first = report(&mut reports, "first", ROUTE).await;
    assert!(first.source_registration.same_registration(&registration));
    assert_eq!(first.outcome, OutcomeKind::Succeeded);
    assert_eq!(
        first.invocation_id.unwrap().as_str(),
        invocation.invocation_id.unwrap().value
    );
    let second = b.invocation().await;
    source.source_ack(gap, CauseUnspecified).await;
    b.finish(second).await;
    assert_eq!(
        report(&mut reports, "second", ROUTE).await.outcome,
        OutcomeKind::Succeeded
    );
    let gap = report(&mut reports, "gap", ROUTE).await;
    assert_eq!(gap.cause, Some(CauseCategory::EventGap));
    assert!(gap.invocation_id.is_none());

    let mut stopped = event("stopped");
    stopped.source_sequence = Some(12);
    source.source_ack(stopped, CauseUnspecified).await;
    // An independent unordered route needs no sequence even on this admission.
    let mut independent = event("independent");
    independent.operation_id = "other-event".into();
    independent.source_sequence = None;
    // The stopped frame may briefly occupy the only FIFO slot. Drain it using a
    // test-side barrier before sending the independent frame.
    timeout(WAIT, owner.wait_for_source_fifo()).await.unwrap();
    source.source_ack(independent, CauseUnspecified).await;
    let invocation = c.invocation().await;
    c.finish(invocation).await;
    assert_eq!(
        report(&mut reports, "independent", INDEPENDENT)
            .await
            .outcome,
        OutcomeKind::Succeeded
    );
    assert!(b.requests.try_recv().is_err());
    assert_eq!(reports.dropped(), 0);
    owner.close().await;
}

#[tokio::test]
async fn source_routing_owner_restart_discards_an_acknowledged_pending_event() {
    let snapshot = snapshot_with_independent_operation(None, "other-event");
    let (first, _reports) = owner(&snapshot);
    let (mut b, _c) = attach_other_modules(&first, &snapshot).await;
    let (_, mut source) = attach_source(&first, &snapshot).await;
    first.admit_startup(config_generation()).await.unwrap();
    source
        .source_ack(event("in-flight"), CauseUnspecified)
        .await;
    let _hold_target = b.invocation().await;
    let mut pending = event("pending");
    pending.source_sequence = Some(11);
    source.source_ack(pending, CauseUnspecified).await;
    // No graceful drain. The first target cannot finish and the pending event
    // is known to have been accepted before dropping the owner and its worker.
    drop(first);

    let (mut fresh, mut reports) = owner(&snapshot);
    let (mut b, _c) = attach_other_modules(&fresh, &snapshot).await;
    let (_, mut source) = attach_source(&fresh, &snapshot).await;
    fresh.admit_startup(config_generation()).await.unwrap();
    let sentinel = source_event("fresh", br#"{"name":"fresh"}"#);
    source.source_ack(sentinel, CauseUnspecified).await;
    let invocation = b.invocation().await;
    assert_eq!(
        invocation.input.as_ref().unwrap().utf8_json,
        br#"{"name":"fresh"}"#
    );
    b.finish(invocation).await;
    assert_eq!(
        report(&mut reports, "fresh", ROUTE).await.outcome,
        OutcomeKind::Succeeded
    );
    assert!(b.requests.try_recv().is_err());
    fresh.close().await;
}

#[tokio::test]
async fn source_routing_lost_ack_can_be_retried_on_a_fresh_admission() {
    let snapshot = snapshot_with_independent_operation(None, "other-event");
    let (first, _reports) = owner(&snapshot);
    let (mut b, _c) = attach_other_modules(&first, &snapshot).await;
    let (mut session, mut source) =
        Peer::open_with_ordering(&snapshot, "module-a", "generation-a", Some(&first), true).await;
    source.send_ready("module-a", &mut session, true).await;
    let sender = session.sender.clone();
    first.attach_volatile_source(session).await.unwrap();
    first.admit_startup(config_generation()).await.unwrap();
    source
        .source_ack(event("in-flight"), CauseUnspecified)
        .await;
    let _held = b.invocation().await;

    let writer = std::sync::Arc::new(tokio::sync::Semaphore::new(0));
    *sender.writer_gate.lock().await = Some(writer.clone());
    let mut retry = event("retry");
    retry.source_sequence = Some(11);
    source
        .send("source", Body::SourceEvent(retry.clone()))
        .await;
    timeout(WAIT, sender.writer_gate_started.notified())
        .await
        .unwrap();
    // ACK was queued, but never observed. The previous invocation keeps the
    // accepted event in the old FIFO until disconnect retires that admission.
    assert!(source.requests.try_recv().is_err());
    drop(source);
    writer.close();
    drop(first);

    let (mut fresh, mut reports) = owner(&snapshot);
    let (mut b, _c) = attach_other_modules(&fresh, &snapshot).await;
    let (_, mut source) = attach_source(&fresh, &snapshot).await;
    fresh.admit_startup(config_generation()).await.unwrap();
    source.source_ack(retry, CauseUnspecified).await;
    let invocation = b.invocation().await;
    b.finish(invocation).await;
    assert_eq!(
        report(&mut reports, "retry", ROUTE).await.outcome,
        OutcomeKind::Succeeded
    );
    fresh.close().await;
}

#[tokio::test]
async fn source_routing_does_not_retarget_a_reused_wire_generation() {
    let snapshot = snapshot_with_independent_operation(None, "other-event");
    let (mut owner, mut reports) = owner(&snapshot);
    let (b, mut c) = attach_other_modules(&owner, &snapshot).await;
    let (registration, mut source) = attach_source(&owner, &snapshot).await;
    owner.admit_startup(config_generation()).await.unwrap();

    drop(b);
    timeout(WAIT, owner.wait_for_retired_pump(2)).await.unwrap();
    let (b, mut replacement) = Peer::ready(&snapshot, "module-b", "generation-b").await;
    owner.attach("module-b", b).await.unwrap();
    // Even another successful startup query cannot change the worker's pin
    // while the same exact source attachment is active.
    owner.admit_startup(config_generation()).await.unwrap();
    source.source_ack(event("old-pin"), CauseUnspecified).await;
    let unavailable = report(&mut reports, "old-pin", ROUTE).await;
    assert!(
        unavailable
            .source_registration
            .same_registration(&registration)
    );
    assert_eq!(unavailable.cause, Some(CauseCategory::Unavailable));
    assert!(unavailable.invocation_id.is_none());

    let mut independent = event("unaffected");
    independent.operation_id = "other-event".into();
    source.source_ack(independent, CauseUnspecified).await;
    let invocation = c.invocation().await;
    c.finish(invocation).await;
    assert_eq!(
        report(&mut reports, "unaffected", INDEPENDENT)
            .await
            .outcome,
        OutcomeKind::Succeeded
    );
    assert!(replacement.requests.try_recv().is_err());
    owner.close().await;
}

#[tokio::test]
async fn source_routing_rebinds_schema_identity_and_validates_target_input() {
    let snapshot = snapshot_with_independent_operation(None, "other-event");
    let (mut owner, mut reports) = owner(&snapshot);
    let (mut b, mut target) = Peer::open(&snapshot, "module-b", "generation-b", None).await;
    let schema = br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"name":{"type":"string","enum":["allowed"]}},"required":["name"],"additionalProperties":false}"#;
    let compiled = router_json_schema::CompiledSchema::compile(
        "target-input",
        schema,
        &router_json_schema::Limits::default(),
    )
    .unwrap();
    target.target_input_schema = Some(wire::SchemaDocument {
        utf8_json: schema.to_vec(),
        schema_id: "target-input".into(),
        schema_profile: router_json_schema::PROFILE_ID.into(),
        canonical_schema_digest: Some(wire::Digest {
            algorithm: "sha-256".into(),
            value: compiled.digest.to_vec(),
        }),
    });
    target.send_ready("module-b", &mut b, true).await;
    owner.attach("module-b", b).await.unwrap();
    let (c, _peer) = Peer::ready(&snapshot, "module-c", "generation-c").await;
    owner.attach("module-c", c).await.unwrap();
    let (_, mut source) = attach_source(&owner, &snapshot).await;
    owner.admit_startup(config_generation()).await.unwrap();

    source
        .source_ack(event("target-invalid"), CauseUnspecified)
        .await;
    let invalid = report(&mut reports, "target-invalid", ROUTE).await;
    assert_eq!(invalid.cause, Some(CauseCategory::InvalidInput));
    assert!(invalid.invocation_id.is_none());

    let mut valid = source_event("target-valid", br#"{"name":"allowed"}"#);
    valid.source_sequence = Some(11);
    source.source_ack(valid, CauseUnspecified).await;
    let invocation = target.invocation().await;
    assert_eq!(invocation.input.as_ref().unwrap().schema_id, "target-input");
    let result = event("result").payload;
    target
        .send(
            "terminal",
            Body::Terminal(wire::Terminal {
                invocation_id: invocation.invocation_id,
                outcome: Some(wire::TerminalOutcome {
                    outcome: wire::OutcomeKind::Succeeded as i32,
                    execution: wire::ExecutionKnowledge::Completed as i32,
                    result,
                    ..Default::default()
                }),
            }),
        )
        .await;
    assert_eq!(
        report(&mut reports, "target-valid", ROUTE).await.outcome,
        OutcomeKind::Succeeded
    );
    owner.close().await;
}
