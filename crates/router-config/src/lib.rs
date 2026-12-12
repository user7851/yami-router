use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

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
    pub fn limits(&self) -> &Limits {
        &self.limits
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedSnapshot(EffectiveConfig);

impl ValidatedSnapshot {
    pub fn config(&self) -> &EffectiveConfig {
        &self.0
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
