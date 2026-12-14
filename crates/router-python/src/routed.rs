//! Configured remote modules, with post-Ready Connect events owned by RouteOwner.

use std::net::IpAddr;

use futures_util::{StreamExt, future::join_all, stream::FuturesUnordered};
use router_core::{JsonPayload, OpaqueId, PayloadDigest, PayloadRole};
use router_transport::route_owner::{
    RootHandle, RootRequest, RootStatus, RouteOwner, RouteOwnerLimits, RouteUpdateLimits,
    RouteUpdates,
};
use router_transport::{InvocationBuildError, TransportError};
use tokio::sync::{Semaphore, mpsc, oneshot, watch};
use tokio::time::{Instant, timeout, timeout_at};

use super::*;

const ROUTE_TIMEOUT: Duration = Duration::from_secs(5);
const OWNER_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_HOST_UPDATES: usize = 64;
const MAX_STARTUP_CONNECTS: usize = 2;
// Shared bound for registry-backed roots and legacy parent route scopes.
const MAX_PARENT_SCOPES: usize = 3;

#[derive(Clone)]
#[pyclass(frozen, module = "router_native._router_native")]
pub(super) struct RemoteModule {
    module_id: String,
    capability_id: String,
    operation_id: String,
    remote: RemoteTls,
}

#[pymethods]
impl RemoteModule {
    #[new]
    #[allow(clippy::too_many_arguments)]
    #[pyo3(signature = (module_id, endpoint, capability_id, operation_id, *, credential_ref, bearer_token, ca_pem=None))]
    fn new(
        module_id: String,
        endpoint: &str,
        capability_id: String,
        operation_id: String,
        credential_ref: String,
        bearer_token: String,
        ca_pem: Option<&str>,
    ) -> PyResult<Self> {
        validate_config_value("module_id", &module_id, 128)?;
        validate_config_value("capability_id", &capability_id, 128)?;
        validate_config_value("operation_id", &operation_id, 128)?;
        Ok(Self {
            module_id,
            capability_id,
            operation_id,
            remote: parse_remote_tls(endpoint, credential_ref, bearer_token, ca_pem)?,
        })
    }
}

fn normalized_tls_name(endpoint: &RemoteEndpoint) -> String {
    let host = endpoint.tls_domain();
    match host.parse::<IpAddr>() {
        Ok(address) => address.to_string(),
        Err(_) => host.to_ascii_lowercase(),
    }
}

impl RemoteTls {
    fn connection(&self) -> ModuleConnection {
        ModuleConnection::Remote {
            endpoint: format!(
                "https://{}",
                self.endpoint
                    .uri()
                    .authority()
                    .expect("validated authority")
            ),
            credential_ref: self.credential.reference.clone(),
        }
    }
}

impl RemoteModule {
    fn definition(&self) -> ModuleDefinition {
        ModuleDefinition {
            id: self.module_id.clone(),
            connection: self.remote.connection(),
            allowed_capabilities: BTreeSet::from([self.capability_id.clone()]),
        }
    }

    fn operation(&self) -> Operation {
        Operation {
            module_id: self.module_id.clone(),
            capability_id: self.capability_id.clone(),
            operation_id: self.operation_id.clone(),
        }
    }
}

struct Operation {
    module_id: String,
    capability_id: String,
    operation_id: String,
}

impl Operation {
    fn pin(
        &self,
        startup: &ServingStartup,
        id: InvocationId,
    ) -> PyResult<startup_config::PinnedRouteExecution> {
        startup
            .admit_host_invocation(id, &self.module_id, &self.capability_id, &self.operation_id)
            .map_err(|_| PyRuntimeError::new_err("configured operation is not admitted"))
    }

    fn check_unary(&self, startup: &ServingStartup) -> PyResult<()> {
        let probe = InvocationId::new("routed-startup-check").expect("valid invocation ID");
        let pin = self.pin(startup, probe)?;
        if !pin
            .operation_metadata()
            .is_some_and(|metadata| metadata.output_mode == "unary")
        {
            return Err(PyValueError::new_err(
                "RoutedRouter requires unary operations on configured modules",
            ));
        }
        Ok(())
    }

    fn parent_request(
        &self,
        startup: &ServingStartup,
        id: InvocationId,
        input_json: String,
    ) -> PyResult<(startup_config::PinnedRouteExecution, InvocationRequest)> {
        let pin = self.pin(startup, id)?;
        let input = self.input_payload(&pin, input_json)?;
        let request = InvocationRequest::from_pinned_route(
            &pin,
            &input,
            InvocationTiming::new(None, CANCELLATION_GRACE),
        )
        .map_err(|error| match error {
            InvocationBuildError::InvalidInput(_) => {
                PyValueError::new_err("input does not match configured operation schema")
            }
            _ => PyRuntimeError::new_err("configured unary operation is not admitted"),
        })?;
        Ok((pin, request))
    }

    fn input_payload(
        &self,
        pin: &startup_config::PinnedRouteExecution,
        input_json: String,
    ) -> PyResult<JsonPayload> {
        let (schema_id, profile, digest) = pin
            .target_generation()
            .admitted()
            .schemas()
            .schema_identity(&self.operation_id, PayloadRole::Input)
            .ok_or_else(|| PyRuntimeError::new_err("configured operation has no input schema"))?;
        Ok(JsonPayload {
            utf8_json: input_json.into_bytes(),
            schema_id: schema_id.to_owned(),
            schema_profile: profile.to_owned(),
            schema_digest: Some(PayloadDigest {
                algorithm: "sha-256".into(),
                value: digest.to_vec(),
            }),
        })
    }
}

