use startup_config::*;
use std::collections::BTreeMap;
use std::path::PathBuf;

fn local_module(id: &str, program: &str) -> ModuleDefinition {
    ModuleDefinition {
        id: id.into(),
        connection: ModuleConnection::Local {
            program: program.into(),
            argv: vec!["--safe".into()],
            working_directory: None,
        },
        allowed_capabilities: ["tools".into()].into_iter().collect(),
    }
}

fn route(id: &str) -> RouteDefinition {
    RouteDefinition {
        id: id.into(),
        source_module: "source".into(),
        source_operation: "begin".into(),
        target_module: "target".into(),
        target_capability: "tools".into(),
        target_operation: "run".into(),
    }
}

fn file_source(path: &str) -> RawSource {
    RawSource {
        provenance: SourceProvenance::file(path, path),
        config: RawConfig {
            modules: vec![
                ModuleChange::Add(local_module("source", "source-bin")),
                ModuleChange::Add(local_module("target", "target-bin")),
            ],
            routes: vec![RouteChange::Add(route("route"))],
            model: None,
            limits: Some(Limits::default()),
        },
    }
}

#[derive(Default)]
struct FakeStartupAdapter {
    calls: Vec<String>,
    fail_module: Option<String>,
    wrong_identity_module: Option<String>,
    fail_cleanup_module: Option<String>,
}

impl StartupAdapter for FakeStartupAdapter {
    type Error = &'static str;

    fn preflight(&mut self, _snapshot: &ValidatedSnapshot) -> Result<(), Self::Error> {
        self.calls.push("preflight".into());
        Ok(())
    }

    fn start_and_admit(
        &mut self,
        module: &EffectiveModule,
        _policy: router_core::DescriptorPolicy,
        _schema_limits: router_json_schema::Limits,
    ) -> Result<router_core::AdmittedGeneration, Self::Error> {
        self.calls.push(format!("start:{}", module.definition.id));
        if self.fail_module.as_deref() == Some(&module.definition.id) {
            return Err("fake module failure");
        }
        let admitted_id = if self.wrong_identity_module.as_deref() == Some(&module.definition.id) {
            "other-module"
        } else {
            &module.definition.id
        };
        fake_ready_generation(admitted_id)
    }

    fn cleanup(&mut self, module_id: &str) -> Result<(), Self::Error> {
        self.calls.push(format!("cleanup:{module_id}"));
        if self.fail_cleanup_module.as_deref() == Some(module_id) {
            Err("fake cleanup failure")
        } else {
            Ok(())
        }
    }
}

fn fake_ready_generation(module_id: &str) -> Result<router_core::AdmittedGeneration, &'static str> {
    const SCHEMA: &[u8] = br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"name":{"type":"string"}},"required":["name"],"additionalProperties":false}"#;
    let compiled = router_json_schema::CompiledSchema::compile(
        "profile",
        SCHEMA,
        &router_json_schema::Limits::default(),
    )
    .map_err(|_| "schema compilation failed")?;
    let document = || router_protocol::v1::SchemaDocument {
        utf8_json: SCHEMA.to_vec(),
        schema_id: "profile".into(),
        schema_profile: router_json_schema::PROFILE_ID.into(),
        canonical_schema_digest: Some(router_protocol::v1::Digest {
            algorithm: "sha-256".into(),
            value: compiled.digest.to_vec(),
        }),
    };
    let operation_id = if module_id == "source" {
        "begin"
    } else {
        "run"
    };
    let ack = router_protocol::v1::HandshakeAck {
        selected_protocol: Some(router_protocol::v1::ProtocolVersion { major: 1, minor: 0 }),
        descriptor: Some(router_protocol::v1::CapabilityDescriptor {
            module_id: module_id.into(),
            implementation_name: "fake".into(),
            implementation_version: "1".into(),
            capabilities: vec![router_protocol::v1::Capability {
                capability_id: "tools".into(),
                semantic_version: "1.0".into(),
            }],
            operations: vec![router_protocol::v1::OperationDescriptor {
                operation_id: operation_id.into(),
                semantic_version: "1.0".into(),
                input_schema: Some(document()),
                output_schema: Some(document()),
                output_modes: vec!["unary".into()],
                idempotent: false,
                supports_cancel: false,
                max_concurrency: 1,
                media: vec![],
            }],
            extensions: vec![],
            max_concurrency: 1,
        }),
        generation_id: Some(router_protocol::v1::Id {
            value: format!("generation-{module_id}"),
        }),
        selected_extensions: vec![],
    };
    let policy = router_core::DescriptorPolicy {
        configured_module_id: module_id.into(),
        allowed_capabilities: ["tools".into()].into_iter().collect(),
        required_capabilities: Default::default(),
        supported_extensions: Default::default(),
        required_extensions: Default::default(),
    };
    let mut admission = router_core::ConnectAdmission::new(
        router_core::ProtocolVersionRange {
            major: 1,
            min_minor: 0,
            max_minor: 0,
        },
        policy,
        router_json_schema::Limits::default(),
    );
    admission
        .accept_handshake_ack(ack)
        .map_err(|_| "fake handshake failed")?;
    admission
        .accept_ready(router_protocol::v1::Ready {
            generation_id: Some(router_protocol::v1::Id {
                value: format!("generation-{module_id}"),
            }),
        })
        .map_err(|_| "fake Ready failed")?;
    admission
        .ready_generation()
        .cloned()
        .ok_or("fake generation not Ready")
}

