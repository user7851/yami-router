#![forbid(unsafe_code)]

#[cfg(not(target_os = "linux"))]
compile_error!("router-process is supported only on Linux");

use std::{
    ffi::OsString,
    fmt,
    os::unix::fs::{DirBuilderExt, FileTypeExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    task::{Context, Poll},
    time::Duration,
};
use tokio::process::{Child, Command};

const SOCKET_ENV: &str = "ROUTER_MODULE_SOCKET";
const STARTUP_FAILURE_GRACE: Duration = Duration::from_millis(100);
const FORCED_EXIT_TIMEOUT: Duration = Duration::from_secs(2);
static NEXT_INSTANCE: AtomicU64 = AtomicU64::new(1);
static START_TIMESTAMP: std::sync::OnceLock<u128> = std::sync::OnceLock::new();

fn start_timestamp() -> u128 {
    *START_TIMESTAMP.get_or_init(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModuleCommand {
    pub executable: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LauncherLimits {
    pub handshake_timeout: Duration,
    pub shutdown_grace: Duration,
}

impl Default for LauncherLimits {
    fn default() -> Self {
        Self {
            handshake_timeout: Duration::from_secs(15),
            shutdown_grace: Duration::from_secs(30),
        }
    }
}

#[derive(Debug)]
pub enum LauncherError {
    InvalidInput,
    ReservedSocketEnvironment,
    Transport,
    Io(std::io::Error),
    NotReady,
    Timeout,
    ShutdownTimeout,
    ProcessGroupOwnershipLost,
    ChildExited(Option<i32>),
}

impl fmt::Display for LauncherError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput => f.write_str("module launcher input is invalid"),
            Self::ReservedSocketEnvironment => {
                f.write_str("module launcher environment overrides a reserved key")
            }
            Self::Transport => f.write_str("UDS gRPC connection failed"),
            Self::Io(_) => f.write_str("module launcher I/O failed"),
            Self::NotReady => f.write_str("module exited before becoming ready"),
            Self::Timeout => f.write_str("module startup timed out"),
            Self::ShutdownTimeout => f.write_str("module process group did not exit after SIGKILL"),
            Self::ProcessGroupOwnershipLost => {
                f.write_str("module process group exit could not be verified after leader reap")
            }
            Self::ChildExited(code) => write!(f, "module process exited ({code:?})"),
        }
    }
}

impl std::error::Error for LauncherError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for LauncherError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

/// Private directory and socket path whose ownership is scoped to one launcher instance.
pub struct PrivateEndpoint {
    directory: PathBuf,
    socket_path: PathBuf,
}

impl PrivateEndpoint {
    pub fn create(runtime_root: &Path) -> Result<Self, LauncherError> {
        let start = start_timestamp();
        let root = runtime_root.canonicalize()?;
        for _ in 0..32 {
            let nonce = NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed);
            let directory = root.join(format!(
                "router-module-{}-{start:x}-{nonce:x}",
                std::process::id()
            ));
            let mut builder = std::fs::DirBuilder::new();
            builder.mode(0o700);
            match builder.create(&directory) {
                Ok(()) => {
                    let socket_path = directory.join("module.sock");
                    if socket_path.as_os_str().as_encoded_bytes().len() >= 108 {
                        let _ = std::fs::remove_dir(&directory);
                        return Err(LauncherError::InvalidInput);
                    }
                    return Ok(Self {
                        directory,
                        socket_path,
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Err(LauncherError::InvalidInput)
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Remove this private tree after a Router-owned child has stopped, even
    /// if the child left a malformed endpoint or other artifacts behind.
    pub fn cleanup_owned_directory(self) -> Result<(), LauncherError> {
        match std::fs::remove_dir_all(&self.directory) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn launch(&self, command: &ModuleCommand) -> Result<RunningModule, LauncherError> {
        if command
            .env
            .iter()
            .any(|(key, _)| key == std::ffi::OsStr::new(SOCKET_ENV))
        {
            return Err(LauncherError::ReservedSocketEnvironment);
        }
        let mut process = Command::new(&command.executable);
        process
            .args(&command.args)
            .env_clear()
            .envs(command.env.iter().cloned())
            .env(SOCKET_ENV, &self.socket_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .process_group(0);
        let child = process.spawn()?;
        let process_group = child.id().ok_or(LauncherError::NotReady)? as i32;
        Ok(RunningModule {
            child: Some(child),
            process_group,
            wait_failed: false,
        })
    }
}

impl Drop for PrivateEndpoint {
    fn drop(&mut self) {
        if std::fs::symlink_metadata(&self.socket_path)
            .is_ok_and(|metadata| metadata.file_type().is_socket())
        {
            let _ = std::fs::remove_file(&self.socket_path);
        }
        let _ = std::fs::remove_dir(&self.directory);
    }
}

/// Owns the launched child and its Linux process group. The host must not
/// reap this child through another waiter (including a process-wide SIGCHLD
/// handler that reaps arbitrary children).
pub struct RunningModule {
    child: Option<Child>,
    process_group: i32,
    wait_failed: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShutdownOutcome {
    /// The leader was reaped and the group disappeared without escalation.
    Graceful,
    /// The grace expired and exit was verified after sending SIGKILL.
    Escalated,
}

struct StartupGuard<'a> {
    module: &'a mut RunningModule,
    armed: bool,
}

impl Drop for StartupGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.module.kill_owned_group();
        }
    }
}

impl RunningModule {
    /// Observe early exit while the caller drives its own startup protocol.
    pub async fn wait_for_exit(&mut self) -> LauncherError {
        match self.wait_for_leader().await {
            Ok(status) => LauncherError::ChildExited(status.code()),
            Err(error) => error,
        }
    }

    pub async fn wait_ready<T>(
        &mut self,
        handshake: impl std::future::Future<Output = Result<T, LauncherError>>,
        timeout: Duration,
    ) -> Result<T, LauncherError> {
        if self.child.is_none() {
            return Err(LauncherError::NotReady);
        }
        let mut cancellation_guard = StartupGuard {
            module: self,
            armed: true,
        };
        let result = {
            tokio::pin!(handshake);
            tokio::time::timeout(timeout, async {
                tokio::select! {
                    result = &mut handshake => result,
                    error = cancellation_guard.module.wait_for_exit() => Err(error),
                }
            })
            .await
            .unwrap_or(Err(LauncherError::Timeout))
        };
        // Keep the startup error. If rollback itself fails, the armed guard
        // may send SIGKILL only if the module still owns the group identity.
        if result.is_err()
            && cancellation_guard
                .module
                .stop(STARTUP_FAILURE_GRACE)
                .await
                .is_err()
        {
            return result;
        }
        cancellation_guard.armed = false;
        result
    }

    pub fn process_id(&self) -> Option<u32> {
        self.child.as_ref().and_then(Child::id)
    }

    pub async fn shutdown(self, grace: Duration) -> Result<(), LauncherError> {
        self.shutdown_with_outcome(grace).await.map(|_| ())
    }

    /// Send SIGTERM to the owned Linux process group, then escalate after
    /// `grace`. Both reaping the leader and observing the group disappear are
    /// covered by the post-SIGKILL deadline. Descendants that leave the group
    /// are outside this ownership boundary. If the leader has already been
    /// reaped when escalation is needed, return an ownership error instead
    /// of signaling a potentially reused group ID.
    pub async fn shutdown_with_outcome(
        mut self,
        grace: Duration,
    ) -> Result<ShutdownOutcome, LauncherError> {
        self.stop(grace).await
    }

    async fn stop(&mut self, grace: Duration) -> Result<ShutdownOutcome, LauncherError> {
        if self.child.is_none() {
            return Ok(ShutdownOutcome::Graceful);
        }
        let group = self.process_group;
        if self.owns_group_id() {
            signal_owned_group(group, nix::sys::signal::Signal::SIGTERM)?;
        }
        let outcome = match tokio::time::timeout(grace, self.wait_for_owned_exit()).await {
            Ok(result) => {
                result?;
                ShutdownOutcome::Graceful
            }
            Err(_) => {
                if !self.owns_group_id() {
                    return Err(LauncherError::ProcessGroupOwnershipLost);
                }
                signal_owned_group(group, nix::sys::signal::Signal::SIGKILL)?;
                tokio::time::timeout(FORCED_EXIT_TIMEOUT, self.wait_for_owned_exit())
                    .await
                    .map_err(|_| LauncherError::ShutdownTimeout)??;
                ShutdownOutcome::Escalated
            }
        };
        // Disarm Drop only once exit is verified.
        self.child = None;
        Ok(outcome)
    }

    async fn wait_for_leader(&mut self) -> Result<std::process::ExitStatus, LauncherError> {
        let child = self.child.as_mut().ok_or(LauncherError::NotReady)?;
        let result = child.wait().await;
        // In particular ECHILD can mean another waiter already reaped the
        // leader, although Tokio still has a cached numeric ID.
        self.wait_failed |= result.is_err();
        result.map_err(Into::into)
    }

    async fn wait_for_owned_exit(&mut self) -> Result<(), LauncherError> {
        self.wait_for_leader().await?;
        wait_for_process_group_exit(self.process_group).await?;
        Ok(())
    }

    fn owns_group_id(&self) -> bool {
        // This launcher must be the exclusive waiter for its child. With
        // that contract, even an exited but unreaped leader pins its ID.
        !self.wait_failed && self.process_id().is_some()
    }

    fn kill_owned_group(&self) {
        if self.owns_group_id() {
            let _ = signal_owned_group(self.process_group, nix::sys::signal::Signal::SIGKILL);
        }
    }
}

fn signal_owned_group(group: i32, signal: nix::sys::signal::Signal) -> std::io::Result<()> {
    match signal_process_group(group, signal) {
        Ok(()) | Err(nix::errno::Errno::ESRCH) => Ok(()),
        Err(error) => Err(std::io::Error::from_raw_os_error(error as i32)),
    }
}

async fn wait_for_process_group_exit(process_group: i32) -> std::io::Result<()> {
    loop {
        match nix::sys::signal::kill(nix::unistd::Pid::from_raw(-process_group), None) {
            Err(nix::errno::Errno::ESRCH) => return Ok(()),
            Ok(()) | Err(nix::errno::Errno::EPERM) => {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Err(error) => return Err(std::io::Error::from_raw_os_error(error as i32)),
        }
    }
}

fn signal_process_group(
    process_group: i32,
    signal: nix::sys::signal::Signal,
) -> Result<(), nix::errno::Errno> {
    nix::sys::signal::kill(nix::unistd::Pid::from_raw(-process_group), signal)
}

impl Drop for RunningModule {
    fn drop(&mut self) {
        self.kill_owned_group();
    }
}

#[derive(Clone)]
struct UnixConnector {
    socket_path: PathBuf,
}

impl tower::Service<http::Uri> for UnixConnector {
    type Response = hyper_util::rt::TokioIo<tokio::net::UnixStream>;
    type Error = std::io::Error;
    type Future = std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<Self::Response, Self::Error>> + Send>,
    >;

    fn poll_ready(&mut self, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, _uri: http::Uri) -> Self::Future {
        let path = self.socket_path.clone();
        Box::pin(async move {
            tokio::net::UnixStream::connect(path)
                .await
                .map(hyper_util::rt::TokioIo::new)
        })
    }
}

pub async fn connect_uds(
    socket_path: impl Into<PathBuf>,
) -> Result<
    router_protocol::v1::module_link_client::ModuleLinkClient<tonic::transport::Channel>,
    LauncherError,
> {
    let channel = connect_uds_channel(socket_path).await?;
    Ok(router_protocol::v1::module_link_client::ModuleLinkClient::new(channel))
}

pub async fn connect_uds_channel(
    socket_path: impl Into<PathBuf>,
) -> Result<tonic::transport::Channel, LauncherError> {
    let socket_path = socket_path.into();
    let endpoint = tonic::transport::Endpoint::try_from("http://[::]:50051")
        .map_err(|_| LauncherError::Transport)?;
    endpoint
        .connect_with_connector(UnixConnector { socket_path })
        .await
        .map_err(|_| LauncherError::Transport)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn uds_channel_connects_without_performing_handshake() {
        let root =
            std::env::temp_dir().join(format!("router-process-channel-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let endpoint = PrivateEndpoint::create(&root).unwrap();
        let listener = tokio::net::UnixListener::bind(endpoint.socket_path()).unwrap();
        let accepted = tokio::spawn(async move { listener.accept().await.unwrap() });

        let channel = connect_uds_channel(endpoint.socket_path()).await.unwrap();
        let (_stream, _) = tokio::time::timeout(Duration::from_secs(2), accepted)
            .await
            .unwrap()
            .unwrap();

        drop(channel);
        drop(endpoint);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn directory_collision_retries_without_removing_existing_directory() {
        let root =
            std::env::temp_dir().join(format!("router-process-collision-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let nonce = NEXT_INSTANCE.fetch_add(1, Ordering::Relaxed);
        let collision = root.join(format!(
            "router-module-{}-{:x}-{nonce:x}",
            std::process::id(),
            start_timestamp()
        ));
        std::fs::create_dir(&collision).unwrap();
        std::fs::write(collision.join("keep"), b"not ours").unwrap();

        let endpoint = PrivateEndpoint::create(&root).unwrap();
        assert_ne!(endpoint.directory(), collision);
        drop(endpoint);
        assert_eq!(std::fs::read(collision.join("keep")).unwrap(), b"not ours");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn private_endpoint_is_restrictive_and_cleans_up_only_owned_path() {
        let root = std::env::temp_dir().join(format!("router-process-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let endpoint = PrivateEndpoint::create(&root).unwrap();
        let mode = std::fs::metadata(endpoint.directory())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
        assert!(endpoint.socket_path().starts_with(endpoint.directory()));
        drop(endpoint);
        assert!(!root.join("unused.sock").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn reserved_socket_environment_is_rejected() {
        let root =
            std::env::temp_dir().join(format!("router-process-env-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let endpoint = PrivateEndpoint::create(&root).unwrap();
        let command = ModuleCommand {
            executable: PathBuf::from("unused"),
            args: Vec::new(),
            env: vec![(SOCKET_ENV.into(), "other.sock".into())],
        };
        assert!(matches!(
            endpoint.launch(&command).await,
            Err(LauncherError::ReservedSocketEnvironment)
        ));
        drop(endpoint);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn failed_child_launch_returns_io_error_without_removing_endpoint() {
        let root = std::env::temp_dir().join(format!(
            "router-process-spawn-failure-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let endpoint = PrivateEndpoint::create(&root).unwrap();
        let directory = endpoint.directory().to_path_buf();
        let command = ModuleCommand {
            executable: directory.join("missing-executable"),
            args: Vec::new(),
            env: Vec::new(),
        };
        assert!(matches!(
            endpoint.launch(&command).await,
            Err(LauncherError::Io(_))
        ));
        assert!(directory.is_dir());
        drop(endpoint);
        assert!(!directory.exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn early_child_exit_is_reported_and_reaped() {
        let root =
            std::env::temp_dir().join(format!("router-process-exit-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let endpoint = PrivateEndpoint::create(&root).unwrap();
        let command = ModuleCommand {
            executable: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), "exit 7".into()],
            env: Vec::new(),
        };
        let mut child = endpoint.launch(&command).await.unwrap();
        assert!(matches!(
            child
                .wait_ready(
                    std::future::pending::<Result<(), LauncherError>>(),
                    Duration::from_secs(2)
                )
                .await,
            Err(LauncherError::ChildExited(Some(7)))
        ));
        assert_eq!(child.process_id(), None);
        assert_eq!(
            child.shutdown_with_outcome(Duration::ZERO).await.unwrap(),
            ShutdownOutcome::Graceful
        );
        drop(endpoint);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn shell_env() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
        // These fixtures use `sleep`, whose location is platform-dependent.
        std::env::var_os("PATH")
            .map(|path| vec![("PATH".into(), path)])
            .unwrap_or_default()
    }

    async fn wait_for_marker(path: &Path) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while !path.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("fixture did not reach its barrier");
    }

    #[tokio::test]
    async fn readiness_timeout_terminates_child() {
        let root = std::env::temp_dir().join(format!(
            "router-process-timeout-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let endpoint = PrivateEndpoint::create(&root).unwrap();
        let command = ModuleCommand {
            executable: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), "exec sleep 30".into()],
            env: shell_env(),
        };
        let mut child = endpoint.launch(&command).await.unwrap();
        assert!(matches!(
            child
                .wait_ready(
                    std::future::pending::<Result<(), LauncherError>>(),
                    Duration::from_millis(50)
                )
                .await,
            Err(LauncherError::Timeout)
        ));
        assert_eq!(child.process_id(), None);
        drop(endpoint);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn cancelling_readiness_wait_kills_owned_process_group() {
        let root =
            std::env::temp_dir().join(format!("router-process-cancel-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let endpoint = PrivateEndpoint::create(&root).unwrap();
        let command = ModuleCommand {
            executable: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), "exec sleep 30".into()],
            env: shell_env(),
        };
        let mut child = endpoint.launch(&command).await.unwrap();
        let group = child.process_group;
        let (entered, wait_entered) = tokio::sync::oneshot::channel();
        // Drop only the startup future, leaving the owner alive so its Drop
        // cannot mask a missing cancellation signal from the startup guard.
        tokio::select! {
            biased;
            result = child.wait_ready(
                    async {
                        entered.send(()).unwrap();
                        std::future::pending::<Result<(), LauncherError>>().await
                    },
                    Duration::from_secs(30),
                ) => panic!("startup completed before cancellation: {result:?}"),
            barrier = wait_entered => barrier.unwrap(),
        }
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(2), child.wait_for_exit()).await,
            Ok(LauncherError::ChildExited(None))
        ));
        tokio::time::timeout(Duration::from_secs(2), wait_for_process_group_exit(group))
            .await
            .unwrap()
            .unwrap();
        child.shutdown(Duration::ZERO).await.unwrap();
        drop(endpoint);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn shutdown_drains_group_when_leader_and_descendant_handle_sigterm() {
        let root = std::env::temp_dir().join(format!(
            "router-process-graceful-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let endpoint = PrivateEndpoint::create(&root).unwrap();
        let ready = endpoint.directory().join("leader-ready");
        let descendant_ready = endpoint.directory().join("descendant-ready");
        let descendant_stopped = endpoint.directory().join("descendant-stopped");
        let leader_stopped = endpoint.directory().join("leader-stopped");
        let command = ModuleCommand {
            executable: PathBuf::from("/bin/sh"),
            args: vec![
                "-c".into(),
                r#"
                    (trap ': > "$3"; exit 0' TERM; : > "$2"; while :; do :; done) &
                    descendant=$!
                    trap 'wait "$descendant"; : > "$4"; exit 0' TERM
                    : > "$1"
                    wait "$descendant"
                    while :; do :; done
                "#
                .into(),
                "fixture".into(),
                ready.clone().into_os_string(),
                descendant_ready.clone().into_os_string(),
                descendant_stopped.clone().into_os_string(),
                leader_stopped.clone().into_os_string(),
            ],
            env: Vec::new(),
        };
        let child = endpoint.launch(&command).await.unwrap();
        let group = child.process_group;
        wait_for_marker(&ready).await;
        wait_for_marker(&descendant_ready).await;
        assert_eq!(
            child
                .shutdown_with_outcome(Duration::from_secs(5))
                .await
                .unwrap(),
            ShutdownOutcome::Graceful
        );
        assert!(leader_stopped.exists());
        assert!(descendant_stopped.exists());
        assert_group_gone(group);
        endpoint.cleanup_owned_directory().unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[tokio::test]
    async fn dropping_owner_kills_process_group() {
        let root =
            std::env::temp_dir().join(format!("router-process-drop-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let endpoint = PrivateEndpoint::create(&root).unwrap();
        let command = ModuleCommand {
            executable: PathBuf::from("/bin/sh"),
            args: vec!["-c".into(), "exec sleep 30".into()],
            env: shell_env(),
        };
        let child = endpoint.launch(&command).await.unwrap();
        let group = child.process_group;
        drop(child);
        tokio::time::timeout(Duration::from_secs(2), wait_for_process_group_exit(group))
            .await
            .unwrap()
            .unwrap();
        drop(endpoint);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn shutdown_escalates_after_sigterm_is_ignored() {
        let root = std::env::temp_dir().join(format!(
            "router-process-shutdown-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let endpoint = PrivateEndpoint::create(&root).unwrap();
        let ready = endpoint.directory().join("ready");
        let command = ModuleCommand {
            executable: PathBuf::from("/bin/sh"),
            args: vec![
                "-c".into(),
                "trap '' TERM; : > \"$1\"; exec sleep 30".into(),
                "fixture".into(),
                ready.clone().into_os_string(),
            ],
            env: shell_env(),
        };
        let child = endpoint.launch(&command).await.unwrap();
        let group = child.process_group;
        wait_for_marker(&ready).await;
        assert_eq!(
            child
                .shutdown_with_outcome(Duration::from_millis(50))
                .await
                .unwrap(),
            ShutdownOutcome::Escalated
        );
        assert_group_gone(group);
        endpoint.cleanup_owned_directory().unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    fn assert_group_gone(group: i32) {
        assert_eq!(
            nix::sys::signal::kill(nix::unistd::Pid::from_raw(-group), None),
            Err(nix::errno::Errno::ESRCH)
        );
    }

    #[tokio::test]
    async fn shutdown_does_not_escalate_after_reaping_the_leader() {
        let root = std::env::temp_dir().join(format!(
            "router-process-ownership-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let endpoint = PrivateEndpoint::create(&root).unwrap();
        let mut leader = endpoint
            .launch(&ModuleCommand {
                executable: PathBuf::from("/bin/sh"),
                args: vec!["-c".into(), "exec sleep 30".into()],
                env: shell_env(),
            })
            .await
            .unwrap();
        let group = leader.process_group;
        let ready = endpoint.directory().join("member-ready");
        let alive = endpoint.directory().join("member-alive");
        // The test is the member's direct parent so it can always reap it,
        // independently of the machine's orphan reaper.
        let mut member = Command::new("/bin/sh")
            .args([
                "-c",
                "trap 'exit 9' TERM; trap ': > \"$2\"; exit 0' USR1; : > \"$1\"; while :; do :; done",
                "fixture",
            ])
            .arg(&ready)
            .arg(&alive)
            .process_group(group)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        wait_for_marker(&ready).await;

        // Reap explicitly before shutdown, so loss of signal authority is a
        // barrier rather than a race between leader exit and the grace timer.
        nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(group),
            nix::sys::signal::Signal::SIGTERM,
        )
        .unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(5), leader.wait_for_exit()).await,
            Ok(LauncherError::ChildExited(None))
        ));
        let result = tokio::time::timeout(
            Duration::from_secs(5),
            leader.shutdown_with_outcome(Duration::from_millis(50)),
        )
        .await;
        assert!(matches!(
            result,
            Ok(Err(LauncherError::ProcessGroupOwnershipLost))
        ));
        // Wait for a response from the member's own signal handler rather
        // than relying on try_wait immediately after shutdown's Drop.
        let pid = nix::unistd::Pid::from_raw(member.id().unwrap() as i32);
        nix::sys::signal::kill(pid, nix::sys::signal::Signal::SIGUSR1).unwrap();
        wait_for_marker(&alive).await;
        assert!(member.wait().await.unwrap().success());
        assert_group_gone(group);
        endpoint.cleanup_owned_directory().unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn endpoint_drop_preserves_regular_file_at_socket_path() {
        let root =
            std::env::temp_dir().join(format!("router-process-file-test-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let endpoint = PrivateEndpoint::create(&root).unwrap();
        let socket_path = endpoint.socket_path().to_path_buf();
        std::fs::write(&socket_path, b"owned by someone else").unwrap();
        drop(endpoint);
        assert_eq!(
            std::fs::read(&socket_path).unwrap(),
            b"owned by someone else"
        );
        std::fs::remove_file(socket_path).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_instances_get_distinct_directories() {
        let root = std::env::temp_dir().join(format!(
            "router-process-instance-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let first = PrivateEndpoint::create(&root).unwrap();
        let second = PrivateEndpoint::create(&root).unwrap();
        assert_ne!(first.directory(), second.directory());
        drop((first, second));
        std::fs::remove_dir_all(root).unwrap();
    }
}
