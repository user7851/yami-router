//! Standalone native Rust acceptance probe for the transition Unix transport.
//!
//! The router is launched by the caller. This probe deliberately uses the
//! generated tonic client, UnixStream, and TokioIo rather than Python grpcio.

use std::{env, error::Error, path::PathBuf, time::Duration};

#[cfg(unix)]
use hyper_util::rt::TokioIo;
#[cfg(unix)]
use prost::Message;
#[cfg(unix)]
use router_protocol::transition::{
    self as wire, client_frame::Body as In, router_transition_client::RouterTransitionClient,
    server_frame::Body as Out,
};
#[cfg(unix)]
use tokio::{net::UnixStream, sync::mpsc, time::timeout};
#[cfg(unix)]
use tokio_stream::wrappers::ReceiverStream;
#[cfg(unix)]
use tonic::transport::Endpoint;
#[cfg(unix)]
use tower::service_fn;

const A_TOKEN: &[u8] = b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B_TOKEN: &[u8] = b"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

type BoxError = Box<dyn Error + Send + Sync>;

#[cfg(unix)]
#[derive(Clone)]
struct Peer {
    tx: mpsc::Sender<wire::ClientFrame>,
}

#[cfg(unix)]
fn path(name: &str) -> wire::Path {
    wire::Path {
        steps: vec![wire::PathStep {
            kind: wire::PathKind::Key as i32,
            key: name.to_owned(),
            index: 0,
        }],
    }
}

// The generated tonic stream is owned by this task; requests and observations
// communicate through a tiny correlated inbox. This avoids assuming delivery
// arrives after an ACK and makes request_id matching explicit.
#[cfg(unix)]
async fn run_peer(
    socket: &PathBuf,
    participant: &str,
    credential: &[u8],
) -> Result<(Peer, mpsc::Receiver<wire::ServerFrame>), BoxError> {
    let socket_for_connect = socket.clone();
    let channel = Endpoint::from_static("http://localhost")
        .connect_with_connector(service_fn(move |_: tonic::transport::Uri| {
            let socket = socket_for_connect.clone();
            async move { Ok::<_, std::io::Error>(TokioIo::new(UnixStream::connect(socket).await?)) }
        }))
        .await?;
    let (tx, rx) = mpsc::channel(32);
    let mut client = RouterTransitionClient::new(channel);
    let mut stream = client.connect(ReceiverStream::new(rx)).await?.into_inner();
    let (frames_tx, frames_rx) = mpsc::channel(32);
    tokio::spawn(async move {
        while let Ok(Some(frame)) = stream.message().await {
            if frames_tx.send(frame).await.is_err() {
                break;
            }
        }
    });
    let peer = Peer { tx };
    peer.tx
        .send(wire::ClientFrame {
            request_id: 1,
            body: Some(In::Handshake(wire::Handshake {
                participant_id: participant.to_owned(),
                credential: credential.to_vec(),
                role: wire::ParticipantRole::Module as i32,
            })),
        })
        .await?;
    Ok((peer, frames_rx))
}

#[cfg(unix)]
async fn expect(
    rx: &mut mpsc::Receiver<wire::ServerFrame>,
    id: u64,
) -> Result<wire::ServerFrame, BoxError> {
    loop {
        let frame = timeout(Duration::from_secs(5), rx.recv())
            .await?
            .ok_or("stream ended")?;
        if frame.request_id == id {
            return Ok(frame);
        }
        if matches!(frame.body, Some(Out::Delivery(_))) {
            continue;
        }
        return Err(format!(
            "unmatched response request_id={}, expected={id}",
            frame.request_id
        )
        .into());
    }
}

#[cfg(unix)]
async fn send(
    peer: &Peer,
    rx: &mut mpsc::Receiver<wire::ServerFrame>,
    id: u64,
    body: In,
) -> Result<wire::ServerFrame, BoxError> {
    peer.tx
        .send(wire::ClientFrame {
            request_id: id,
            body: Some(body),
        })
        .await?;
    expect(rx, id).await
}