fn resolve(
    files: Vec<RawSource>,
    cli: CliOverrides,
    env: Vec<EnvironmentMapping>,
) -> Result<ValidatedSnapshot, ConfigError> {
    resolve_startup(
        files,
        cli,
        SourceProvenance::cli("CLI", None),
        env,
        SourceProvenance::environment("mapped env", None),
    )
}

#[test]
fn machine_readable_accepted_fixture_is_valid() {
    let source = parse_json(
        include_str!("../fixtures/accepted/remote-module.json"),
        SourceProvenance::file(
            "accepted/remote-module.json",
            "/fixtures/remote-module.json",
        ),
    )
    .unwrap();
    let snapshot = resolve(vec![source], CliOverrides::default(), vec![]).unwrap();
    assert!(snapshot.config().modules().contains_key("remote-worker"));
    assert!(snapshot.module("remote-worker").is_some());
    assert_eq!(snapshot.limits(), snapshot.config().limits());
    let schema_limits = snapshot.schema_limits().unwrap();
    assert_eq!(
        schema_limits.schema_bytes,
        snapshot.limits().schema_descriptor_bytes as usize
    );
    assert_eq!(
        schema_limits.payload_bytes,
        snapshot.limits().schema_payload_bytes as usize
    );
    assert_eq!(
        schema_limits.schema_depth,
        snapshot.limits().schema_nesting_depth as usize
    );
    assert_eq!(
        schema_limits.payload_depth,
        snapshot.limits().schema_nesting_depth as usize
    );
    assert_eq!(
        schema_limits.deadline,
        std::time::Duration::from_millis(snapshot.limits().schema_validation_budget_ms)
    );
    assert_eq!(
        snapshot.limits_source().kind,
        SourceKind::BuiltIn,
        "omitted limits retain built-in defaults"
    );
}

#[test]
fn snapshot_descriptor_policy_admits_only_configured_target_capabilities() {
    let mut source = file_source("/cfg/router.json");
    if let ModuleChange::Add(target) = &mut source.config.modules[1] {
        target.allowed_capabilities.insert("events".into());
    }
    let snapshot = resolve(vec![source], CliOverrides::default(), vec![]).unwrap();
    let policy = snapshot.descriptor_policy("target").unwrap();
    assert_eq!(policy.configured_module_id, "target");
    assert!(policy.allowed_capabilities.contains("tools"));
    assert!(policy.required_capabilities.contains("tools"));
    assert!(snapshot.descriptor_policy("missing").is_none());
    let supported = router_core::ProtocolVersionRange {
        major: 1,
        min_minor: 0,
        max_minor: 4,
    };
    assert!(snapshot
        .connect_admission("missing", supported)
        .unwrap()
        .is_none());
    let admission = snapshot
        .connect_admission("target", supported)
        .unwrap()
        .unwrap();
    assert!(!admission.is_ready());
    let descriptor = router_core::ModuleDescriptor {
        module_id: "target".into(),
        capabilities: vec!["tools".into(), "admin".into()],
        extensions: vec![],
    };
    let accepted = policy.validate(&descriptor).unwrap();
    assert_eq!(accepted.module_id(), "target");
    assert!(accepted.capabilities().contains("tools"));
    assert!(!accepted.capabilities().contains("admin"));
    snapshot.validate_admitted_descriptor(&accepted).unwrap();

    let missing_required = router_core::ModuleDescriptor {
        capabilities: vec![],
        ..descriptor
    };
    assert_eq!(
        policy.validate(&missing_required),
        Err(router_core::DescriptorValidationError::MissingRequiredCapability)
    );
    let missing_route_capability = router_core::DescriptorPolicy {
        configured_module_id: "target".into(),
        allowed_capabilities: ["events".into()].into_iter().collect(),
        required_capabilities: Default::default(),
        supported_extensions: Default::default(),
        required_extensions: Default::default(),
    }
    .validate(&router_core::ModuleDescriptor {
        module_id: "target".into(),
        capabilities: vec!["events".into()],
        extensions: vec![],
    })
    .unwrap();
    assert_eq!(
        snapshot
            .validate_admitted_descriptor(&missing_route_capability)
            .unwrap_err()
            .field_path,
        "routes.route.target_capability"
    );
    let error = snapshot
        .admit_startup(
            ConfigGenerationId::new("config-17").unwrap(),
            BTreeMap::new(),
        )
        .unwrap_err();
    assert_eq!(error.field_path, "modules.source");
}

