//! Explicit local development entry point for the transition protocol.

use std::{
    ffi::OsString,
    io::{self, BufRead, Read, Write},
    sync::Arc,
    time::Duration,
};

use serde_json::json;
use yami_router::{
    transition_service::TransitionRouter, transition_supervision::Supervisor,
    transition_transfer::TransferLimits, BootstrapConfig, Journal,
};

use crate::{listener, platform};

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    platform::prepare()?;
    let mut line = String::new();
    io::stdin().lock().take(256 * 1024).read_line(&mut line)?;
    if !line.ends_with('\n') {
        return Err("bootstrap must be a newline-terminated JSON message up to 256 KiB".into());
    }
    let config = BootstrapConfig::from_json(&line)?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(serve(config))
}

async fn serve(config: BootstrapConfig) -> Result<(), Box<dyn std::error::Error>> {
    let shutdown_requested = platform::shutdown_requested()?;
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let shutdown_tx = stop_tx.clone();
    tokio::spawn(async move {
        shutdown_requested.await;
        let _ = shutdown_tx.send(true);
    });
    let journal = Journal::open(&config.journal_path)?;
    let modules = config
        .modules
        .iter()
        .map(|(id, module)| (id.clone(), module.credential.as_bytes().to_vec()));
    let router = TransitionRouter::try_development_at_with_modules(
        &config.session_db_path,
        config.controller.id.clone(),
        config.controller.credential().as_bytes().to_vec(),
        modules,
        TransferLimits {
        max_queued: config.resources.max_queued_commands as usize,
        max_active: config.resources.max_active_reads as usize,
        max_staged_bytes: config.resources.max_active_bytes as usize,
        max_frame_bytes: config.resources.max_frame_bytes as usize,
        max_retries: config.resources.max_retries,
            progress_timeout_ms: config.resources.progress_timeout_ms,
        },
    )?;

    #[cfg(unix)]
    let (incoming, _socket) = listener::bind(
        config
            .listener
            .socket
            .as_deref()
            .ok_or("Unix listener is required")?,
    )?;
    #[cfg(unix)]
    let endpoint = config
        .listener
        .socket
        .as_ref()
        .unwrap()
        .display()
        .to_string();
    #[cfg(windows)]
    let (incoming, address) = listener::bind().await?;
    #[cfg(windows)]
    let endpoint = address.to_string();
    #[cfg(unix)]
    let module_endpoint = format!("unix://{endpoint}");
    #[cfg(windows)]
    let module_endpoint = endpoint.clone();

    journal.record("ok", "router.transition.start", json!({}));
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "ready {endpoint}")?;
    stdout.flush()?;
    let supervisor = Arc::new(Supervisor::new()?);
    let mut module_tasks = tokio::task::JoinSet::new();
    for (id, module) in config.modules {
        module_tasks.spawn(supervise_module(
            id,
            module,
            module_endpoint.clone(),
            supervisor.clone(),
            journal.clone(),
            stop_rx.clone(),
        ));
    }

    let server = tonic::transport::Server::builder()
        .add_service(router.service())
        .serve_with_incoming(incoming);
    tokio::pin!(server);
    let mut router_stop = stop_rx.clone();
    let server_result: Result<(), tonic::transport::Error> = tokio::select! {
        biased;
        _ = router_stop.changed() => Ok(()),
        result = &mut server => result,
    };
    let _ = stop_tx.send(true);
    while let Some(result) = module_tasks.join_next().await {
        if let Err(error) = result {
            journal.record(
                "error",
                "module.supervisor",
                json!({"detail": error.to_string()}),
            );
        }
    }
    journal.record("ok", "router.transition.stop", json!({}));
    server_result?;
    Ok(())
}

