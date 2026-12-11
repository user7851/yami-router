from __future__ import annotations

import json
from types import SimpleNamespace

from modular_agent.configuration.loader import DEFAULT_CONFIG
from modular_agent.contracts.protocol import ModelResult, ToolCall, ToolSpec
from modular_agent.routing.router import Router


class FakeMCPServer:
    def __init__(self, name, config):
        self.name = name
        self.config = config
        self.status = "available"
        self.calls = []

    def tools(self):
        if self.status != "available":
            return []
        return [ToolSpec(f"{self.name}.echo", "Echo text", {
            "type": "object",
            "properties": {"text": {"type": "string"}},
            "required": ["text"],
        })]

    def execute(self, name, arguments):
        self.calls.append((name, arguments))
        return {"text": arguments["text"]}


class FakeCore:
    def __init__(self):
        self.calls = 0

    def complete(self, messages, profile, tools):
        self.calls += 1
        if self.calls == 1:
            assert any(tool.name == "echo.echo" for tool in tools)
            message = {"role": "assistant", "content": None, "tool_calls": []}
            return ModelResult(None, [ToolCall("call-1", "echo.echo", {"text": "hello"})], message, "fake")
        assert '"text": "hello"' in messages[-1]["content"]
        return ModelResult("<answer>done</answer>", [], {"role": "assistant", "content": "<answer>done</answer>"}, "fake")


def test_router_loads_enabled_stdio_server_from_single_config_and_dispatches(tmp_path, monkeypatch):
    mcp_config = tmp_path / "mcp.json"
    mcp_config.write_text(json.dumps({"servers": [
        {"name": "off", "status": "disabled", "transport": "stdio", "command": "never"},
        {"name": "echo", "status": "enabled", "transport": "stdio", "command": "python", "args": []},
    ]}), encoding="utf-8")
    monkeypatch.setattr("modular_agent.routing.router.MCPServer", FakeMCPServer)
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"].update({"modules": [], "mcp_config": str(mcp_config), "session_dir": str(tmp_path / "sessions")})

    router = Router(config, core=FakeCore())
    events = list(router.run(SimpleNamespace(
        content="echo", profile="medium", session_id="mcp-test", system=None,
        metadata={}, max_steps=3, request_id="request-1",
    )))

    assert [event.event for event in events if event.event not in ("status", "tool")] == ["block", "finished"]
    tool_event = next(event for event in events if event.event == "tool")
    assert tool_event.data["input"] == {"text": "hello"}
    assert tool_event.data["output"] == {"text": "hello"}
    assert next(event.block for event in events if event.event == "block").content == "done"
    assert set(router.modules) == {"echo"}
    assert router.modules["echo"].calls == [("echo.echo", {"text": "hello"})]
    rows = [json.loads(line) for line in (tmp_path / "sessions" / "mcp-test.jsonl").read_text(encoding="utf-8").splitlines()]
    assert any(row.get("name") == "echo.echo" and row.get("result") == {"text": "hello"} for row in rows)


def test_broken_mcp_configuration_does_not_break_router(tmp_path, caplog):
    mcp_config = tmp_path / "mcp.json"
    mcp_config.write_text("{broken", encoding="utf-8")
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["mcp_config"] = str(mcp_config)

    router = Router(config, core=FakeCore())

    assert router.modules == {}
    assert "Could not read MCP configuration" in caplog.text


def test_legacy_mcp_config_is_limited_by_current_catalog_allowlist(tmp_path, monkeypatch, caplog):
    mcp_config = tmp_path / "mcp.json"
    mcp_config.write_text(json.dumps({"servers": [
        {"name": "echo", "status": "enabled", "transport": "stdio", "command": "noop"},
    ]}), encoding="utf-8")
    monkeypatch.setattr("modular_agent.routing.router.MCPServer", FakeMCPServer)
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"].update({
        "mcp_config": str(mcp_config),
        "manifest_data": {"modules": [{"name": "other", "kind": "mcp", "enabled": True}]},
    })

    router = Router(config, core=FakeCore())

    assert "echo" not in router.modules
    assert "not declared in the manifest" in caplog.text


