use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use router_connector::{ConnectTimeouts, CredentialProvider, RemoteEndpoint, SecretToken};
use router_core::{
    ConnectRuntime, ConnectRuntimeUpdate, DiagnosticSink, InvocationId, InvocationOutputMode,
    InvocationTiming, InvocationUpdate, OPERATION_ITEMS_PROFILE_ID,
    OPERATION_ITEMS_PROFILE_VERSION, ProtocolVersionRange,
};
use router_protocol::v1 as wire;
use router_transport::{
    Command, ConnectSender, ConnectSession, ConnectTransport, GrpcFailure, InvocationRequest,
    SessionEvent, TransportFailure, TransportLimits,
};
use startup_config::{
    CliOverrides, ConfigGenerationId, ModuleChange, ModuleConnection, ModuleDefinition,
    RouteChange, RouteDefinition, ServingStartup, SourceProvenance, ValidatedSnapshot,
};
use tonic::transport::Endpoint;

mod diagnostics;
mod routed;
mod transfer;

const MAX_IN_FLIGHT_INVOCATIONS: usize = 64;
// Core retains invocation deduplication records for the generation lifetime.
const MAX_SESSION_INVOCATIONS: usize = 1024;
const MAX_JSON_PAYLOAD_BYTES: usize = 1024 * 1024;
const MAX_TERMINAL_CACHE_BYTES: usize = 8 * 1024 * 1024;
const MAX_CALL_UPDATE_BYTES: u32 = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug)]
enum CallUpdateError {
    Overflow,
    UnsupportedMedia,
    InvalidJson,
    TransferFailed,
}

impl CallUpdateError {
    fn into_py_err(self, invocation_id: &str) -> PyErr {
        let message = match self {
            Self::Overflow => "call update buffer overflowed",
            Self::UnsupportedMedia => {
                "operation event requires nonempty inline media without transfer references"
            }
            Self::InvalidJson => "invalid JSON in call update",
            Self::TransferFailed => "Transfer result exchange failed",
        };
        PyRuntimeError::new_err(format!("{message}: {invocation_id}"))
    }
}

struct QueuedUpdate {
    json: String,
    transfer_id: Option<router_core::TransferId>,
    _permit: tokio::sync::OwnedSemaphorePermit,
}
const DEFAULT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const CANCELLATION_GRACE: Duration = Duration::from_secs(5);
const HOST_ROUTE: &str = "python-invoke";

#[derive(Clone)]
struct ModuleConfig {
    module_id: String,
    snapshot: ValidatedSnapshot,
    capability_id: String,
    operation_id: String,
    operation_version: String,
    enable_items: bool,
    enable_transfer_results: bool,
    diagnostics: Option<Arc<DiagnosticSink>>,
    #[cfg(target_os = "linux")]
    local_launch: Option<LocalLaunch>,
}

#[derive(Clone)]
struct RemoteTls {
    endpoint: RemoteEndpoint,
    credential: Arc<HostCredential>,
}

// Kept outside the typed configuration snapshot. The host has already resolved
// this one reference; no implicit lookup or Python callback occurs in startup.
struct HostCredential {
    reference: String,
    token: String,
}

impl CredentialProvider for HostCredential {
    type Error = ();

    async fn resolve(&self, credential_ref: &str) -> Result<SecretToken, Self::Error> {
        if credential_ref != self.reference {
            return Err(());
        }
        SecretToken::new(self.token.clone()).map_err(|_| ())
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Debug)]
struct LocalLaunch {
    runtime_root: std::path::PathBuf,
    env: BTreeMap<String, String>,
}

#[cfg(target_os = "linux")]
struct LocalProcess {
    child: router_process::RunningModule,
    endpoint: router_process::PrivateEndpoint,
}

#[cfg(target_os = "linux")]
impl LocalProcess {
    async fn shutdown(self, grace: Duration) -> Result<(), router_process::LauncherError> {
        let Self { child, endpoint } = self;
        // Only recursively remove the private tree once the launcher has
        // verified exit. On error, PrivateEndpoint still does its narrow
        // best-effort socket/empty-directory cleanup.
        child.shutdown(grace).await?;
        endpoint.cleanup_owned_directory()
    }
}

struct RouterInstanceState {
    config: ModuleConfig,
    remote: Option<RemoteTls>,
    session: Option<PythonSession>,
    active: BTreeSet<String>,
    pending_calls: BTreeSet<String>,
    session_invocations: usize,
    call_senders: BTreeMap<String, tokio::sync::mpsc::Sender<QueuedUpdate>>,
    transfer_calls: BTreeMap<String, Arc<transfer::CallTransfer>>,
    update_budget: Arc<tokio::sync::Semaphore>,
    terminal_cache: BTreeMap<String, String>,
    update_errors: BTreeMap<String, CallUpdateError>,
    terminal_cache_bytes: usize,
    dispatcher: Option<tokio::task::JoinHandle<()>>,
    dispatcher_stop: Option<tokio::sync::oneshot::Sender<()>>,
    shutdown: tokio::sync::watch::Sender<bool>,
    close_done: Option<tokio::sync::watch::Receiver<Option<Result<(), String>>>>,
    transition: Arc<tokio::sync::Mutex<()>>,
    connecting: bool,
    failed: bool,
    closed: bool,
}

struct PythonSession {
    sender: ConnectSender,
    startup: ServingStartup,
    transfer: Option<transfer::Owner>,
    session: Option<ConnectSession>,
    events: Option<router_transport::ConnectReceiver>,
    #[cfg(target_os = "linux")]
    local_process: Option<LocalProcess>,
}

impl PythonSession {
    fn request_close(&self) {
        if let Some(session) = &self.session {
            session.request_close();
        }
    }
    async fn join(mut self) -> Result<(), String> {
        let transport = match self.session.take() {
            Some(session) => join_connect(session).await,
            None => Ok(()),
        };
        #[cfg(target_os = "linux")]
        if let Some(process) = self.local_process.take() {
            process
                .shutdown(Duration::from_secs(1))
                .await
                .map_err(|error| format!("module shutdown failed: {error}"))?;
        }
        transport
    }
}

async fn join_connect(session: ConnectSession) -> Result<(), String> {
    match tokio::time::timeout(CONNECT_SHUTDOWN_TIMEOUT, session.join()).await {
        Ok(Err(router_transport::TransportError::TaskFailed)) => {
            Err("Connect task failed during shutdown".to_owned())
        }
        Err(_) => Err("Connect shutdown timed out".to_owned()),
        _ => Ok(()),
    }
}

#[pyclass]
struct RouterInstance {
    state: Arc<Mutex<RouterInstanceState>>,
}

#[pyclass]
struct CallHandle {
    invocation_id: String,
    state: Arc<Mutex<RouterInstanceState>>,
    updates: Arc<tokio::sync::Mutex<tokio::sync::mpsc::Receiver<QueuedUpdate>>>,
    transfer: Option<Arc<transfer::CallTransfer>>,
}

