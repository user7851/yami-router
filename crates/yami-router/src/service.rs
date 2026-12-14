use std::{
    collections::BTreeMap,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    process::Stdio,
    time::Duration,
};

use router_protocol::link::router_link_server::RouterLinkServer;
use serde::Deserialize;
use serde_json::json;
use tokio::{process::Command, sync::watch, task::JoinSet};
use yami_router::{Access, Journal, MAX_FRAME, Router};

use crate::platform;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bootstrap {
    #[cfg(target_os = "linux")]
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

fn token() -> io::Result<String> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    platform::prepare()?;
    let mut line = String::new();
    io::stdin().lock().take(256 * 1024).read_line(&mut line)?;
    if !line.ends_with('\n') {
        return Err("bootstrap must be a newline-terminated JSON message up to 256 KiB".into());
    }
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
    let shutdown_requested = platform::shutdown_requested()?;
    tokio::pin!(shutdown_requested);
    let journal = Journal::open(&config.journal)?;
    let mut tokens = BTreeMap::from([(config.owner.clone(), config.token)]);
    let mut access = BTreeMap::from([(config.owner.clone(), Access::all())]);
    for (id, module) in &config.modules {
        tokens.insert(id.clone(), token()?);
        access.insert(id.clone(), module.access.clone());
    }
    let router = Router::new(config.owner, tokens.clone(), access, journal.clone())?;
    #[cfg(target_os = "linux")]
    let listener = tokio::net::UnixListener::bind(&config.socket)?;
    #[cfg(target_os = "linux")]
    let _socket = SocketFile(&config.socket);
    #[cfg(target_os = "linux")]
    let (endpoint, incoming) = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&config.socket, std::fs::Permissions::from_mode(0o600))?;
        (
            config.socket.as_os_str().to_owned(),
            tokio_stream::wrappers::UnixListenerStream::new(listener),
        )
    };
    #[cfg(windows)]
    let (endpoint, incoming) = {
        let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
        (
            std::ffi::OsString::from(listener.local_addr()?.to_string()),
            tokio_stream::wrappers::TcpListenerStream::new(listener),
        )
    };
    journal.record("ok", "router.start", json!({}));
    {
        let mut stdout = io::stdout().lock();
        #[cfg(target_os = "linux")]
        writeln!(stdout, "ready")?;
        #[cfg(windows)]
        writeln!(stdout, "ready {}", endpoint.to_string_lossy())?;
        stdout.flush()?;
    }
    let shutdown = router.subscribe_stop();
    let mut supervisors = JoinSet::new();
    for (id, module) in config.modules {
        supervisors.spawn(supervise(
            id.clone(),
            module,
            endpoint.clone(),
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
            .serve_with_incoming(incoming),
    );
    let mut deadlines = tokio::time::interval(Duration::from_millis(25));
    deadlines.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let result = loop {
        tokio::select! {
            biased;
            _ = &mut shutdown_requested => break Ok(()),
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

#[cfg(target_os = "linux")]
struct SocketFile<'a>(&'a std::path::Path);

#[cfg(target_os = "linux")]
impl Drop for SocketFile<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0);
    }
}

async fn supervise(
    id: String,
    module: Module,
    endpoint: std::ffi::OsString,
    mut credential: String,
    router: Router,
    journal: Journal,
    mut stop: watch::Receiver<bool>,
) {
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
            .env("YAMI_PARTICIPANT", &id)
            .env("YAMI_TOKEN", &credential);
        platform::configure_child(&mut command, &endpoint);
        let Some(launched) = router.launch_module(&id, credential, || command.spawn()) else {
            return;
        };
        let failed = match launched {
            Ok(mut child) => {
                let pid = child.id().unwrap();
                journal.record(
                    "ok",
                    "module.start",
                    json!({"id": id, "attempt": attempt, "pid": pid}),
                );
                tokio::select! {
                    biased;
                    _ = stop.changed() => {
                        platform::stop_child(&mut child, pid).await;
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