struct TlsStartup {
    modules: Vec<(String, RemoteTls)>,
    snapshot: ValidatedSnapshot,
}

impl TlsStartup {
    fn new(modules: Vec<(String, RemoteTls)>, snapshot: ValidatedSnapshot) -> PyResult<Self> {
        let mut ids = BTreeSet::new();
        let mut tls_names = BTreeSet::new();
        for (id, remote) in &modules {
            if !ids.insert(id) {
                return Err(PyValueError::new_err(
                    "RoutedRouter requires distinct module IDs",
                ));
            }
            if !tls_names.insert(normalized_tls_name(&remote.endpoint)) {
                return Err(PyValueError::new_err(
                    "RoutedRouter requires distinct TLS endpoint names",
                ));
            }
            if !snapshot
                .module(id)
                .is_some_and(|module| module.definition.connection == remote.connection())
            {
                return Err(PyValueError::new_err(
                    "TLS module does not match the configured connection",
                ));
            }
        }
        if modules.is_empty() || modules.len() != snapshot.config().modules().len() {
            return Err(PyValueError::new_err(
                "TLS modules must cover the configured module set",
            ));
        }
        Ok(Self { modules, snapshot })
    }
}

struct Configuration {
    startup: TlsStartup,
    source: Operation,
    host_version: Option<String>,
    operations: Vec<Operation>,
}

impl Configuration {
    fn new(source: &RemoteModule, target: &RemoteModule, route_id: String) -> PyResult<Self> {
        Self::from_modules(
            &[source, target],
            vec![RouteDefinition {
                id: route_id,
                source_module: source.module_id.clone(),
                source_operation: source.operation_id.clone(),
                target_module: target.module_id.clone(),
                target_capability: target.capability_id.clone(),
                target_operation: target.operation_id.clone(),
            }],
            source.operation(),
            None,
        )
    }

    fn from_modules(
        modules: &[&RemoteModule],
        routes: Vec<RouteDefinition>,
        source: Operation,
        host_version: Option<String>,
    ) -> PyResult<Self> {
        let mut by_id = BTreeMap::new();
        for module in modules {
            if by_id.insert(module.module_id.as_str(), *module).is_some() {
                return Err(PyValueError::new_err(
                    "RoutedRouter requires distinct module IDs",
                ));
            }
        }
        if !by_id.get(source.module_id.as_str()).is_some_and(|module| {
            module.capability_id == source.capability_id
                && module.operation_id == source.operation_id
        }) {
            return Err(PyValueError::new_err("host entrypoint is not configured"));
        }
        for route in &routes {
            validate_config_value("route_id", &route.id, 128)?;
            if !by_id
                .get(route.source_module.as_str())
                .is_some_and(|module| module.operation_id == route.source_operation)
                || !by_id
                    .get(route.target_module.as_str())
                    .is_some_and(|module| {
                        module.capability_id == route.target_capability
                            && module.operation_id == route.target_operation
                    })
            {
                return Err(PyValueError::new_err(
                    "route references an unconfigured module or operation",
                ));
            }
        }
        let provenance = SourceProvenance::builtin();
        let snapshot = startup_config::resolve_startup(
            vec![],
            CliOverrides {
                modules: modules
                    .iter()
                    .map(|module| ModuleChange::Add(module.definition()))
                    .collect(),
                routes: routes.into_iter().map(RouteChange::Add).collect(),
                ..Default::default()
            },
            provenance.clone(),
            vec![],
            provenance,
        )
        .map_err(|_| PyValueError::new_err("invalid routed module or route configuration"))?;
        Ok(Self {
            startup: TlsStartup::new(
                modules
                    .iter()
                    .map(|module| (module.module_id.clone(), module.remote.clone()))
                    .collect(),
                snapshot,
            )?,
            source,
            host_version,
            operations: modules.iter().map(|module| module.operation()).collect(),
        })
    }
}

#[derive(FromPyObject)]
struct HostInput {
    module_id: String,
    capability_id: String,
    operation_id: String,
    operation_version: String,
}

#[derive(FromPyObject)]
struct RouteInput {
    route_id: String,
    source_module: String,
    source_operation: String,
    target_module: String,
    target_capability: String,
    target_operation: String,
}

impl From<RouteInput> for RouteDefinition {
    fn from(route: RouteInput) -> Self {
        Self {
            id: route.route_id,
            source_module: route.source_module,
            source_operation: route.source_operation,
            target_module: route.target_module,
            target_capability: route.target_capability,
            target_operation: route.target_operation,
        }
    }
}

type ShutdownResult = watch::Receiver<Option<Result<(), String>>>;

enum State {
    Configured(Box<Configuration>),
    Started {
        commands: mpsc::Sender<HostCommand>,
        ready: watch::Receiver<bool>,
        done: ShutdownResult,
    },
    Closed(Option<ShutdownResult>),
}

struct Control {
    state: Mutex<State>,
    stop: watch::Sender<bool>,
    diagnostics: Option<Arc<DiagnosticSink>>,
}