#[test]
fn startup_bundle_keeps_config_generation_identity_separate_and_immutable() {
    let mut source = file_source("/cfg/router.json");
    source.config.modules.clear();
    source.config.routes.clear();
    let snapshot = resolve(vec![source], CliOverrides::default(), vec![]).unwrap();
    let config_generation_id = ConfigGenerationId::new("config-17").unwrap();
    let startup = snapshot
        .admit_startup(config_generation_id.clone(), BTreeMap::new())
        .unwrap();
    assert_eq!(startup.config_generation_id(), &config_generation_id);
    assert!(startup.modules().is_empty());
    assert!(startup.module("missing").is_none());
    assert_eq!(startup.snapshot(), &snapshot);
    let execution = startup.pin_invocation(router_core::InvocationId::new("invoke-1").unwrap());
    assert_eq!(execution.invocation_id().as_str(), "invoke-1");
    assert_eq!(execution.config_generation_id(), &config_generation_id);
    assert_eq!(execution.snapshot(), &snapshot);
    assert!(execution.module("missing").is_none());
}

#[test]
fn startup_adapter_orders_preflight_before_modules_and_returns_pinned_bundle() {
    let source = file_source("/cfg/router.json");
    let snapshot = resolve(vec![source], CliOverrides::default(), vec![]).unwrap();
    let mut adapter = FakeStartupAdapter::default();
    let startup = start_serving(
        &snapshot,
        ConfigGenerationId::new("config-18").unwrap(),
        &mut adapter,
    )
    .unwrap();
    assert_eq!(adapter.calls, ["preflight", "start:source", "start:target"]);
    assert_eq!(startup.modules().len(), 2);
    assert_eq!(startup.module("target").unwrap().module_id(), "target");
    assert_eq!(
        startup.module("target").unwrap().config_generation_id(),
        startup.config_generation_id()
    );
    let execution = startup.pin_invocation(router_core::InvocationId::new("invoke-2").unwrap());
    assert_eq!(
        execution
            .module("target")
            .unwrap()
            .admitted()
            .handshake()
            .generation_id()
            .as_str(),
        "generation-target"
    );
    let invocation = startup
        .admit_invocation(
            router_core::InvocationId::new("invoke-route").unwrap(),
            "route",
        )
        .unwrap();
    assert_eq!(
        invocation.execution().config_generation_id(),
        startup.config_generation_id()
    );
    assert_eq!(
        invocation.execution().invocation_id().as_str(),
        "invoke-route"
    );
    assert_eq!(invocation.route_id(), "route");
    assert_eq!(invocation.target_module(), "target");
    assert_eq!(invocation.target_operation(), "run");
    assert_eq!(
        invocation
            .target_generation()
            .admitted()
            .handshake()
            .generation_id()
            .as_str(),
        "generation-target"
    );
    assert!(matches!(
        startup.admit_invocation(
            router_core::InvocationId::new("invoke-missing").unwrap(),
            "missing-route"
        ),
        Err(InvocationAdmissionError::UnknownRoute { route_id }) if route_id == "missing-route"
    ));
}

#[test]
fn startup_publication_failure_cleans_all_modules_and_reports_cleanup_failure_safely() {
    let source = file_source("/cfg/router.json");
    let snapshot = resolve(vec![source], CliOverrides::default(), vec![]).unwrap();
    let mut adapter = FakeStartupAdapter {
        wrong_identity_module: Some("target".into()),
        fail_cleanup_module: Some("source".into()),
        ..FakeStartupAdapter::default()
    };
    let error = start_serving(
        &snapshot,
        ConfigGenerationId::new("config-publication-failure").unwrap(),
        &mut adapter,
    )
    .unwrap_err();
    assert_eq!(error.stage, StartupStage::Publication);
    assert!(error.module_id.is_none());
    assert_eq!(error.message, "startup publication validation failed");
    assert_eq!(
        error.cleanup_failures,
        [("source".into(), "cleanup failed".into())]
    );
    assert_eq!(
        adapter.calls,
        [
            "preflight",
            "start:source",
            "start:target",
            "cleanup:target",
            "cleanup:source"
        ]
    );
}

