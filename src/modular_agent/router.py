from __future__ import annotations

import importlib
import importlib.metadata
import json
import time
import uuid
from datetime import datetime, timezone
from pathlib import Path
from typing import Any, Iterator

from .core import OpenAICompatibleCore
from .mcp_client import MCPServer
from .protocol import Block, Event, Request


class Router:
    def __init__(self, config: dict[str, Any], core: Any | None = None):
        self.config = config
        self.core = core or OpenAICompatibleCore(config.get("core", {}))
        self.modules: dict[str, Any] = {}
        self._load_modules()
        self._load_mcp_servers()

    def _load_modules(self) -> None:
        wanted = self.config.get("router", {}).get("modules", [])
        builtin = {"calculator": "modular_agent.modules.calculator:CalculatorModule"}
        try:
            eps = importlib.metadata.entry_points()
            group = eps.select(group="modular_agent.modules") if hasattr(eps, "select") else eps.get("modular_agent.modules", [])
            discovered = {entry.name: entry for entry in group}
        except Exception:
            discovered = {}
        for name in wanted:
            try:
                if name in builtin:
                    module_path, class_name = builtin[name].split(":")
                    cls = getattr(importlib.import_module(module_path), class_name)
                elif name in discovered:
                    cls = discovered[name].load()
                else:
                    continue
                module = cls()
                if not hasattr(module, "tools") or not hasattr(module, "execute"):
                    continue
                self.modules[name] = module
            except Exception:
                continue

    def close(self) -> None:
        for module in self.modules.values():
            close = getattr(module, "close", None)
            if callable(close):
                close()

    def _load_mcp_servers(self) -> None:
        router_config = self.config.get("router", {})
        config_path = Path(router_config.get("mcp_config", "config/mcp.json"))
        if not config_path.is_absolute():
            config_path = Path.cwd() / config_path
        if not config_path.exists():
            if "mcp_config" in router_config:
                raise FileNotFoundError(f"MCP configuration file not found: {config_path}")
            return
        with config_path.open("r", encoding="utf-8") as handle:
            config = json.load(handle)
        servers = config.get("servers", [])
        if not isinstance(servers, list):
            raise ValueError("MCP config 'servers' must be a list")
        for server_config in servers:
            if not isinstance(server_config, dict):
                raise ValueError("Each MCP server configuration must be an object")
            name = server_config.get("name")
            if not isinstance(name, str) or not name or "." in name:
                raise ValueError("Each MCP server needs a non-empty name without dots")
            if server_config.get("status", "disabled") != "enabled":
                continue
            transport = server_config.get("transport", "stdio")
            if transport != "stdio":
                raise ValueError(f"Unsupported MCP transport {transport!r} for server {name!r}")
            if name in self.modules:
                raise ValueError(f"Duplicate module name: {name}")
            self.modules[name] = MCPServer(name, server_config)

    def run(self, request: Request) -> Iterator[Event]:
        run_id = request.request_id or str(uuid.uuid4())
        session_id = request.session_id or str(uuid.uuid4())
        router_config = self.config.get("router", {})
        defaults = router_config.get("defaults", {})
        profile = request.profile or defaults.get("profile", "medium")
        max_steps = request.max_steps if request.max_steps is not None else router_config.get("max_steps", defaults.get("max_steps", 32))
        system = request.system or defaults.get("system", "You are a helpful assistant.")
        history = self._read_session(session_id)
        history.append({"role": "user", "content": request.content})
        self._record(session_id, {"event": "request", "run_id": run_id, "request": self._request_json(request)})
        status = "completed"
        metadata: dict[str, Any] = {"run_id": run_id, "session_id": session_id}
        max_tool_calls = router_config.get("max_tool_calls", 128)
        max_runtime_seconds = router_config.get("max_runtime_seconds", 1800)
        tool_call_count = 0
        started_at = time.monotonic()
        try:
            messages: list[dict[str, Any]] = [{"role": "system", "content": system}, *history]
            for step in range(max_steps):
                if time.monotonic() - started_at >= max_runtime_seconds:
                    status = "max_runtime"
                    metadata["reason"] = "Run time limit reached"
                    break
                available = self._available_tools()
                result = self.core.complete(messages, profile, available)
                metadata["model"] = result.model
                if router_config.get("usage_tracking", True):
                    usage = metadata.setdefault("usage", {"input_tokens": 0, "output_tokens": 0, "total_tokens": 0})
                    for key, value in (("input_tokens", result.input_tokens), ("output_tokens", result.output_tokens), ("total_tokens", result.total_tokens)):
                        if value is not None:
                            usage[key] += value
                    self._record(session_id, {
                        "event": "model_usage",
                        "run_id": run_id,
                        "model": result.model,
                        "input_tokens": result.input_tokens,
                        "output_tokens": result.output_tokens,
                        "total_tokens": result.total_tokens,
                    })
                if result.content:
                    block = Block(router_config.get("block_type", "answer"), result.content, {"run_id": run_id, "session_id": session_id})
                    self._record(session_id, {"event": "block", "block": self._block_json(block)})
                    routes = [route for route in router_config.get("routes", []) if route.get("type") in (block.type, "*")]
                    if not router_config.get("routes"):
                        yield Event("block", block=block, destination="caller")
                    for route in routes:
                        destination = route.get("to", "caller")
                        if destination == "caller":
                            yield Event("block", block=block, destination=destination)
                        elif destination in self.modules:
                            module = self.modules[destination]
                            handler = getattr(module, "handle_event", None)
                            if callable(handler) and getattr(module, "status", "available") == "available":
                                handler({"event": "block", "block": self._block_json(block), "metadata": request.metadata})
                messages.append(result.assistant_message)
                if not result.tool_calls:
                    if result.content:
                        self._append_message(self._session_path(session_id), "assistant", result.content)
                    break
                if tool_call_count + len(result.tool_calls) > max_tool_calls:
                    status = "max_tool_calls"
                    metadata["reason"] = "Tool call limit reached"
                    break
                for call in result.tool_calls:
                    if tool_call_count >= max_tool_calls:
                        status = "max_tool_calls"
                        metadata["reason"] = "Tool call limit reached"
                        break
                    tool_call_count += 1
                    module_name = call.name.split(".", 1)[0]
                    module = self.modules.get(module_name)
                    current = {tool.name for tool in self._available_tools()}
                    if module is None or call.name not in current or getattr(module, "status", "available") != "available":
                        tool_result = {"error": f"Tool {call.name!r} is unavailable"}
                    else:
                        try:
                            tool_result = module.execute(call.name, call.arguments)
                        except Exception as error:
                            tool_result = {"error": str(error)}
                    self._record(session_id, {"event": "tool", "name": call.name, "arguments": call.arguments, "result": tool_result})
                    messages.append({"role": "tool", "tool_call_id": call.id, "content": json.dumps(tool_result, ensure_ascii=False)})
                if status == "max_tool_calls":
                    break
            else:
                status = "max_steps"
                metadata["reason"] = "Tool/model step limit reached"
        except Exception as error:
            status = "error"
            metadata["error"] = str(error)
        metadata["steps"] = step + 1 if "step" in locals() else 0
        metadata["tool_calls"] = tool_call_count
        metadata["duration_seconds"] = round(time.monotonic() - started_at, 3)
        self._record(session_id, {"event": "finished", "status": status, "metadata": metadata})
        yield Event("finished", status=status, metadata=metadata)

    def _available_tools(self):
        tools = []
        for module in self.modules.values():
            if getattr(module, "status", "available") == "available":
                try:
                    tools.extend(module.tools())
                except Exception:
                    continue
        return tools

    def _read_session(self, session_id: str) -> list[dict[str, Any]]:
        path = self._session_path(session_id)
        messages = []
        if path.exists():
            try:
                for line in path.read_text(encoding="utf-8").splitlines():
                    row = json.loads(line)
                    if row.get("event") == "message" and row.get("role") in ("user", "assistant"):
                        messages.append({"role": row["role"], "content": row.get("content", "")})
            except (OSError, json.JSONDecodeError):
                pass
        return messages

    def _record(self, session_id: str, data: dict[str, Any]) -> None:
        path = self._session_path(session_id)
        path.parent.mkdir(parents=True, exist_ok=True)
        row = {"timestamp": datetime.now(timezone.utc).isoformat(), **data}
        with path.open("a", encoding="utf-8") as handle:
            handle.write(json.dumps(row, ensure_ascii=False) + "\n")
        if data.get("event") == "request":
            request = data.get("request", {})
            self._append_message(path, "user", request.get("content", ""))

    @staticmethod
    def _append_message(path: Path, role: str, content: str) -> None:
        with path.open("a", encoding="utf-8") as handle:
            handle.write(json.dumps({"timestamp": datetime.now(timezone.utc).isoformat(), "event": "message", "role": role, "content": content}, ensure_ascii=False) + "\n")

    def _session_path(self, session_id: str) -> Path:
        safe_id = "".join(c for c in session_id if c.isalnum() or c in "-_.")
        if not safe_id:
            safe_id = str(uuid.uuid4())
        return Path(self.config.get("router", {}).get("session_dir", "./data/sessions")) / f"{safe_id}.jsonl"

    @staticmethod
    def _request_json(request: Request) -> dict[str, Any]:
        return {"content": request.content, "profile": request.profile, "session_id": request.session_id, "metadata": request.metadata}

    @staticmethod
    def _block_json(block: Block) -> dict[str, Any]:
        return {"type": block.type, "content": block.content, "metadata": block.metadata}