impl Control {
    fn lock(&self) -> PyResult<std::sync::MutexGuard<'_, State>> {
        self.state
            .lock()
            .map_err(|_| PyRuntimeError::new_err("RoutedRouter state is unavailable"))
    }

    async fn connect(&self, duration: Duration) -> PyResult<()> {
        let (startup, mut published) = {
            let mut state = self.lock()?;
            match &*state {
                State::Configured(_) => {}
                State::Started {
                    ready, commands, ..
                } if *ready.borrow() && !commands.is_closed() => return Ok(()),
                State::Started { .. } => {
                    return Err(PyRuntimeError::new_err(
                        "RoutedRouter has already attempted to connect",
                    ));
                }
                State::Closed(_) => return Err(PyRuntimeError::new_err("RoutedRouter is closed")),
            }
            let (commands, command_rx) = mpsc::channel(8);
            let (ready, ready_rx) = watch::channel(false);
            let (done, done_rx) = watch::channel(None);
            let (complete, startup) = oneshot::channel();
            let State::Configured(configuration) = std::mem::replace(
                &mut *state,
                State::Started {
                    commands,
                    ready: ready_rx.clone(),
                    done: done_rx,
                },
            ) else {
                unreachable!("configuration reserved under state lock")
            };
            let stop = self.stop.subscribe();
            let diagnostics = self.diagnostics.clone();
            tokio::spawn(async move {
                let result = supervise(
                    *configuration,
                    duration,
                    command_rx,
                    ready,
                    stop,
                    complete,
                    diagnostics,
                )
                .await;
                done.send_replace(Some(result));
            });
            (startup, ready_rx)
        };
        startup
            .await
            .map_err(|_| PyRuntimeError::new_err("RoutedRouter startup task failed"))??;
        published
            .wait_for(|ready| *ready)
            .await
            .map_err(|_| not_serving())?;
        Ok(())
    }

    async fn close(&self) -> PyResult<()> {
        let done = {
            let mut state = self.lock()?;
            self.stop.send_replace(true);
            match &*state {
                State::Closed(done) => done.clone(),
                _ => {
                    let done = match &*state {
                        State::Started { done, .. } => Some(done.clone()),
                        _ => None,
                    };
                    *state = State::Closed(done.clone());
                    done
                }
            }
        };
        if let Some(mut done) = done {
            done.wait_for(Option::is_some)
                .await
                .map_err(|_| PyRuntimeError::new_err("RoutedRouter shutdown task failed"))?
                .clone()
                .expect("shutdown completed")
                .map_err(PyRuntimeError::new_err)?;
        }
        Ok(())
    }

    fn commands(&self) -> PyResult<mpsc::Sender<HostCommand>> {
        match &*self.lock()? {
            State::Started {
                commands, ready, ..
            } if *ready.borrow() && !commands.is_closed() => Ok(commands.clone()),
            State::Closed(_) => Err(PyRuntimeError::new_err("RoutedRouter is closed")),
            _ => Err(PyRuntimeError::new_err("RoutedRouter is not ready")),
        }
    }
}

#[pyclass(module = "router_native._router_native")]
pub(super) struct RoutedRouter {
    control: Arc<Control>,
}

#[pymethods]
impl RoutedRouter {
    #[new]
    #[pyo3(signature = (source, target, route_id, *, diagnostics_capacity=None))]
    fn new(
        source: &RemoteModule,
        target: &RemoteModule,
        route_id: String,
        diagnostics_capacity: Option<usize>,
    ) -> PyResult<Self> {
        let configuration = Configuration::new(source, target, route_id)?;
        Self::with_configuration(configuration, diagnostics_capacity)
    }

    #[staticmethod]
    #[pyo3(signature = (modules, routes, host, *, diagnostics_capacity=None))]
    fn from_configured(
        modules: Vec<PyRef<'_, RemoteModule>>,
        routes: Vec<RouteInput>,
        host: HostInput,
        diagnostics_capacity: Option<usize>,
    ) -> PyResult<Self> {
        validate_config_value("operation_version", &host.operation_version, 64)?;
        let configuration = Configuration::from_modules(
            &modules.iter().map(|module| &**module).collect::<Vec<_>>(),
            routes.into_iter().map(RouteDefinition::from).collect(),
            Operation {
                module_id: host.module_id,
                capability_id: host.capability_id,
                operation_id: host.operation_id,
            },
            Some(host.operation_version),
        )?;
        Self::with_configuration(configuration, diagnostics_capacity)
    }

    fn drain_diagnostics(&self) -> PyResult<Option<String>> {
        diagnostics::drain(self.control.diagnostics.as_deref())
    }

