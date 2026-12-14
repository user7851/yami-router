//! Run the router and loopback peers in a disposable OS process. The parent
//! observes the ACK barrier through stdout before killing that exact child.

use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
};

use super::*;

const MODE: &str = "YAMI_TEST_SOURCE_ROUTING_CRASH_MODE";
const ACKED: &str = "source-routing-fixture: pending event acknowledged";
const RESTARTED: &str = "source-routing-fixture: fresh event processed";
const PROCESS_WAIT: Duration = Duration::from_secs(20);

struct FixtureProcess {
    child: Child,
    lines: mpsc::Receiver<String>,
}

impl FixtureProcess {
    fn start(mode: &str) -> Self {
        let module = module_path!().split_once("::").unwrap().1;
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--nocapture",
                "--exact",
                &format!("{module}::fixture_process"),
            ])
            .env(MODE, mode)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Self { child, lines }
    }

    fn await_marker(&self, marker: &str) {
        let deadline = std::time::Instant::now() + PROCESS_WAIT;
        let mut output = Vec::new();
        loop {
            match self
                .lines
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            {
                Ok(line) if line.contains(marker) => return,
                Ok(line) => output.push(line),
                Err(error) => panic!("fixture did not reach {marker:?}: {error}: {output:?}"),
            }
        }
    }

    fn await_success(&mut self) {
        let deadline = std::time::Instant::now() + PROCESS_WAIT;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "restarted fixture exited with {status}");
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "restarted fixture did not exit"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for FixtureProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn kill_after_ack_loses_pending_event_without_replay() {
    let mut initial = FixtureProcess::start("hold-after-ack");
    initial.await_marker(ACKED);
    initial.child.kill().unwrap();
    assert!(!initial.child.wait().unwrap().success());

    let mut restarted = FixtureProcess::start("restart");
    restarted.await_marker(RESTARTED);
    restarted.await_success();
}

#[tokio::test]
#[ignore = "spawned by kill_after_ack_loses_pending_event_without_replay"]
async fn fixture_process() {
    let Ok(mode) = std::env::var(MODE) else {
        return;
    };
    let snapshot = snapshot_with_independent_operation(None, "other-event");
    let (mut owner, mut reports) = owner(&snapshot);
    let (mut target, _independent) = attach_other_modules(&owner, &snapshot).await;
    let (_, mut source) = attach_source(&owner, &snapshot).await;
    owner.admit_startup(config_generation()).await.unwrap();

    match mode.as_str() {
        "hold-after-ack" => {
            source
                .source_ack(event("in-flight"), CauseUnspecified)
                .await;
            let _held = target.invocation().await;
            let mut pending = source_event("pending", br#"{"name":"pending"}"#);
            pending.source_sequence = Some(11);
            source.source_ack(pending, CauseUnspecified).await;
            // The held target prevents dispatch of the accepted pending frame.
            // Stay here until killed, without running RouteOwner::close/Drop.
            println!("{ACKED}");
            std::io::stdout().flush().unwrap();
            std::future::pending::<()>().await;
        }
        "restart" => {
            source
                .source_ack(
                    source_event("fresh", br#"{"name":"fresh"}"#),
                    CauseUnspecified,
                )
                .await;
            let invocation = target.invocation().await;
            assert_eq!(
                invocation.input.as_ref().unwrap().utf8_json,
                br#"{"name":"fresh"}"#
            );
            target.finish(invocation).await;
            assert_eq!(
                report(&mut reports, "fresh", ROUTE).await.outcome,
                OutcomeKind::Succeeded
            );
            // Keep the stream running long enough to catch any deferred replay.
            target.assert_quiet().await;
            owner.close().await;
            println!("{RESTARTED}");
            std::io::stdout().flush().unwrap();
        }
        _ => panic!("unknown fixture mode {mode:?}"),
    }
}
