from __future__ import annotations

import sys

from modular_agent.mcp_client import MCPServer


def test_stdio_mcp_server_defaults_working_directory_to_current_directory(monkeypatch, tmp_path):
    monkeypatch.chdir(tmp_path)
    server = MCPServer("test", {"command": sys.executable, "args": ["--version"]})

    try:
        params = server._server_parameters()
        assert params.cwd == str(tmp_path)
    finally:
        server.close()


def test_router_preserves_explicit_mcp_cwd(monkeypatch, tmp_path):
    import json

    from modular_agent import router as router_module

    explicit_cwd = tmp_path / "custom"
    config_path = tmp_path / "mcp.json"
    config_path.write_text(json.dumps({"servers": [{"name": "probe", "status": "enabled", "command": "probe", "cwd": str(explicit_cwd)}]}), encoding="utf-8")
    captured = {}

    class FakeMCPServer:
        def __init__(self, name, config):
            captured["config"] = config

    monkeypatch.setattr(router_module, "MCPServer", FakeMCPServer)
    router = router_module.Router.__new__(router_module.Router)
    router.config = {"router": {"mcp_config": str(config_path), "mcp_cwd": str(tmp_path)}}
    router.modules = {}

    router._load_mcp_servers()

    assert captured["config"]["cwd"] == str(explicit_cwd)


def test_router_supplies_project_cwd_to_mcp_servers(monkeypatch, tmp_path):
    import json

    from modular_agent import router as router_module

    config_path = tmp_path / "mcp.json"
    config_path.write_text(json.dumps({"servers": [{"name": "probe", "status": "enabled", "command": "probe"}]}), encoding="utf-8")
    captured = {}

    class FakeMCPServer:
        def __init__(self, name, config):
            captured["name"] = name
            captured["config"] = config

    monkeypatch.setattr(router_module, "MCPServer", FakeMCPServer)
    router = router_module.Router.__new__(router_module.Router)
    router.config = {"router": {"mcp_config": str(config_path), "mcp_cwd": str(tmp_path)}}
    router.modules = {}

    router._load_mcp_servers()

    assert captured["name"] == "probe"
    assert captured["config"]["cwd"] == str(tmp_path)


def test_router_resolves_relative_mcp_cwd_against_project(monkeypatch, tmp_path):
    import json

    from modular_agent import router as router_module

    config_path = tmp_path / "mcp.json"
    config_path.write_text(json.dumps({"servers": [{"name": "probe", "status": "enabled", "command": "probe", "cwd": "subdir"}]}), encoding="utf-8")
    captured = {}

    class FakeMCPServer:
        def __init__(self, name, config):
            captured["config"] = config

    monkeypatch.setattr(router_module, "MCPServer", FakeMCPServer)
    router = router_module.Router.__new__(router_module.Router)
    router.config = {"router": {"mcp_config": str(config_path), "mcp_cwd": str(tmp_path)}}
    router.modules = {}

    router._load_mcp_servers()

    assert captured["config"]["cwd"] == str((tmp_path / "subdir").resolve())


def test_stdio_mcp_server_discovers_and_executes_tools(tmp_path):
    server_script = tmp_path / "server.py"
    server_script.write_text(
        "from mcp.server.fastmcp import FastMCP\n"
        "server = FastMCP('test-server')\n"
        "@server.tool()\n"
        "def echo(text: str) -> str:\n"
        "    return text\n"
        "server.run(transport='stdio')\n",
        encoding="utf-8",
    )
    server = MCPServer("test", {"command": sys.executable, "args": [str(server_script)]})

    try:
        tools = server.tools()
        result = server.execute("test.echo", {"text": "hello MCP"})

        assert [tool.name for tool in tools] == ["test.echo"]
        assert tools[0].parameters["properties"]["text"]["type"] == "string"
        assert result["structuredContent"]["result"] == "hello MCP"
    finally:
        server.close()