#[test]
fn startup_publication_rejects_unadvertised_route_operation() {
    let mut source = file_source("/cfg/router.json");
    if let RouteChange::Add(route) = &mut source.config.routes[0] {
        route.target_operation = "missing-operation".into();
    }
    let snapshot = resolve(vec![source], CliOverrides::default(), vec![]).unwrap();
    let mut adapter = FakeStartupAdapter::default();
    let error = start_serving(
        &snapshot,
        ConfigGenerationId::new("config-operation-check").unwrap(),
        &mut adapter,
    )
    .unwrap_err();
    assert_eq!(error.stage, StartupStage::Publication);
    assert_eq!(
        adapter.calls,
        [
            "preflight",
            "start:source",
            "start:target",
            "cleanup:target",
            "cleanup:source"
        ]
    );
}

#[test]
fn startup_adapter_cleans_up_after_partial_start_failure() {
    let source = file_source("/cfg/router.json");
    let snapshot = resolve(vec![source], CliOverrides::default(), vec![]).unwrap();
    let mut adapter = FakeStartupAdapter {
        fail_module: Some("target".into()),
        ..FakeStartupAdapter::default()
    };
    let error = start_serving(
        &snapshot,
        ConfigGenerationId::new("config-19").unwrap(),
        &mut adapter,
    )
    .unwrap_err();
    assert_eq!(error.stage, StartupStage::ModuleAdmission);
    assert_eq!(error.module_id.as_deref(), Some("target"));
    assert!(error.cleanup_failures.is_empty());
    assert_eq!(
        adapter.calls,
        [
            "preflight",
            "start:source",
            "start:target",
            "cleanup:target",
            "cleanup:source"
        ]
    );
}

#[test]
fn startup_preflight_failure_has_no_module_side_effects() {
    struct RejectPreflight;
    impl StartupAdapter for RejectPreflight {
        type Error = &'static str;
        fn preflight(&mut self, _: &ValidatedSnapshot) -> Result<(), Self::Error> {
            Err("ignored details")
        }
        fn start_and_admit(
            &mut self,
            _: &EffectiveModule,
            _: router_core::DescriptorPolicy,
            _: router_json_schema::Limits,
        ) -> Result<router_core::AdmittedGeneration, Self::Error> {
            panic!("module side effect must not run after preflight failure")
        }
        fn cleanup(&mut self, _: &str) -> Result<(), Self::Error> {
            panic!("no module was started")
        }
    }
    let snapshot = resolve(
        vec![file_source("/cfg/router.json")],
        CliOverrides::default(),
        vec![],
    )
    .unwrap();
    let error = start_serving(
        &snapshot,
        ConfigGenerationId::new("config-20").unwrap(),
        &mut RejectPreflight,
    )
    .unwrap_err();
    assert_eq!(error.stage, StartupStage::Preflight);
    assert!(error.module_id.is_none());
    assert_eq!(error.message, "startup preflight failed");
    assert!(error.cleanup_failures.is_empty());
}

#[test]
fn machine_readable_rejected_fixtures_are_rejected() {
    let unknown = parse_json(
        include_str!("../fixtures/rejected/unknown-field.json"),
        SourceProvenance::file(
            "rejected/unknown-field.json",
            "/fixtures/unknown-field.json",
        ),
    )
    .unwrap_err();
    assert_eq!(unknown.category, ConfigErrorCategory::UnknownField);

    let insecure = parse_json(
        include_str!("../fixtures/rejected/insecure-endpoint.json"),
        SourceProvenance::file(
            "rejected/insecure-endpoint.json",
            "/fixtures/insecure-endpoint.json",
        ),
    )
    .unwrap();
    assert_eq!(
        resolve(vec![insecure], CliOverrides::default(), vec![])
            .unwrap_err()
            .category,
        ConfigErrorCategory::InvalidValue
    );
}

