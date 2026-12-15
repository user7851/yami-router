use std::{
    collections::BTreeMap,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
    process::Stdio,
    time::Duration,
};

use serde::Deserialize;
use serde_json::json;
use tokio::{process::Command, sync::watch, task::JoinSet};
use yami_router::{Journal, NextAccess, NextRouter};

use crate::{listener, platform};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bootstrap {
    #[cfg(target_os = "linux")]
    socket: PathBuf,
    journal: PathBuf,
    owner: String,
    token: String,
    #[serde(default = "default_result_part_bytes")]
    result_part_bytes: usize,
    #[serde(default)]
    modules: BTreeMap<String, Module>,
}

fn default_result_part_bytes() -> usize {
    NextRouter::DEFAULT_RESULT_PART_BYTES
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Module {
    command: Vec<String>,
    #[serde(default)]
    restart_limit: u32,
    #[serde(default)]
    access: NextAccess,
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
    let access = config
        .modules
        .iter()
        .map(|(id, module)| (id.clone(), module.access.clone()))
        .collect();
    let router = NextRouter::bootstrap_with_result_part_bytes(
        config.owner,
        config.token,
        access,
        config.result_part_bytes,
    )?;
    let journal = Journal::open(&config.journal)?;
    #[cfg(target_os = "linux")]
    let (incoming, _socket) = listener::bind(&config.socket)?;
    #[cfg(target_os = "linux")]
    let endpoint = config.socket.as_os_str().to_owned();
    #[cfg(windows)]
    let (endpoint, incoming) = {
        let (incoming, address) = listener::bind().await?;
        (std::ffi::OsString::from(address.to_string()), incoming)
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
            id,
            module,
            endpoint.clone(),
            router.clone(),
            journal.clone(),
            shutdown.clone(),
        ));
    }
    let mut server = Box::pin(
        tonic::transport::Server::builder()
            .add_service(router.clone().service())
            .serve_with_incoming(incoming),
    );
    let result = tokio::select! {
        biased;
        _ = &mut shutdown_requested => Ok(()),
        result = &mut server => result,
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

async fn supervise(
    id: String,
    module: Module,
    endpoint: std::ffi::OsString,
    router: NextRouter,
    journal: Journal,
    mut stop: watch::Receiver<bool>,
) {
    for attempt in 0..=module.restart_limit {
        if *stop.borrow() {
            return;
        }
        let credential = match token() {
            Ok(credential) => credential,
            Err(_) => {
                journal.record("error", "module.credentials", json!({"id": id}));
                return;
            }
        };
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
                        router.revoke_module(&id);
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
    }
}