#[pymethods]
impl RouterInstance {
    #[staticmethod]
    #[pyo3(signature = (module_id, endpoint, capability_id, operation_id, operation_version, *, diagnostics_capacity=None, enable_items=false))]
    fn from_endpoint(
        module_id: String,
        endpoint: String,
        capability_id: String,
        operation_id: String,
        operation_version: String,
        diagnostics_capacity: Option<usize>,
        enable_items: bool,
    ) -> PyResult<Self> {
        validate_config_value("endpoint", &endpoint, 2048)?;
        let parsed = Endpoint::from_shared(endpoint.clone())
            .map_err(|_| PyValueError::new_err("endpoint must be a valid http(s) URI"))?;
        if !matches!(parsed.uri().scheme_str(), Some("http" | "https")) {
            return Err(PyValueError::new_err(
                "endpoint scheme must be http or https",
            ));
        }
        if parsed.uri().scheme_str() == Some("https") {
            return Err(PyValueError::new_err(
                "HTTPS endpoints require the explicit remote TLS profile",
            ));
        }
        if parsed.uri().authority().is_none() {
            return Err(PyValueError::new_err(
                "endpoint must include a host and port",
            ));
        }
        let host = parsed.uri().host().unwrap_or("");
        let address = host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .ok()
            .zip(parsed.uri().port_u16())
            .map(|(ip, port)| std::net::SocketAddr::new(ip, port))
            .ok_or_else(|| {
                PyValueError::new_err(
                    "endpoint must be a numeric loopback address with an explicit port",
                )
            })?;
        if !matches!(
            parsed.uri().path_and_query().map(|value| value.as_str()),
            None | Some("/")
        ) || parsed
            .uri()
            .authority()
            .is_some_and(|authority| authority.as_str().contains('@'))
        {
            return Err(PyValueError::new_err(
                "endpoint must be a numeric loopback address with an explicit port",
            ));
        }
        Self::from_connection(
            module_id,
            ModuleConnection::HostLoopback { address },
            capability_id,
            operation_id,
            operation_version,
            None,
            diagnostics::sink(diagnostics_capacity)?,
            enable_items,
            false,
            #[cfg(target_os = "linux")]
            None,
        )
    }

    #[staticmethod]
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature = (module_id, endpoint, capability_id, operation_id, operation_version, *, credential_ref, bearer_token, ca_pem=None, diagnostics_capacity=None, enable_items=false, enable_transfer_results=false))]
    fn from_remote_tls(
        module_id: String,
        endpoint: String,
        capability_id: String,
        operation_id: String,
        operation_version: String,
        credential_ref: String,
        bearer_token: String,
        ca_pem: Option<String>,
        diagnostics_capacity: Option<usize>,
        enable_items: bool,
        enable_transfer_results: bool,
    ) -> PyResult<Self> {
        let remote = parse_remote_tls(&endpoint, credential_ref, bearer_token, ca_pem.as_deref())?;
        Self::from_connection(
            module_id,
            ModuleConnection::Remote {
                endpoint,
                credential_ref: remote.credential.reference.clone(),
            },
            capability_id,
            operation_id,
            operation_version,
            Some(remote),
            diagnostics::sink(diagnostics_capacity)?,
            enable_items,
            enable_transfer_results,
            #[cfg(target_os = "linux")]
            None,
        )
    }

    #[staticmethod]
    #[allow(clippy::too_many_arguments)] // Preserve the public Python constructor signature.
    #[pyo3(signature = (module_id, executable, runtime_root, capability_id, operation_id, operation_version, *, args=None, env=None, diagnostics_capacity=None, enable_items=false))]
    fn from_local_process(
        module_id: String,
        executable: std::path::PathBuf,
        runtime_root: std::path::PathBuf,
        capability_id: String,
        operation_id: String,
        operation_version: String,
        args: Option<Vec<String>>,
        env: Option<BTreeMap<String, String>>,
        diagnostics_capacity: Option<usize>,
        enable_items: bool,
    ) -> PyResult<Self> {
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (
                module_id,
                executable,
                runtime_root,
                capability_id,
                operation_id,
                operation_version,
                args,
                env,
                diagnostics_capacity,
                enable_items,
            );
            Err(PyRuntimeError::new_err(
                "local process profile is supported only on Linux",
            ))
        }
        #[cfg(target_os = "linux")]
        {
            let args = args.unwrap_or_default();
            let env = env.unwrap_or_default();
            if [&executable, &runtime_root]
                .iter()
                .any(|path| !path.is_absolute() || path.as_os_str().as_encoded_bytes().contains(&0))
            {
                return Err(PyValueError::new_err(
                    "executable and runtime_root must be absolute paths without NUL",
                ));
            }
            if args.iter().any(|arg| arg.contains('\0')) {
                return Err(PyValueError::new_err(
                    "module arguments must not contain NUL",
                ));
            }
            if env.iter().any(|(key, value)| {
                key.is_empty()
                    || key.contains(['=', '\0'])
                    || key == "ROUTER_MODULE_SOCKET"
                    || value.contains('\0')
            }) {
                return Err(PyValueError::new_err(
                    "invalid or reserved module environment entry",
                ));
            }
            Self::from_connection(
                module_id,
                ModuleConnection::Local {
                    program: executable,
                    argv: args,
                    working_directory: None,
                },
                capability_id,
                operation_id,
                operation_version,
                None,
                diagnostics::sink(diagnostics_capacity)?,
                enable_items,
                false,
                Some(LocalLaunch { runtime_root, env }),
            )
        }
    }

    fn connect<'py>(
        &self,
        py: Python<'py>,
        timeout_seconds: Option<f64>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let state = self.state.clone();
        let timeout = timeout_seconds.unwrap_or(DEFAULT_HANDSHAKE_TIMEOUT.as_secs_f64());
        if !timeout.is_finite() || timeout <= 0.0 || timeout > 300.0 {
            return Err(PyValueError::new_err(
                "timeout_seconds must be between 0 and 300",
            ));
        }
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let (config, remote, transition, mut shutdown) = {
                let mut state = lock_state(&state)?;
                ensure_open(&state)?;
                if state.session.is_some() {
                    return Ok(());
                }
                if state.connecting {
                    return Err(PyRuntimeError::new_err(
                        "Router instance is already connecting",
                    ));
                }
                // Reserve the transition before close can observe an in-progress connect.
                let transition = state.transition.clone().try_lock_owned().map_err(|_| {
                    PyRuntimeError::new_err("Router instance is already transitioning")
                })?;
                state.connecting = true;
                (
                    state.config.clone(),
                    state.remote.clone(),
                    transition,
                    state.shutdown.subscribe(),
                )
            };
            let connecting = ConnectingGuard(state.clone());
            let (mut complete, result) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                let startup =
                    create_session(config, remote, Duration::from_secs_f64(timeout), async {
                        tokio::select! {
                            _ = shutdown.wait_for(|closed| *closed) => {},
                            _ = complete.closed() => {},
                        }
                    })
                    .await;
                // Keep connect/close serialized until rollback has reaped the child.
                match startup {
                    Ok(session) => publish_session(&state, session, complete).await,
                    Err(error) => {
                        drop(transition);
                        drop(connecting);
                        let _ = complete.send(Err(error));
                    }
                }
            });
            result
                .await
                .map_err(|_| PyRuntimeError::new_err("module startup task failed"))?
        })
    }
    fn drain_diagnostics(&self) -> PyResult<Option<String>> {
        let sink = lock_state(&self.state)?.config.diagnostics.clone();
        diagnostics::drain(sink.as_deref())
    }

    fn __repr__(&self) -> PyResult<String> {
        let state = lock_state(&self.state)?;
        Ok(format!(
            "RouterInstance(ready={}, closed={})",
            state.session.is_some(),
            state.closed
        ))
    }

    fn is_ready(&self) -> PyResult<bool> {
        let state = lock_state(&self.state)?;
        Ok(state.session.is_some() && !state.closed && !state.failed)
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let state = self.state.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            close_instance(state).await?;
            Ok(())
        })
    }

    #[getter]
    fn items_enabled(&self) -> PyResult<bool> {
        Ok(self.state.lock().map_err(to_py_err)?.config.enable_items)
    }

    #[pyo3(signature = (payload_json, output_mode=None, expected_transfer_result=None))]
    fn invoke<'py>(
        &self,
        py: Python<'py>,
        payload_json: String,
        output_mode: Option<String>,
        expected_transfer_result: Option<(u64, Vec<u8>, String)>,
    ) -> PyResult<Bound<'py, PyAny>> {
        if payload_json.len() > MAX_JSON_PAYLOAD_BYTES {
            return Err(PyValueError::new_err(
                "payload exceeds the 1 MiB inline limit",
            ));
        }
        let payload_value: serde_json::Value = serde_json::from_str(&payload_json)
            .map_err(|_| PyValueError::new_err("payload_json must contain valid JSON"))?;
        if !payload_value.is_object() {
            return Err(PyValueError::new_err("payload_json must be a JSON object"));
        }
        let mode = parse_output_mode(output_mode.as_deref())?;
        let expected = expected_transfer_result
            .map(transfer::Expected::try_from)
            .transpose()?;
        if expected.is_some() && mode != InvocationOutputMode::Events {
            return Err(PyValueError::new_err(
                "Transfer results require output_mode='events'",
            ));
        }
        if mode == InvocationOutputMode::Items && !self.items_enabled()? {
            return Err(PyValueError::new_err(
                "output_mode='items' requires enable_items=True at startup",
            ));
        }
        let state = self.state.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let (invocation_id, updates, transfer) =
                start_call(state.clone(), payload_json, mode, expected).await?;
            Python::attach(|py| {
                Py::new(
                    py,
                    CallHandle {
                        invocation_id,
                        state,
                        updates: Arc::new(tokio::sync::Mutex::new(updates)),
                        transfer,
                    },
                )
            })
        })
    }
}