#[test]
fn defaults_and_file_owner_relative_paths() {
    let source = file_source("/etc/router/main.json");
    let snapshot = resolve(vec![source], CliOverrides::default(), vec![]).unwrap();
    let config = snapshot.config();
    assert_eq!(config.limits().control_message_bytes, 4 * 1024 * 1024);
    assert_eq!(config.limits().inline_binary_bytes, 256 * 1024);
    assert_eq!(config.limits().inline_json_bytes, 1024 * 1024);
    assert_eq!(config.limits().active_invocations_per_module, 64);
    assert_eq!(config.limits().active_invocations_per_router, 512);
    assert_eq!(config.limits().event_queue_count, 10_000);
    assert_eq!(config.limits().event_queue_bytes, 64 * 1024 * 1024);
    assert_eq!(config.limits().branch_fanout, 32);
    assert_eq!(config.limits().schema_descriptor_bytes, 1024 * 1024);
    assert_eq!(config.limits().schema_nesting_depth, 64);
    assert_eq!(config.limits().operations_per_module, 1024);
    assert_eq!(config.limits().schema_payload_bytes, 8 * 1024 * 1024);
    assert_eq!(config.limits().schema_validation_budget_ms, 100);
    assert_eq!(config.limits().active_root_runtimes, 128);
    assert_eq!(config.limits().child_depth, 8);
    assert_eq!(config.limits().children_per_parent, 32);
    assert_eq!(config.limits().active_branches_per_runtime, 128);
    assert_eq!(config.limits().stream_buffer_bytes, 4 * 1024 * 1024);
    assert_eq!(config.limits().transfer_chunk_bytes, 1024 * 1024);
    assert_eq!(config.limits().transfer_bytes, 2 * 1024 * 1024 * 1024);
    assert_eq!(
        config.limits().transfer_storage_bytes,
        10 * 1024 * 1024 * 1024
    );
    assert_eq!(config.limits().event_dedup_retention_seconds, 24 * 60 * 60);
    assert_eq!(config.limits().invocation_dedup_retention_seconds, 10 * 60);
    assert_eq!(config.limits().transfer_lease_seconds, 60 * 60);
    assert_eq!(
        config.limits().incomplete_transfer_retention_seconds,
        10 * 60
    );
    assert_eq!(config.limits().cancellation_grace_seconds, 5);
    assert_eq!(config.limits().terminal_task_retention_seconds, 3600);
    let program = match &config.modules()["source"].definition.connection {
        ModuleConnection::Local { program, .. } => program,
        _ => unreachable!(),
    };
    assert_eq!(program, &PathBuf::from("/etc/router/source-bin"));
}

#[test]
fn ordered_files_cli_and_mapped_environment_precedence() {
    let first = file_source("/one/config.json");
    let second = RawSource {
        provenance: SourceProvenance::file("second", "/two/config.json"),
        config: RawConfig {
            modules: vec![ModuleChange::Replace(local_module(
                "target",
                "second-program",
            ))],
            routes: vec![],
            model: Some(ModelSettings {
                adapter_id: "adapter".into(),
                model_id: "file-model".into(),
                endpoint: None,
                credential_ref: None,
            }),
            limits: None,
        },
    };
    let cli = CliOverrides {
        modules: vec![ModuleChange::Replace(local_module(
            "target",
            "/cli-program",
        ))],
        model: Some(ModelSettings {
            adapter_id: "adapter".into(),
            model_id: "cli-model".into(),
            endpoint: None,
            credential_ref: None,
        }),
        ..Default::default()
    };
    let env = vec![EnvironmentMapping {
        variable: "APP_MODEL".into(),
        value: "env-model".into(),
        target: EnvironmentTarget::ModelId,
    }];
    let snapshot = resolve_startup(
        vec![first, second],
        cli,
        SourceProvenance::cli("CLI", Some("/cli".into())),
        env,
        SourceProvenance::environment("mapped env", None),
    )
    .unwrap();
    let target_program = match &snapshot.config().modules()["target"].definition.connection {
        ModuleConnection::Local { program, .. } => program,
        _ => unreachable!(),
    };
    assert_eq!(target_program, &PathBuf::from("/cli-program"));
    assert_eq!(snapshot.config().model().unwrap().model_id, "env-model");
}

#[test]
fn ignores_unmapped_environment_values() {
    let snapshot = resolve(
        vec![file_source("/etc/router/config.json")],
        CliOverrides::default(),
        vec![],
    )
    .unwrap();
    assert_eq!(snapshot.config().modules().len(), 2);
}

#[test]
fn duplicate_ids_require_explicit_replace_and_replacement_is_whole_definition() {
    let mut second = file_source("/two/config.json");
    second.config.modules = vec![ModuleChange::Add(local_module("target", "ignored"))];
    let error = resolve(
        vec![file_source("/one/config.json"), second],
        CliOverrides::default(),
        vec![],
    )
    .unwrap_err();
    assert_eq!(error.category, ConfigErrorCategory::DuplicateId);
    let cli = CliOverrides {
        modules: vec![ModuleChange::Replace(ModuleDefinition {
            id: "target".into(),
            connection: ModuleConnection::Local {
                program: "/bin/new".into(),
                argv: vec![],
                working_directory: None,
            },
            allowed_capabilities: Default::default(),
        })],
        ..Default::default()
    };
    let mut initial = file_source("/one/config.json");
    initial.config.routes.clear();
    let replaced = resolve_startup(
        vec![initial],
        cli,
        SourceProvenance::cli("CLI", Some("/cli".into())),
        vec![],
        SourceProvenance::environment("env", None),
    )
    .unwrap();
    assert!(replaced.config().modules()["target"]
        .definition
        .allowed_capabilities
        .is_empty());
}

