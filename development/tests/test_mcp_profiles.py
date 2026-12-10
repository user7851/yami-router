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


def test_development_profile_keeps_shell_allowlist_restricted():
    profile_path = Path(__file__).parents[2] / "project" / "mcp-profiles" / "custom" / "development.json"
    profile = json.loads(profile_path.read_text(encoding="utf-8"))
    servers = {server["name"]: server for server in profile["servers"]}
    shell = servers["shell"]
    allowed = set(shell["env"]["ALLOW_COMMANDS"].split(","))

    assert "MCP_SHELL_SAFE_PATH" in shell["env"]
    assert not allowed.intersection({"python", "python3", "sh", "bash", "node"})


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


def test_cli_selects_named_mcp_profile(tmp_path, monkeypatch, capsys):
    profiles = tmp_path / "profiles"
    profiles.mkdir()
    (profiles / "coding.json").write_text(json.dumps({"servers": [
        {"name": "coding", "status": "enabled", "transport": "stdio", "command": "noop"}
    ]}), encoding="utf-8")
    captured = {}

    class FakeRouter:
        def __init__(self, config):
            captured["path"] = config["router"]["mcp_config"]
            self.modules = {"coding": FakeMCPServer("coding", {})}

        def _available_tools(self):
            return []

        def close(self):
            pass

    monkeypatch.setattr(cli, "load_config", lambda path: {
        "router": {"mcp_profiles_dir": str(profiles)}
    })
    monkeypatch.setattr(cli, "Router", FakeRouter)

    assert cli.main(["--mcp-profile", "coding", "--list-tools"]) == 0
    assert Path(captured["path"]) == profiles / "coding.json"
    assert json.loads(capsys.readouterr().out) == []


def test_cli_rejects_unknown_mcp_profile(tmp_path, monkeypatch, capsys):
    profiles = tmp_path / "profiles"
    profiles.mkdir()
    monkeypatch.setattr(cli, "load_config", lambda path: {
        "router": {"mcp_profiles_dir": str(profiles)}
    })

    assert cli.main(["--mcp-profile", "missing", "--list-tools"]) == 2
    assert "MCP configuration file not found" in capsys.readouterr().err


def test_cli_rejects_profile_path_traversal(monkeypatch, capsys):
    monkeypatch.setattr(cli, "load_config", lambda path: {})

    assert cli.main(["--mcp-profile", "../outside", "--list-tools"]) == 2
    assert "simple profile name" in capsys.readouterr().err