impl RouterInstance {
    #[allow(clippy::too_many_arguments)]
    fn from_connection(
        module_id: String,
        connection: ModuleConnection,
        capability_id: String,
        operation_id: String,
        operation_version: String,
        remote: Option<RemoteTls>,
        diagnostics: Option<Arc<DiagnosticSink>>,
        enable_items: bool,
        enable_transfer_results: bool,
        #[cfg(target_os = "linux")] local_launch: Option<LocalLaunch>,
    ) -> PyResult<Self> {
        validate_config_value("module_id", &module_id, 128)?;
        validate_config_value("capability_id", &capability_id, 128)?;
        validate_config_value("operation_id", &operation_id, 128)?;
        validate_config_value("operation_version", &operation_version, 64)?;
        let source = SourceProvenance::builtin();
        let snapshot = startup_config::resolve_startup(
            vec![],
            CliOverrides {
                modules: vec![ModuleChange::Add(ModuleDefinition {
                    id: module_id.clone(),
                    connection,
                    allowed_capabilities: BTreeSet::from([capability_id.clone()]),
                })],
                routes: vec![RouteChange::Add(RouteDefinition {
                    id: HOST_ROUTE.to_owned(),
                    source_module: module_id.clone(),
                    source_operation: operation_id.clone(),
                    target_module: module_id.clone(),
                    target_capability: capability_id.clone(),
                    target_operation: operation_id.clone(),
                })],
                ..CliOverrides::default()
            },
            source.clone(),
            vec![],
            source,
        )
        .map_err(|_| PyValueError::new_err("invalid module or route configuration"))?;
        Ok(Self {
            state: Arc::new(Mutex::new(RouterInstanceState {
                config: ModuleConfig {
                    module_id,
                    snapshot,
                    capability_id,
                    operation_id,
                    operation_version,
                    enable_items,
                    enable_transfer_results,
                    diagnostics,
                    #[cfg(target_os = "linux")]
                    local_launch,
                },
                remote,
                session: None,
                active: BTreeSet::new(),
                pending_calls: BTreeSet::new(),
                session_invocations: 0,
                call_senders: BTreeMap::new(),
                transfer_calls: BTreeMap::new(),
                update_budget: Arc::new(tokio::sync::Semaphore::new(
                    MAX_CALL_UPDATE_BYTES as usize,
                )),
                terminal_cache: BTreeMap::new(),
                update_errors: BTreeMap::new(),
                terminal_cache_bytes: 0,
                dispatcher: None,
                dispatcher_stop: None,
                shutdown: tokio::sync::watch::channel(false).0,
                close_done: None,
                transition: Arc::new(tokio::sync::Mutex::new(())),
                connecting: false,
                failed: false,
                closed: false,
            })),
        })
    }
}

#[pymethods]
impl CallHandle {
    #[getter]
    fn invocation_id(&self) -> &str {
        &self.invocation_id
    }

    fn cancel<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let state = self.state.clone();
        let invocation_id = self.invocation_id.clone();
        let transfer = self.transfer.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            if let Some(transfer) = transfer {
                transfer.revoke().await;
            }
            let (session, id) = {
                let state = lock_state(&state)?;
                ensure_open(&state)?;
                if !state.active.contains(&invocation_id) {
                    return Ok(());
                }
                let session = state
                    .session
                    .as_ref()
                    .ok_or_else(|| PyRuntimeError::new_err("Router instance is not ready"))?;
                let id = InvocationId::new(invocation_id.clone()).map_err(to_py_err)?;
                (session.sender.clone(), id)
            };
            let cancelled = tokio::time::timeout(
                Duration::from_secs(5),
                session.send(Command::Cancel {
                    invocation_id: id,
                    reason: "host_cancelled".to_owned(),
                }),
            )
            .await
            .map_err(|_| PyRuntimeError::new_err("cancel delivery timed out"))?;
            match cancelled {
                Ok(())
                | Err(router_transport::TransportError::Runtime(
                    router_core::RuntimeFrameError::InvalidTransition,
                )) => {}
                Err(error) => return Err(to_py_err(error)),
            }
            Ok(())
        })
    }

    fn read_transfer_result<'py>(
        &self,
        py: Python<'py>,
        transfer_id: String,
        offset: usize,
        max_bytes: usize,
    ) -> PyResult<Bound<'py, PyAny>> {
        let transfer = self.transfer.clone().ok_or_else(transfer::unavailable)?;
        let state = self.state.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            ensure_open(&*lock_state(&state)?)?;
            let (bytes, _slot) = transfer.read(&transfer_id, offset, max_bytes).await?;
            ensure_open(&*lock_state(&state)?)?;
            Python::attach(|py| Ok(pyo3::types::PyBytes::new(py, &bytes).unbind()))
        })
    }

    fn next_update<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let invocation_id = self.invocation_id.clone();
        let state = self.state.clone();
        let updates = self.updates.clone();
        let transfer = self.transfer.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let mut updates = updates.lock().await;
            let serialized = match updates.recv().await {
                Some(serialized) => {
                    if let (Some(transfer), Some(id)) = (&transfer, serialized.transfer_id) {
                        transfer.deliver(id);
                    }
                    Some(serialized.json)
                }
                None => {
                    let mut state = lock_state(&state)?;
                    if let Some(error) = state.update_errors.remove(&invocation_id) {
                        return Err(error.into_py_err(&invocation_id));
                    }
                    state
                        .terminal_cache
                        .remove(&invocation_id)
                        .inspect(|value| {
                            state.terminal_cache_bytes =
                                state.terminal_cache_bytes.saturating_sub(value.len());
                        })
                }
            };
            let json = serialized.unwrap_or_else(|| {
                serde_json::json!({"type":"closed","invocation_id":invocation_id}).to_string()
            });
            Python::attach(|py| Ok(json.into_pyobject(py)?.into_any().unbind()))
        })
    }
}

