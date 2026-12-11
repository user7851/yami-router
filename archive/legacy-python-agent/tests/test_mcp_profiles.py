from __future__ import annotations

import json
from pathlib import Path

from modular_agent.interfaces import cli
from modular_agent.configuration.loader import DEFAULT_CONFIG
from modular_agent.routing.router import Router


class FakeMCPServer:
    def __init__(self, name, config):
        self.name = name
        self.config = config
        self.status = "available"

    def tools(self):
        return []

    def execute(self, name, arguments):
        return {}


def test_development_profile_keeps_shell_disabled_and_default_allowlist_restricted():
    root = Path(__file__).parents[2] / "project"
    catalog = json.loads((root / "modules.json").read_text(encoding="utf-8"))
    shell = next(module for module in catalog["modules"] if module["name"] == "shell")
    shell_config = json.loads((root / shell["config_file"]).read_text(encoding="utf-8"))
    profile = catalog["profiles"]["development"]
    allowed = set(shell_config["env"]["ALLOW_COMMANDS"].split(","))

    assert shell["enabled"] is False
    assert profile["modules"]["shell"]["enabled"] is False
    assert profile["modules"]["filesystem"]["enabled"] is True
    assert not allowed.intersection({"python", "python3", "sh", "bash", "node"})


def test_catalog_defines_builtin_modules_and_module_local_configs():
    root = Path(__file__).parents[2] / "project"
    catalog = json.loads((root / "modules.json").read_text(encoding="utf-8"))
    modules = {module["name"]: module for module in catalog["modules"]}

    assert set(modules) == {"answer", "filesystem", "shell", "calculator"}
    assert modules["filesystem"]["config_file"] == "modules/filesystem/config.json"
    assert modules["shell"]["config_file"] == "modules/shell/config.json"
    assert modules["calculator"]["enabled"] is False
    assert (root / "modules" / "filesystem" / "README.md").is_file()
    assert (root / "modules" / "shell" / "README.md").is_file()
    assert (root / "modules" / "calculator" / "README.md").is_file()


def test_router_uses_default_mcp_config(tmp_path, monkeypatch):
    mcp_config = tmp_path / "default.json"
    mcp_config.write_text(json.dumps({"servers": [
        {"name": "default", "status": "enabled", "transport": "stdio", "command": "noop"}
    ]}), encoding="utf-8")
    monkeypatch.setattr("modular_agent.routing.router.MCPServer", FakeMCPServer)
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["mcp_config"] = str(mcp_config)

    router = Router(config, core=object())

    assert set(router.modules) == {"default"}
    router.close()


def test_router_loads_module_config_from_project_relative_config_file(tmp_path, monkeypatch):
    module_dir = tmp_path / "modules" / "files"
    module_dir.mkdir(parents=True)
    (module_dir / "config.json").write_text(json.dumps({
        "transport": "stdio", "command": "from-file", "args": ["."]
    }), encoding="utf-8")
    catalog = tmp_path / "modules.json"
    catalog.write_text(json.dumps({
        "version": 1,
        "modules": [{"name": "files", "kind": "mcp", "enabled": True,
                     "config_file": "modules/files/config.json"}],
        "profiles": {},
    }), encoding="utf-8")
    monkeypatch.chdir(tmp_path.parent)
    monkeypatch.setattr("modular_agent.routing.router.MCPServer", FakeMCPServer)
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"].update({"mcp_catalog": str(catalog), "mcp_config": None,
                              "mcp_cwd": str(tmp_path), "manifest_data": {}})

    router = Router(config, core=object())

    assert router.modules["files"].config["command"] == "from-file"
    assert router.modules["files"].config["args"] == ["."]
    router.close()


def test_router_loads_mcp_modules_from_catalog_with_profile_overrides(tmp_path, monkeypatch):
    catalog = tmp_path / "modules.json"
    catalog.write_text(json.dumps({
        "version": 1,
        "modules": [
            {"name": "files", "kind": "mcp", "enabled": True,
             "config": {"transport": "stdio", "command": "base", "args": ["base"]}},
            {"name": "shell", "kind": "mcp", "enabled": False,
             "config": {"transport": "stdio", "command": "shell"}},
        ],
        "profiles": {"development": {"modules": {
            "files": {"config": {"command": "dev", "cwd": "."}},
            "shell": {"enabled": True},
        }}},
    }), encoding="utf-8")
    monkeypatch.setattr("modular_agent.routing.router.MCPServer", FakeMCPServer)
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"].update({"mcp_catalog": str(catalog), "mcp_config": None,
                              "mcp_profile": "development", "manifest_data": {}})

    router = Router(config, core=object())

    assert set(router.modules) == {"files", "shell"}
    assert router.modules["files"].config["command"] == "dev"
    assert router.modules["files"].config["args"] == ["base"]
    assert router.modules["shell"].config["command"] == "shell"
    assert router._module_catalog() == [
        {"name": "files", "description": "files"},
        {"name": "shell", "description": "shell"},
    ]
    router.close()


