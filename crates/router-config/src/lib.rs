use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

mod route_admission;

pub use route_admission::{AdmittedRouteRequest, RouteAdmissionError, TrustedRouteSource};
pub use router_core::OpaqueId as ConfigGenerationId;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConfigErrorCategory {
    Parse,
    DuplicateField,
    UnknownField,
    DuplicateId,
    MissingField,
    InvalidValue,
    InvalidReference,
    LimitExceeded,
    AmbiguousPath,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigError {
    pub category: ConfigErrorCategory,
    pub source: Box<SourceProvenance>,
    pub field_path: String,
    pub message: String,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:?} at {}:{}: {}",
            self.category, self.source.name, self.field_path, self.message
        )
    }
}

impl std::error::Error for ConfigError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SourceKind {
    BuiltIn,
    File,
    Cli,
    Environment,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceProvenance {
    pub kind: SourceKind,
    pub name: String,
    pub owner_file: Option<PathBuf>,
    pub base_directory: Option<PathBuf>,
}

impl SourceProvenance {
    pub fn builtin() -> Self {
        Self {
            kind: SourceKind::BuiltIn,
            name: "built-in defaults".into(),
            owner_file: None,
            base_directory: None,
        }
    }
    pub fn file(name: impl Into<String>, owner_file: impl Into<PathBuf>) -> Self {
        Self {
            kind: SourceKind::File,
            name: name.into(),
            owner_file: Some(owner_file.into()),
            base_directory: None,
        }
    }
    pub fn cli(name: impl Into<String>, base_directory: Option<PathBuf>) -> Self {
        Self {
            kind: SourceKind::Cli,
            name: name.into(),
            owner_file: None,
            base_directory,
        }
    }
    pub fn environment(name: impl Into<String>, base_directory: Option<PathBuf>) -> Self {
        Self {
            kind: SourceKind::Environment,
            name: name.into(),
            owner_file: None,
            base_directory,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawConfig {
    #[serde(default)]
    pub modules: Vec<ModuleChange>,
    #[serde(default)]
    pub routes: Vec<RouteChange>,
    #[serde(default)]
    pub model: Option<ModelSettings>,
    #[serde(default)]
    pub limits: Option<Limits>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleDefinition {
    pub id: String,
    pub connection: ModuleConnection,
    #[serde(default)]
    pub allowed_capabilities: BTreeSet<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ModuleConnection {
    Local {
        program: PathBuf,
        #[serde(default)]
        argv: Vec<String>,
        #[serde(default)]
        working_directory: Option<PathBuf>,
    },
    /// A host-managed, already running module. Not accepted in config files.
    #[serde(skip)]
    HostLoopback { address: std::net::SocketAddr },
    Remote {
        endpoint: String,
        credential_ref: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteDefinition {
    pub id: String,
    pub source_module: String,
    pub source_operation: String,
    pub target_module: String,
    pub target_capability: String,
    pub target_operation: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSettings {
    pub adapter_id: String,
    pub model_id: String,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub credential_ref: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    #[serde(default = "default_message_bytes")]
    pub control_message_bytes: u64,
    #[serde(default = "default_inline_binary_bytes")]
    pub inline_binary_bytes: u64,
    #[serde(default = "default_inline_json_bytes")]
    pub inline_json_bytes: u64,
    #[serde(default = "default_invocations_per_module")]
    pub active_invocations_per_module: u64,
    #[serde(default = "default_invocations_per_router")]
    pub active_invocations_per_router: u64,
    #[serde(default = "default_schema_descriptor_bytes")]
    pub schema_descriptor_bytes: u64,
    #[serde(default = "default_schema_depth")]
    pub schema_nesting_depth: u64,
    #[serde(default = "default_operations_per_module")]
    pub operations_per_module: u64,
    #[serde(default = "default_schema_payload_bytes")]
    pub schema_payload_bytes: u64,
    #[serde(default = "default_schema_validation_ms")]
    pub schema_validation_budget_ms: u64,
    #[serde(default = "default_active_root_runtimes")]
    pub active_root_runtimes: u64,
    #[serde(default = "default_child_depth")]
    pub child_depth: u64,
    #[serde(default = "default_children_per_parent")]
    pub children_per_parent: u64,
    #[serde(default = "default_active_branches_per_runtime")]
    pub active_branches_per_runtime: u64,
    #[serde(default = "default_stream_buffer_bytes")]
    pub stream_buffer_bytes: u64,
    #[serde(default = "default_transfer_chunk_bytes")]
    pub transfer_chunk_bytes: u64,
    #[serde(default = "default_transfer_bytes")]
    pub transfer_bytes: u64,
    #[serde(default = "default_transfer_storage_bytes")]
    pub transfer_storage_bytes: u64,
    #[serde(default = "default_event_dedup_seconds")]
    pub event_dedup_retention_seconds: u64,
    #[serde(default = "default_invocation_dedup_seconds")]
    pub invocation_dedup_retention_seconds: u64,
    #[serde(default = "default_transfer_lease_seconds")]
    pub transfer_lease_seconds: u64,
    #[serde(default = "default_incomplete_transfer_seconds")]
    pub incomplete_transfer_retention_seconds: u64,
    #[serde(default = "default_cancellation_grace_seconds")]
    pub cancellation_grace_seconds: u64,
    #[serde(default = "default_event_count")]
    pub event_queue_count: u64,
    #[serde(default = "default_event_bytes")]
    pub event_queue_bytes: u64,
    #[serde(default = "default_fanout")]
    pub branch_fanout: u64,
    #[serde(default = "default_task_retention_seconds")]
    pub terminal_task_retention_seconds: u64,
    #[serde(default = "default_handshake_seconds")]
    pub handshake_timeout_seconds: u64,
    #[serde(default = "default_shutdown_seconds")]
    pub graceful_shutdown_seconds: u64,
}

fn default_message_bytes() -> u64 {
    4 * 1024 * 1024
}
fn default_inline_binary_bytes() -> u64 {
    256 * 1024
}
fn default_inline_json_bytes() -> u64 {
    1024 * 1024
}
fn default_invocations_per_module() -> u64 {
    64
}
fn default_invocations_per_router() -> u64 {
    512
}
fn default_schema_descriptor_bytes() -> u64 {
    1024 * 1024
}
fn default_schema_depth() -> u64 {
    64
}
fn default_operations_per_module() -> u64 {
    1024
}
fn default_schema_payload_bytes() -> u64 {
    8 * 1024 * 1024
}
fn default_schema_validation_ms() -> u64 {
    100
}
fn default_active_root_runtimes() -> u64 {
    128
}
fn default_child_depth() -> u64 {
    8
}
fn default_children_per_parent() -> u64 {
    32
}
fn default_active_branches_per_runtime() -> u64 {
    128
}
fn default_stream_buffer_bytes() -> u64 {
    4 * 1024 * 1024
}
fn default_transfer_chunk_bytes() -> u64 {
    1024 * 1024
}
fn default_transfer_bytes() -> u64 {
    2 * 1024 * 1024 * 1024
}
fn default_transfer_storage_bytes() -> u64 {
    10 * 1024 * 1024 * 1024
}
fn default_event_dedup_seconds() -> u64 {
    24 * 60 * 60
}
fn default_invocation_dedup_seconds() -> u64 {
    10 * 60
}
fn default_transfer_lease_seconds() -> u64 {
    60 * 60
}
fn default_incomplete_transfer_seconds() -> u64 {
    10 * 60
}
fn default_cancellation_grace_seconds() -> u64 {
    5
}
fn default_event_count() -> u64 {
    10_000
}
fn default_event_bytes() -> u64 {
    64 * 1024 * 1024
}
fn default_fanout() -> u64 {
    32
}
fn default_task_retention_seconds() -> u64 {
    3600
}
fn default_handshake_seconds() -> u64 {
    15
}
fn default_shutdown_seconds() -> u64 {
    30
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            control_message_bytes: default_message_bytes(),
            inline_binary_bytes: default_inline_binary_bytes(),
            inline_json_bytes: default_inline_json_bytes(),
            schema_descriptor_bytes: default_schema_descriptor_bytes(),
            schema_nesting_depth: default_schema_depth(),
            operations_per_module: default_operations_per_module(),
            schema_payload_bytes: default_schema_payload_bytes(),
            schema_validation_budget_ms: default_schema_validation_ms(),
            active_root_runtimes: default_active_root_runtimes(),
            child_depth: default_child_depth(),
            children_per_parent: default_children_per_parent(),
            active_branches_per_runtime: default_active_branches_per_runtime(),
            stream_buffer_bytes: default_stream_buffer_bytes(),
            transfer_chunk_bytes: default_transfer_chunk_bytes(),
            transfer_bytes: default_transfer_bytes(),
            transfer_storage_bytes: default_transfer_storage_bytes(),
            event_dedup_retention_seconds: default_event_dedup_seconds(),
            invocation_dedup_retention_seconds: default_invocation_dedup_seconds(),
            transfer_lease_seconds: default_transfer_lease_seconds(),
            incomplete_transfer_retention_seconds: default_incomplete_transfer_seconds(),
            cancellation_grace_seconds: default_cancellation_grace_seconds(),
            active_invocations_per_module: default_invocations_per_module(),
            active_invocations_per_router: default_invocations_per_router(),
            event_queue_count: default_event_count(),
            event_queue_bytes: default_event_bytes(),
            branch_fanout: default_fanout(),
            terminal_task_retention_seconds: default_task_retention_seconds(),
            handshake_timeout_seconds: default_handshake_seconds(),
            graceful_shutdown_seconds: default_shutdown_seconds(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawSource {
    pub provenance: SourceProvenance,
    pub config: RawConfig,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(
    tag = "operation",
    content = "definition",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum ModuleChange {
    Add(ModuleDefinition),
    Replace(ModuleDefinition),
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(
    tag = "operation",
    content = "definition",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum RouteChange {
    Add(RouteDefinition),
    Replace(RouteDefinition),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CliOverrides {
    pub modules: Vec<ModuleChange>,
    pub routes: Vec<RouteChange>,
    pub model: Option<ModelSettings>,
    pub limits: Option<Limits>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EnvironmentMapping {
    pub variable: String,
    pub value: String,
    pub target: EnvironmentTarget,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum EnvironmentTarget {
    ModelId,
    ModelCredentialReference,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EffectiveModule {
    pub definition: ModuleDefinition,
    pub source: SourceProvenance,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EffectiveRoute {
    pub definition: RouteDefinition,
    pub source: SourceProvenance,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EffectiveConfig {
    modules: BTreeMap<String, EffectiveModule>,
    routes: BTreeMap<String, EffectiveRoute>,
    model: Option<(ModelSettings, SourceProvenance)>,
    limits: Limits,
    limit_source: SourceProvenance,
}

impl EffectiveConfig {
    pub fn modules(&self) -> &BTreeMap<String, EffectiveModule> {
        &self.modules
    }
    pub fn routes(&self) -> &BTreeMap<String, EffectiveRoute> {
        &self.routes
    }
    pub fn model(&self) -> Option<&ModelSettings> {
        self.model.as_ref().map(|(model, _)| model)
    }
    pub fn model_source(&self) -> Option<&SourceProvenance> {
        self.model.as_ref().map(|(_, source)| source)
    }
    pub fn limits(&self) -> &Limits {
        &self.limits
    }
    pub fn limits_source(&self) -> &SourceProvenance {
        &self.limit_source
    }

    pub fn schema_limits(&self) -> Result<router_json_schema::Limits, ConfigError> {
        let to_usize = |value: u64, field: &str| {
            usize::try_from(value).map_err(|_| {
                error(
                    ConfigErrorCategory::LimitExceeded,
                    &self.limit_source,
                    field,
                    "configured schema limit is not representable on this platform",
                )
            })
        };
        let payload_bytes = to_usize(
            self.limits.schema_payload_bytes,
            "limits.schema_payload_bytes",
        )?;
        let schema_bytes = to_usize(
            self.limits.schema_descriptor_bytes,
            "limits.schema_descriptor_bytes",
        )?;
        let schema_depth = to_usize(
            self.limits.schema_nesting_depth,
            "limits.schema_nesting_depth",
        )?;
        let payload_depth = schema_depth;
        let mut limits = router_json_schema::Limits {
            schema_bytes,
            payload_bytes,
            schema_depth,
            payload_depth,
            ..router_json_schema::Limits::default()
        };
        limits.deadline = Duration::from_millis(self.limits.schema_validation_budget_ms);
        Ok(limits)
    }

    pub fn descriptor_policy(&self, module_id: &str) -> Option<router_core::DescriptorPolicy> {
        let module = self.modules.get(module_id)?;
        let required_capabilities = self
            .routes
            .values()
            .filter(|route| route.definition.target_module == module_id)
            .map(|route| route.definition.target_capability.clone())
            .collect();
        Some(router_core::DescriptorPolicy {
            configured_module_id: module_id.to_owned(),
            allowed_capabilities: module.definition.allowed_capabilities.clone(),
            required_capabilities,
            supported_extensions: BTreeMap::new(),
            required_extensions: BTreeMap::new(),
        })
    }

    pub fn validate_admitted_descriptor(
        &self,
        descriptor: &router_core::AcceptedDescriptor,
    ) -> Result<(), ConfigError> {
        let module_id = descriptor.module_id();
        let Some(module) = self.modules.get(module_id) else {
            return Err(error(
                ConfigErrorCategory::InvalidReference,
                &SourceProvenance::builtin(),
                format!("modules.{module_id}"),
                "admitted descriptor has no matching configured module",
            ));
        };
        if !descriptor
            .capabilities()
            .is_subset(&module.definition.allowed_capabilities)
        {
            return Err(error(
                ConfigErrorCategory::InvalidReference,
                &module.source,
                format!("modules.{module_id}.allowed_capabilities"),
                "admitted descriptor contains a capability outside the configured allowlist",
            ));
        }
        for (route_id, route) in &self.routes {
            let definition = &route.definition;
            if definition.target_module == module_id
                && !descriptor
                    .capabilities()
                    .contains(&definition.target_capability)
            {
                return Err(error(
                    ConfigErrorCategory::InvalidReference,
                    &route.source,
                    format!("routes.{route_id}.target_capability"),
                    "admitted descriptor does not provide the configured route capability",
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedSnapshot(EffectiveConfig);

#[derive(Clone, Debug)]
pub struct ServingStartup {
    config_generation_id: ConfigGenerationId,
    snapshot: Arc<ValidatedSnapshot>,
    modules: BTreeMap<String, PinnedModuleGeneration>,
}

#[derive(Clone, Debug)]
pub struct PinnedModuleGeneration {
    config_generation_id: ConfigGenerationId,
    module_id: String,
    generation: Arc<router_core::AdmittedGeneration>,
}

impl PinnedModuleGeneration {
    pub fn config_generation_id(&self) -> &ConfigGenerationId {
        &self.config_generation_id
    }

    pub fn module_id(&self) -> &str {
        &self.module_id
    }

    pub fn admitted(&self) -> &router_core::AdmittedGeneration {
        &self.generation
    }
}

impl ServingStartup {
    pub fn config_generation_id(&self) -> &ConfigGenerationId {
        &self.config_generation_id
    }

    pub fn snapshot(&self) -> &ValidatedSnapshot {
        &self.snapshot
    }

    pub fn modules(&self) -> &BTreeMap<String, PinnedModuleGeneration> {
        &self.modules
    }

    pub fn module(&self, module_id: &str) -> Option<&PinnedModuleGeneration> {
        self.modules.get(module_id)
    }

    pub fn pin_invocation(&self, invocation_id: router_core::InvocationId) -> PinnedExecution {
        PinnedExecution {
            invocation_id,
            config_generation_id: self.config_generation_id.clone(),
            snapshot: Arc::clone(&self.snapshot),
            modules: self.modules.clone(),
        }
    }

    /// Pins a router-originated invocation. For module requests use
    /// [`PinnedExecution::admit_route_request`] instead.
    pub fn admit_invocation(
        &self,
        invocation_id: router_core::InvocationId,
        route_id: &str,
    ) -> Result<PinnedRouteExecution, InvocationAdmissionError> {
        self.pin_invocation(invocation_id).pin_route(route_id)
    }

    /// Pin a destination selected by the trusted host without creating a
    /// module-callable route. The module, capability and operation must already
    /// belong to the admitted startup.
    pub fn admit_host_invocation(
        &self,
        invocation_id: router_core::InvocationId,
        module_id: &str,
        capability_id: &str,
        operation_id: &str,
    ) -> Result<PinnedRouteExecution, InvocationAdmissionError> {
        self.pin_invocation(invocation_id).pin_operation(
            None,
            module_id,
            capability_id,
            operation_id,
        )
    }
}

#[derive(Clone, Debug)]
pub struct PinnedExecution {
    invocation_id: router_core::InvocationId,
    config_generation_id: ConfigGenerationId,
    snapshot: Arc<ValidatedSnapshot>,
    modules: BTreeMap<String, PinnedModuleGeneration>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InvocationAdmissionError {
    UnknownRoute {
        route_id: String,
    },
    UnavailableModule {
        module_id: String,
    },
    RouteCapabilityUnavailable {
        route_id: String,
        module_id: String,
    },
    OperationNotAdvertised {
        module_id: String,
        operation_id: String,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StartupStage {
    Preflight,
    ModuleAdmission,
    Publication,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StartupError {
    pub stage: StartupStage,
    pub module_id: Option<String>,
    pub message: String,
    pub cleanup_failures: Vec<(String, String)>,
}

pub trait StartupAdapter {
    type Error: std::fmt::Display;

    fn preflight(&mut self, snapshot: &ValidatedSnapshot) -> Result<(), Self::Error>;

    fn start_and_admit(
        &mut self,
        module: &EffectiveModule,
        policy: router_core::DescriptorPolicy,
        schema_limits: router_json_schema::Limits,
    ) -> Result<router_core::AdmittedGeneration, Self::Error>;

    fn cleanup(&mut self, module_id: &str) -> Result<(), Self::Error>;
}

pub fn start_serving<A: StartupAdapter>(
    snapshot: &ValidatedSnapshot,
    config_generation_id: ConfigGenerationId,
    adapter: &mut A,
) -> Result<ServingStartup, StartupError> {
    adapter.preflight(snapshot).map_err(|_| StartupError {
        stage: StartupStage::Preflight,
        module_id: None,
        message: "startup preflight failed".into(),
        cleanup_failures: Vec::new(),
    })?;

    let schema_limits = snapshot.schema_limits().map_err(|_| StartupError {
        stage: StartupStage::Preflight,
        module_id: None,
        message: "schema limit conversion failed".into(),
        cleanup_failures: Vec::new(),
    })?;
    let mut admitted = BTreeMap::new();
    for (module_id, module) in snapshot.config().modules() {
        let policy = snapshot
            .descriptor_policy(module_id)
            .ok_or_else(|| StartupError {
                stage: StartupStage::Preflight,
                module_id: Some(module_id.clone()),
                message: "configured module has no descriptor policy".into(),
                cleanup_failures: Vec::new(),
            })?;
        match adapter.start_and_admit(module, policy, schema_limits.clone()) {
            Ok(generation) => {
                admitted.insert(module_id.clone(), generation);
            }
            Err(_) => {
                let mut cleanup_failures = Vec::new();
                if adapter.cleanup(module_id).is_err() {
                    cleanup_failures.push((module_id.clone(), "cleanup failed".into()));
                }
                cleanup_failures.extend(cleanup_modules(adapter, admitted.keys().rev()));
                return Err(StartupError {
                    stage: StartupStage::ModuleAdmission,
                    module_id: Some(module_id.clone()),
                    message: "module start or admission failed".into(),
                    cleanup_failures,
                });
            }
        }
    }

    match snapshot.admit_startup(config_generation_id, admitted) {
        Ok(startup) => Ok(startup),
        Err(_) => {
            let cleanup_failures =
                cleanup_modules(adapter, snapshot.config().modules().keys().rev());
            Err(StartupError {
                stage: StartupStage::Publication,
                module_id: None,
                message: "startup publication validation failed".into(),
                cleanup_failures,
            })
        }
    }
}

fn cleanup_modules<'a, A: StartupAdapter>(
    adapter: &mut A,
    modules: impl Iterator<Item = &'a String>,
) -> Vec<(String, String)> {
    modules
        .filter_map(|module_id| {
            adapter
                .cleanup(module_id)
                .err()
                .map(|_| (module_id.clone(), "cleanup failed".into()))
        })
        .collect()
}

impl PinnedExecution {
    /// Create a child invocation pin without consulting a newer config or module generation.
    pub fn for_invocation(&self, invocation_id: router_core::InvocationId) -> Self {
        Self {
            invocation_id,
            ..self.clone()
        }
    }

    pub fn invocation_id(&self) -> &router_core::InvocationId {
        &self.invocation_id
    }

    pub fn config_generation_id(&self) -> &ConfigGenerationId {
        &self.config_generation_id
    }

    pub fn snapshot(&self) -> &ValidatedSnapshot {
        &self.snapshot
    }

    pub fn module(&self, module_id: &str) -> Option<&PinnedModuleGeneration> {
        self.modules.get(module_id)
    }

    /// Resolves a destination only; does not authorize a module caller.
    pub fn pin_route(
        &self,
        route_id: &str,
    ) -> Result<PinnedRouteExecution, InvocationAdmissionError> {
        let route = self.snapshot.route(route_id).ok_or_else(|| {
            InvocationAdmissionError::UnknownRoute {
                route_id: route_id.to_owned(),
            }
        })?;
        self.pin_destination(&route.definition)
    }

    fn pin_destination(
        &self,
        route: &RouteDefinition,
    ) -> Result<PinnedRouteExecution, InvocationAdmissionError> {
        self.pin_operation(
            Some(&route.id),
            &route.target_module,
            &route.target_capability,
            &route.target_operation,
        )
    }

    fn pin_operation(
        &self,
        route_id: Option<&str>,
        target_module: &str,
        target_capability: &str,
        target_operation: &str,
    ) -> Result<PinnedRouteExecution, InvocationAdmissionError> {
        let target_generation = self.modules.get(target_module).cloned().ok_or_else(|| {
            InvocationAdmissionError::UnavailableModule {
                module_id: target_module.to_owned(),
            }
        })?;
        let descriptor = target_generation.admitted().handshake().descriptor();
        if !descriptor.capabilities().contains(target_capability) {
            return Err(InvocationAdmissionError::RouteCapabilityUnavailable {
                route_id: route_id.unwrap_or_default().to_owned(),
                module_id: target_module.to_owned(),
            });
        }
        let schemas = target_generation.admitted().schemas();
        if schemas
            .schema_identity(target_operation, router_core::PayloadRole::Input)
            .is_none()
            || schemas
                .schema_identity(target_operation, router_core::PayloadRole::Output)
                .is_none()
        {
            return Err(InvocationAdmissionError::OperationNotAdvertised {
                module_id: target_module.to_owned(),
                operation_id: target_operation.to_owned(),
            });
        }
        Ok(PinnedRouteExecution {
            execution: self.clone(),
            route_id: route_id.map(str::to_owned),
            target_module: target_module.to_owned(),
            target_capability: target_capability.to_owned(),
            target_operation: target_operation.to_owned(),
            target_generation,
        })
    }
}

#[derive(Clone, Debug)]
pub struct PinnedRouteExecution {
    execution: PinnedExecution,
    route_id: Option<String>,
    target_module: String,
    target_capability: String,
    target_operation: String,
    target_generation: PinnedModuleGeneration,
}

impl PinnedRouteExecution {
    pub fn execution(&self) -> &PinnedExecution {
        &self.execution
    }

    /// The configured route ID, or an empty string for a direct host invocation.
    pub fn route_id(&self) -> &str {
        self.route_id.as_deref().unwrap_or_default()
    }

    pub fn target_module(&self) -> &str {
        &self.target_module
    }

    pub fn target_capability(&self) -> &str {
        &self.target_capability
    }

    pub fn target_operation(&self) -> &str {
        &self.target_operation
    }

    pub fn target_generation(&self) -> &PinnedModuleGeneration {
        &self.target_generation
    }

    pub fn operation_metadata(&self) -> Option<&router_core::OperationMetadata> {
        self.target_generation
            .admitted()
            .operation(&self.target_operation)
    }

    pub fn matches_generation(&self, admitted: &router_core::AdmittedGeneration) -> bool {
        admitted.is_ready()
            && admitted.handshake().descriptor().module_id() == self.target_module
            && admitted.handshake().generation_id()
                == self
                    .target_generation
                    .admitted()
                    .handshake()
                    .generation_id()
    }

    /// Validate input against the exact module generation pinned for this route.
    /// Callers must do this before making an invocation visible to transport.
    pub fn validate_input(
        &self,
        payload: &router_core::JsonPayload,
    ) -> Result<router_core::ValidatedJsonPayload, router_core::PayloadValidationError> {
        self.target_generation
            .admitted()
            .schemas()
            .validate_payload(
                &self.target_operation,
                router_core::PayloadRole::Input,
                payload,
            )
    }
}

impl ValidatedSnapshot {
    pub fn config(&self) -> &EffectiveConfig {
        &self.0
    }

    pub fn module(&self, id: &str) -> Option<&EffectiveModule> {
        self.0.modules.get(id)
    }

    pub fn route(&self, id: &str) -> Option<&EffectiveRoute> {
        self.0.routes.get(id)
    }

    pub fn model(&self) -> Option<&ModelSettings> {
        self.0.model()
    }

    pub fn model_source(&self) -> Option<&SourceProvenance> {
        self.0.model_source()
    }

    pub fn limits(&self) -> &Limits {
        self.0.limits()
    }

    pub fn limits_source(&self) -> &SourceProvenance {
        self.0.limits_source()
    }

    pub fn schema_limits(&self) -> Result<router_json_schema::Limits, ConfigError> {
        self.0.schema_limits()
    }

    pub fn descriptor_policy(&self, module_id: &str) -> Option<router_core::DescriptorPolicy> {
        self.0.descriptor_policy(module_id)
    }

    pub fn connect_admission(
        &self,
        module_id: &str,
        supported_protocols: router_core::ProtocolVersionRange,
    ) -> Result<Option<router_core::ConnectAdmission>, ConfigError> {
        let Some(policy) = self.0.descriptor_policy(module_id) else {
            return Ok(None);
        };
        Ok(Some(router_core::ConnectAdmission::new(
            supported_protocols,
            policy,
            self.0.schema_limits()?,
        )))
    }

    pub fn validate_admitted_descriptor(
        &self,
        descriptor: &router_core::AcceptedDescriptor,
    ) -> Result<(), ConfigError> {
        self.0.validate_admitted_descriptor(descriptor)
    }

    pub fn validate_admitted_generation(
        &self,
        module_id: &str,
        admitted: &router_core::AdmittedGeneration,
    ) -> Result<(), ConfigError> {
        if admitted.handshake().descriptor().module_id() != module_id {
            return Err(error(
                ConfigErrorCategory::InvalidReference,
                &SourceProvenance::builtin(),
                format!("modules.{module_id}"),
                "admitted generation identity does not match the configured module",
            ));
        }
        self.validate_admitted_descriptor(admitted.handshake().descriptor())?;
        for (route_id, route) in &self.0.routes {
            let definition = &route.definition;
            for (configured_module, operation_id, field) in [
                (
                    &definition.source_module,
                    &definition.source_operation,
                    "source_operation",
                ),
                (
                    &definition.target_module,
                    &definition.target_operation,
                    "target_operation",
                ),
            ] {
                if configured_module != module_id {
                    continue;
                }
                let schemas = admitted.schemas();
                let has_input = schemas
                    .schema_identity(operation_id, router_core::PayloadRole::Input)
                    .is_some();
                let has_output = schemas
                    .schema_identity(operation_id, router_core::PayloadRole::Output)
                    .is_some();
                if !has_input || !has_output {
                    return Err(error(
                        ConfigErrorCategory::InvalidReference,
                        &route.source,
                        format!("routes.{route_id}.{field}"),
                        "configured route operation is not admitted with input and output schemas",
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn admit_startup(
        &self,
        config_generation_id: ConfigGenerationId,
        modules: BTreeMap<String, router_core::AdmittedGeneration>,
    ) -> Result<ServingStartup, ConfigError> {
        for (module_id, admitted) in &modules {
            if !admitted.is_ready() {
                return Err(error(
                    ConfigErrorCategory::InvalidReference,
                    &SourceProvenance::builtin(),
                    format!("modules.{module_id}.generation"),
                    "startup admission contains a module generation that is not Ready",
                ));
            }
            self.validate_admitted_generation(module_id, admitted)?;
        }
        let expected = self.0.modules.keys().collect::<BTreeSet<_>>();
        let actual = modules.keys().collect::<BTreeSet<_>>();
        if expected != actual {
            let missing = expected
                .difference(&actual)
                .next()
                .map(|id| id.as_str())
                .unwrap_or("unknown");
            return Err(error(
                ConfigErrorCategory::InvalidReference,
                &SourceProvenance::builtin(),
                format!("modules.{missing}"),
                "startup admission must contain exactly one admitted generation for each configured module",
            ));
        }
        let modules = modules
            .into_iter()
            .map(|(module_id, generation)| {
                (
                    module_id.clone(),
                    PinnedModuleGeneration {
                        config_generation_id: config_generation_id.clone(),
                        module_id,
                        generation: Arc::new(generation),
                    },
                )
            })
            .collect();
        Ok(ServingStartup {
            config_generation_id,
            snapshot: Arc::new(self.clone()),
            modules,
        })
    }
}

fn error(
    category: ConfigErrorCategory,
    source: &SourceProvenance,
    field_path: impl Into<String>,
    message: impl Into<String>,
) -> ConfigError {
    ConfigError {
        category,
        source: Box::new(source.clone()),
        field_path: field_path.into(),
        message: message.into(),
    }
}

pub fn parse_json(input: &str, provenance: SourceProvenance) -> Result<RawSource, ConfigError> {
    let config: RawConfig = serde_json::from_str(input).map_err(|e| {
        let msg = e.to_string();
        let (category, safe_message) = if msg.contains("duplicate field") {
            (
                ConfigErrorCategory::DuplicateField,
                "configuration contains a duplicate field",
            )
        } else if msg.contains("unknown field") {
            (
                ConfigErrorCategory::UnknownField,
                "configuration contains an unknown field",
            )
        } else if msg.contains("expected") || msg.contains("invalid type") {
            (
                ConfigErrorCategory::InvalidValue,
                "configuration field has an invalid type or value",
            )
        } else {
            (
                ConfigErrorCategory::Parse,
                "configuration is not valid JSON",
            )
        };
        error(category, &provenance, "$", safe_message)
    })?;
    Ok(RawSource { provenance, config })
}

fn resolve_path(
    path: &Path,
    source: &SourceProvenance,
    field: &str,
) -> Result<PathBuf, ConfigError> {
    if path.is_absolute() {
        return Ok(normalize_path(path));
    }
    let base = source
        .owner_file
        .as_ref()
        .and_then(|p| p.parent())
        .or(source.base_directory.as_deref())
        .ok_or_else(|| {
            error(
                ConfigErrorCategory::AmbiguousPath,
                source,
                field,
                "relative path needs an owning file or explicit base directory",
            )
        })?;
    Ok(normalize_path(&base.join(path)))
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            other => result.push(other.as_os_str()),
        }
    }
    result
}

fn validate_module(
    mut module: ModuleDefinition,
    source: &SourceProvenance,
) -> Result<ModuleDefinition, ConfigError> {
    if module.id.trim().is_empty() || module.id.contains('\n') || module.id.contains('\r') {
        return Err(error(
            ConfigErrorCategory::InvalidValue,
            source,
            "modules[].id",
            "module ID must not be empty",
        ));
    }
    match &mut module.connection {
        ModuleConnection::HostLoopback { address } => {
            if !address.ip().is_loopback() || address.port() == 0 {
                return Err(error(
                    ConfigErrorCategory::InvalidValue,
                    source,
                    "modules[].connection.address",
                    "host-managed module must use a loopback address with a nonzero port",
                ));
            }
        }
        ModuleConnection::Local {
            program,
            working_directory,
            ..
        } => {
            *program = resolve_path(program, source, "modules[].connection.program")?;
            if let Some(path) = working_directory {
                *path = resolve_path(path, source, "modules[].connection.working_directory")?;
            }
        }
        ModuleConnection::Remote {
            endpoint,
            credential_ref,
        } => {
            if !(endpoint.starts_with("https://") || endpoint.starts_with("grpcs://"))
                || endpoint.len() <= 8
                || endpoint.ends_with("://")
                || endpoint.ends_with('/')
                || endpoint.contains('@')
            {
                return Err(error(
                    ConfigErrorCategory::InvalidValue,
                    source,
                    "modules[].connection.endpoint",
                    "remote endpoint must be explicit and use a secure scheme",
                ));
            }
            if credential_ref.trim().is_empty() {
                return Err(error(
                    ConfigErrorCategory::InvalidValue,
                    source,
                    "modules[].connection.credential_ref",
                    "credential reference must not be empty",
                ));
            }
        }
    }
    Ok(module)
}

fn apply_module(
    map: &mut BTreeMap<String, EffectiveModule>,
    change: ModuleChange,
    source: &SourceProvenance,
    path: &str,
) -> Result<(), ConfigError> {
    let replace = matches!(change, ModuleChange::Replace(_));
    let module = match change {
        ModuleChange::Add(m) | ModuleChange::Replace(m) => validate_module(m, source)?,
    };
    let id = module.id.clone();
    if replace {
        if !map.contains_key(&id) {
            return Err(error(
                ConfigErrorCategory::InvalidReference,
                source,
                path,
                format!("cannot replace undefined module ID '{id}'"),
            ));
        }
    } else if map.contains_key(&id) {
        return Err(error(
            ConfigErrorCategory::DuplicateId,
            source,
            path,
            format!("duplicate module ID '{id}' requires explicit full replace"),
        ));
    }
    map.insert(
        id,
        EffectiveModule {
            definition: module,
            source: source.clone(),
        },
    );
    Ok(())
}

fn apply_route(
    map: &mut BTreeMap<String, EffectiveRoute>,
    change: RouteChange,
    source: &SourceProvenance,
    path: &str,
) -> Result<(), ConfigError> {
    let replace = matches!(change, RouteChange::Replace(_));
    let route = match change {
        RouteChange::Add(r) | RouteChange::Replace(r) => r,
    };
    if route.id.trim().is_empty()
        || route.id.contains('\n')
        || route.id.contains('\r')
        || route.source_module.trim().is_empty()
        || route.source_operation.trim().is_empty()
        || route.target_module.trim().is_empty()
        || route.target_capability.trim().is_empty()
        || route.target_operation.trim().is_empty()
    {
        return Err(error(
            ConfigErrorCategory::MissingField,
            source,
            path,
            "route ID, source/target module, operation, and target capability are required",
        ));
    }
    let id = route.id.clone();
    if replace {
        if !map.contains_key(&id) {
            return Err(error(
                ConfigErrorCategory::InvalidReference,
                source,
                path,
                format!("cannot replace undefined route ID '{id}'"),
            ));
        }
    } else if map.contains_key(&id) {
        return Err(error(
            ConfigErrorCategory::DuplicateId,
            source,
            path,
            format!("duplicate route ID '{id}' requires explicit full replace"),
        ));
    }
    map.insert(
        id,
        EffectiveRoute {
            definition: route,
            source: source.clone(),
        },
    );
    Ok(())
}

fn validate_limits(limits: &Limits, source: &SourceProvenance) -> Result<(), ConfigError> {
    let entries = [
        ("limits.control_message_bytes", limits.control_message_bytes),
        ("limits.inline_binary_bytes", limits.inline_binary_bytes),
        ("limits.inline_json_bytes", limits.inline_json_bytes),
        (
            "limits.schema_descriptor_bytes",
            limits.schema_descriptor_bytes,
        ),
        ("limits.schema_nesting_depth", limits.schema_nesting_depth),
        ("limits.operations_per_module", limits.operations_per_module),
        ("limits.schema_payload_bytes", limits.schema_payload_bytes),
        (
            "limits.schema_validation_budget_ms",
            limits.schema_validation_budget_ms,
        ),
        ("limits.active_root_runtimes", limits.active_root_runtimes),
        ("limits.child_depth", limits.child_depth),
        ("limits.children_per_parent", limits.children_per_parent),
        (
            "limits.active_branches_per_runtime",
            limits.active_branches_per_runtime,
        ),
        ("limits.stream_buffer_bytes", limits.stream_buffer_bytes),
        ("limits.transfer_chunk_bytes", limits.transfer_chunk_bytes),
        ("limits.transfer_bytes", limits.transfer_bytes),
        (
            "limits.transfer_storage_bytes",
            limits.transfer_storage_bytes,
        ),
        (
            "limits.event_dedup_retention_seconds",
            limits.event_dedup_retention_seconds,
        ),
        (
            "limits.invocation_dedup_retention_seconds",
            limits.invocation_dedup_retention_seconds,
        ),
        (
            "limits.transfer_lease_seconds",
            limits.transfer_lease_seconds,
        ),
        (
            "limits.incomplete_transfer_retention_seconds",
            limits.incomplete_transfer_retention_seconds,
        ),
        (
            "limits.cancellation_grace_seconds",
            limits.cancellation_grace_seconds,
        ),
        (
            "limits.active_invocations_per_module",
            limits.active_invocations_per_module,
        ),
        (
            "limits.active_invocations_per_router",
            limits.active_invocations_per_router,
        ),
        ("limits.event_queue_count", limits.event_queue_count),
        ("limits.event_queue_bytes", limits.event_queue_bytes),
        ("limits.branch_fanout", limits.branch_fanout),
        (
            "limits.terminal_task_retention_seconds",
            limits.terminal_task_retention_seconds,
        ),
        (
            "limits.invocation_dedup_retention_seconds",
            limits.invocation_dedup_retention_seconds,
        ),
        (
            "limits.handshake_timeout_seconds",
            limits.handshake_timeout_seconds,
        ),
        (
            "limits.graceful_shutdown_seconds",
            limits.graceful_shutdown_seconds,
        ),
    ];
    for (field, value) in entries {
        if value == 0 {
            return Err(error(
                ConfigErrorCategory::LimitExceeded,
                source,
                field,
                "configured limits must be finite and greater than zero",
            ));
        }
    }
    Ok(())
}

pub fn resolve_startup(
    files: Vec<RawSource>,
    cli: CliOverrides,
    cli_source: SourceProvenance,
    env: Vec<EnvironmentMapping>,
    env_source: SourceProvenance,
) -> Result<ValidatedSnapshot, ConfigError> {
    let builtin = SourceProvenance::builtin();
    let mut config = EffectiveConfig {
        modules: BTreeMap::new(),
        routes: BTreeMap::new(),
        model: None,
        limits: Limits::default(),
        limit_source: builtin.clone(),
    };
    for file in files {
        let source = &file.provenance;
        for change in file.config.modules {
            apply_module(&mut config.modules, change, source, "modules")?;
        }
        for change in file.config.routes {
            apply_route(&mut config.routes, change, source, "routes")?;
        }
        if let Some(model) = file.config.model {
            config.model = Some((model, source.clone()));
        }
        if let Some(limits) = file.config.limits {
            config.limits = limits;
            config.limit_source = source.clone();
        }
    }
    for change in cli.modules {
        apply_module(&mut config.modules, change, &cli_source, "modules")?;
    }
    for change in cli.routes {
        apply_route(&mut config.routes, change, &cli_source, "routes")?;
    }
    if let Some(model) = cli.model {
        config.model = Some((model, cli_source.clone()));
    }
    if let Some(limits) = cli.limits {
        config.limits = limits;
        config.limit_source = cli_source.clone();
    }
    let mut seen_variables = BTreeSet::new();
    let mut seen_targets = BTreeSet::new();
    for mapping in env {
        if !seen_variables.insert(mapping.variable.clone())
            || !seen_targets.insert(mapping.target.clone())
        {
            return Err(error(
                ConfigErrorCategory::DuplicateId,
                &env_source,
                "environment",
                "explicit environment mappings must have unique variables and targets",
            ));
        }
        match mapping.target {
            EnvironmentTarget::ModelId => {
                if mapping.value.trim().is_empty() {
                    return Err(error(
                        ConfigErrorCategory::InvalidValue,
                        &env_source,
                        "model.model_id",
                        "model ID must not be empty",
                    ));
                }
                let (model, source) = config.model.as_mut().ok_or_else(|| {
                    error(
                        ConfigErrorCategory::InvalidReference,
                        &env_source,
                        "model.model_id",
                        "environment mapping targets an unset model",
                    )
                })?;
                model.model_id = mapping.value;
                *source = env_source.clone();
            }
            EnvironmentTarget::ModelCredentialReference => {
                if mapping.value.trim().is_empty() {
                    return Err(error(
                        ConfigErrorCategory::InvalidValue,
                        &env_source,
                        "model.credential_ref",
                        "credential reference must not be empty",
                    ));
                }
                let (model, source) = config.model.as_mut().ok_or_else(|| {
                    error(
                        ConfigErrorCategory::InvalidReference,
                        &env_source,
                        "model.credential_ref",
                        "environment mapping targets an unset model",
                    )
                })?;
                model.credential_ref = Some(mapping.value);
                *source = env_source.clone();
            }
        }
    }
    validate_limits(&config.limits, &config.limit_source)?;
    validate_effective(&config)?;
    Ok(ValidatedSnapshot(config))
}

fn validate_effective(config: &EffectiveConfig) -> Result<(), ConfigError> {
    for (id, effective) in &config.routes {
        let route = &effective.definition;
        for (module_id, field) in [
            (&route.source_module, "source_module"),
            (&route.target_module, "target_module"),
        ] {
            if !config.modules.contains_key(module_id) {
                return Err(error(
                    ConfigErrorCategory::InvalidReference,
                    &effective.source,
                    format!("routes.{id}.{field}"),
                    format!("route references undefined module ID '{module_id}'"),
                ));
            }
        }
        let target = &config.modules[&route.target_module];
        if !target
            .definition
            .allowed_capabilities
            .contains(&route.target_capability)
        {
            return Err(error(
                ConfigErrorCategory::InvalidReference,
                &effective.source,
                format!("routes.{id}.target_capability"),
                format!(
                    "target module does not allow capability '{}'",
                    route.target_capability
                ),
            ));
        }
    }
    if let Some((model, source)) = &config.model {
        if model.adapter_id.trim().is_empty() || model.model_id.trim().is_empty() {
            return Err(error(
                ConfigErrorCategory::MissingField,
                source,
                "model",
                "adapter_id and model_id are required",
            ));
        }
        if let Some(endpoint) = &model.endpoint {
            if !(endpoint.starts_with("https://") || endpoint.starts_with("grpcs://"))
                || endpoint.ends_with("://")
                || endpoint.ends_with('/')
                || endpoint.contains('@')
            {
                return Err(error(
                    ConfigErrorCategory::InvalidValue,
                    source,
                    "model.endpoint",
                    "model endpoint must use a secure explicit scheme",
                ));
            }
        }
        if model
            .credential_ref
            .as_ref()
            .is_some_and(|reference| reference.trim().is_empty())
        {
            return Err(error(
                ConfigErrorCategory::InvalidValue,
                source,
                "model.credential_ref",
                "credential reference must not be empty",
            ));
        }
    }
    Ok(())
}
