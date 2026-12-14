use super::*;
use router_core::{ConnectAdmissionError, ExecutionKnowledge, ReadyError};
use std::io::{self, Write};
use tonic::transport::Channel;

const SOURCE_GENERATION: &str = "generation-a";

async fn ready(session: &mut ConnectSession) {
    for ready in [false, true] {
        assert!(matches!(
            session.events.recv().await,
            Some(SessionEvent::Runtime(update))
                if *update == ConnectRuntimeUpdate::HandshakeProgress { ready }
        ));
    }
    // The runner owns this test-only loopback endpoint and every named peer.
    session.bind_verified_route_peer().await.unwrap();
}

fn signal(label: &str) {
    // --nocapture gives the independent harness a barrier, not a timing delay.
    println!("F_PEER {label}");
    io::stdout().flush().unwrap();
}

async fn check_report(
    reports: &mut SourceRouteReports,
    registration: &SessionRegistration,
    event_id: &str,
    route_id: &str,
    gap: bool,
) {
    let result = report(reports, event_id, route_id).await;
    assert!(result.source_registration.same_registration(registration));
    if gap {
        assert_eq!(result.cause, Some(CauseCategory::EventGap));
        assert_eq!(result.outcome, OutcomeKind::Failed);
        assert_eq!(result.execution, ExecutionKnowledge::NotStarted);
        assert!(result.invocation_id.is_none());
    } else {
        assert_eq!(result.cause, None);
        assert_eq!(result.outcome, OutcomeKind::Succeeded);
        assert_eq!(result.execution, ExecutionKnowledge::Completed);
        assert!(result.invocation_id.is_some());
    }
}

#[tokio::test]
#[ignore = "requires the independent Python/gRPC fixture"]
async fn f_ordered_source_python_grpc_peer() {
    let port: u16 = std::env::var("ROUTER_F_PEER_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let scenario = std::env::var("ROUTER_F_PEER_SCENARIO").unwrap();
    timeout(WAIT * 4, async {
        let channel = Channel::from_shared(format!("http://127.0.0.1:{port}"))
            .unwrap()
            .connect()
            .await
            .unwrap();
        let snapshot = snapshot_with_extra_route(None, "other-event", true);
        let (mut owner, mut reports) = owner_with_queue(&snapshot, 4);
        let open_source = |owner: &RouteOwner| {
            open_fixture_session(
                ModuleLinkClient::new(channel.clone()),
                &snapshot,
                "module-a",
                SOURCE_GENERATION,
                Some(owner),
                true,
                false,
            )
        };
        let mut source = open_source(&owner);
        if scenario == "wrong-ready" {
            assert!(matches!(
                source.events.recv().await,
                Some(SessionEvent::Runtime(update))
                    if *update == ConnectRuntimeUpdate::HandshakeProgress { ready: false }
            ));
            assert!(matches!(
                source.events.recv().await,
                Some(SessionEvent::Failure(TransportFailure::MalformedFrame))
            ));
            assert!(source.sender.admitted_generation().await.is_none());
            assert!(matches!(
                source.join().await,
                Err(TransportError::Runtime(RuntimeFrameError::Admission(
                    ConnectAdmissionError::Ready(ReadyError::WrongGeneration)
                )))
            ));
            owner.close().await;
            return;
        }

        ready(&mut source).await;
        let registration = owner.attach_volatile_source(source).await.unwrap();
        for (module, generation) in [("module-b", "generation-b"), ("module-c", "generation-c")] {
            let mut target = open_fixture_session(
                ModuleLinkClient::new(channel.clone()),
                &snapshot,
                module,
                generation,
                None,
                false,
                false,
            );
            ready(&mut target).await;
            owner.attach(module, target).await.unwrap();
        }
        let startup = owner.admit_startup(config_generation()).await;
        if scenario == "offer-only" {
            assert!(matches!(
                startup,
                Err(SessionRegistryError::InvalidSourcePolicy)
            ));
            owner.close().await;
            assert!(reports.recv().await.is_none());
            return;
        }
        assert_eq!(scenario, "negotiated");
        let startup = startup.unwrap();
        signal("initial-active");
        for (event_id, route_id, gap) in [
            ("zero", ROUTE, false),
            ("one", ROUTE, false),
            ("gap", ROUTE, true),
            ("independent", INDEPENDENT, false),
        ] {
            check_report(&mut reports, &registration, event_id, route_id, gap).await;
        }

        // Python closes the source only after receiving the pending event's ACK
        // while the target holds the previous invocation. Release the terminal
        // only after source retirement has discarded the old FIFO.
        owner.wait_for_retired_pump(2).await;
        signal("source-retired");
        check_report(&mut reports, &registration, "held", INDEPENDENT, false).await;

        let mut source = open_source(&owner);
        ready(&mut source).await;
        let replacement = owner.attach_volatile_source(source).await.unwrap();
        assert!(!registration.same_registration(&replacement));
        let fresh = owner.admit_startup(config_generation()).await.unwrap();
        assert!(
            !fresh
                .module("module-a")
                .unwrap()
                .admitted()
                .same_admission(startup.module("module-a").unwrap().admitted())
        );
        signal("replacement-active");
        for (event_id, route_id, gap) in [
            ("fresh-zero", ROUTE, false),
            ("missing", ROUTE, true),
            ("sentinel", INDEPENDENT, false),
        ] {
            check_report(&mut reports, &replacement, event_id, route_id, gap).await;
        }
        signal("replacement-processed");
        owner.wait_for_retired_pump(2).await;
        owner.close().await;
        assert!(
            reports.recv().await.is_none(),
            "unexpected extra route report"
        );
        assert_eq!(reports.dropped(), 0);
    })
    .await
    .expect("ordered-source Python/gRPC fixture timed out");
}
