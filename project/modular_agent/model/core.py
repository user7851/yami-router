from __future__ import annotations

import json
import os
import urllib.error
import urllib.parse
import urllib.request
from typing import Any, Callable

from ..contracts.protocol import ModelResult, ToolCall, ToolSpec


class ModelError(RuntimeError):
    pass


def _embedded_tool_action(content: str, valid_names: set[str]) -> tuple[str, dict[str, Any]] | None:
    decoder = json.JSONDecoder()
    for index, character in enumerate(content):
        if character != "{":
            continue
        try:
            action, _ = decoder.raw_decode(content, index)
        except json.JSONDecodeError:
            continue
        if not isinstance(action, dict) or not isinstance(action.get("tool"), str):
            continue
        name = action["tool"]
        arguments = action.get("arguments", {})
        if name in valid_names and isinstance(arguments, dict):
            return name, arguments
    return None


class OpenAICompatibleCore:
    """Provider-neutral adapter for the OpenAI Chat Completions-compatible API."""

    def __init__(self, config: dict[str, Any]):
        self.config = config

    @staticmethod
    def _read_stream(response, on_chunk: Callable[[str], None]) -> dict[str, Any]:
        content_parts: list[str] = []
        tool_call_parts: dict[int, dict[str, Any]] = {}
        usage: dict[str, Any] = {}
        started = False
        for raw_line in response:
            line = raw_line.decode("utf-8", errors="replace").strip()
            if not line or line.startswith(":") or not line.startswith("data:"):
                continue
            payload = line[5:].strip()
            if payload == "[DONE]":
                break
            try:
                chunk = json.loads(payload)
            except json.JSONDecodeError as error:
                raise ModelError(f"Invalid streaming response: {error}") from error
            usage.update(chunk.get("usage") or {})
            choices = chunk.get("choices", [])
            if not started and choices:
                started = True
                on_chunk("\x00MODEL_STARTED\x00")
            for choice in choices:
                delta = choice.get("delta") or {}
                text = delta.get("content")
                if isinstance(text, str) and text:
                    content_parts.append(text)
                    on_chunk(text)
                for call in delta.get("tool_calls", []):
                    index = call.get("index", 0)
                    state = tool_call_parts.setdefault(index, {"id": "", "type": "function", "function": {"name": "", "arguments": ""}})
                    if call.get("id"):
                        state["id"] = call["id"]
                    if call.get("type"):
                        state["type"] = call["type"]
                    function = call.get("function") or {}
                    state["function"]["name"] += function.get("name", "")
                    state["function"]["arguments"] += function.get("arguments", "")
        result: dict[str, Any] = {"choices": [{"message": {
            "role": "assistant",
            "content": "".join(content_parts) or None,
            "tool_calls": [tool_call_parts[index] for index in sorted(tool_call_parts)],
        }}]}
        if usage:
            result["usage"] = usage
        return result

    def select_model(self, profile: str) -> tuple[str, str | None]:
        models = self.config.get("models", {})
        if profile in models:
            return models[profile], None
        order = self.config.get("profile_order", ["fast", "medium", "hard"])
        candidates = [name for name in order if name in models]
        if not candidates:
            raise ModelError("No models are configured")
        requested_idx = order.index(profile) if profile in order else order.index("medium") if "medium" in order else 0
        # Prefer the nearest configured profile at or above the requested capability.
        higher = [name for name in candidates if order.index(name) >= requested_idx]
        chosen = min(higher, key=order.index) if higher else max(candidates, key=order.index)
        return models[chosen], f"Profile '{profile}' unavailable; using '{chosen}'"

    def complete(
        self,
        messages: list[dict[str, Any]],
        profile: str,
        tools: list[ToolSpec],
        on_chunk: Callable[[str], None] | None = None,
    ) -> ModelResult:
        model, _ = self.select_model(profile)
        tool_mode = self.config.get("tool_mode", "native")
        if tool_mode not in ("native", "json"):
            raise ModelError(f"Unsupported tool mode: {tool_mode}")
        api_key_env = self.config.get("api_key_env", "OPENAI_API_KEY")
        api_key = os.environ.get(api_key_env)
        if not api_key:
            raise ModelError(f"API key environment variable {api_key_env} is not set")
        request_messages = messages
        if tools and tool_mode == "json":
            available_tools = {
                tool.name: {
                    "description": tool.description,
                    "parameters": tool.parameters,
                }
                for tool in tools
            }
            instruction = (
                "Available tools (callable modules): "
                + json.dumps(available_tools, ensure_ascii=False)
                + "\nThe router.list_modules tool returns the compact catalog of available modules. "
                + "Call router.list_tools with a module name to discover its callable tools; after discovery, "
                + "those tools may be called by their exact names. Do not guess undiscovered tool names. "
                + "\nWhen a tool is needed, respond with only a JSON object in this shape: "
                + '{"tool":"tool.name","arguments":{...}}. '
                + "Use one of the exact available tool names. Do not execute the tool yourself. "
                + "When no tool is needed, answer normally."
            )
            request_messages = [
                {"role": "system", "content": instruction},
                *messages,
            ]
        payload: dict[str, Any] = {"model": model, "messages": request_messages}
        if on_chunk is not None:
            payload["stream"] = True
            payload["stream_options"] = {"include_usage": True}
        tool_names: dict[str, str] = {}
        if tools and tool_mode == "native":
            api_tools = []
            for tool in tools:
                api_name = tool.name.replace(".", "__")
                if len(api_name) > 64 or not all(char.isalnum() or char in "_-" for char in api_name):
                    raise ModelError(f"Tool name {tool.name!r} cannot be represented in the OpenAI function-calling format")
                if api_name in tool_names:
                    raise ModelError(f"Tool names collide after API normalization: {tool.name!r}")
                tool_names[api_name] = tool.name
                api_tools.append({"type": "function", "function": {"name": api_name, "description": tool.description, "parameters": tool.parameters}})
            payload["tools"] = api_tools
            payload["tool_choice"] = "auto"
        base_url = self.config.get("base_url", "https://api.openai.com/v1").rstrip("/")
        endpoint = self.config.get("endpoint", "/chat/completions")
        endpoint_path = "/" + endpoint.lstrip("/")
        base_path = urllib.parse.urlparse(base_url).path.rstrip("/")
        if base_path and endpoint_path.startswith(base_path + "/"):
            endpoint_path = endpoint_path[len(base_path):]
        url = f"{base_url}{endpoint_path}"
        request = urllib.request.Request(
            url,
            data=json.dumps(payload).encode("utf-8"),
            headers={
                "Authorization": f"Bearer {api_key}",
                "Content-Type": "application/json",
                "User-Agent": "modular-agent-mvp/0.1.0 (OpenAI-compatible client)",
            },
            method="POST",
        )
        try:
            with urllib.request.urlopen(request, timeout=self.config.get("timeout", 90)) as response:
                if on_chunk is None:
                    data = json.loads(response.read().decode("utf-8"))
                else:
                    data = self._read_stream(response, on_chunk)
        except urllib.error.HTTPError as error:
            detail = error.read().decode("utf-8", errors="replace")
            raise ModelError(f"Model API returned HTTP {error.code}: {detail}") from error
        except (urllib.error.URLError, TimeoutError) as error:
            raise ModelError(f"Model API request failed: {error}") from error
        try:
            message = data["choices"][0]["message"]
            calls = [ToolCall(
                id=c["id"],
                name=tool_names.get(c["function"]["name"], c["function"]["name"]),
                arguments=json.loads(c["function"].get("arguments") or "{}"),
            ) for c in message.get("tool_calls", [])]
            if tool_names:
                message = {
                    **message,
                    "tool_calls": [
                        {
                            **call,
                            "function": {**call["function"], "name": tool_names.get(call["function"]["name"], call["function"]["name"])},
                        }
                        for call in message.get("tool_calls", [])
                    ],
                }
            if tools and not calls and message.get("content"):
                action = _embedded_tool_action(
                    message["content"],
                    {tool.name for tool in tools},
                )
                if action is not None:
                    name, arguments = action
                    calls.append(ToolCall(id="json-tool-call-1", name=name, arguments=arguments))
                    message = {**message, "tool_calls": [{
                        "id": "json-tool-call-1",
                        "type": "function",
                        "function": {"name": name, "arguments": json.dumps(arguments, ensure_ascii=False)},
                    }]}
                    message["content"] = None
            usage = data.get("usage") or {}
            return ModelResult(
                content=message.get("content"),
                tool_calls=calls,
                assistant_message=message,
                model=model,
                input_tokens=usage.get("prompt_tokens", usage.get("input_tokens")),
                output_tokens=usage.get("completion_tokens", usage.get("output_tokens")),
                total_tokens=usage.get("total_tokens"),
            )
        except (KeyError, IndexError, TypeError, json.JSONDecodeError) as error:
            raise ModelError(f"Unexpected OpenAI-compatible response: {error}") from error
