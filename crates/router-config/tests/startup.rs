use startup_config::*;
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