struct ConnectingGuard(Arc<Mutex<RouterInstanceState>>);

struct CallRegistrationGuard {
    state: Arc<Mutex<RouterInstanceState>>,
    invocation_id: String,
    armed: bool,
}

impl CallRegistrationGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for CallRegistrationGuard {
    fn drop(&mut self) {
        if self.armed {
            if let Ok(mut state) = self.state.lock() {
                state.pending_calls.remove(&self.invocation_id);
                state.active.remove(&self.invocation_id);
                state.call_senders.remove(&self.invocation_id);
                state.transfer_calls.remove(&self.invocation_id);
                state.update_errors.remove(&self.invocation_id);
                remove_terminal_cache(&mut state, &self.invocation_id);
            }
        }
    }
}

impl Drop for ConnectingGuard {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.lock() {
            state.connecting = false;
        }
    }
}

impl Drop for RouterInstance {
    fn drop(&mut self) {
        if let Ok(mut state) = self.state.lock() {
            state.closed = true;
            state.shutdown.send_replace(true);
            state.remote = None;
            if let Some(session) = state.session.take() {
                session.request_close();
                if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                    runtime.spawn(async move {
                        let _ = session.join().await;
                    });
                }
            }
            if let Some(dispatcher) = state.dispatcher.take() {
                dispatcher.abort();
            }
            state.active.clear();
            state.pending_calls.clear();
            state.call_senders.clear();
            state.transfer_calls.clear();
            state.terminal_cache.clear();
            state.update_errors.clear();
            state.terminal_cache_bytes = 0;
        }
    }
}

impl Drop for CallHandle {
    fn drop(&mut self) {
        if let Some(transfer) = &self.transfer {
            transfer.clone().schedule_revoke();
        }
        if let Ok(mut state) = self.state.lock() {
            state.call_senders.remove(&self.invocation_id);
            state.transfer_calls.remove(&self.invocation_id);
            state.update_errors.remove(&self.invocation_id);
            remove_terminal_cache(&mut state, &self.invocation_id);
        }
    }
}

async fn start_call(
    state: Arc<Mutex<RouterInstanceState>>,
    payload_json: String,
    output_mode: InvocationOutputMode,
    expected: Option<transfer::Expected>,
) -> Result<
    (
        String,
        tokio::sync::mpsc::Receiver<QueuedUpdate>,
        Option<Arc<transfer::CallTransfer>>,
    ),
    PyErr,
> {
    let invocation_id = format!("py-{}", uuid_v4()?);
    let (sender, config, startup, transfer_owner) = {
        let mut state = lock_state(&state)?;
        ensure_open(&state)?;
        if state.active.len() + state.pending_calls.len() >= MAX_IN_FLIGHT_INVOCATIONS {
            return Err(PyRuntimeError::new_err(
                "instance invocation capacity reached",
            ));
        }
        let session = state
            .session
            .as_ref()
            .ok_or_else(|| PyRuntimeError::new_err("Router instance is not ready"))?;
        let values = (
            session.sender.clone(),
            state.config.clone(),
            session.startup.clone(),
            session.transfer.clone(),
        );
        state.pending_calls.insert(invocation_id.clone());
        values
    };
    let mut registration = CallRegistrationGuard {
        state: state.clone(),
        invocation_id: invocation_id.clone(),
        armed: true,
    };
    let (update_sender, update_receiver) = tokio::sync::mpsc::channel(64);
    let route = startup
        .admit_invocation(
            InvocationId::new(invocation_id.clone()).map_err(to_py_err)?,
            HOST_ROUTE,
        )
        .map_err(|_| PyRuntimeError::new_err("configured operation is not admitted"))?;
    let mode_name = output_mode.as_str();
    let metadata = route
        .operation_metadata()
        .ok_or_else(|| PyRuntimeError::new_err("configured operation is not admitted"))?;
    if metadata.output_mode != mode_name {
        return Err(PyValueError::new_err(format!(
            "configured operation does not advertise output_mode='{mode_name}'"
        )));
    }
    let generation = route.target_generation().admitted();
    let transfer = expected
        .as_ref()
        .map(|expected| {
            let owner = transfer_owner.ok_or_else(|| {
                PyValueError::new_err(
                    "Transfer results require enable_transfer_results=True on a verified TLS owner",
                )
            })?;
            let media = generation.operation_media(&config.operation_id);
            owner.call(
                sender.clone(),
                route.execution().invocation_id().clone(),
                expected,
                media,
            )
        })
        .transpose()?;
    let (schema_id, profile, digest) = generation
        .schemas()
        .schema_identity(&config.operation_id, router_core::PayloadRole::Input)
        .ok_or_else(|| PyRuntimeError::new_err("configured operation has no input schema"))?;
    let payload = wire::JsonPayload {
        utf8_json: payload_json.into_bytes(),
        schema_id: schema_id.to_owned(),
        schema_profile: profile.to_owned(),
        schema_digest: Some(wire::Digest {
            algorithm: "sha-256".into(),
            value: digest.to_vec(),
        }),
    };
    let invocation = wire::Invocation {
        invocation_id: Some(wire::Id {
            value: invocation_id.clone(),
        }),
        causal: transfer.as_ref().map(|transfer| transfer.causal()),
        capability_id: config.capability_id.clone(),
        operation_id: config.operation_id.clone(),
        operation_version: config.operation_version,
        input: Some(payload),
        idempotency_key: String::new(),
        output_mode: mode_name.to_owned(),
    };
    {
        let mut state = lock_state(&state)?;
        ensure_open(&state)?;
        if state.active.len() >= MAX_IN_FLIGHT_INVOCATIONS {
            return Err(PyRuntimeError::new_err(
                "instance invocation capacity reached",
            ));
        }
        if state.session_invocations >= MAX_SESSION_INVOCATIONS {
            return Err(PyRuntimeError::new_err("session invocation limit reached"));
        }
        state.session_invocations += 1;
        state.pending_calls.remove(&invocation_id);
        state.active.insert(invocation_id.clone());
        state
            .call_senders
            .insert(invocation_id.clone(), update_sender);
        if let Some(transfer) = &transfer {
            state
                .transfer_calls
                .insert(invocation_id.clone(), transfer.clone());
        }
    }
    let send_result = tokio::time::timeout(
        Duration::from_secs(5),
        sender.send_admitted(
            &route,
            InvocationRequest {
                invocation,
                operation_id: config.operation_id,
                output_mode,
                timing: InvocationTiming::new(None, CANCELLATION_GRACE),
            },
        ),
    )
    .await;
    if let Err(error) = match send_result {
        Ok(result) => result,
        Err(_) => Err(router_transport::TransportError::QueueFull),
    } {
        return Err(match error {
            router_transport::TransportError::AdmissionRejected => {
                PyValueError::new_err("input does not match configured operation schema")
            }
            other => to_py_err(other),
        });
    }
    if let (Some(transfer), Some(expected)) = (&transfer, expected) {
        transfer.spawn_receive(state.clone(), expected);
    }
    registration.disarm();
    Ok((invocation_id, update_receiver, transfer))
}

