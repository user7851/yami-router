from __future__ import annotations

import sys

from modular_agent.mcp_client import MCPServer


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
