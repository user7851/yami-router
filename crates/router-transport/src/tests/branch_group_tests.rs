use super::*;
use crate::route_owner::{
    BranchGroupError, BranchGroupHandle, BranchGroupRequest, BranchGroupStatus, BranchJoin,
    JoinPolicy, RootHandle, RootRequest, RoutedBranch,
};
use router_core::{
    BranchGroupDiagnostic as Phase, BranchGroupId, BranchId, CauseCategory, DiagnosticEvent,
    DiagnosticJoin, DiagnosticJoinPolicy, DiagnosticKind, DiagnosticOverflowPolicy,
    ExecutionKnowledge, JsonPayload, OutcomeKind,
};
use std::sync::Arc;

async fn fixture(
    max_requests: usize,
    per_runtime: u64,
) -> (RouteOwner, RootHandle, Peer, Peer, Peer, ConnectSender) {
    let (owner, parent, a, b, c, [b_sender, _]) =
        fixture_with_diagnostics(max_requests, per_runtime, None).await;
    (owner, parent, a, b, c, b_sender)
}

async fn fixture_with_diagnostics(
    max_requests: usize,
    per_runtime: u64,
    diagnostics: Option<Arc<DiagnosticSink>>,
) -> (RouteOwner, RootHandle, Peer, Peer, Peer, [ConnectSender; 2]) {
    let snapshot = snapshot_with_limits(Some(startup_config::Limits {
        branch_fanout: 3,
        active_branches_per_runtime: per_runtime,
        cancellation_grace_seconds: 1,
        terminal_task_retention_seconds: 1,
        ..Default::default()
    }));
    let owner = RouteOwner::new_with_diagnostics(
        snapshot.clone(),
        RouteOwnerLimits {
            max_sessions: 3,
            max_scopes: 4,
            max_requests,
            max_dispatches: 4,
            timeout: DISPATCH_TIMEOUT,
        },
        diagnostics.clone(),
    )
    .unwrap();
    let (sa, mut a) = Peer::ready_with_mode(&snapshot, "module-a", "generation-a", "unary").await;
    let ((sb, b), (sc, c)) = if diagnostics.is_some() {
        tokio::join!(
            diagnostic_target(&snapshot, "module-b", "peer-generation-b-canary"),
            diagnostic_target(&snapshot, "module-c", "peer-generation-c-canary"),
        )
    } else {
        tokio::join!(
            Peer::ready_with_mode(&snapshot, "module-b", "generation-b", "unary"),
            Peer::ready_with_mode(&snapshot, "module-c", "generation-c", "unary"),
        )
    };
    owner.attach("module-a", sa).await.unwrap();
    let targets = [sb.sender.clone(), sc.sender.clone()];
    owner.attach("module-b", sb).await.unwrap();
    owner.attach("module-c", sc).await.unwrap();
    let parent = owner
        .start_root(RootRequest {
            module_id: "module-a",
            capability_id: "lookup",
            operation_id: "lookup",
            input: &input(),
            timeout: DISPATCH_TIMEOUT,
        })
        .await
        .unwrap();
    assert_eq!(
        a.invocation().await.invocation_id,
        Some(id(parent.invocation_id().as_str()))
    );
    (owner, parent, a, b, c, targets)
}

async fn diagnostic_target(
    snapshot: &ValidatedSnapshot,
    module: &str,
    generation: &'static str,
) -> (ConnectSession, Peer) {
    const TOKEN: &str = "fanout-bearer-canary";
    let (client, requests, responses) = timeout(WAIT, in_process_client_with_bearer(Some(TOKEN)))
        .await
        .unwrap();
    // Attach a separate Connect sink so lifecycle diagnostics do not count toward the
    // routed-event budget. The sender still carries its locally assigned attempt ID.
    let connect_sink = Arc::new(
        DiagnosticSink::new(
            4,
            DiagnosticOverflowPolicy::DropOldest,
            100.try_into().unwrap(),
        )
        .unwrap(),
    );
    let runtime = ConnectRuntime::new(router_core::ConnectAdmission::new(
        router_core::ProtocolVersionRange {
            major: 1,
            min_minor: 0,
            max_minor: 1,
        },
        snapshot.descriptor_policy(module).unwrap(),
        router_json_schema::Limits::default(),
    ));
    let mut handshake = test_handshake();
    handshake.configured_module_id = module.into();
    let mut session = ConnectTransport::new(TransportLimits::default())
        .unwrap()
        .with_diagnostics(connect_sink.clone())
        .open_authenticated(
            client,
            format!("Bearer {TOKEN}").parse().unwrap(),
            handshake,
            generation,
            runtime,
        );
    let mut peer = Peer {
        generation,
        requests,
        responses,
        ordered_source: false,
        select_ordered_source: false,
        select_causal_work: false,
        select_causal_work_status: false,
        target_input_schema: None,
    };
    assert!(matches!(peer.next().await, ClientBody::Handshake(_)));
    peer.send_ready_with_mode(module, &mut session, true, "unary")
        .await;
    assert_eq!(
        connect_sink
            .drain()
            .unwrap()
            .events
            .last()
            .unwrap()
            .safe_projection()
            .connection_id,
        session.sender.diagnostics_connection_id,
    );
    (session, peer)
}