    #[pyo3(signature = (timeout_seconds=None))]
    fn connect<'py>(
        &self,
        py: Python<'py>,
        timeout_seconds: Option<f64>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let seconds = timeout_seconds.unwrap_or(DEFAULT_HANDSHAKE_TIMEOUT.as_secs_f64());
        if !seconds.is_finite() || seconds <= 0.0 || seconds > 300.0 {
            return Err(PyValueError::new_err(
                "timeout_seconds must be between 0 and 300",
            ));
        }
        let control = self.control.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            control.connect(Duration::from_secs_f64(seconds)).await
        })
    }

    fn invoke<'py>(&self, py: Python<'py>, input_json: String) -> PyResult<Bound<'py, PyAny>> {
        validate_input_json(&input_json)?;
        let control = self.control.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let commands = control.commands()?;
            let (reply, result) = oneshot::channel();
            commands
                .try_send(HostCommand::Invoke { input_json, reply })
                .map_err(command_error)?;
            let (invocation_id, updates) = result.await.map_err(|_| not_serving())??;
            Python::attach(|py| {
                Py::new(
                    py,
                    RoutedCallHandle {
                        invocation_id,
                        commands,
                        updates: Arc::new(tokio::sync::Mutex::new(updates)),
                    },
                )
            })
        })
    }

    #[pyo3(signature = (input_json, *, timeout_seconds=None))]
    fn start_root<'py>(
        &self,
        py: Python<'py>,
        input_json: String,
        timeout_seconds: Option<f64>,
    ) -> PyResult<Bound<'py, PyAny>> {
        validate_input_json(&input_json)?;
        let duration = match timeout_seconds {
            Some(seconds) => Duration::try_from_secs_f64(seconds)
                .ok()
                .filter(|duration| !duration.is_zero() && seconds <= ROUTE_TIMEOUT.as_secs_f64())
                .ok_or_else(|| PyValueError::new_err("root timeout_seconds must be in (0, 5]"))?,
            None => ROUTE_TIMEOUT,
        };
        let control = self.control.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let (reply, result) = oneshot::channel();
            control
                .commands()?
                .try_send(HostCommand::StartRoot {
                    input_json,
                    duration,
                    reply,
                })
                .map_err(command_error)?;
            let handle = result.await.map_err(|_| not_serving())??;
            Python::attach(|py| Py::new(py, RoutedRootHandle(handle)))
        })
    }

    fn root_status<'py>(
        &self,
        py: Python<'py>,
        handle: &RoutedRootHandle,
    ) -> PyResult<Bound<'py, PyAny>> {
        let control = self.control.clone();
        let handle = handle.0.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let (reply, result) = oneshot::channel();
            control
                .commands()?
                .try_send(HostCommand::RootStatus {
                    handle: handle.clone(),
                    reply,
                })
                .map_err(command_error)?;
            let RootStatus { state, outcome } = result.await.map_err(|_| not_serving())??;
            let id = handle.invocation_id();
            let outcome = outcome
                .map(|outcome| terminal_to_json(id, outcome))
                .transpose()
                .map_err(|error| error.into_py_err(id.as_str()))?;
            Ok(serde_json::json!({
                "state": format!("{state:?}").to_lowercase(),
                "outcome": outcome,
            })
            .to_string())
        })
    }

    fn cancel_root<'py>(
        &self,
        py: Python<'py>,
        handle: &RoutedRootHandle,
    ) -> PyResult<Bound<'py, PyAny>> {
        let control = self.control.clone();
        let handle = handle.0.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let (reply, result) = oneshot::channel();
            control
                .commands()?
                .try_send(HostCommand::CancelRoot { handle, reply })
                .map_err(command_error)?;
            result.await.map_err(|_| not_serving())?
        })
    }

    fn close<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let control = self.control.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move { control.close().await })
    }
}

fn validate_input_json(input_json: &str) -> PyResult<()> {
    if input_json.len() > MAX_JSON_PAYLOAD_BYTES {
        return Err(PyValueError::new_err(
            "payload exceeds the 1 MiB inline limit",
        ));
    }
    if !serde_json::from_str::<serde_json::Value>(input_json).is_ok_and(|value| value.is_object()) {
        return Err(PyValueError::new_err(
            "input_json must contain a valid JSON object",
        ));
    }
    Ok(())
}

impl RoutedRouter {
    fn with_configuration(
        configuration: Configuration,
        diagnostics_capacity: Option<usize>,
    ) -> PyResult<Self> {
        Ok(Self {
            control: Arc::new(Control {
                state: Mutex::new(State::Configured(Box::new(configuration))),
                stop: watch::channel(false).0,
                diagnostics: diagnostics::sink(diagnostics_capacity)?,
            }),
        })
    }
}

impl Drop for RoutedRouter {
    fn drop(&mut self) {
        self.control.stop.send_replace(true);
    }
}

fn not_serving() -> PyErr {
    PyRuntimeError::new_err("RoutedRouter is no longer serving")
}

fn command_error(error: mpsc::error::TrySendError<HostCommand>) -> PyErr {
    match error {
        mpsc::error::TrySendError::Closed(_) => not_serving(),
        mpsc::error::TrySendError::Full(_) => {
            PyRuntimeError::new_err("RoutedRouter command queue is full")
        }
    }
}

#[pyclass(module = "router_native._router_native")]
struct RoutedCallHandle {
    invocation_id: InvocationId,
    commands: mpsc::Sender<HostCommand>,
    updates: Arc<tokio::sync::Mutex<CallUpdates>>,
}

#[pymethods]
impl RoutedCallHandle {
    #[getter]
    fn invocation_id(&self) -> &str {
        self.invocation_id.as_str()
    }

