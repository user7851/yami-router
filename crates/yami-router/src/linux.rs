use std::{
    collections::BTreeMap,
    io::{self, BufRead, Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use router_protocol::link::router_link_server::RouterLinkServer;
use serde::Deserialize;
use serde_json::json;
use tokio::{
    net::UnixListener,
    process::Command,
    signal::unix::{SignalKind, signal},
    sync::watch,
    task::JoinSet,
};
use tokio_stream::wrappers::UnixListenerStream;
use yami_router::{Access, Journal, MAX_FRAME, Router};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bootstrap {
    socket: PathBuf,
    journal: PathBuf,
    owner: String,
    token: String,
    #[serde(default)]
    modules: BTreeMap<String, Module>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Module {
    command: Vec<String>,
    #[serde(default)]
    restart_limit: u32,
    #[serde(default)]
    access: Access,
}

fn arm_parent(expected: libc::pid_t) -> io::Result<()> {
    if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) } == -1 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::getppid() } != expected {
        return Err(io::Error::other("expected parent already exited"));
    }
    Ok(())
}

fn token() -> io::Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let expected = std::env::args()
        .nth(1)
        .ok_or("expected parent PID required")?
        .parse()?;
    if expected <= 1 {
        return Err("invalid parent PID".into());
    }
    arm_parent(expected)?;
    let mut line = String::new();
    io::stdin().lock().take(256 * 1024).read_line(&mut line)?;
    let config: Bootstrap = serde_json::from_str(&line).map_err(|_| "invalid bootstrap JSON")?;
    if config.modules.contains_key(&config.owner)
        || config.modules.values().any(|module| {
            module.restart_limit > 3 || module.command.first().is_none_or(String::is_empty)
        })
    {
        return Err("invalid module configuration".into());
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(serve(config))?;
    Ok(())
}

async fn serve(config: Bootstrap) -> Result<(), Box<dyn std::error::Error>> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let journal = Journal::open(&config.journal)?;
    let mut tokens = BTreeMap::from([(config.owner.clone(), config.token)]);
    let mut access = BTreeMap::from([(config.owner.clone(), Access::all())]);
    for (id, module) in &config.modules {
        tokens.insert(id.clone(), token()?);
        access.insert(id.clone(), module.access.clone());
    }
    let router = Router::new(config.owner, tokens.clone(), access, journal.clone())?;
    let listener = UnixListener::bind(&config.socket)?;
    let _socket = SocketFile(&config.socket);
    std::fs::set_permissions(&config.socket, std::fs::Permissions::from_mode(0o600))?;
    journal.record("ok", "router.start", json!({}));
    {
        let mut stdout = io::stdout().lock();
        writeln!(stdout, "ready")?;
        stdout.flush()?;
    }
    let shutdown = router.subscribe_stop();
    let mut supervisors = JoinSet::new();
    for (id, module) in config.modules {
        supervisors.spawn(supervise(
            id.clone(),
            module,
            config.socket.clone(),
            tokens.remove(&id).unwrap(),
            router.clone(),
            journal.clone(),
            shutdown.clone(),
        ));
    }
    let mut server = Box::pin(
        tonic::transport::Server::builder()
            .add_service(
                RouterLinkServer::new(router.clone())
                    .max_decoding_message_size(MAX_FRAME)
                    .max_encoding_message_size(MAX_FRAME),
            )
            .serve_with_incoming(UnixListenerStream::new(listener)),
    );
    let mut deadlines = tokio::time::interval(Duration::from_millis(25));
    deadlines.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let result = loop {
        tokio::select! {
            biased;
            _ = terminate.recv() => break Ok(()),
            _ = interrupt.recv() => break Ok(()),
            result = &mut server => break result,
            _ = deadlines.tick() => router.expire_calls(),
        }
    };
    router.shutdown();
    drop(server);
    while let Some(result) = supervisors.join_next().await {
        if result.is_err() {
            journal.record("error", "module.supervisor", json!({}));
        }
    }
    journal.record(
        if result.is_ok() { "ok" } else { "error" },
        "router.stop",
        json!({}),
    );
    result?;
    Ok(())
}

struct SocketFile<'a>(&'a Path);

impl Drop for SocketFile<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0);
    }
}

async fn supervise(
    id: String,
    module: Module,
    socket: PathBuf,
    mut credential: String,
    router: Router,
    journal: Journal,
    mut stop: watch::Receiver<bool>,
) {
    let parent = std::process::id() as libc::pid_t;
    for attempt in 0..=module.restart_limit {
        if *stop.borrow() {
            return;
        }
        let mut command = Command::new(&module.command[0]);
        command
            .args(&module.command[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .process_group(0)
            .env("YAMI_SOCKET", &socket)
            .env("YAMI_PARTICIPANT", &id)
            .env("YAMI_TOKEN", &credential);
        // The closure runs between fork and exec: only use async-signal-safe calls.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == -1 {
                    return Err(io::Error::last_os_error());
                }
                if libc::getppid() != parent {
                    return Err(io::Error::from_raw_os_error(libc::ECHILD));
                }
                Ok(())
            });
        }
        let Some(launched) = router.launch_module(&id, credential, || command.spawn()) else {
            return;
        };
        let failed = match launched {
            Ok(mut child) => {
                let pid = child.id().unwrap() as libc::pid_t;
                journal.record(
                    "ok",
                    "module.start",
                    json!({"id": id, "attempt": attempt, "pid": pid}),
                );
                tokio::select! {
                    biased;
                    _ = stop.changed() => {
                        unsafe { libc::kill(-pid, libc::SIGTERM); }
                        // Give the process group a short grace period before forcing it down.
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        unsafe { libc::kill(-pid, libc::SIGKILL); }
                        let _ = child.wait().await;
                        journal.record("ok", "module.stop", json!({"id": id}));
                        false
                    }
                    status = child.wait() => {
                        let failed = status.as_ref().map_or(true, |status| !status.success());
                        journal.record(if failed { "error" } else { "ok" }, "module.exit",
                            json!({"id": id, "attempt": attempt, "code": status.ok().and_then(|s| s.code())}));
                        failed
                    }
                }
            }
            Err(error) => {
                journal.record(
                    "error",
                    "module.spawn",
                    json!({"id": id, "attempt": attempt, "os_error": error.raw_os_error()}),
                );
                true
            }
        };
        router.revoke(&id);
        if !failed || *stop.borrow() {
            return;
        }
        if attempt == module.restart_limit {
            journal.record(
                "error",
                "module.restart_exhausted",
                json!({"id": id, "restarts": attempt}),
            );
            return;
        }
        journal.record(
            "scheduled",
            "module.restart",
            json!({"id": id, "attempt": attempt + 1}),
        );
        tokio::select! {
            _ = stop.changed() => return,
            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
        }
        match token() {
            Ok(next) => credential = next,
            Err(_) => {
                journal.record("error", "module.credentials", json!({"id": id}));
                return;
            }
        }
    }
}