#[cfg(unix)]
#[tokio::main]
async fn main() -> Result<(), BoxError> {
    let socket = PathBuf::from(
        env::args()
            .nth(1)
            .ok_or("usage: transition-unix-rust-probe SOCKET")?,
    );
    let (alpha, mut alpha_rx) = run_peer(&socket, "alpha", A_TOKEN).await?;
    let (beta, mut beta_rx) = run_peer(&socket, "beta", B_TOKEN).await?;
    let handshake_a = expect(&mut alpha_rx, 1).await?;
    let handshake_b = expect(&mut beta_rx, 1).await?;
    assert!(
        matches!(handshake_a.body, Some(Out::Handshake(ref a)) if a.status == wire::StatusCode::Ok as i32)
    );
    assert!(
        matches!(handshake_b.body, Some(Out::Handshake(ref b)) if b.status == wire::StatusCode::Ok as i32)
    );

    let ownership = |id: &str| wire::Ownership {
        roots: vec![path(id)],
        readable: vec![path(id)],
        subscriptions: vec![path("events")],
        ..Default::default()
    };
    let versions = wire::VersionSet {
        code_version: "rust-probe".into(),
        compatible_data_versions: vec!["rust-probe".into()],
        ..Default::default()
    };
    for (peer, rx, id, module) in [
        (&alpha, &mut alpha_rx, 2, "alpha"),
        (&beta, &mut beta_rx, 2, "beta"),
    ] {
        let frame = send(
            peer,
            rx,
            id,
            In::Register(wire::Register {
                module_id: module.into(),
                ownership: Some(ownership(module)),
                versions: Some(versions.clone()),
                initial_values: vec![],
            }),
        )
        .await?;
        assert!(
            matches!(frame.body, Some(Out::Registration(ref r)) if r.status == wire::StatusCode::Ok as i32)
        );
    }
    for (peer, rx, id) in [(&alpha, &mut alpha_rx, 3), (&beta, &mut beta_rx, 3)] {
        let frame = send(
            peer,
            rx,
            id,
            In::ModuleReady(wire::ModuleReady {}),
        )
        .await?;
        assert!(
            matches!(frame.body, Some(Out::ModuleReady(ref r)) if r.status == wire::StatusCode::Ok as i32)
        );
    }
    let write = wire::AtomicWrite {
        envelope: Some(wire::WriteEnvelope {
            edits: vec![wire::AtomicEdit {
                kind: wire::WriteKind::Replace as i32,
                path: Some(wire::Path {
                    steps: vec![
                        wire::PathStep {
                            kind: wire::PathKind::Key as i32,
                            key: "alpha".into(),
                            index: 0,
                        },
                        wire::PathStep {
                            kind: wire::PathKind::Key as i32,
                            key: "answer".into(),
                            index: 0,
                        },
                    ],
                }),
                json: b"42".to_vec(),
                edit_index: 0,
            }],
        }),
        ..Default::default()
    };
    let terminal = send(&alpha, &mut alpha_rx, 4, In::Write(write)).await?;
    assert!(
        matches!(terminal.body, Some(Out::Terminal(ref t)) if t.kind == wire::TerminalKind::Succeeded as i32 && terminal.request_id == 4)
    );
    alpha
        .tx
        .send(wire::ClientFrame {
            request_id: 5,
            body: Some(In::Read(wire::StateRead {
                selectors: vec![wire::Path {
                    steps: vec![
                        wire::PathStep {
                            kind: wire::PathKind::Key as i32,
                            key: "alpha".into(),
                            index: 0,
                        },
                        wire::PathStep {
                            kind: wire::PathKind::Key as i32,
                            key: "answer".into(),
                            index: 0,
                        },
                    ],
                }],
            })),
        })
        .await?;
    let mut bytes = Vec::new();
    loop {
        let frame = expect(&mut alpha_rx, 5).await?;
        match frame.body {
            Some(Out::ReadPart(part)) => bytes.extend(part.result_bytes),
            Some(Out::Terminal(t)) => {
                assert_eq!(t.kind, wire::TerminalKind::Succeeded as i32);
                break;
            }
            _ => return Err("unexpected read response".into()),
        }
    }
    let envelope = wire::ReadEnvelope::decode(bytes.as_slice())?;
    assert_eq!(envelope.results[0].json, b"42");
    let publish = send(
        &alpha,
        &mut alpha_rx,
        6,
        In::Publish(wire::Publish {
            path: Some(path("events")),
            json: br#"{"ready":true}"#.to_vec(),
        }),
    )
    .await?;
    assert!(
        matches!(publish.body, Some(Out::Publish(ref p)) if p.status == wire::StatusCode::Ok as i32 && p.queued == 1)
    );
    let delivery = timeout(Duration::from_secs(5), async {
        loop {
            let frame = beta_rx.recv().await.ok_or("stream ended")?;
            if let Some(Out::Delivery(d)) = frame.body {
                return Ok::<_, BoxError>(d);
            }
        }
    })
    .await??;
    assert_eq!(delivery.json, br#"{"ready":true}"#);
    println!(
        "PASS: Rust native Unix tonic probe; two handshakes, registration/readiness, correlated write/read, publish ACK queued=1, subscriber Delivery"
    );
    Ok(())
}

#[cfg(not(unix))]
fn main() {
    eprintln!("transition-unix-rust-probe requires Unix");
}
