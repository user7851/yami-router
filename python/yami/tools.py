"""Optional local MCP tools participant: python -m yami.tools (install yami[tools])."""

import argparse
import asyncio
from contextlib import asynccontextmanager
import json
from pathlib import Path

from .client import Peer, encode


CATALOG = "chat.tools"
INVOKE = "chat.tools.invoke"
_NAME = "uppercase"
_MAX_TEXT = 4096
_MAX_RESULT_JSON = 60 * 1024  # Leave room within the router's 64 KiB JSON limit.
_REFRESH_SECONDS = 0.25


def _valid_arguments(arguments):
    if not isinstance(arguments, dict) or arguments.keys() != {"text"}:
        return False
    text = arguments["text"]
    if not isinstance(text, str) or len(text) > _MAX_TEXT:
        return False
    try:
        text.encode("utf-8")
    except UnicodeEncodeError:
        return False
    return True


@asynccontextmanager
async def demo_session(disable_flag=None):
    """Real MCP client and server over private memory streams; no subprocess or network."""
    from mcp import ClientSession, types
    from mcp.server import Server
    from mcp.shared.memory import create_client_server_memory_streams

    def available():
        return disable_flag is None or not disable_flag.exists()

    async def list_tools(_context, _params):
        tools = []
        if available():
            tools.append(types.Tool(
                name=_NAME, description="Convert text to uppercase.",
                input_schema={"type": "object", "required": ["text"],
                              "properties": {"text": {"type": "string", "maxLength": _MAX_TEXT}},
                              "additionalProperties": False},
            ))
        return types.ListToolsResult(tools=tools)

    async def call_tool(_context, params):
        if params.name != _NAME or not available() or not _valid_arguments(params.arguments):
            return types.CallToolResult(is_error=True, content=[
                types.TextContent(type="text", text="Tool unavailable or invalid arguments."),
            ])
        return types.CallToolResult(content=[
            types.TextContent(type="text", text=params.arguments["text"].upper()),
        ])

    server = Server("yami-local-demo", on_list_tools=list_tools, on_call_tool=call_tool)
    async with create_client_server_memory_streams() as (client_streams, server_streams):
        async with asyncio.TaskGroup() as tasks:
            task = tasks.create_task(server.run(*server_streams, server.create_initialization_options()))
            try:
                async with ClientSession(*client_streams, read_timeout_seconds=1) as session:
                    await session.initialize()
                    yield session
            finally:
                task.cancel()


async def list_catalog(session):
    listing = await session.list_tools()
    return {"tools": [tool.model_dump(mode="json", by_alias=True, exclude_none=True)
                      for tool in listing.tools]}


async def publish_catalog(peer, session, previous=None):
    catalog = await list_catalog(session)
    if catalog != previous:
        outcome = await peer.set_variable(CATALOG, catalog)
        if outcome.outcome != "accepted":
            raise RuntimeError(f"router rejected {CATALOG}: {outcome.reason}")
    return catalog


async def invoke_tool(session, payload, timeout_ms):
    from mcp import MCPError, types

    try:
        request = json.loads(payload)
    except (ValueError, RecursionError):
        return False, {"error": "invalid_request"}
    if (not isinstance(request, dict) or request.keys() != {"name", "arguments"}
            or not isinstance(request["name"], str) or not _valid_arguments(request["arguments"])):
        return False, {"error": "invalid_request"}
    if request["name"] != _NAME:
        return False, {"error": "tool_failed"}
    try:
        result = await session.call_tool(_NAME, request["arguments"],
                                         read_timeout_seconds=min(timeout_ms / 1000, 1))
    except (MCPError, TimeoutError):
        return False, {"error": "tool_failed"}
    if (not isinstance(result, types.CallToolResult) or result.is_error or len(result.content) != 1
            or not isinstance(result.content[0], types.TextContent)):
        return False, {"error": "tool_failed"}
    value = {"text": result.content[0].text}
    if len(encode(value)) > _MAX_RESULT_JSON:
        return False, {"error": "tool_failed"}
    return True, value


async def serve(disable_flag=None):
    async with demo_session(disable_flag) as session:
        async with Peer.from_env(operations=[INVOKE]) as peer:
            catalog = await publish_catalog(peer, session)

            async def refresh():
                nonlocal catalog
                while True:
                    await asyncio.sleep(_REFRESH_SECONDS)
                    catalog = await publish_catalog(peer, session, catalog)

            async with asyncio.TaskGroup() as tasks:
                refresh_task = tasks.create_task(refresh()) if disable_flag is not None else None
                try:
                    async for frame in peer.events():
                        if frame.HasField("invoke") and frame.invoke.operation == INVOKE:
                            succeeded, result = await invoke_tool(session, frame.invoke.json,
                                                                  frame.invoke.timeout_ms)
                            await peer.reply(frame.id, result, succeeded=succeeded)
                finally:
                    if refresh_task is not None:
                        refresh_task.cancel()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disable-flag", type=Path, help="hide the demo tool while this path exists")
    args = parser.parse_args()
    asyncio.run(serve(args.disable_flag))


if __name__ == "__main__":
    main()