    fn cancel<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let commands = self.commands.clone();
        let id = self.invocation_id.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            let (reply, result) = oneshot::channel();
            match commands.try_send(HostCommand::Cancel { id, reply }) {
                Ok(()) => result.await.unwrap_or(Ok(())),
                Err(mpsc::error::TrySendError::Closed(_)) => Ok(()),
                Err(error) => Err(command_error(error)),
            }
        })
    }

    fn next_update<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let updates = self.updates.clone();
        let id = self.invocation_id.clone();
        pyo3_async_runtimes::tokio::future_into_py(py, async move {
            updates
                .lock()
                .await
                .next(&id)
                .await
                .map_err(|error| error.into_py_err(id.as_str()))
        })
    }
}

enum HostCommand {
    Invoke {
        input_json: String,
        reply: oneshot::Sender<PyResult<(InvocationId, CallUpdates)>>,
    },
    Cancel {
        id: InvocationId,
        reply: oneshot::Sender<PyResult<()>>,
    },
    StartRoot {
        input_json: String,
        duration: Duration,
        reply: oneshot::Sender<PyResult<RootHandle>>,
    },
    RootStatus {
        handle: RootHandle,
        reply: oneshot::Sender<PyResult<RootStatus>>,
    },
    CancelRoot {
        handle: RootHandle,
        reply: oneshot::Sender<PyResult<()>>,
    },
}

/// Local root capability issued by a RoutedRouter. IDs are informational.
#[pyclass(frozen, name = "RootHandle", module = "router_native._router_native")]
pub(super) struct RoutedRootHandle(RootHandle);

#[pymethods]
impl RoutedRootHandle {
    #[getter]
    fn runtime_id(&self) -> &str {
        self.0.runtime_id().as_str()
    }

    #[getter]
    fn task_id(&self) -> &str {
        self.0.task_id().as_str()
    }

    #[getter]
    fn invocation_id(&self) -> &str {
        self.0.invocation_id().as_str()
    }
}

struct CallUpdates {
    prefix: mpsc::Receiver<QueuedUpdate>,
    terminal: Option<oneshot::Receiver<Result<QueuedUpdate, CallUpdateError>>>,
}

impl CallUpdates {
    async fn next(&mut self, id: &InvocationId) -> Result<String, CallUpdateError> {
        if let Some(update) = self.prefix.recv().await {
            return Ok(update.json);
        }
        // Poll by reference so cancelling next_update cannot consume the terminal.
        if let Some(terminal) = &mut self.terminal {
            let end = terminal.await;
            self.terminal = None;
            match end {
                Ok(Ok(update)) => return Ok(update.json),
                Ok(Err(error)) => return Err(error),
                Err(_) => {}
            }
        }
        Ok(serde_json::json!({"type":"closed", "invocation_id":id.as_str()}).to_string())
    }
}

struct Parent {
    id: InvocationId,
    runtime_id: OpaqueId,
    prefix: Option<mpsc::Sender<QueuedUpdate>>,
    terminal: oneshot::Sender<Result<QueuedUpdate, CallUpdateError>>,
}

impl Parent {
    fn new(id: InvocationId, runtime_id: OpaqueId) -> (Self, CallUpdates) {
        let (prefix, prefix_rx) = mpsc::channel(MAX_HOST_UPDATES);
        let (terminal, terminal_rx) = oneshot::channel();
        (
            Self {
                id,
                runtime_id,
                prefix: Some(prefix),
                terminal,
            },
            CallUpdates {
                prefix: prefix_rx,
                terminal: Some(terminal_rx),
            },
        )
    }
}

struct Serving {
    source: Operation,
    startup: ServingStartup,
    sender: ConnectSender,
    updates: Option<RouteUpdates>,
}

async fn open_ready(
    module_id: &str,
    remote: &RemoteTls,
    snapshot: &ValidatedSnapshot,
    session: &mut Option<ConnectSession>,
    transport: &ConnectTransport,
) -> PyResult<()> {
    let authenticated = router_connector::connect_remote(
        &remote.endpoint,
        &remote.credential.reference,
        remote.credential.as_ref(),
        ConnectTimeouts::default(),
    )
    .await
    .map_err(to_py_err)?;
    let opened = session.insert(open_authenticated(
        transport,
        authenticated,
        connect_handshake(module_id)?,
        format!("generation-{}", uuid_v4()?),
        connect_runtime(snapshot, module_id, &[])?,
    ));
    wait_ready(opened).await?;
    // The host binds a distinct TLS name to each module. The connector
    // authenticated the name and certificate chain on this exact Connect channel;
    // the Bearer token only authenticates us to the peer.
    opened.bind_verified_route_peer().await.map_err(to_py_err)?;
    // Validate configured operations before transfer so descriptor mismatches
    // are rolled back and joined from the supervisor's still-owned slot.
    let admitted = opened
        .sender
        .admitted_generation()
        .await
        .ok_or_else(|| to_py_err(TransportError::NotReady))?;
    snapshot
        .validate_admitted_generation(module_id, &admitted)
        .map_err(to_py_err)
}