def test_user_mcp_overrides_apply_after_selected_profile(tmp_path, monkeypatch):
    catalog = tmp_path / "modules.json"
    catalog.write_text(json.dumps({
        "version": 1,
        "modules": [{"name": "files", "kind": "mcp", "enabled": True,
                     "config": {"command": "base", "args": ["base"]}}],
        "profiles": {"development": {"modules": {
            "files": {"enabled": True, "config": {"command": "profile", "cwd": "profile-dir"}}
        }}},
    }), encoding="utf-8")
    monkeypatch.setattr("modular_agent.routing.router.MCPServer", FakeMCPServer)
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"].update({
        "mcp_catalog": str(catalog), "mcp_config": None, "mcp_profile": "development",
        "mcp_overrides": {"files": {"enabled": True, "config": {"command": "user"}}},
        "manifest_data": {},
    })

    router = Router(config, core=object())

    assert router.modules["files"].config["command"] == "user"
    assert router.modules["files"].config["args"] == ["base"]
    assert router.modules["files"].config["cwd"] == "profile-dir"
    router.close()


def test_cli_selects_named_mcp_profile(tmp_path, monkeypatch, capsys):
    catalog = tmp_path / "modules.json"
    catalog.write_text(json.dumps({
        "version": 1,
        "modules": [{"name": "coding", "kind": "mcp", "enabled": True,
                     "config": {"transport": "stdio", "command": "noop"}}],
        "profiles": {"development": {"modules": {"coding": {"enabled": True}}}},
    }), encoding="utf-8")
    captured = {}

    class FakeRouter:
        def __init__(self, config, modules=None):
            captured.update(config["router"])
            self.modules = {"coding": FakeMCPServer("coding", {})}

        def _available_tools(self):
            return []

        def close(self):
            pass

    monkeypatch.setattr(cli, "load_config", lambda path: {
        "router": {"mcp_catalog": str(catalog), "mcp_config": None}
    })
    monkeypatch.setattr(cli, "Router", FakeRouter)

    assert cli.main(["--mcp-profile", "development", "--list-tools"]) == 0
    assert captured["mcp_profile"] == "development"
    assert json.loads(capsys.readouterr().out) == []


def test_cli_rejects_unknown_mcp_profile(tmp_path, monkeypatch, capsys):
    catalog = tmp_path / "modules.json"
    catalog.write_text(json.dumps({"version": 1, "modules": [], "profiles": {}}), encoding="utf-8")
    monkeypatch.setattr(cli, "load_config", lambda path: {
        "router": {"mcp_catalog": str(catalog), "mcp_config": None}
    })
    monkeypatch.setattr("modular_agent.routing.router.MCPServer", FakeMCPServer)

    assert cli.main(["--mcp-profile", "missing", "--list-tools"]) == 2
    assert "MCP profile not found" in capsys.readouterr().err


def test_profile_can_enable_catalog_modules_and_local_overrides_are_last_layer(tmp_path, monkeypatch):
    catalog = tmp_path / "modules.json"
    catalog.write_text(json.dumps({
        "version": 1,
        "modules": [
            {"name": "files", "kind": "mcp", "enabled": False,
             "config": {"command": "base"}},
            {"name": "calculator", "kind": "python", "enabled": False,
             "implementation": "modular_agent.tools.calculator:CalculatorModule"},
        ],
        "profiles": {"development": {"modules": {
            "files": {"enabled": True, "config": {"command": "profile"}},
            "calculator": {"enabled": True, "visibility": "always"},
        }}},
    }), encoding="utf-8")
    monkeypatch.setattr("modular_agent.routing.router.MCPServer", FakeMCPServer)
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"].update({
        "mcp_catalog": str(catalog), "mcp_config": None, "mcp_profile": "development",
        "mcp_overrides": {"files": {"enabled": True, "config": {"command": "user"}}},
        "manifest_data": {},
    })

    router = Router(config, core=object())

    assert set(router.modules) == {"files", "calculator"}
    assert router.modules["files"].config["command"] == "user"
    assert "calculator.evaluate" in {tool.name for tool in router._available_tools()}
    router.close()


def test_cli_rejects_profile_path_traversal(monkeypatch, capsys):
    monkeypatch.setattr(cli, "load_config", lambda path: {})

    assert cli.main(["--mcp-profile", "../outside", "--list-tools"]) == 2
    assert "simple profile name" in capsys.readouterr().err