#[test]
fn duplicate_route_ids_and_broken_references_are_rejected() {
    let incomplete = RawSource {
        provenance: SourceProvenance::file("route", "/one/config.json"),
        config: RawConfig {
            modules: vec![],
            routes: vec![RouteChange::Add(RouteDefinition {
                id: "route".into(),
                source_module: "".into(),
                source_operation: "begin".into(),
                target_module: "target".into(),
                target_capability: "tools".into(),
                target_operation: "run".into(),
            })],
            model: None,
            limits: Some(Limits::default()),
        },
    };
    assert_eq!(
        resolve(vec![incomplete], CliOverrides::default(), vec![])
            .unwrap_err()
            .category,
        ConfigErrorCategory::MissingField
    );

    let mut second = file_source("/two/config.json");
    second.config.routes = vec![RouteChange::Add(route("route"))];
    let error = resolve(
        vec![file_source("/one/config.json"), second],
        CliOverrides::default(),
        vec![],
    )
    .unwrap_err();
    assert_eq!(error.category, ConfigErrorCategory::DuplicateId);
    let mut broken = file_source("/one/config.json");
    broken.config.routes[0] = RouteChange::Add(RouteDefinition {
        target_module: "missing".into(),
        ..route("route")
    });
    assert_eq!(
        resolve(vec![broken], CliOverrides::default(), vec![])
            .unwrap_err()
            .category,
        ConfigErrorCategory::InvalidReference
    );
}

#[test]
fn cli_relative_paths_without_base_are_ambiguous() {
    let cli = CliOverrides {
        modules: vec![ModuleChange::Add(local_module("cli", "relative-program"))],
        ..Default::default()
    };
    let error = resolve_startup(
        vec![file_source("/one/config.json")],
        cli,
        SourceProvenance::cli("CLI", None),
        vec![],
        SourceProvenance::environment("env", None),
    )
    .unwrap_err();
    assert_eq!(error.category, ConfigErrorCategory::AmbiguousPath);
}

#[test]
fn cli_path_uses_explicit_base_directory() {
    let cli = CliOverrides {
        modules: vec![ModuleChange::Add(local_module("cli", "relative-program"))],
        ..Default::default()
    };
    let snapshot = resolve_startup(
        vec![file_source("/one/config.json")],
        cli,
        SourceProvenance::cli("CLI", Some("/cli".into())),
        vec![],
        SourceProvenance::environment("env", None),
    )
    .unwrap();
    let program = match &snapshot.config().modules()["cli"].definition.connection {
        ModuleConnection::Local { program, .. } => program,
        _ => unreachable!(),
    };
    assert_eq!(program, &PathBuf::from("/cli/relative-program"));
}

#[test]
fn structured_program_and_argv_are_kept_separate() {
    let input = r#"{"modules":[{"operation":"add","definition":{"id":"local","connection":{"kind":"local","program":"/usr/bin/tool","argv":["one two","; not shell"]}}}],"routes":[]}"#;
    let parsed = parse_json(input, SourceProvenance::file("fixture", "/cfg/input.json")).unwrap();
    assert!(
        matches!(&parsed.config.modules[0], ModuleChange::Add(ModuleDefinition { connection: ModuleConnection::Local { argv, .. }, .. }) if argv == &["one two", "; not shell"])
    );
}

#[test]
fn remote_endpoint_credential_reference_and_secret_redaction() {
    let input = r#"{"modules":[{"operation":"add","definition":{"id":"remote","connection":{"kind":"remote","endpoint":"https://module.example","credential_ref":"secret-store/operator-token"}}}],"routes":[]}"#;
    let parsed = parse_json(input, SourceProvenance::file("fixture", "/cfg/input.json")).unwrap();
    let snapshot = resolve(vec![parsed], CliOverrides::default(), vec![]).unwrap();
    assert!(
        matches!(&snapshot.config().modules()["remote"].definition.connection, ModuleConnection::Remote { credential_ref, .. } if credential_ref == "secret-store/operator-token")
    );
    let bad = r#"{"modules":[{"operation":"add","definition":{"id":"remote","connection":{"kind":"remote","endpoint":"http://module.example","credential_ref":"TOP-SECRET-VALUE"}}}],"routes":[]}"#;
    let bad_source = parse_json(bad, SourceProvenance::file("fixture", "/cfg/input.json")).unwrap();
    let error = resolve(vec![bad_source], CliOverrides::default(), vec![]).unwrap_err();
    assert!(!error.to_string().contains("TOP-SECRET-VALUE"));
}