async fn attach_configured(
    config: Configuration,
    owner: &RouteOwner,
    opening: &mut [Option<ConnectSession>],
    diagnostics: Option<&Arc<DiagnosticSink>>,
) -> PyResult<Serving> {
    let Configuration {
        startup,
        source,
        host_version,
        operations,
    } = config;
    let TlsStartup { modules, snapshot } = startup;
    let transport = diagnostics::transport(diagnostics)?.with_route_requests();
    let limits = RouteUpdateLimits::new(MAX_HOST_UPDATES, MAX_CALL_UPDATE_BYTES as usize)
        .map_err(to_py_err)?;
    let mut host = None;
    {
        // Futures borrow the supervisor's slots; dropping the startup future
        // preserves any sessions still waiting for Ready. Completed handoffs
        // belong to RouteOwner. ConnectSession's Drop cancels a handoff that
        // fails or is interrupted before registration.
        let mut modules = modules.into_iter().zip(opening);
        let mut pending = FuturesUnordered::new();
        loop {
            while pending.len() < MAX_STARTUP_CONNECTS {
                let Some(((id, remote), slot)) = modules.next() else {
                    break;
                };
                let (snapshot, transport) = (&snapshot, &transport);
                pending.push(async move {
                    open_ready(&id, &remote, snapshot, slot, transport).await?;
                    Ok::<_, PyErr>((id, slot))
                });
            }
            let Some(opened) = pending.next().await else {
                break;
            };
            let (id, slot) = opened?;
            let session = slot.take().expect("Ready session");
            if id == source.module_id {
                let sender = session.sender.clone();
                let (_, updates) = owner
                    .attach_with_updates(&id, session, limits)
                    .await
                    .map_err(to_py_err)?;
                host = Some((sender, updates));
            } else {
                owner.attach(&id, session).await.map_err(to_py_err)?;
            }
        }
    }
    let generation =
        ConfigGenerationId::new(format!("config-{}", uuid_v4()?)).map_err(to_py_err)?;
    let startup = owner.admit_startup(generation).await.map_err(to_py_err)?;
    for operation in operations {
        operation.check_unary(&startup)?;
    }
    if let Some(version) = host_version {
        let probe = InvocationId::new("routed-startup-check").expect("valid invocation ID");
        if !source
            .pin(&startup, probe)?
            .operation_metadata()
            .is_some_and(|metadata| metadata.semantic_version == version)
        {
            return Err(PyValueError::new_err(
                "host operation version does not match the Ready descriptor",
            ));
        }
    }
    let (sender, updates) = host.expect("admitted host module is attached");
    Ok(Serving {
        source,
        startup,
        sender,
        updates: Some(updates),
    })
}

async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|value| *value).await;
}

fn route_owner(
    startup: &TlsStartup,
    diagnostics: Option<Arc<DiagnosticSink>>,
) -> Result<RouteOwner, TransportError> {
    RouteOwner::new_with_diagnostics(
        startup.snapshot.clone(),
        RouteOwnerLimits {
            max_sessions: startup.modules.len(),
            max_scopes: MAX_PARENT_SCOPES,
            max_requests: MAX_SESSION_INVOCATIONS,
            max_dispatches: 1,
            timeout: ROUTE_TIMEOUT,
        },
        diagnostics,
    )
}

async fn supervise(
    config: Configuration,
    duration: Duration,
    mut commands: mpsc::Receiver<HostCommand>,
    ready: watch::Sender<bool>,
    mut stop: watch::Receiver<bool>,
    mut complete: oneshot::Sender<PyResult<()>>,
    diagnostics: Option<Arc<DiagnosticSink>>,
) -> Result<(), String> {
    let deadline = Instant::now() + duration;
    let mut owner = match route_owner(&config.startup, diagnostics.clone()) {
        Ok(owner) => owner,
        Err(error) => {
            let _ = complete.send(Err(to_py_err(error)));
            return Ok(());
        }
    };
    let mut opening: Vec<_> = (0..config.startup.modules.len()).map(|_| None).collect();
    let startup = tokio::select! {
        biased;
        _ = stopped(&mut stop) => Err(PyRuntimeError::new_err("RoutedRouter closed during connect")),
        _ = complete.closed() => Err(PyRuntimeError::new_err("RoutedRouter connect was cancelled")),
        result = timeout_at(deadline, attach_configured(config, &owner, &mut opening, diagnostics.as_ref())) => {
            result.unwrap_or_else(|_| Err(PyRuntimeError::new_err("RoutedRouter startup timed out")))
        }
    };
    let startup_error = match startup {
        Ok(serving) if !*stop.borrow() => {
            if complete.send(Ok(())).is_ok() {
                ready.send_replace(true);
                serve(&owner, serving, &mut commands, &mut stop).await;
            }
            None
        }
        Ok(_) => Some((
            complete,
            PyRuntimeError::new_err("RoutedRouter closed during connect"),
        )),
        Err(error) => Some((complete, error)),
    };
    ready.send_replace(false);
    commands.close();
    drop(commands);
    let (owner_result, unattached_results) = tokio::join!(
        timeout(OWNER_SHUTDOWN_TIMEOUT, owner.close()),
        join_all(opening.into_iter().flatten().map(join_connect)),
    );
    let cleanup = owner_result
        .map_err(|_| "RoutedRouter owner shutdown timed out".to_owned())
        .and_then(|()| unattached_results.into_iter().collect());
    if let Some((complete, error)) = startup_error {
        let _ = complete.send(Err(error));
    }
    cleanup
}