fn queued_update(budget: &Arc<tokio::sync::Semaphore>, json: String) -> Option<QueuedUpdate> {
    let permits = u32::try_from(json.len()).ok()?;
    if permits == 0 {
        return Some(QueuedUpdate {
            json,
            transfer_id: None,
            _permit: budget.clone().try_acquire_many_owned(1).ok()?,
        });
    }
    Some(QueuedUpdate {
        transfer_id: None,
        _permit: budget.clone().try_acquire_many_owned(permits).ok()?,
        json,
    })
}

fn remove_terminal_cache(state: &mut RouterInstanceState, id: &str) {
    if let Some(value) = state.terminal_cache.remove(id) {
        state.terminal_cache_bytes = state.terminal_cache_bytes.saturating_sub(value.len());
    }
}

fn cache_terminal(state: &mut RouterInstanceState, id: String, value: String) {
    remove_terminal_cache(state, &id);
    if state.terminal_cache_bytes.saturating_add(value.len()) <= MAX_TERMINAL_CACHE_BYTES {
        state.terminal_cache_bytes += value.len();
        state.terminal_cache.insert(id, value);
    } else {
        state.update_errors.insert(id, CallUpdateError::Overflow);
    }
}

async fn close_instance(state: Arc<Mutex<RouterInstanceState>>) -> Result<(), PyErr> {
    let mut done = {
        let mut state = lock_state(&state)?;
        if let Some(done) = &state.close_done {
            done.clone()
        } else {
            state.closed = true;
            state.shutdown.send_replace(true);
            state.remote = None;
            state.pending_calls.clear();
            let session = state.session.take();
            if let Some(session) = &session {
                session.request_close();
            }
            let dispatcher = state.dispatcher.take();
            let dispatcher_stop = state.dispatcher_stop.take();
            let transition = state.transition.clone();
            let (complete, done) = tokio::sync::watch::channel(None);
            state.close_done = Some(done.clone());
            tokio::spawn(async move {
                // Cleanup outlives cancellation of the initiating Python await.
                let _transition = transition.lock().await;
                let transport = if let Some(session) = session {
                    session.request_close();
                    session.join().await
                } else {
                    Ok(())
                };
                if let Some(stop) = dispatcher_stop {
                    let _ = stop.send(());
                }
                let dispatch = if let Some(mut dispatcher) = dispatcher {
                    match tokio::time::timeout(CONNECT_SHUTDOWN_TIMEOUT, &mut dispatcher).await {
                        Ok(result) => result.map_err(|_| "update dispatcher failed".to_owned()),
                        Err(_) => {
                            dispatcher.abort();
                            Err("update dispatcher shutdown timed out".to_owned())
                        }
                    }
                } else {
                    Ok(())
                };
                complete.send_replace(Some(transport.and(dispatch)));
            });
            done
        }
    };
    let result = done
        .wait_for(Option::is_some)
        .await
        .map_err(|_| PyRuntimeError::new_err("shutdown task failed"))?
        .clone();
    result.unwrap_or(Ok(())).map_err(PyRuntimeError::new_err)
}

async fn create_session(
    config: ModuleConfig,
    remote: Option<RemoteTls>,
    timeout: Duration,
    cancelled: impl std::future::Future<Output = ()>,
) -> Result<PythonSession, PyErr> {
    let deadline = tokio::time::Instant::now() + timeout;
    tokio::pin!(cancelled);
    let mut session = None;
    #[cfg(target_os = "linux")]
    let mut local_process = None;
    let module = config
        .snapshot
        .module(&config.module_id)
        .ok_or_else(|| PyRuntimeError::new_err("configured module is missing"))?;
    let result = match &module.definition.connection {
        ModuleConnection::Remote { credential_ref, .. } => {
            let remote = remote
                .ok_or_else(|| PyRuntimeError::new_err("remote TLS configuration is missing"))?;
            tokio::select! {
                biased;
                _ = &mut cancelled => Err(connect_interrupted()),
                result = async {
                    let timeouts = ConnectTimeouts::default();
                    let remote = tokio::time::timeout_at(
                        deadline,
                        router_connector::connect_remote(
                            &remote.endpoint, credential_ref, remote.credential.as_ref(), timeouts,
                        ),
                    )
                    .await
                    .map_err(|_| PyRuntimeError::new_err("remote TLS startup timed out"))?
                    .map_err(to_py_err)?;
                    await_admission(&config, StartupClient::Remote(remote), deadline, &mut session).await
                } => result,
            }
        }
        ModuleConnection::HostLoopback { address } => {
            let endpoint = Endpoint::from_shared(format!("http://{address}"))
                .map_err(|_| PyValueError::new_err("invalid loopback endpoint"))?;
            tokio::select! {
                biased;
                _ = &mut cancelled => Err(connect_interrupted()),
                result = async {
                    let channel = tokio::time::timeout_at(deadline, endpoint.connect())
                        .await
                        .map_err(|_| PyRuntimeError::new_err("module connection timed out"))?
                        .map_err(|_| PyRuntimeError::new_err("module connection failed"))?;
                    await_admission(&config, StartupClient::Local(channel), deadline, &mut session).await
                } => result,
            }
        }
        #[cfg(target_os = "linux")]
        ModuleConnection::Local { program, argv, .. } => {
            let launch = config
                .local_launch
                .as_ref()
                .ok_or_else(|| PyRuntimeError::new_err("local launch configuration is missing"))?;
            let endpoint =
                router_process::PrivateEndpoint::create(&launch.runtime_root).map_err(to_py_err)?;
            let command = router_process::ModuleCommand {
                executable: program.clone(),
                args: argv.iter().map(std::ffi::OsString::from).collect(),
                env: launch
                    .env
                    .iter()
                    .map(|(k, v)| (k.into(), v.into()))
                    .collect(),
            };
            let child = tokio::select! {
                biased;
                _ = &mut cancelled => return Err(connect_interrupted()),
                result = endpoint.launch(&command) => result.map_err(to_py_err)?,
            };
            let mut process = LocalProcess { child, endpoint };
            let socket = process.endpoint.socket_path();
            let result = tokio::select! {
                biased;
                _ = &mut cancelled => Err(connect_interrupted()),
                exit = process.child.wait_for_exit() => Err(to_py_err(exit)),
                result = async {
                    let channel = tokio::time::timeout_at(deadline, connect_local_socket(socket))
                        .await
                        .map_err(|_| PyRuntimeError::new_err("module socket connection timed out"))??;
                    await_admission(&config, StartupClient::Local(channel), deadline, &mut session).await
                } => result,
            };
            local_process = Some(process);
            result
        }
        #[cfg(not(target_os = "linux"))]
        ModuleConnection::Local { .. } => {
            return Err(PyRuntimeError::new_err("unsupported module connection"));
        }
    };
    match result {
        Ok((sender, startup, transfer)) => Ok(PythonSession {
            sender,
            startup,
            transfer,
            events: session.as_mut().map(ConnectSession::take_events),
            session,
            #[cfg(target_os = "linux")]
            local_process,
        }),
        Err(error) => {
            let transport = match session {
                Some(session) => join_connect(session).await,
                None => Ok(()),
            };
            #[cfg(target_os = "linux")]
            if let Some(process) = local_process {
                process
                    .shutdown(Duration::from_millis(100))
                    .await
                    .map_err(|cleanup| {
                        PyRuntimeError::new_err(format!(
                            "{error}; module rollback failed: {cleanup}"
                        ))
                    })?;
            }
            if let Err(cleanup) = transport {
                return Err(PyRuntimeError::new_err(format!("{error}; {cleanup}")));
            }
            Err(error)
        }
    }
}