#[test]
fn strict_unknown_duplicate_fields_and_invalid_limits_are_rejected() {
    let unknown = parse_json(
        r#"{"extra":true}"#,
        SourceProvenance::file("unknown", "/cfg/unknown.json"),
    )
    .unwrap_err();
    assert_eq!(unknown.category, ConfigErrorCategory::UnknownField);
    let duplicate = parse_json(
        r#"{"modules":[],"modules":[]}"#,
        SourceProvenance::file("duplicate", "/cfg/duplicate.json"),
    )
    .unwrap_err();
    assert_eq!(duplicate.category, ConfigErrorCategory::DuplicateField);
    let invalid = RawSource {
        provenance: SourceProvenance::file("limits", "/cfg/limits.json"),
        config: RawConfig {
            limits: Some(Limits {
                branch_fanout: 0,
                ..Limits::default()
            }),
            ..RawConfig {
                modules: vec![],
                routes: vec![],
                model: None,
                limits: Some(Limits::default()),
            }
        },
    };
    let err = resolve(vec![invalid], CliOverrides::default(), vec![]).unwrap_err();
    assert_eq!(err.category, ConfigErrorCategory::LimitExceeded);
    assert_eq!(err.field_path, "limits.branch_fanout");
}

#[test]
fn model_requires_identity_and_secure_endpoint() {
    let bad = RawSource {
        provenance: SourceProvenance::file("model", "/cfg/model.json"),
        config: RawConfig {
            modules: vec![],
            routes: vec![],
            model: Some(ModelSettings {
                adapter_id: "a".into(),
                model_id: "m".into(),
                endpoint: Some("http://provider".into()),
                credential_ref: None,
            }),
            limits: Some(Limits::default()),
        },
    };
    let err = resolve(vec![bad], CliOverrides::default(), vec![]).unwrap_err();
    assert_eq!(err.category, ConfigErrorCategory::InvalidValue);
    assert_eq!(err.field_path, "model.endpoint");
}

#[test]
fn provenance_tracks_each_file_and_final_cli_environment_values() {
    let first = file_source("/one/config.json");
    let second = RawSource {
        provenance: SourceProvenance::file("second-config", "/two/override.json"),
        config: RawConfig {
            modules: vec![ModuleChange::Replace(local_module("target", "worker"))],
            routes: vec![],
            model: Some(ModelSettings {
                adapter_id: "adapter".into(),
                model_id: "file-model".into(),
                endpoint: None,
                credential_ref: None,
            }),
            limits: None,
        },
    };
    let cli = CliOverrides {
        model: Some(ModelSettings {
            adapter_id: "adapter".into(),
            model_id: "cli-model".into(),
            endpoint: None,
            credential_ref: None,
        }),
        ..Default::default()
    };
    let snapshot = resolve_startup(
        vec![first, second],
        cli,
        SourceProvenance::cli("CLI", None),
        vec![EnvironmentMapping {
            variable: "APP_MODEL".into(),
            value: "env-model".into(),
            target: EnvironmentTarget::ModelId,
        }],
        SourceProvenance::environment("mapped environment", None),
    )
    .unwrap();

    let module_source = &snapshot.config().modules()["target"].source;
    assert_eq!(module_source.kind, SourceKind::File);
    assert_eq!(module_source.name, "second-config");
    assert_eq!(
        module_source.owner_file,
        Some(PathBuf::from("/two/override.json"))
    );
    assert_eq!(snapshot.config().model().unwrap().model_id, "env-model");
    assert_eq!(
        snapshot.model_source().unwrap().kind,
        SourceKind::Environment
    );
    assert_eq!(snapshot.model_source().unwrap().name, "mapped environment");
    assert_eq!(snapshot.limits_source().kind, SourceKind::File);
    assert_eq!(
        snapshot.limits_source().owner_file,
        Some(PathBuf::from("/one/config.json"))
    );
    let error = resolve_startup(
        vec![RawSource {
            provenance: SourceProvenance::file("model", "/one/model.json"),
            config: RawConfig {
                modules: vec![],
                routes: vec![],
                model: Some(ModelSettings {
                    adapter_id: "adapter".into(),
                    model_id: "file-model".into(),
                    endpoint: None,
                    credential_ref: None,
                }),
                limits: None,
            },
        }],
        CliOverrides::default(),
        SourceProvenance::cli("CLI", None),
        vec![EnvironmentMapping {
            variable: "APP_MODEL".into(),
            value: "   ".into(),
            target: EnvironmentTarget::ModelId,
        }],
        SourceProvenance::environment("mapped environment", None),
    )
    .unwrap_err();
    assert_eq!(error.source.kind, SourceKind::Environment);
    assert_eq!(error.source.name, "mapped environment");
    assert_eq!(error.field_path, "model.model_id");
}

