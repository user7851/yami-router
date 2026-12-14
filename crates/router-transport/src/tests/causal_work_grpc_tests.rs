use super::*;
use crate::causal_work::CausalWorkOptIn;
use router_connector::{ConnectTimeouts, CredentialProvider, RemoteEndpoint, SecretToken};
use std::io::{self, Write};

struct FixtureCredential;

impl CredentialProvider for FixtureCredential {
    type Error = ();

    async fn resolve(&self, reference: &str) -> Result<SecretToken, ()> {
        assert_eq!(reference, "fixture/causal-work");
        Ok(SecretToken::new("causal-work-fixture-token".into()).unwrap())
    }
}

fn signal(label: &str) {
    println!("E_PEER {label}");
    io::stdout().flush().unwrap();
}

async fn open(
    owner: &RouteOwner,
    endpoint: &RemoteEndpoint,
    module: &str,
    generation: &str,
    expected: (bool, bool),
) -> ConnectSession {
    let handshake = wire::Handshake {
        configured_module_id: module.into(),
        ..test_handshake()
    };
    let (transport, runtime) = owner
        .prepare_causal_work_connect(
            ConnectTransport::new(TransportLimits::default()).unwrap(),
            &handshake,
            CausalWorkOptIn::WithStatusAndCancel,
        )
        .await
        .unwrap();
    let mut session = transport
        .open_remote(
            endpoint,
            "fixture/causal-work",
            &FixtureCredential,
            ConnectTimeouts::default(),
            handshake,
            generation,
            runtime,
        )
        .await
        .unwrap();
    for ready in [false, true] {
        assert!(matches!(
            session.events.recv().await,
            Some(SessionEvent::Runtime(update))
                if *update == ConnectRuntimeUpdate::HandshakeProgress { ready }
        ));
    }
    let admitted = session.sender.admitted_generation().await.unwrap();
    assert_eq!(
        (
            admitted.causal_work_negotiated(),
            admitted.causal_work_status_negotiated()
        ),
        expected,
    );
    // The ephemeral TLS endpoint is provisioned solely for these named fixture
    // peers. The outbound fixture token is not the peer attestation.
    session.bind_verified_route_peer().await.unwrap();
    session
}

#[tokio::test]
async fn causal_work_startup_requires_configured_child_owner_and_typed_offer() {
    let transport = || ConnectTransport::new(TransportLimits::default()).unwrap();
    let opt_in = CausalWorkOptIn::CreateAndBranch;
    let mut handshake = test_handshake();
    let owner = RouteOwner::new(snapshot(), limits()).unwrap();
    assert!(matches!(
        owner
            .prepare_causal_work_connect(transport(), &handshake, opt_in)
            .await,
        Err(TransportError::AdmissionRejected)
    ));
    let owner =
        RouteOwner::new_with_child_profile(snapshot(), limits(), child_profile(|_, _| pending()))
            .unwrap();
    assert!(
        owner
            .prepare_causal_work_connect(transport(), &handshake, opt_in)
            .await
            .is_ok()
    );
    let module = std::mem::replace(&mut handshake.configured_module_id, "unknown-module".into());
    assert!(matches!(
        owner
            .prepare_causal_work_connect(transport(), &handshake, opt_in)
            .await,
        Err(TransportError::AdmissionRejected)
    ));
    handshake.configured_module_id = module;
    opt_in.offer(&mut handshake);
    assert!(matches!(
        owner
            .prepare_causal_work_connect(transport(), &handshake, opt_in)
            .await,
        Err(TransportError::AdmissionRejected)
    ));
}

#[tokio::test]
#[ignore = "requires the independent Python/gRPC TLS fixture"]
async fn e_causal_work_python_grpc_peer() {
    let port: u16 = std::env::var("ROUTER_E_PEER_PORT")
        .unwrap()
        .parse()
        .unwrap();
    let ca = std::fs::read_to_string(std::env::var_os("ROUTER_E_PEER_CA").unwrap()).unwrap();
    let endpoint = RemoteEndpoint::parse(&format!("https://localhost:{port}"))
        .unwrap()
        .with_ca_pem(&ca);
    let scenario = std::env::var("ROUTER_E_PEER_SCENARIO").unwrap();
    let expected = match scenario.as_str() {
        "legacy" => (false, false),
        "base-only" => (true, false),
        "negotiated" => (true, true),
        _ => panic!("unknown fixture scenario"),
    };
    timeout(WAIT * 4, async {
        let started = Arc::new(Semaphore::new(0));
        let profile = child_profile({
            let started = started.clone();
            move |_, _| {
                started.add_permits(1);
                pending()
            }
        });
        let mut owner = RouteOwner::new_with_child_profile(snapshot(), limits(), profile).unwrap();
        let session = open(&owner, &endpoint, "module-a", "generation-a", expected).await;
        let (original, mut updates) = owner
            .attach_with_updates(
                "module-a",
                session,
                RouteUpdateLimits::new(4, 4096).unwrap(),
            )
            .await
            .unwrap();
        for (module, generation) in [("module-b", "generation-b"), ("module-c", "generation-c")] {
            let selected = if module == "module-b" && expected.1 {
                expected
            } else {
                (false, false)
            };
            let session = open(&owner, &endpoint, module, generation, selected).await;
            owner.attach(module, session).await.unwrap();
        }
        owner.admit_startup(config_generation()).await.unwrap();
        let root = owner
            .start_root(RootRequest {
                module_id: "module-a",
                capability_id: "lookup",
                operation_id: "lookup",
                input: &JsonPayload::from(&input()),
                timeout: DISPATCH_TIMEOUT,
            })
            .await
            .unwrap();

        if expected.1 {
            started.acquire_many(2).await.unwrap().forget();
            signal("children-running");
        }
        while owner.root_status(&root).unwrap().state != RootState::Succeeded {
            tokio::task::yield_now().await;
        }
        signal("parent-settled");

        if expected.1 {
            owner.wait_for_retired_pump(2).await;
            let session = open(&owner, &endpoint, "module-a", "generation-a", expected).await;
            let replacement = owner.attach("module-a", session).await.unwrap();
            assert!(!original.same_registration(&replacement));
            owner.admit_startup(config_generation()).await.unwrap();
            signal("replacement-active");
        } else {
            loop {
                if let Err(failure) = updates.recv().await {
                    assert_eq!(
                        failure,
                        RouteUpdateError::SessionFailed(TransportFailure::MalformedFrame)
                    );
                    break;
                }
            }
        }
        owner.wait_for_retired_pump(2).await;
        owner.close().await;
    })
    .await
    .expect("causal-work Python/gRPC fixture timed out");
}