async fn serve(
    owner: &RouteOwner,
    mut serving: Serving,
    commands: &mut mpsc::Receiver<HostCommand>,
    stop: &mut watch::Receiver<bool>,
) {
    let prefix_budget = Arc::new(Semaphore::new(MAX_CALL_UPDATE_BYTES as usize));
    let terminal_budget = Arc::new(Semaphore::new(MAX_TERMINAL_CACHE_BYTES));
    let mut active = None;
    let mut started = 0;
    loop {
        tokio::select! {
            biased;
            _ = stopped(stop) => break,
            update = async { serving.updates.as_mut().expect("enabled updates").recv().await },
                if serving.updates.is_some() => match update {
                Ok(update) => publish_update(&mut active, update, &prefix_budget, &terminal_budget),
                // No call can be correlated safely after the subscription ends.
                // Dropping the active parent closes its stream without fabricating a terminal.
                // The registry still tracks roots and retains their outcomes.
                Err(_) => {
                    active = None;
                    serving.updates = None;
                }
            },
            command = commands.recv() => match command {
                Some(HostCommand::Invoke { input_json, reply }) => {
                    if reply.is_closed() { continue; }
                    if serving.updates.is_none() {
                        let _ = reply.send(Err(not_serving()));
                        continue;
                    }
                    if active.is_some() {
                        let _ = reply.send(Err(PyRuntimeError::new_err("RoutedRouter already has an active parent")));
                        continue;
                    }
                    if started >= MAX_SESSION_INVOCATIONS {
                        let _ = reply.send(Err(PyRuntimeError::new_err("session invocation limit reached")));
                        continue;
                    }
                    // Losing any required session must prevent new host calls.
                    let generation = serving.startup.config_generation_id().clone();
                    let admitted = tokio::select! {
                        biased;
                        _ = stopped(stop) => break,
                        result = timeout(ROUTE_TIMEOUT, owner.admit_startup(generation)) => result,
                    };
                    if !matches!(admitted, Ok(Ok(_))) {
                        let _ = reply.send(Err(not_serving()));
                        serving.updates = None;
                        continue;
                    }
                    if reply.is_closed() { continue; }
                    // Once dispatch begins, let RouteOwner finish publishing
                    // the scope even if the invoking Python await is dropped.
                    let result = tokio::select! {
                        biased;
                        _ = stopped(stop) => break,
                        result = start_parent(owner, &serving, input_json) => result,
                    };
                    match result {
                        Ok((parent, updates)) => {
                            started += 1;
                            let id = parent.id.clone();
                            active = Some(parent);
                            if reply.send(Ok((id, updates))).is_err() {
                                // A send can win a race with cancellation of the invoking await.
                                // Keep tracking its terminal and do not open a second parent.
                                let parent = active.as_ref().expect("active parent");
                                tokio::select! {
                                    biased;
                                    _ = stopped(stop) => break,
                                    _ = cancel_parent(owner, &serving.sender, parent) => {},
                                }
                            }
                        }
                        Err(error) => { let _ = reply.send(Err(error)); }
                    }
                }
                Some(HostCommand::Cancel { id, reply }) => {
                    let result = if let Some(parent) = active.as_ref().filter(|parent| parent.id == id) {
                        tokio::select! {
                            biased;
                            _ = stopped(stop) => break,
                            result = cancel_parent(owner, &serving.sender, parent) => result,
                        }
                    } else { Ok(()) };
                    let _ = reply.send(result);
                }
                Some(HostCommand::StartRoot { input_json, duration, reply }) => {
                    if reply.is_closed() { continue; }
                    let result = tokio::select! {
                        biased;
                        _ = stopped(stop) => break,
                        result = start_root(owner, &serving, input_json, duration) => result,
                    };
                    // An accepted root belongs to the owner even if the waiter went away.
                    let _ = reply.send(result);
                }
                Some(HostCommand::RootStatus { handle, reply }) => {
                    let _ = reply.send(owner.root_status(&handle).map_err(to_py_err));
                }
                Some(HostCommand::CancelRoot { handle, reply }) => {
                    let result = tokio::select! {
                        biased;
                        _ = stopped(stop) => break,
                        result = owner.cancel_root(&handle) => result.map_err(to_py_err),
                    };
                    let _ = reply.send(result);
                }
                None => break,
            },
        }
    }
}

async fn start_root(
    owner: &RouteOwner,
    serving: &Serving,
    input_json: String,
    duration: Duration,
) -> PyResult<RootHandle> {
    let host = &serving.source;
    let probe = InvocationId::new("routed-root-input").expect("valid invocation ID");
    let pin = host.pin(&serving.startup, probe)?;
    let input = host.input_payload(&pin, input_json)?;
    owner
        .start_root(RootRequest {
            module_id: &host.module_id,
            capability_id: &host.capability_id,
            operation_id: &host.operation_id,
            input: &input,
            timeout: duration,
        })
        .await
        .map_err(to_py_err)
}

async fn start_parent(
    owner: &RouteOwner,
    serving: &Serving,
    input_json: String,
) -> PyResult<(Parent, CallUpdates)> {
    let id = InvocationId::new(format!("py-routed-{}", uuid_v4()?)).map_err(to_py_err)?;
    let runtime_id = OpaqueId::new(format!("py-runtime-{}", uuid_v4()?)).map_err(to_py_err)?;
    let (pin, request) = serving
        .source
        .parent_request(&serving.startup, id.clone(), input_json)?;
    owner
        .start_parent(&serving.sender, &pin, request, runtime_id.clone())
        .await
        .map_err(to_py_err)?;
    Ok(Parent::new(id, runtime_id))
}