#[test]
fn file_relative_paths_use_each_owning_file_directory() {
    let first = RawSource {
        provenance: SourceProvenance::file("first", "/one/nested/first.json"),
        config: RawConfig {
            modules: vec![ModuleChange::Add(local_module("first", "bin/worker"))],
            routes: vec![],
            model: None,
            limits: Some(Limits::default()),
        },
    };
    let second = RawSource {
        provenance: SourceProvenance::file("second", "/two/config.json"),
        config: RawConfig {
            modules: vec![ModuleChange::Add(local_module("second", "./bin/worker"))],
            routes: vec![],
            model: None,
            limits: None,
        },
    };
    let snapshot = resolve(vec![first, second], CliOverrides::default(), vec![]).unwrap();
    for (id, expected) in [
        ("first", "/one/nested/bin/worker"),
        ("second", "/two/bin/worker"),
    ] {
        let program = match &snapshot.config().modules()[id].definition.connection {
            ModuleConnection::Local { program, .. } => program,
            _ => unreachable!(),
        };
        assert_eq!(program, &PathBuf::from(expected));
    }
}

#[test]
fn secret_sentinel_is_absent_from_display_and_debug_for_remote_validation_errors() {
    let secret = "SYNTHETIC-SECRET-SENTINEL-9f62";
    for (endpoint, credential_ref, expected_field) in [
        (
            "http://module.example",
            secret,
            "modules[].connection.endpoint",
        ),
        ("https://", secret, "modules[].connection.endpoint"),
        (
            "https://module.example",
            "",
            "modules[].connection.credential_ref",
        ),
    ] {
        let input = format!(
            r#"{{"modules":[{{"operation":"add","definition":{{"id":"remote","connection":{{"kind":"remote","endpoint":"{endpoint}","credential_ref":"{credential_ref}"}}}}}}],"routes":[]}}"#
        );
        let source = parse_json(
            &input,
            SourceProvenance::file("synthetic-secret-case", "/cfg/remote.json"),
        )
        .unwrap();
        let error = resolve(vec![source], CliOverrides::default(), vec![]).unwrap_err();
        assert_eq!(error.category, ConfigErrorCategory::InvalidValue);
        assert_eq!(error.field_path, expected_field);
        assert_eq!(error.source.kind, SourceKind::File);
        assert_eq!(error.source.name, "synthetic-secret-case");
        assert!(!error.to_string().contains(secret));
        assert!(!format!("{error:?}").contains(secret));
    }
}

#[test]
fn repeated_resolution_is_deterministic_for_successful_snapshots() {
    let inputs = vec![file_source("/one/config.json")];
    let cli = CliOverrides {
        modules: vec![ModuleChange::Replace(local_module("target", "/bin/target"))],
        ..Default::default()
    };
    let first = resolve_startup(
        inputs.clone(),
        cli.clone(),
        SourceProvenance::cli("CLI", Some("/cli".into())),
        vec![],
        SourceProvenance::environment("mapped env", None),
    )
    .unwrap();
    let second = resolve_startup(
        inputs,
        cli,
        SourceProvenance::cli("CLI", Some("/cli".into())),
        vec![],
        SourceProvenance::environment("mapped env", None),
    )
    .unwrap();
    assert_eq!(first, second);
    assert_eq!(
        first.config().modules()["target"].source.kind,
        SourceKind::Cli
    );
    assert_eq!(
        first.config().modules()["source"].source.owner_file,
        Some(PathBuf::from("/one/config.json"))
    );
}

#[test]
fn repeated_resolution_is_deterministic_including_error_location() {
    let bad = RawSource {
        provenance: SourceProvenance::file("broken", "/cfg/broken.json"),
        config: RawConfig {
            modules: vec![],
            routes: vec![RouteChange::Add(route("orphan"))],
            model: None,
            limits: Some(Limits::default()),
        },
    };
    let first = resolve(vec![bad.clone()], CliOverrides::default(), vec![]).unwrap_err();
    let second = resolve(vec![bad], CliOverrides::default(), vec![]).unwrap_err();
    assert_eq!(first, second);
    assert_eq!(
        first.source.owner_file,
        Some(PathBuf::from("/cfg/broken.json"))
    );
    assert_eq!(first.field_path, "routes.orphan.source_module");
}
