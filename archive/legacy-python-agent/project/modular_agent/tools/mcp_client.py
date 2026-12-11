from __future__ import annotations

import asyncio
import concurrent.futures
import os
import threading
import logging
from typing import Any

from mcp import ClientSession, StdioServerParameters
from mcp.client.stdio import stdio_client

from ..contracts.protocol import ToolSpec


logger = logging.getLogger(__name__)
_MCP_ERRLOG = open(os.devnull, "w", encoding="utf-8")


class MCPServer:
    def __init__(self, name: str, config: dict[str, Any]):
        self.name = name
        self.config = config
        self.status = "available"
        self._tools: dict[str, str] = {}
        self._tool_specs: list[ToolSpec] | None = None
        self._loop = asyncio.new_event_loop()
        self._thread = threading.Thread(target=self._run_loop, daemon=True, name=f"mcp-{name}")
        self._queue: asyncio.Queue = asyncio.Queue()
        self._thread.start()
        self._session_manager = None
        self._session = None
        self._closed = False

    def tools(self) -> list[ToolSpec]:
        if self._tool_specs is None:
            discovered = self._submit(self._ensure_connected())
            self._tools = {tool.name: tool.name for tool in discovered}
            self._tool_specs = [
                ToolSpec(
                    name=f"{self.name}.{tool.name}",
                    description=tool.description or "",
                    parameters=tool.inputSchema or {"type": "object", "properties": {}},
                )
                for tool in discovered
            ]
        return list(self._tool_specs)

    def execute(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        prefix = f"{self.name}."
        if not name.startswith(prefix):
            raise ValueError(f"Tool {name!r} does not belong to MCP server {self.name!r}")
        remote_name = name[len(prefix):]
        if remote_name not in self._tools:
            raise ValueError(f"MCP tool {name!r} has not been discovered")
        return self._submit(self._execute(remote_name, arguments))

    def close(self) -> None:
        if self._closed:
            return
        try:
            self._submit(self._disconnect())
        finally:
            self._closed = True
            self._loop.call_soon_threadsafe(self._loop.stop)
            self._thread.join(timeout=5)

    async def _ensure_connected(self):
        if self._closed:
            raise RuntimeError(f"MCP server {self.name!r} is closed")
        if self._session is None:
            manager = stdio_client(
                self._server_parameters(),
                errlog=self.config.get("errlog", _MCP_ERRLOG),
            )
            read_stream, write_stream = await manager.__aenter__()
            session = ClientSession(read_stream, write_stream)
            try:
                await session.__aenter__()
                await session.initialize()
                result = await session.list_tools()
            except BaseException as error:
                await session.__aexit__(type(error), error, error.__traceback__)
                await manager.__aexit__(type(error), error, error.__traceback__)
                raise
            self._session_manager = manager
            self._session = session
            return result.tools
        result = await self._session.list_tools()
        self._tools = {tool.name: tool.name for tool in result.tools}
        self._tool_specs = [
            ToolSpec(
                name=f"{self.name}.{tool.name}",
                description=tool.description or "",
                parameters=tool.inputSchema or {"type": "object", "properties": {}},
            )
            for tool in result.tools
        ]
        return result.tools

    async def _execute(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        await self._ensure_connected()
        result = await self._session.call_tool(name, arguments)
        if result.structuredContent is not None:
            output: dict[str, Any] = {"structuredContent": result.structuredContent}
        else:
            output = {"content": [self._content_item(item) for item in result.content]}
        if result.isError:
            output["isError"] = True
        return output

    async def _disconnect(self) -> None:
        if self._session is not None:
            try:
                await self._session.__aexit__(None, None, None)
            finally:
                self._session = None
        if self._session_manager is not None:
            try:
                await self._session_manager.__aexit__(None, None, None)
            finally:
                self._session_manager = None

    def _server_parameters(self) -> StdioServerParameters:
        command = self.config.get("command")
        if not isinstance(command, str) or not command:
            raise ValueError(f"MCP server {self.name!r} requires a command")
        args = self.config.get("args", [])
        if not isinstance(args, list) or not all(isinstance(arg, str) for arg in args):
            raise ValueError(f"MCP server {self.name!r} args must be a list of strings")
        configured_env = self.config.get("env", {})
        if not isinstance(configured_env, dict):
            raise ValueError(f"MCP server {self.name!r} env must be an object")
        env = os.environ.copy()
        env.update({str(key): str(value) for key, value in configured_env.items()})
        return StdioServerParameters(
            command=command,
            args=args,
            env=env,
            cwd=self.config.get("cwd") or os.getcwd(),
        )

    def _submit(self, coroutine):
        if self._closed:
            coroutine.close()
            raise RuntimeError(f"MCP server {self.name!r} is closed")
        future: concurrent.futures.Future = concurrent.futures.Future()
        self._loop.call_soon_threadsafe(self._queue.put_nowait, (coroutine, future))
        return future.result()

    async def _process_queue(self) -> None:
        while True:
            coroutine, future = await self._queue.get()
            if future.cancelled():
                coroutine.close()
                continue
            try:
                result = await coroutine
            except BaseException as error:
                if not future.done():
                    future.set_exception(error)
            else:
                if not future.done():
                    future.set_result(result)

    def _run_loop(self) -> None:
        asyncio.set_event_loop(self._loop)
        self._loop.create_task(self._process_queue())
        self._loop.run_forever()
        pending = asyncio.all_tasks(self._loop)
        for task in pending:
            task.cancel()
        if pending:
            self._loop.run_until_complete(asyncio.gather(*pending, return_exceptions=True))
        self._loop.close()

    @staticmethod
    def _content_item(item: Any) -> dict[str, Any]:
        if hasattr(item, "text"):
            return {"type": "text", "text": item.text}
        if hasattr(item, "data"):
            return {"type": getattr(item, "type", "blob"), "mimeType": getattr(item, "mimeType", None), "data": item.data}
        return {"type": getattr(item, "type", "unknown")}