fn connect_interrupted() -> PyErr {
    PyRuntimeError::new_err("Router instance was closed during connect")
}

#[cfg(target_os = "linux")]
async fn connect_local_socket(socket: &std::path::Path) -> PyResult<tonic::transport::Channel> {
    use std::os::unix::fs::FileTypeExt;

    loop {
        match tokio::fs::symlink_metadata(socket).await {
            Ok(metadata) if metadata.file_type().is_socket() => {
                // bind() can expose the socket path before listen() completes.
                if let Ok(channel) = router_process::connect_uds_channel(socket).await {
                    return Ok(channel);
                }
            }
            Ok(_) => {
                return Err(PyRuntimeError::new_err(
                    "module socket path is not a socket",
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(PyRuntimeError::new_err("could not inspect module socket")),
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

enum StartupClient {
    Local(tonic::transport::Channel),
    Remote(router_connector::AuthenticatedRemote),
}

async fn await_admission(
    config: &ModuleConfig,
    client: StartupClient,
    deadline: tokio::time::Instant,
    session: &mut Option<ConnectSession>,
) -> PyResult<(ConnectSender, ServingStartup, Option<transfer::Owner>)> {
    let mut handshake = connect_handshake(&config.module_id)?;
    if config.enable_items {
        let (major, minor) = OPERATION_ITEMS_PROFILE_VERSION;
        handshake.extensions.push(wire::ExtensionProfile {
            id: OPERATION_ITEMS_PROFILE_ID.to_owned(),
            major,
            minor,
            required: false,
        });
    }
    let mut transport = diagnostics::transport(config.diagnostics.as_ref())?;
    let transfer = if config.enable_transfer_results {
        if !matches!(&client, StartupClient::Remote(_)) {
            return Err(PyValueError::new_err(
                "Transfer results require verified TLS",
            ));
        }
        let (owner, grants) = transfer::Owner::offer(&mut handshake, config.snapshot.limits())?;
        transport = transport.with_transfer_grants(grants);
        Some(owner)
    } else {
        None
    };
    let runtime = connect_runtime(&config.snapshot, &config.module_id, &handshake.extensions)?;
    let generation_id = format!("generation-{}", uuid_v4()?);
    let session = session.insert(match client {
        StartupClient::Local(channel) => transport.open_with_timeout(
            wire::module_link_client::ModuleLinkClient::new(channel),
            handshake,
            generation_id,
            runtime,
            deadline.saturating_duration_since(tokio::time::Instant::now()),
        ),
        StartupClient::Remote(remote) => {
            open_authenticated(&transport, remote, handshake, generation_id, runtime)
        }
    });
    tokio::time::timeout_at(deadline, async {
        wait_ready(session).await?;
        if transfer.is_some() {
            session
                .bind_verified_transfer_reference_peer()
                .await
                .map_err(to_py_err)?;
        }
        let sender = session.sender.clone();
        let generation = sender
            .admitted_generation()
            .await
            .ok_or_else(|| PyRuntimeError::new_err("module generation is not Ready"))?;
        let config_generation =
            ConfigGenerationId::new(format!("config-{}", uuid_v4()?)).map_err(to_py_err)?;
        let startup = config
            .snapshot
            .admit_startup(
                config_generation,
                BTreeMap::from([(config.module_id.clone(), generation)]),
            )
            .map_err(|_| {
                PyRuntimeError::new_err("Ready module does not match configured operation")
            })?;
        Ok((sender, startup, transfer))
    })
    .await
    .map_err(|_| PyRuntimeError::new_err("Connect session timed out before admission"))?
}

fn connect_runtime(
    snapshot: &ValidatedSnapshot,
    module_id: &str,
    extensions: &[wire::ExtensionProfile],
) -> PyResult<ConnectRuntime> {
    let mut policy = snapshot
        .descriptor_policy(module_id)
        .ok_or_else(|| PyRuntimeError::new_err("configured module has no descriptor policy"))?;
    for extension in extensions {
        policy
            .supported_extensions
            .insert(extension.id.clone(), (extension.major, extension.minor));
    }
    let limits = snapshot
        .schema_limits()
        .map_err(|_| PyValueError::new_err("invalid schema limits"))?;
    let admission = router_core::ConnectAdmission::new(
        ProtocolVersionRange {
            major: 1,
            min_minor: 0,
            max_minor: 1,
        },
        policy,
        limits,
    );
    Ok(ConnectRuntime::new(admission))
}

fn connect_handshake(module_id: &str) -> PyResult<wire::Handshake> {
    Ok(wire::Handshake {
        supported_protocol: Some(wire::VersionRange {
            major: 1,
            min_minor: 0,
            max_minor: 1,
        }),
        configured_module_id: module_id.to_owned(),
        router_instance_id: Some(wire::Id {
            value: format!("router-{}", uuid_v4()?),
        }),
        connection_nonce: Some(wire::Id {
            value: format!("nonce-{}", uuid_v4()?),
        }),
        extensions: Vec::new(),
    })
}

fn open_authenticated(
    transport: &ConnectTransport,
    remote: router_connector::AuthenticatedRemote,
    handshake: wire::Handshake,
    generation_id: String,
    runtime: ConnectRuntime,
) -> ConnectSession {
    let (client, mut authorization) = remote.into_parts();
    authorization.set_sensitive(true);
    transport.open_authenticated(client, authorization, handshake, generation_id, runtime)
}

async fn wait_ready(session: &mut ConnectSession) -> PyResult<()> {
    loop {
        match session.events.recv().await {
            Some(SessionEvent::Runtime(update))
                if matches!(
                    *update,
                    ConnectRuntimeUpdate::HandshakeProgress { ready: true }
                ) =>
            {
                return Ok(());
            }
            Some(SessionEvent::Runtime(_)) => {}
            Some(SessionEvent::Failure(TransportFailure::Grpc(
                GrpcFailure::Unauthenticated | GrpcFailure::PermissionDenied,
            ))) => {
                return Err(to_py_err(router_connector::ConnectorError::Authentication));
            }
            Some(SessionEvent::Failure(TransportFailure::HandshakeTimeout)) => {
                return Err(PyRuntimeError::new_err(
                    "Connect session timed out before admission",
                ));
            }
            _ => {
                return Err(PyRuntimeError::new_err(
                    "Connect session failed before Ready",
                ));
            }
        }
    }
}

async fn publish_session(
    state: &Arc<Mutex<RouterInstanceState>>,
    mut session: PythonSession,
    complete: tokio::sync::oneshot::Sender<PyResult<()>>,
) {
    let events = session.events.take();
    let rejected = match (lock_state(state), events) {
        (Ok(mut locked), Some(events)) if !locked.closed => {
            // Sending under the state lock arbitrates publication against
            // cancellation. A woken caller cannot observe the state mid-update.
            if complete.send(Ok(())).is_ok() {
                let dispatcher_state = state.clone();
                locked.remote = None;
                locked.session = Some(session);
                let (stop, stopped) = tokio::sync::oneshot::channel();
                locked.dispatcher_stop = Some(stop);
                locked.dispatcher = Some(tokio::spawn(dispatch_events(
                    dispatcher_state,
                    events,
                    stopped,
                )));
                return;
            }
            None
        }
        (Ok(_), Some(_)) => Some((complete, connect_interrupted())),
        (Ok(_), None) => Some((
            complete,
            PyRuntimeError::new_err("Ready session is missing its event receiver"),
        )),
        (Err(error), _) => Some((complete, error)),
    };
    let cleanup = session.join().await;
    if let Some((complete, error)) = rejected {
        let _ = complete.send(Err(cleanup.err().map_or(error, PyRuntimeError::new_err)));
    }
}

async fn dispatch_events(
    state: Arc<Mutex<RouterInstanceState>>,
    mut events: router_transport::ConnectReceiver,
    mut stopped: tokio::sync::oneshot::Receiver<()>,
) {
    let _exit = DispatcherExit(state.clone());
    loop {
        let event = tokio::select! {
            biased;
            event = events.recv() => event,
            // After joining Connect, drain queued updates, then stop even if
            // a Transfer handle still holds a clone of the transport sender.
            _ = &mut stopped => return,
        };
        let Some(event) = event else { return };
        let SessionEvent::Runtime(update) = event else {
            return;
        };
        let Some(id) = update_invocation_id(&update) else {
            continue;
        };
        let terminal = matches!(
            *update,
            ConnectRuntimeUpdate::Invocation(InvocationUpdate::Terminal { .. })
        );
        let mut state = match state.lock() {
            Ok(state) => state,
            Err(_) => return,
        };
        if let Some(sender) = state.call_senders.get(&id).cloned() {
            let transfer = state.transfer_calls.get(&id).cloned();
            let mut transfer_id = None;
            let json = project_update(update, &id, |part| {
                let Some(reference) = &part.transfer_id else {
                    return encode_inline_part(part);
                };
                // This branch is reachable only after Connect's reference verifier.
                if transfer.is_none() || !part.inline_data.is_empty() {
                    return Err(CallUpdateError::UnsupportedMedia);
                }
                transfer_id = Some(
                    router_core::TransferId::new(&reference.value)
                        .map_err(|_| CallUpdateError::UnsupportedMedia)?,
                );
                Ok(encode_part(part))
            })
            .map(|value| value.to_string());
            match json {
                Ok(json) => {
                    let delivered = queued_update(&state.update_budget, json.clone()).is_some_and(
                        |mut update| {
                            update.transfer_id = transfer_id;
                            sender.try_send(update).is_ok()
                        },
                    );
                    if !delivered {
                        state.call_senders.remove(&id);
                        if terminal {
                            cache_terminal(&mut state, id.clone(), json);
                        } else {
                            if let Some(transfer) = transfer {
                                transfer.schedule_revoke();
                            }
                            state
                                .update_errors
                                .insert(id.clone(), CallUpdateError::Overflow);
                        }
                    }
                }
                Err(error) => {
                    if let Some(transfer) = transfer {
                        transfer.schedule_revoke();
                    }
                    state.call_senders.remove(&id);
                    state.update_errors.insert(id.clone(), error);
                }
            }
        }
        if terminal {
            state.call_senders.remove(&id);
            state.transfer_calls.remove(&id);
            state.active.remove(&id);
        }
    }
}

struct DispatcherExit(Arc<Mutex<RouterInstanceState>>);

impl Drop for DispatcherExit {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.lock() {
            state.failed = true;
            state.active.clear();
            state.call_senders.clear();
            state.transfer_calls.clear();
            if let Some(session) = &state.session {
                session.request_close();
            }
        }
    }
}

fn parse_output_mode(value: Option<&str>) -> PyResult<InvocationOutputMode> {
    match value.unwrap_or("unary") {
        "unary" => Ok(InvocationOutputMode::Unary),
        "events" => Ok(InvocationOutputMode::Events),
        "items" => Ok(InvocationOutputMode::Items),
        _ => Err(PyValueError::new_err(
            "output_mode must be 'unary', 'events', or 'items'",
        )),
    }
}

fn update_invocation_id(update: &ConnectRuntimeUpdate) -> Option<String> {
    match update {
        ConnectRuntimeUpdate::Invocation(InvocationUpdate::Terminal { invocation_id, .. })
        | ConnectRuntimeUpdate::Invocation(InvocationUpdate::Accepted(invocation_id))
        | ConnectRuntimeUpdate::Invocation(InvocationUpdate::Started(invocation_id))
        | ConnectRuntimeUpdate::Invocation(InvocationUpdate::OperationEvent {
            invocation_id,
            ..
        })
        | ConnectRuntimeUpdate::Invocation(InvocationUpdate::OperationItem {
            invocation_id, ..
        })
        | ConnectRuntimeUpdate::Invocation(InvocationUpdate::EventBuffered {
            invocation_id, ..
        })
        | ConnectRuntimeUpdate::Invocation(InvocationUpdate::LifecycleAction {
            invocation_id,
            ..
        }) => Some(invocation_id.to_string()),
        ConnectRuntimeUpdate::Invocation(InvocationUpdate::Diagnostic(diagnostic)) => {
            diagnostic.invocation_id.as_ref().map(ToString::to_string)
        }
        ConnectRuntimeUpdate::Server(_) | ConnectRuntimeUpdate::HandshakeProgress { .. } => None,
    }
}

fn update_to_json(
    update: Box<ConnectRuntimeUpdate>,
    invocation_id: &str,
) -> Result<serde_json::Value, CallUpdateError> {
    project_update(update, invocation_id, encode_inline_part)
}

fn project_update(
    update: Box<ConnectRuntimeUpdate>,
    invocation_id: &str,
    encode_part: impl FnMut(wire::DataPart) -> Result<serde_json::Value, CallUpdateError>,
) -> Result<serde_json::Value, CallUpdateError> {
    let mut value = match *update {
        ConnectRuntimeUpdate::HandshakeProgress { ready } => {
            Ok(serde_json::json!({"type":"ready","ready":ready}))
        }
        ConnectRuntimeUpdate::Server(_) => Ok(serde_json::json!({"type":"server_event"})),
        ConnectRuntimeUpdate::Invocation(InvocationUpdate::Terminal {
            invocation_id: id,
            outcome,
            ..
        }) => terminal_to_json(&id, outcome),
        ConnectRuntimeUpdate::Invocation(InvocationUpdate::OperationEvent {
            invocation_id: id,
            sequence,
            event_kind,
            payload,
            data,
        }) => {
            let payload = decode_payload(payload)?;
            let mut event = serde_json::json!({
                "type":"event", "invocation_id":id.to_string(), "sequence":sequence,
                "event_kind":event_kind, "payload":payload,
            });
            if !data.is_empty() {
                let parts = data
                    .into_iter()
                    .map(encode_part)
                    .collect::<Result<Vec<_>, _>>()?;
                event["data"] = serde_json::Value::Array(parts);
            }
            Ok(event)
        }
        ConnectRuntimeUpdate::Invocation(InvocationUpdate::Accepted(id)) => {
            Ok(serde_json::json!({"type":"accepted","invocation_id":id.to_string()}))
        }
        ConnectRuntimeUpdate::Invocation(InvocationUpdate::OperationItem {
            invocation_id: id,
            sequence,
            payload,
        }) => Ok(serde_json::json!({
            "type": "item", "invocation_id": id.to_string(), "sequence": sequence,
            "payload": decode_payload(Some(payload))?,
        })),
        ConnectRuntimeUpdate::Invocation(InvocationUpdate::Started(id)) => {
            Ok(serde_json::json!({"type":"started","invocation_id":id.to_string()}))
        }
        ConnectRuntimeUpdate::Invocation(InvocationUpdate::Diagnostic(diagnostic)) => Ok(
            serde_json::json!({"type":"diagnostic","invocation_id":diagnostic.invocation_id.map(|id| id.to_string()),"kind":format!("{:?}",diagnostic.kind)}),
        ),
        ConnectRuntimeUpdate::Invocation(InvocationUpdate::EventBuffered {
            invocation_id: id,
            sequence,
        }) => Ok(
            serde_json::json!({"type":"event_buffered","invocation_id":id.to_string(),"sequence":sequence}),
        ),
        ConnectRuntimeUpdate::Invocation(InvocationUpdate::LifecycleAction {
            invocation_id: id,
            action,
        }) => Ok(
            serde_json::json!({"type":"lifecycle","invocation_id":id.to_string(),"action":format!("{:?}",action)}),
        ),
    }?;
    if value.get("invocation_id").is_none() {
        value["invocation_id"] = serde_json::Value::String(invocation_id.to_owned());
    }
    Ok(value)
}

fn encode_inline_part(part: wire::DataPart) -> Result<serde_json::Value, CallUpdateError> {
    // Connect validates the representation, declaration and byte limit before delivery.
    if part.transfer_id.is_some() || part.inline_data.is_empty() {
        return Err(CallUpdateError::UnsupportedMedia);
    }
    Ok(encode_part(part))
}

fn encode_part(part: wire::DataPart) -> serde_json::Value {
    // Base64 is internal to the JSON bridge; the Python facade returns bytes.
    let mut value = serde_json::json!({
        "media_kind": part.media_kind,
        "media_type": part.media_type,
        "encoding": part.encoding,
        "length": part.length,
        "digest": part.digest.map(|digest| serde_json::json!({
            "algorithm": digest.algorithm,
            "value": BASE64.encode(digest.value),
        })),
        "expires_unix_ms": part.expires_unix_ms,
    });
    if let Some(id) = part.transfer_id {
        value["transfer_id"] = serde_json::Value::String(id.value);
    } else {
        value["inline_data"] = serde_json::Value::String(BASE64.encode(part.inline_data));
    }
    value
}

#[cfg(test)]
mod inline_media_tests {
    use super::*;

    #[test]
    fn event_projection_rejects_transfer_reference_even_with_inline_bytes() {
        let update = ConnectRuntimeUpdate::Invocation(InvocationUpdate::OperationEvent {
            invocation_id: InvocationId::new("py-media").unwrap(),
            sequence: 2,
            event_kind: "progress".to_owned(),
            payload: None,
            data: vec![wire::DataPart {
                inline_data: vec![1],
                transfer_id: Some(wire::Id {
                    value: "transfer".to_owned(),
                }),
                ..Default::default()
            }],
        });
        assert!(matches!(
            update_to_json(Box::new(update), "py-media"),
            Err(CallUpdateError::UnsupportedMedia)
        ));
    }
}

fn terminal_to_json(
    id: &InvocationId,
    outcome: router_core::TerminalOutcome,
) -> Result<serde_json::Value, CallUpdateError> {
    let result = decode_payload(outcome.result)?;
    Ok(serde_json::json!({
        "type":"terminal",
        "invocation_id":id.to_string(),
        "outcome":format!("{:?}", outcome.outcome).to_lowercase(),
        "cause":outcome.cause.map(|cause| format!("{:?}", cause).to_lowercase()),
        "execution":format!("{:?}", outcome.execution).to_lowercase(),
        "result":result,
        "message":outcome.safe_message,
        "retry_hint":outcome.retry_hint
    }))
}

fn decode_payload(
    payload: Option<router_core::JsonPayload>,
) -> Result<Option<serde_json::Value>, CallUpdateError> {
    payload
        .map(|payload| serde_json::from_slice(&payload.utf8_json))
        .transpose()
        .map_err(|_| CallUpdateError::InvalidJson)
}

fn validate_config_value(name: &str, value: &str, max_bytes: usize) -> PyResult<()> {
    if value.is_empty()
        || value.trim() != value
        || value.len() > max_bytes
        || value.chars().any(char::is_control)
    {
        return Err(PyValueError::new_err(format!(
            "{name} is empty, too long, or contains control characters"
        )));
    }
    Ok(())
}

fn parse_remote_tls(
    endpoint: &str,
    credential_ref: String,
    bearer_token: String,
    ca_pem: Option<&str>,
) -> PyResult<RemoteTls> {
    validate_config_value("endpoint", endpoint, 2048)?;
    validate_config_value("credential_ref", &credential_ref, 2048)?;
    // RFC 6750 b64token. Keep credential contents out of errors.
    let unpadded = bearer_token.trim_end_matches('=');
    if unpadded.is_empty()
        || !unpadded.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'+' | b'/')
        })
    {
        return Err(PyValueError::new_err("invalid remote Bearer credential"));
    }
    let mut endpoint = RemoteEndpoint::parse(endpoint)
        .map_err(|_| PyValueError::new_err("invalid remote TLS endpoint"))?;
    if let Some(ca_pem) = ca_pem {
        endpoint = endpoint.with_ca_pem(ca_pem);
    }
    Ok(RemoteTls {
        endpoint,
        credential: Arc::new(HostCredential {
            reference: credential_ref,
            token: bearer_token,
        }),
    })
}

fn lock_state(
    state: &Arc<Mutex<RouterInstanceState>>,
) -> PyResult<std::sync::MutexGuard<'_, RouterInstanceState>> {
    state
        .lock()
        .map_err(|_| PyRuntimeError::new_err("Router instance state is unavailable"))
}

fn ensure_open(state: &RouterInstanceState) -> PyResult<()> {
    if state.closed {
        Err(PyRuntimeError::new_err("Router instance is closed"))
    } else if state.failed {
        Err(PyRuntimeError::new_err(
            "Router session has failed; close the instance",
        ))
    } else {
        Ok(())
    }
}

fn to_py_err(error: impl std::fmt::Display) -> PyErr {
    PyRuntimeError::new_err(error.to_string())
}

fn uuid_v4() -> PyResult<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| PyRuntimeError::new_err("operating system randomness is unavailable"))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[pyfunction]
fn native_status() -> &'static str {
    "native Router binding loaded"
}

#[pymodule]
fn _router_native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_class::<RouterInstance>()?;
    module.add_class::<CallHandle>()?;
    module.add_class::<routed::RemoteModule>()?;
    module.add_class::<routed::RoutedRouter>()?;
    module.add_class::<routed::RoutedRootHandle>()?;
    module.add_function(wrap_pyfunction!(native_status, module)?)?;
    Ok(())
}