async fn cancel_parent(
    owner: &RouteOwner,
    sender: &ConnectSender,
    parent: &Parent,
) -> PyResult<()> {
    timeout(ROUTE_TIMEOUT, async {
        owner.revoke_runtime(&parent.runtime_id).await;
        match sender
            .send(Command::Cancel {
                invocation_id: parent.id.clone(),
                reason: "host_cancelled".into(),
            })
            .await
        {
            Ok(())
            | Err(TransportError::Runtime(router_core::RuntimeFrameError::InvalidTransition)) => {
                Ok(())
            }
            Err(error) => Err(to_py_err(error)),
        }
    })
    .await
    .map_err(|_| PyRuntimeError::new_err("cancel delivery timed out"))?
}

fn publish_update(
    active: &mut Option<Parent>,
    update: InvocationUpdate,
    prefix_budget: &Arc<Semaphore>,
    terminal_budget: &Arc<Semaphore>,
) {
    let Some(parent) = active else {
        return;
    };
    let terminal = matches!(update, InvocationUpdate::Terminal { .. });
    let update = Box::new(ConnectRuntimeUpdate::Invocation(update));
    if update_invocation_id(&update).as_deref() != Some(parent.id.as_str()) {
        return;
    }
    let encode = |budget| {
        let json = update_to_json(update, parent.id.as_str())?.to_string();
        queued_update(budget, json).ok_or(CallUpdateError::Overflow)
    };
    if terminal {
        let encoded = encode(terminal_budget);
        let parent = active.take().expect("matching active parent");
        let _ = parent.terminal.send(encoded);
    } else if let Some(prefix) = &parent.prefix {
        if !encode(prefix_budget).is_ok_and(|update| prefix.try_send(update).is_ok()) {
            // A slow consumer loses its remaining nonterminal prefix. Keep the
            // first terminal separately, even if the prefix buffer is full.
            parent.prefix = None;
        }
    }
}

#[cfg(test)]
mod startup_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use router_core::{ExecutionKnowledge, OutcomeKind, TerminalDisposition, TerminalOutcome};

    fn terminal(id: &InvocationId, message: &str) -> InvocationUpdate {
        InvocationUpdate::Terminal {
            invocation_id: id.clone(),
            disposition: TerminalDisposition::Applied,
            outcome: TerminalOutcome {
                outcome: OutcomeKind::Succeeded,
                cause: None,
                execution: ExecutionKnowledge::Completed,
                result: None,
                safe_message: Some(message.into()),
                diagnostic_id: None,
                retry_hint: false,
                target_code_namespace: None,
                target_code: None,
            },
        }
    }

    #[test]
    fn tls_name_ignores_scheme_port_case_and_ipv6_spelling() {
        let name = |s| normalized_tls_name(&RemoteEndpoint::parse(s).unwrap());
        assert_eq!(
            name("grpcs://MODULE.example:5001"),
            name("https://module.example")
        );
        assert_eq!(
            name("https://[0:0:0:0:0:0:0:1]:5002"),
            name("https://[::1]:5001")
        );
        assert_ne!(name("https://localhost"), name("https://127.0.0.1"));
    }

    #[tokio::test]
    async fn parent_retains_first_terminal_after_prefix_overflow() {
        let id = InvocationId::new("parent").unwrap();
        let (parent, mut updates) = Parent::new(id.clone(), OpaqueId::new("runtime").unwrap());
        let mut active = Some(parent);
        let prefix_budget = Arc::new(Semaphore::new(MAX_CALL_UPDATE_BYTES as usize));
        let terminal_budget = Arc::new(Semaphore::new(MAX_TERMINAL_CACHE_BYTES));
        let mut publish =
            |update| publish_update(&mut active, update, &prefix_budget, &terminal_budget);
        for _ in 0..MAX_HOST_UPDATES + 1 {
            publish(InvocationUpdate::Accepted(id.clone()));
        }
        let other = InvocationId::new("unrelated").unwrap();
        publish(terminal(&other, "unrelated"));
        publish(terminal(&id, "first"));
        publish(terminal(&id, "duplicate"));
        assert!(active.is_none());

        for _ in 0..MAX_HOST_UPDATES {
            let update: serde_json::Value =
                serde_json::from_str(&updates.next(&id).await.unwrap()).unwrap();
            assert_eq!(update["type"], "accepted");
            assert_eq!(update["invocation_id"], id.as_str());
        }
        let end: serde_json::Value =
            serde_json::from_str(&updates.next(&id).await.unwrap()).unwrap();
        assert_eq!(end["type"], "terminal");
        assert_eq!(end["message"], "first");
        assert_eq!(end["invocation_id"], id.as_str());
        let closed: serde_json::Value =
            serde_json::from_str(&updates.next(&id).await.unwrap()).unwrap();
        assert_eq!(
            closed,
            serde_json::json!({"type":"closed", "invocation_id":id.as_str()})
        );
    }

    #[tokio::test]
    async fn abandoned_parent_stream_closes_without_terminal() {
        let id = InvocationId::new("parent").unwrap();
        let (parent, mut updates) = Parent::new(id.clone(), OpaqueId::new("runtime").unwrap());
        drop(parent);
        let closed: serde_json::Value =
            serde_json::from_str(&updates.next(&id).await.unwrap()).unwrap();
        assert_eq!(
            closed,
            serde_json::json!({"type":"closed", "invocation_id":id.as_str()})
        );
    }
}