async fn supervise_module(
    id: String,
    module: yami_router::ModuleConfig,
    endpoint: String,
    supervisor: Arc<Supervisor>,
    journal: Journal,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let executable = module.command[0].clone();
    let command_args = module.command[1..].to_vec();
    let credential = module.credential.into_bytes();
    for attempt in 0..=module.retry_limit {
        if *stop.borrow() {
            return;
        }
        let args: Vec<OsString> = command_args.iter().map(OsString::from).collect();
        #[cfg(unix)]
        let endpoint_key = "YAMI_SOCKET";
        #[cfg(windows)]
        let endpoint_key = "YAMI_ADDRESS";
        let env = [
            (OsString::from("YAMI_PARTICIPANT"), OsString::from(&id)),
            (OsString::from(endpoint_key), OsString::from(&endpoint)),
            (
                OsString::from("YAMI_TOKEN"),
                OsString::from(String::from_utf8_lossy(&credential).as_ref()),
            ),
        ];
        let mut child = match supervisor
            .spawn_with_env(executable.clone(), args, env, &credential)
            .await
        {
            Ok(child) => {
                journal.record(
                    "ok",
                    "module.start",
                    json!({"id": id, "attempt": attempt, "pid": child.id()}),
                );
                child
            }
            Err(error) => {
                journal.record(
                    "error",
                    "module.spawn",
                    json!({"id": id, "attempt": attempt, "os_error": error.raw_os_error()}),
                );
                if attempt == module.retry_limit {
                    journal.record(
                        "error",
                        "module.restart_exhausted",
                        json!({"id": id, "restarts": attempt}),
                    );
                    return;
                }
                if wait_before_retry(&mut stop, attempt).await {
                    return;
                }
                continue;
            }
        };
        let failed = tokio::select! {
            biased;
            _ = stop.changed() => {
                let _ = child.dispose().await;
                journal.record("ok", "module.stop", json!({"id": id}));
                return;
            }
            status = child.wait() => {
                let failed = status.as_ref().map_or(true, |status| !status.success());
                journal.record(if failed { "error" } else { "ok" }, "module.exit", json!({"id": id, "attempt": attempt, "code": status.ok().and_then(|s| s.code())}));
                failed
            }
        };
        if !failed || *stop.borrow() {
            return;
        }
        if attempt == module.retry_limit {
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
        if wait_before_retry(&mut stop, attempt).await {
            return;
        }
    }
}

async fn wait_before_retry(stop: &mut tokio::sync::watch::Receiver<bool>, attempt: u32) -> bool {
    let delay = Duration::from_millis(100u64.saturating_mul(1u64 << attempt.min(4)));
    tokio::select! {
        _ = stop.changed() => true,
        _ = tokio::time::sleep(delay) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn managed_process_restarts_until_exhaustion_and_records_each_attempt() {
        let path = std::env::temp_dir().join(format!(
            "yami-transition-supervisor-{}.jsonl",
            std::process::id()
        ));
        let _ = fs::remove_file(&path);
        let journal = Journal::open(&path).unwrap();
        let supervisor = Arc::new(Supervisor::new().unwrap());
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let _ = stop_tx;
        #[cfg(windows)]
        let command = vec!["cmd".into(), "/C".into(), "exit 7".into()];
        #[cfg(not(windows))]
        let command = vec!["sh".into(), "-c".into(), "exit 7".into()];
        supervise_module(
            "failing-worker".into(),
            yami_router::ModuleConfig {
                command,
                credential: "abcdefghijklmnopqrstuvwxyz012345".into(),
                retry_limit: 2,
                access: yami_router::NextAccess::default(),
            },
            "unused-endpoint".into(),
            supervisor,
            journal,
            stop_rx,
        )
        .await;
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text.matches("\"action\":\"module.start\"").count(), 3);
        assert_eq!(text.matches("\"action\":\"module.restart\"").count(), 2);
        assert_eq!(
            text.matches("\"action\":\"module.restart_exhausted\"")
                .count(),
            1
        );
        let _ = fs::remove_file(path);
    }
}