def test_manifest_visibility_discovers_module_tools_on_demand(tmp_path, monkeypatch):
    mcp_config = tmp_path / "mcp.json"
    mcp_config.write_text(json.dumps({"servers": [
        {"name": "echo", "status": "enabled", "transport": "stdio", "command": "noop"},
    ]}), encoding="utf-8")
    monkeypatch.setattr("modular_agent.routing.router.MCPServer", FakeMCPServer)
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"].update({
        "modules": [], "mcp_config": str(mcp_config),
        "manifest_data": {"modules": [{"name": "echo", "kind": "mcp", "description": "Echo", "visibility": "on_demand", "enabled": True}]},
    })

    router = Router(config, core=FakeCore())
    initial_names = {tool.name for tool in router._available_tools()}

    assert "echo.echo" not in initial_names
    assert {"router.list_modules", "router.list_tools"}.issubset(initial_names)
    assert router._execute_tool("router.list_modules", {}) == {"modules": [{"name": "echo", "description": "Echo"}]}
    discovery = router._execute_tool("router.list_tools", {"module": "echo"})

    assert discovery["tools"][0]["name"] == "echo.echo"
    assert "echo.echo" in {tool.name for tool in router._available_tools()}
    assert router._execute_tool("echo.echo", {"text": "hi"}) == {"text": "hi"}


def test_hidden_module_is_not_listed_or_discovered(tmp_path, monkeypatch):
    mcp_config = tmp_path / "mcp.json"
    mcp_config.write_text(json.dumps({"servers": [
        {"name": "echo", "status": "enabled", "transport": "stdio", "command": "noop"},
    ]}), encoding="utf-8")
    monkeypatch.setattr("modular_agent.routing.router.MCPServer", FakeMCPServer)
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"].update({
        "mcp_config": str(mcp_config),
        "manifest_data": {"modules": [{"name": "echo", "kind": "mcp", "visibility": "hidden"}]},
    })

    router = Router(config, core=FakeCore())

    assert router._module_catalog() == []
    assert router._execute_tool("router.list_tools", {"module": "echo"})["error"]
    assert router._execute_tool("echo.echo", {"text": "hi"})["error"]


def test_manifest_can_hide_specific_mcp_tools(tmp_path, monkeypatch):
    mcp_config = tmp_path / "mcp.json"
    mcp_config.write_text(json.dumps({"servers": [
        {"name": "echo", "status": "enabled", "transport": "stdio", "command": "noop"},
    ]}), encoding="utf-8")
    monkeypatch.setattr("modular_agent.routing.router.MCPServer", FakeMCPServer)
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"].update({
        "mcp_config": str(mcp_config),
        "manifest_data": {"modules": [{"name": "echo", "kind": "mcp", "visibility": "always", "tools": ["not_echo"]}]},
    })

    router = Router(config, core=FakeCore())

    assert "echo.echo" not in {tool.name for tool in router._available_tools()}
    assert router._execute_tool("echo.echo", {"text": "hi"})["error"]


def test_invalid_enabled_mcp_server_does_not_prevent_other_servers_from_loading(tmp_path, monkeypatch, caplog):
    mcp_config = tmp_path / "mcp.json"
    mcp_config.write_text(json.dumps({"servers": [
        {"name": "unsupported", "status": "enabled", "transport": "http"},
        {"name": "healthy", "status": "enabled", "transport": "stdio", "command": "noop"},
    ]}), encoding="utf-8")
    monkeypatch.setattr("modular_agent.routing.router.MCPServer", FakeMCPServer)
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"].update({"modules": [], "mcp_config": str(mcp_config)})

    router = Router(config, core=FakeCore())

    assert set(router.modules) == {"healthy"}
    assert "Could not load MCP server 'unsupported'" in caplog.text


def test_missing_mcp_config_is_error(tmp_path):
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["mcp_config"] = str(tmp_path / "absent.json")
    import pytest
    with pytest.raises(FileNotFoundError, match="MCP configuration file not found"):
        Router(config, core=FakeCore())