fn input() -> JsonPayload {
    (&test_invocation(PARENT).invocation.input.unwrap()).into()
}

fn branch<'a>(name: &str, route: &'a str, input: &'a JsonPayload) -> RoutedBranch<'a> {
    RoutedBranch {
        id: BranchId::new(name).unwrap(),
        route_id: route,
        input,
        timeout: None,
    }
}

fn request<'a>(
    name: &str,
    join: JoinPolicy,
    parallelism: usize,
    branches: &'a [RoutedBranch<'a>],
) -> BranchGroupRequest<'a> {
    BranchGroupRequest {
        id: BranchGroupId::new(name).unwrap(),
        join,
        max_parallelism: parallelism,
        timeout: Duration::from_secs(5),
        branches,
    }
}

async fn status_when(
    owner: &RouteOwner,
    group: &BranchGroupHandle,
    predicate: impl Fn(&BranchGroupStatus) -> bool,
) -> BranchGroupStatus {
    timeout(WAIT, async {
        loop {
            let status = owner.branch_group_status(group).unwrap();
            if predicate(&status) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("group reached expected state")
}

async fn cancel_id(peer: &mut Peer) -> Option<wire::Id> {
    let ClientBody::Cancel(cancel) = peer.next().await else {
        panic!("expected Cancel");
    };
    cancel.invocation_id
}

#[tokio::test]
async fn branch_diagnostics_correlate_failure_and_success_without_peer_data() {
    check_branch_diagnostics(10).await;
}

#[tokio::test]
async fn branch_diagnostics_overflow_does_not_change_join_outcomes() {
    check_branch_diagnostics(1).await;
}

async fn check_branch_diagnostics(capacity: usize) {
    let sink = Arc::new(
        DiagnosticSink::new(
            capacity,
            DiagnosticOverflowPolicy::DropOldest,
            100.try_into().unwrap(),
        )
        .unwrap(),
    );
    let (mut owner, parent, _a, mut b, mut c, [b_sender, c_sender]) =
        fixture_with_diagnostics(1, 2, Some(sink.clone())).await;
    let payload = JsonPayload {
        utf8_json: br#"{"name":"branch-input-canary"}"#.to_vec(),
        ..input()
    };
    fn diagnostic_group<'a>(branches: &'a [RoutedBranch<'a>]) -> BranchGroupRequest<'a> {
        request("group-canary", JoinPolicy::All, 2, branches)
    }
    let failed_branch = branch("failed-branch-canary", ROUTE, &payload);
    let successful_branch = branch("successful-branch-canary", INDEPENDENT, &payload);
    assert!(matches!(
        owner
            .start_branch_group(
                &parent,
                diagnostic_group(&[
                    failed_branch.clone(),
                    branch("rejected-branch-canary", "missing-route-canary", &payload),
                ])
            )
            .await,
        Err(BranchGroupError::BranchRejected {
            cause: CauseCategory::RouteNotFound,
            ..
        })
    ));
    assert_eq!(
        sink.snapshot().unwrap().events,
        [DiagnosticEvent::branch_group(
            parent.invocation_id().clone(),
            None,
            Phase::Rejected {
                cause: CauseCategory::RouteNotFound
            },
            None,
        )]
    );

    let branches = [failed_branch, successful_branch];
    let group = owner
        .start_branch_group(&parent, diagnostic_group(&branches))
        .await
        .unwrap();
    let (failed, succeeded) = tokio::join!(b.invocation(), c.invocation());
    for invocation in [&failed, &succeeded] {
        assert_eq!(
            invocation.input.as_ref().unwrap().utf8_json,
            payload.utf8_json
        );
    }
    let failed_id =
        InvocationId::new(failed.invocation_id.as_ref().unwrap().value.clone()).unwrap();
    let success_id =
        InvocationId::new(succeeded.invocation_id.as_ref().unwrap().value.clone()).unwrap();
    assert_ne!(failed_id, success_id);
    b.send(
        "terminal-frame-canary",
        Body::Terminal(wire::Terminal {
            invocation_id: failed.invocation_id,
            outcome: Some(wire::TerminalOutcome {
                outcome: wire::OutcomeKind::Failed as i32,
                cause: wire::CauseCategory::ModuleError as i32,
                execution: wire::ExecutionKnowledge::Completed as i32,
                safe_message: "peer-error-text-canary".into(),
                diagnostic_id: "peer-diagnostic-id-canary".into(),
                target_code_namespace: "peer-namespace-canary".into(),
                target_code: "peer-target-code-canary".into(),
                ..Default::default()
            }),
        }),
    )
    .await;

    // Hold the sibling open until the failed branch is recorded. This makes the
    // last event deterministic, even when the sink can retain only one record.
    let partial = status_when(&owner, &group, |status| {
        status.branches[0].outcome.is_some()
    })
    .await;
    assert_eq!(partial.join, BranchJoin::Pending);
    assert!(partial.branches[1].outcome.is_none());
    c.finish_with_name(succeeded, "branch-result-canary").await;
    let joined = status_when(&owner, &group, |status| {
        status.join == BranchJoin::AllComplete
    })
    .await;
    let failure = joined.branches[0].outcome.as_ref().unwrap();
    let success = joined.branches[1].outcome.as_ref().unwrap();
    assert_eq!(joined.branches[0].invocation_id, failed_id);
    assert_eq!(joined.branches[1].invocation_id, success_id);
    assert_eq!(
        (failure.outcome, failure.cause, failure.execution),
        (
            OutcomeKind::Failed,
            Some(CauseCategory::ModuleError),
            ExecutionKnowledge::Completed
        )
    );
    assert_eq!(
        failure.safe_message.as_deref(),
        Some("peer-error-text-canary")
    );
    assert_eq!(
        failure.diagnostic_id.as_ref().unwrap().as_str(),
        "peer-diagnostic-id-canary"
    );
    assert_eq!(
        failure.target_code_namespace.as_deref(),
        Some("peer-namespace-canary")
    );
    assert_eq!(
        failure.target_code.as_deref(),
        Some("peer-target-code-canary")
    );
    assert_eq!(
        (success.outcome, success.cause, success.execution),
        (OutcomeKind::Succeeded, None, ExecutionKnowledge::Completed)
    );
    assert_eq!(
        success.result.as_ref().unwrap().utf8_json,
        br#"{"name":"branch-result-canary"}"#
    );

    let drained = sink.drain().unwrap();
    assert_eq!(drained.events.len(), capacity);
    assert_eq!(drained.counters.accepted, 10);
    assert_eq!(drained.counters.evicted, (10 - capacity) as u64);
    assert_eq!(drained.counters.rate_limited, 0);
    assert_eq!(drained.counters.rejected, 0);
    assert_eq!(drained.counters.unavailable, 0);
    let empty = sink.drain().unwrap();
    assert!(empty.events.is_empty());
    assert_eq!(empty.counters, drained.counters);
    for event in &drained.events {
        let projection = event.safe_projection();
        assert!(projection.generation_id.is_none());
        for output in [
            serde_json::to_string(&projection).unwrap(),
            event.to_string(),
            format!("{event:?}"),
        ] {
            assert!(!output.contains("canary"), "{output}");
        }
    }

    let last = drained.events.last().unwrap().safe_projection();
    assert_eq!(last.branch_group, Some(Phase::Drained));
    let correlation = last.group_correlation_id.unwrap();
    assert_eq!(last.parent_invocation_id, Some(parent.invocation_id()));
    let c_connection = c_sender.diagnostics_connection_id;
    let b_connection = b_sender.diagnostics_connection_id;
    assert!(b_connection.is_some() && c_connection.is_some());
    assert_ne!(b_connection, c_connection);
    if capacity == 10 {
        let record = |phase, invocation| {
            DiagnosticEvent::branch_group(
                parent.invocation_id().clone(),
                Some(correlation),
                phase,
                invocation,
            )
        };
        assert_eq!(
            drained
                .events
                .iter()
                .filter(|event| event.safe_projection().group_correlation_id == Some(correlation))
                .cloned()
                .collect::<Vec<_>>(),
            [
                record(
                    Phase::Admitted {
                        policy: DiagnosticJoinPolicy::All,
                        branches: 2
                    },
                    None
                ),
                record(Phase::BranchSettled, Some(failed_id.clone())).with_terminal_facts(failure),
                record(Phase::BranchSettled, Some(success_id.clone())).with_terminal_facts(success),
                record(
                    Phase::Joined {
                        decision: DiagnosticJoin::AllComplete,
                        remaining: 0
                    },
                    None
                ),
                record(Phase::Drained, None),
            ]
        );
        for (id, connection, outcome, cause) in [
            (
                failed_id,
                b_connection,
                OutcomeKind::Failed,
                Some(CauseCategory::ModuleError),
            ),
            (success_id, c_connection, OutcomeKind::Succeeded, None),
        ] {
            let records = drained
                .events
                .iter()
                .filter(|event| {
                    event.kind() != DiagnosticKind::BranchGroup
                        && event.invocation_id() == Some(&id)
                })
                .cloned()
                .collect::<Vec<_>>();
            assert_eq!(
                records,
                [
                    DiagnosticEvent::route_enqueued(
                        connection,
                        id.clone(),
                        parent.invocation_id().clone()
                    ),
                    DiagnosticEvent::routed_invocation_terminal(
                        connection,
                        id,
                        outcome,
                        cause,
                        ExecutionKnowledge::Completed
                    ),
                ]
            );
        }
    }
    timeout(WAIT, owner.close()).await.unwrap();
}

#[tokio::test]
async fn branch_groups_preflight_atomically_and_all_retains_correlated_partial_failure() {
    let (mut owner, parent, _a, mut b, mut c, _) = fixture(1, 2).await;
    let good = input();
    let bad = JsonPayload {
        utf8_json: b"[]".to_vec(),
        ..input()
    };
    fn make<'a>(branches: &'a [RoutedBranch<'a>]) -> BranchGroupRequest<'a> {
        request("all", JoinPolicy::All, 1, branches)
    }
    let first = branch("first", ROUTE, &good);
    let second = branch("second", INDEPENDENT, &good);
    assert!(matches!(
        owner
            .start_branch_group(&parent, make(&[first.clone(), first.clone()]))
            .await,
        Err(BranchGroupError::InvalidRequest)
    ));
    assert!(matches!(
        owner
            .start_branch_group(
                &parent,
                make(&[first.clone(), branch("bad", INDEPENDENT, &bad)])
            )
            .await,
        Err(BranchGroupError::BranchRejected {
            cause: CauseCategory::InvalidInput,
            ..
        })
    ));
    assert!(matches!(
        owner
            .start_branch_group(
                &parent,
                make(&[first.clone(), branch("bad", "missing", &good)])
            )
            .await,
        Err(BranchGroupError::BranchRejected { .. })
    ));
    assert!(matches!(
        owner
            .start_branch_group(
                &parent,
                make(&[
                    first.clone(),
                    second.clone(),
                    branch("third", ROUTE, &good),
                    branch("fourth", ROUTE, &good)
                ])
            )
            .await,
        Err(BranchGroupError::Capacity)
    ));
    b.assert_quiet().await;
    c.assert_quiet().await;

    let branches = [first, second];
    let group = owner
        .start_branch_group(&parent, request("all", JoinPolicy::All, 1, &branches))
        .await
        .unwrap();
    let sent = b.invocation().await;
    let causal = sent.causal.as_ref().unwrap();
    assert_eq!(causal.runtime_id, Some(id(parent.runtime_id().as_str())));
    assert_eq!(
        causal.parent_invocation_id,
        Some(id(parent.invocation_id().as_str()))
    );
    assert!((1..=5000).contains(&causal.remaining_budget_ms));
    assert!(matches!(
        owner
            .start_branch_group(
                &parent,
                request("all", JoinPolicy::AnySuccess, 1, &branches)
            )
            .await,
        Err(BranchGroupError::Duplicate)
    ));
    assert!(matches!(
        owner
            .start_branch_group(&parent, request("other", JoinPolicy::All, 1, &branches))
            .await,
        Err(BranchGroupError::Capacity)
    ));
    c.assert_quiet().await;
    let failed = sent.invocation_id.clone();
    b.send(
        "failed",
        Body::Terminal(wire::Terminal {
            invocation_id: failed.clone(),
            outcome: Some(wire::TerminalOutcome {
                outcome: wire::OutcomeKind::Failed as i32,
                cause: wire::CauseCategory::ModuleError as i32,
                execution: wire::ExecutionKnowledge::Completed as i32,
                ..Default::default()
            }),
        }),
    )
    .await;
    let sent = c.invocation().await;
    let success = sent.invocation_id.clone().unwrap();
    b.finish_with_name(
        test_invocation(&failed.as_ref().unwrap().value).invocation,
        "duplicate",
    )
    .await;
    c.finish(sent).await;
    let status = status_when(&owner, &group, |status| {
        status.join == BranchJoin::AllComplete
    })
    .await;
    assert!(!status.is_partial());
    assert_eq!(
        status.branches[0].invocation_id.as_str(),
        failed.unwrap().value
    );
    assert_eq!(
        status.branches[0].outcome.as_ref().unwrap().outcome,
        OutcomeKind::Failed
    );
    assert_eq!(status.branches[1].invocation_id.as_str(), success.value);
    assert_eq!(
        status.branches[1].outcome.as_ref().unwrap().outcome,
        OutcomeKind::Succeeded
    );
    assert_eq!(owner.branch_group_status(&group).unwrap(), status);
    assert!(matches!(
        owner
            .start_branch_group(&parent, request("all", JoinPolicy::All, 1, &branches))
            .await,
        Err(BranchGroupError::Duplicate)
    ));
    owner.close().await;
}

#[tokio::test]
async fn branch_groups_any_cancels_exact_sent_loser_and_never_enqueues_queued_loser() {
    let sink = Arc::new(
        DiagnosticSink::new(
            32,
            DiagnosticOverflowPolicy::DropOldest,
            100.try_into().unwrap(),
        )
        .unwrap(),
    );
    let (mut owner, parent, _a, mut b, mut c, _) =
        fixture_with_diagnostics(4, 2, Some(sink.clone())).await;
    let input = input();
    let branches = [
        branch("winner", ROUTE, &input),
        branch("sent", INDEPENDENT, &input),
        branch("queued", ROUTE, &input),
    ];
    let group = owner
        .start_branch_group(
            &parent,
            request("any", JoinPolicy::AnySuccess, 2, &branches),
        )
        .await
        .unwrap();
    let (winner, loser) = tokio::join!(b.invocation(), c.invocation());
    assert!(matches!(
        owner
            .start_branch_group(
                &parent,
                request("overlap", JoinPolicy::All, 1, &branches[..1])
            )
            .await,
        Err(BranchGroupError::Capacity)
    ));
    b.finish(winner).await;
    assert_eq!(cancel_id(&mut c).await, loser.invocation_id);
    let partial = owner.branch_group_status(&group).unwrap();
    assert_eq!(
        partial.join,
        BranchJoin::AnySucceeded(branches[0].id.clone())
    );
    assert!(partial.is_partial());
    assert_eq!(
        partial.branches[2].outcome.as_ref().unwrap().execution,
        ExecutionKnowledge::NotStarted
    );
    // A late valid terminal within Core grace is retained without changing the winner.
    c.finish(loser).await;
    let final_status = status_when(&owner, &group, |status| !status.is_partial()).await;
    assert_eq!(final_status.join, partial.join);
    assert_eq!(
        final_status.branches[1].outcome.as_ref().unwrap().outcome,
        OutcomeKind::Succeeded
    );
    let events = sink.drain().unwrap().events;
    let correlation = events[0].safe_projection().group_correlation_id.unwrap();
    let record = |phase, invocation| {
        DiagnosticEvent::branch_group(
            parent.invocation_id().clone(),
            Some(correlation),
            phase,
            invocation,
        )
    };
    let branch_record = |index: usize| {
        let branch = &final_status.branches[index];
        record(Phase::BranchSettled, Some(branch.invocation_id.clone()))
            .with_terminal_facts(branch.outcome.as_ref().unwrap())
    };
    assert_eq!(
        events
            .iter()
            .filter(|event| event.safe_projection().group_correlation_id == Some(correlation))
            .cloned()
            .collect::<Vec<_>>(),
        [
            record(
                Phase::Admitted {
                    policy: DiagnosticJoinPolicy::AnySuccess,
                    branches: 3
                },
                None
            ),
            branch_record(0),
            record(
                Phase::Joined {
                    decision: DiagnosticJoin::AnySucceeded,
                    remaining: 2
                },
                Some(final_status.branches[0].invocation_id.clone())
            ),
            branch_record(2),
            branch_record(1),
            record(Phase::Drained, None),
        ]
    );
    assert!(events.contains(&DiagnosticEvent::branch_group(
        parent.invocation_id().clone(),
        None,
        Phase::Rejected {
            cause: CauseCategory::ResourceExhausted
        },
        None,
    )));
    assert!(
        !events
            .iter()
            .any(|event| event.kind() == DiagnosticKind::RouteEnqueued
                && event.invocation_id() == Some(&final_status.branches[2].invocation_id))
    );
    b.assert_quiet().await;
    c.assert_quiet().await;

    let next = owner
        .start_branch_group(
            &parent,
            request("overlap", JoinPolicy::All, 1, &branches[..1]),
        )
        .await
        .unwrap();
    let sent = b.invocation().await;
    owner.cancel_branch_group(&next).await.unwrap();
    assert_eq!(cancel_id(&mut b).await, sent.invocation_id);
    let status = status_when(&owner, &next, |status| !status.is_partial()).await;
    assert_eq!(
        status.branches[0].outcome.as_ref().unwrap().execution,
        ExecutionKnowledge::PossiblyStarted
    );
    let events = sink.drain().unwrap().events;
    let next_correlation = events[0].safe_projection().group_correlation_id.unwrap();
    assert_ne!(correlation, next_correlation);
    assert!(
        events.contains(
            &DiagnosticEvent::branch_group(
                parent.invocation_id().clone(),
                Some(next_correlation),
                Phase::BranchSettled,
                Some(status.branches[0].invocation_id.clone()),
            )
            .with_terminal_facts(status.branches[0].outcome.as_ref().unwrap())
        )
    );
    owner.close().await;
}

#[tokio::test]
async fn branch_groups_expire_queued_budgets_and_do_not_rebind_a_disconnected_pin() {
    let (mut owner, parent, _a, mut b, c, _) = fixture(4, 2).await;
    let input = input();
    let branches = [
        branch("held", ROUTE, &input),
        RoutedBranch {
            timeout: Some(Duration::from_millis(300)),
            ..branch("expires", ROUTE, &input)
        },
        branch("original", INDEPENDENT, &input),
    ];
    let group = owner
        .start_branch_group(&parent, request("budget", JoinPolicy::All, 1, &branches))
        .await
        .unwrap();
    let held = b.invocation().await;
    let status = status_when(&owner, &group, |status| {
        status.branches[1].outcome.is_some()
    })
    .await;
    let expired = status.branches[1].outcome.as_ref().unwrap();
    assert_eq!(expired.cause, Some(CauseCategory::Deadline));
    assert_eq!(expired.execution, ExecutionKnowledge::NotStarted);
    assert!(status.branches[0].outcome.is_none());

    drop(c);
    owner.wait_for_retired_pump(2).await;
    let (replacement, mut replacement_peer) =
        Peer::ready_with_mode(&snapshot(), "module-c", "generation-c", "unary").await;
    owner.attach("module-c", replacement).await.unwrap();
    assert!(matches!(
        owner
            .start_branch_group(
                &parent,
                request(
                    "stale",
                    JoinPolicy::All,
                    1,
                    &[branch("old", INDEPENDENT, &input)]
                )
            )
            .await,
        Err(BranchGroupError::BranchRejected {
            cause: CauseCategory::Unavailable,
            ..
        })
    ));
    b.finish(held).await;
    let status = status_when(&owner, &group, |status| !status.is_partial()).await;
    assert_eq!(status.join, BranchJoin::AllComplete);
    assert_eq!(
        status.branches[2].outcome.as_ref().unwrap().execution,
        ExecutionKnowledge::NotStarted
    );
    replacement_peer.assert_quiet().await;
    owner.close().await;
}

#[tokio::test]
async fn branch_groups_keep_results_after_parent_loss_and_expire_without_replay() {
    let (mut owner, parent, a, mut b, mut c, _) = fixture(4, 2).await;
    let input = input();
    let branches = [
        branch("sent", ROUTE, &input),
        branch("queued", INDEPENDENT, &input),
    ];
    let group = owner
        .start_branch_group(
            &parent,
            request("lost", JoinPolicy::AnySuccess, 1, &branches),
        )
        .await
        .unwrap();
    let sent = b.invocation().await;
    drop(a);
    assert_eq!(cancel_id(&mut b).await, sent.invocation_id);
    let status = status_when(&owner, &group, |status| !status.is_partial()).await;
    assert_eq!(status.join, BranchJoin::AnyExhausted);
    assert_eq!(
        status.branches[0].outcome.as_ref().unwrap().outcome,
        OutcomeKind::Unknown
    );
    assert_eq!(
        status.branches[1].outcome.as_ref().unwrap().execution,
        ExecutionKnowledge::NotStarted
    );
    assert!(matches!(
        owner
            .start_branch_group(&parent, request("late", JoinPolicy::All, 1, &branches))
            .await,
        Err(BranchGroupError::ParentNotLive)
    ));
    c.assert_quiet().await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(
        owner.branch_group_status(&group),
        Err(BranchGroupError::ResultExpired)
    );
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(
        owner.branch_group_status(&group),
        Err(BranchGroupError::NotFound)
    );
    let fresh = RouteOwner::new(
        snapshot(),
        RouteOwnerLimits {
            max_sessions: 3,
            max_scopes: 4,
            max_requests: 4,
            max_dispatches: 4,
            timeout: DISPATCH_TIMEOUT,
        },
    )
    .unwrap();
    assert_eq!(
        fresh.branch_group_status(&group),
        Err(BranchGroupError::ForeignHandle)
    );
    owner.close().await;
}

#[tokio::test]
async fn branch_groups_any_cancels_a_claim_blocked_before_enqueue() {
    let (mut owner, parent, _a, mut b, mut c, target) = fixture(4, 2).await;
    let data_lane = target
        .data_byte_quota
        .acquire_many(
            target
                .data_byte_quota
                .available_permits()
                .try_into()
                .unwrap(),
        )
        .await
        .unwrap();
    let input = input();
    let branches = [
        branch("blocked", ROUTE, &input),
        branch("winner", INDEPENDENT, &input),
    ];
    let group = owner
        .start_branch_group(
            &parent,
            request("blocked", JoinPolicy::AnySuccess, 2, &branches),
        )
        .await
        .unwrap();
    let sent = c.invocation().await;
    c.finish(sent).await;
    let status = status_when(&owner, &group, |status| !status.is_partial()).await;
    assert_eq!(
        status.join,
        BranchJoin::AnySucceeded(branches[1].id.clone())
    );
    let blocked = status.branches[0].outcome.as_ref().unwrap();
    assert_eq!(blocked.execution, ExecutionKnowledge::NotStarted);
    assert_eq!(blocked.outcome, OutcomeKind::Cancelled);
    assert!(
        target
            .runtime
            .lock()
            .await
            .invocation_lifecycle(&status.branches[0].invocation_id)
            .is_none()
    );
    drop(data_lane);
    b.assert_quiet().await;
    owner.close().await;
}

#[tokio::test]
async fn branch_groups_enforce_deadline_while_waiting_for_enqueue_capacity() {
    let (mut owner, parent, _a, mut b, _c, target) = fixture(4, 2).await;
    let data_lane = target
        .data_byte_quota
        .acquire_many(
            target
                .data_byte_quota
                .available_permits()
                .try_into()
                .unwrap(),
        )
        .await
        .unwrap();
    let input = input();
    let branches = [RoutedBranch {
        timeout: Some(Duration::from_millis(300)),
        ..branch("blocked", ROUTE, &input)
    }];
    let group = owner
        .start_branch_group(
            &parent,
            request("blocked-deadline", JoinPolicy::All, 1, &branches),
        )
        .await
        .unwrap();
    let status = tokio::time::timeout(Duration::from_secs(1), async {
        status_when(&owner, &group, |status| !status.is_partial()).await
    })
    .await
    .expect("branch settles while the outbound lane is still blocked");
    let outcome = status.branches[0].outcome.as_ref().unwrap();
    assert_eq!(outcome.cause, Some(CauseCategory::Deadline));
    assert_eq!(outcome.execution, ExecutionKnowledge::NotStarted);
    assert!(
        target
            .runtime
            .lock()
            .await
            .invocation_lifecycle(&status.branches[0].invocation_id)
            .is_none()
    );
    drop(data_lane);
    b.assert_quiet().await;
    owner.close().await;
}
