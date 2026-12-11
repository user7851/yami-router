from __future__ import annotations

import json
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer

from modular_agent.configuration.loader import DEFAULT_CONFIG
from modular_agent.model.core import OpenAICompatibleCore
from modular_agent.contracts.protocol import Request, ToolSpec
from modular_agent.routing.router import Router


class Handler(BaseHTTPRequestHandler):
    seen = {}

    responses = []

    def do_POST(self):
        Handler.seen["path"] = self.path
        Handler.seen["auth"] = self.headers.get("Authorization")
        payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        Handler.seen["body"] = payload
        if Handler.responses:
            response = Handler.responses.pop(0)
        elif payload.get("tools") and not any(message.get("role") == "tool" for message in payload["messages"]):
            response = {"choices": [{"message": {
                "role": "assistant",
                "content": None,
                "tool_calls": [{"id": "call1", "type": "function", "function": {
                    "name": "calculator.evaluate",
                    "arguments": json.dumps({"expression": "6 * 7"}),
                }}],
            }}]}
        else:
            response = {"choices": [{"message": {"role": "assistant", "content": "<answer>42</answer>"}}]}
        if payload.get("stream"):
            message = response["choices"][0]["message"]
            chunks = []
            if message.get("content"):
                content = message["content"]
                midpoint = max(1, len(content) // 2)
                chunks.extend([
                    {"choices": [{"delta": {"content": content[:midpoint]}}]},
                    {"choices": [{"delta": {"content": content[midpoint:]}}]},
                ])
            if message.get("tool_calls"):
                call = message["tool_calls"][0]
                chunks.append({"choices": [{"delta": {"tool_calls": [{
                    "index": 0, "id": call["id"], "type": "function",
                    "function": {"name": call["function"]["name"], "arguments": call["function"]["arguments"]},
                }]}}]})
            chunks.append({"choices": [{"delta": {}, "finish_reason": "tool_calls" if message.get("tool_calls") else "stop"}]})
            if response.get("usage"):
                chunks.append({"choices": [], "usage": response["usage"]})
            body = "".join(f"data: {json.dumps(chunk)}\n\n" for chunk in chunks) + "data: [DONE]\n\n"
            encoded = body.encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Content-Length", str(len(encoded)))
            self.end_headers()
            self.wfile.write(encoded)
        else:
            body = json.dumps(response).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    def log_message(self, format, *args):
        pass


def test_router_completes_http_tool_call_cycle(tmp_path, monkeypatch):
    Handler.responses = [
        {"choices": [{"message": {
            "role": "assistant",
            "content": None,
            "tool_calls": [{"id": "call1", "type": "function", "function": {
                "name": "calculator.evaluate",
                "arguments": json.dumps({"expression": "6 * 7"}),
            }}],
        }}], "usage": {"prompt_tokens": 20, "completion_tokens": 4, "total_tokens": 24}},
        {"choices": [{"message": {"role": "assistant", "content": "<answer>42</answer>"}}],
         "usage": {"prompt_tokens": 30, "completion_tokens": 2, "total_tokens": 32}},
    ]
    server = HTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        monkeypatch.setenv("TEST_AGENT_KEY", "test-secret")
        config = json.loads(json.dumps(DEFAULT_CONFIG))
        config["core"].update({
            "base_url": f"http://127.0.0.1:{server.server_port}/v1",
            "endpoint": "/v1/chat/completions",
            "api_key_env": "TEST_AGENT_KEY",
            "models": {"medium": "demo"},
        })
        config["router"]["session_dir"] = str(tmp_path)
        config["router"]["modules"] = ["calculator"]
        router = Router(config, core=OpenAICompatibleCore(config["core"]))
        events = list(router.run(Request("calculate", profile="medium", session_id="http-cycle")))
        assert [event.event for event in events if event.event not in ("status", "tool")] == ["block", "finished"]
        tool_event = next(event for event in events if event.event == "tool")
        assert tool_event.data["input"] == {"expression": "6 * 7"}
        assert tool_event.data["output"] == {"result": 42}
        assert next(event.block for event in events if event.event == "block").content == "42"
        finished = events[-1]
        assert finished.status == "completed"
        assert finished.metadata["usage"] == {"input_tokens": 50, "output_tokens": 6, "total_tokens": 56}
        rows = [json.loads(line) for line in (tmp_path / "http-cycle.jsonl").read_text(encoding="utf-8").splitlines()]
        assert any(row["event"] == "tool" and row["name"] == "calculator.evaluate" and row["result"] == {"result": 42} for row in rows)
        assert Handler.seen["body"]["messages"][-2]["role"] == "assistant"
        assert Handler.seen["body"]["messages"][-1]["role"] == "tool"
        assert json.loads(Handler.seen["body"]["messages"][-1]["content"]) == {"result": 42}
        assert "Authorization" not in json.dumps(rows)
    finally:
        server.shutdown()
        thread.join(timeout=2)
        server.server_close()


def test_core_parses_embedded_tool_action_without_showing_preamble(monkeypatch):
    Handler.responses = [{"choices": [{"message": {
        "role": "assistant",
        "content": 'Проверю каталоги.{"tool":"filesystem.list_allowed_directories","arguments":{}} T\\n</SAFEMODE>',
    }}]}]
    server = HTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        monkeypatch.setenv("TEST_AGENT_KEY", "test-secret")
        core = OpenAICompatibleCore({
            "base_url": f"http://127.0.0.1:{server.server_port}/v1",
            "api_key_env": "TEST_AGENT_KEY",
            "models": {"fast": "demo"},
        })
        tool = ToolSpec("filesystem.list_allowed_directories", "List accessible directories.", {
            "type": "object", "properties": {},
        })

        result = core.complete([{"role": "user", "content": "List files"}], "fast", [tool])

        assert result.content is None
        assert len(result.tool_calls) == 1
        assert result.tool_calls[0].name == "filesystem.list_allowed_directories"
        assert result.tool_calls[0].arguments == {}
        assert result.assistant_message["content"] is None
    finally:
        server.shutdown()
        thread.join(timeout=2)
        server.server_close()


def test_router_executes_embedded_tool_action_without_emitting_model_preamble(tmp_path):
    from modular_agent.contracts.protocol import ModelResult, ToolCall
    from modular_agent.routing.router import Router

    class SingleToolModule:
        status = "available"

        def __init__(self):
            self.executed = []

        def tools(self):
            return [ToolSpec("filesystem.list_allowed_directories", "List accessible directories.", {
                "type": "object", "properties": {},
            })]

        def execute(self, name, arguments):
            self.executed.append((name, arguments))
            return {"directories": ["/workspace"]}

    class Core:
        def __init__(self):
            self.calls = 0

        def complete(self, messages, profile, tools):
            self.calls += 1
            if self.calls == 1:
                call = ToolCall("embedded-call", "filesystem.list_allowed_directories", {})
                return ModelResult(None, [call], {
                    "role": "assistant", "content": None, "tool_calls": [{
                        "id": call.id, "type": "function", "function": {
                            "name": call.name, "arguments": "{}",
                        },
                    }],
                }, "fake")
            assert messages[-1]["role"] == "tool"
            content = "<answer>Доступный каталог: /workspace</answer>"
            return ModelResult(content, [], {
                "role": "assistant", "content": content,
            }, "fake")

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    router = Router(config, core=Core())
    module = SingleToolModule()
    router.modules = {"filesystem": module}

    events = list(router.run(Request("List files", profile="medium", session_id="embedded-tool")))

    assert module.executed == [("filesystem.list_allowed_directories", {})]
    blocks = [event.block.content for event in events if event.event == "block"]
    assert blocks == ["Доступный каталог: /workspace"]


def test_core_json_tool_mode_parses_structured_action(monkeypatch):
    Handler.responses = [{"choices": [{"message": {
        "role": "assistant",
        "content": '{"tool":"calculator.evaluate","arguments":{"expression":"6 * 7"}}',
    }}]}]
    server = HTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        monkeypatch.setenv("TEST_AGENT_KEY", "test-secret")
        core = OpenAICompatibleCore({
            "base_url": f"http://127.0.0.1:{server.server_port}/v1",
            "api_key_env": "TEST_AGENT_KEY",
            "tool_mode": "json",
            "models": {"fast": "demo"},
        })
        tool = ToolSpec("calculator.evaluate", "Evaluate arithmetic.", {
            "type": "object",
            "properties": {"expression": {"type": "string"}},
            "required": ["expression"],
            "additionalProperties": False,
        })
        result = core.complete([{"role": "user", "content": "calculate"}], "fast", [tool])
        assert len(result.tool_calls) == 1
        assert result.tool_calls[0].name == "calculator.evaluate"
        assert result.tool_calls[0].arguments == {"expression": "6 * 7"}
        assert result.content is None
        assert "tools" not in Handler.seen["body"]
        assert "calculator.evaluate" in Handler.seen["body"]["messages"][0]["content"]
    finally:
        server.shutdown()
        thread.join(timeout=2)
        server.server_close()


def test_core_normalizes_mcp_tool_names_for_api_and_maps_calls_back(monkeypatch):
    Handler.responses = [{"choices": [{"message": {
        "role": "assistant",
        "content": None,
        "tool_calls": [{"id": "call1", "type": "function", "function": {
            "name": "filesystem__read_text_file",
            "arguments": json.dumps({"path": "README.md"}),
        }}],
    }}]}]
    server = HTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        monkeypatch.setenv("TEST_AGENT_KEY", "test-secret")
        core = OpenAICompatibleCore({
            "base_url": f"http://127.0.0.1:{server.server_port}/v1",
            "api_key_env": "TEST_AGENT_KEY",
            "models": {"fast": "demo"},
        })
        tool = ToolSpec("filesystem.read_text_file", "Read a file.", {
            "type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"],
        })
        result = core.complete([{"role": "user", "content": "read"}], "fast", [tool])

        sent_name = Handler.seen["body"]["tools"][0]["function"]["name"]
        assert sent_name == "filesystem__read_text_file"
        assert result.tool_calls[0].name == "filesystem.read_text_file"
        assert result.assistant_message["tool_calls"][0]["function"]["name"] == "filesystem.read_text_file"
    finally:
        server.shutdown()
        thread.join(timeout=2)
        server.server_close()


def test_core_sends_tool_schema_for_function_calling(monkeypatch):
    Handler.responses = [{"choices": [{"message": {"role": "assistant", "content": "ok"}}]}]
    server = HTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        monkeypatch.setenv("TEST_AGENT_KEY", "test-secret")
        core = OpenAICompatibleCore({
            "base_url": f"http://127.0.0.1:{server.server_port}/v1",
            "endpoint": "/v1/chat/completions",
            "api_key_env": "TEST_AGENT_KEY",
            "models": {"fast": "demo"},
            "profile_order": ["fast", "medium", "hard"],
        })
        tool = ToolSpec("calculator.evaluate", "Evaluate arithmetic.", {
            "type": "object",
            "properties": {"expression": {"type": "string"}},
            "required": ["expression"],
            "additionalProperties": False,
        })
        result = core.complete([{"role": "user", "content": "calculate"}], "fast", [tool])
        assert result.content == "ok"
        assert Handler.seen["body"]["tool_choice"] == "auto"
        assert Handler.seen["body"]["tools"] == [{
            "type": "function",
            "function": {
                "name": "calculator__evaluate",
                "description": "Evaluate arithmetic.",
                "parameters": tool.parameters,
            },
        }]
    finally:
        server.shutdown()
        thread.join(timeout=2)
        server.server_close()


def test_core_calls_openai_compatible_api(monkeypatch):
    Handler.responses = [{
        "choices": [{"message": {"role": "assistant", "content": "ok"}}],
        "usage": {"prompt_tokens": 12, "completion_tokens": 5, "total_tokens": 17},
    }]
    server = HTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        monkeypatch.setenv("TEST_AGENT_KEY", "test-secret")
        core = OpenAICompatibleCore({
            "base_url": f"http://127.0.0.1:{server.server_port}/v1",
            "endpoint": "/v1/chat/completions",
            "api_key_env": "TEST_AGENT_KEY",
            "models": {"fast": "demo"},
            "profile_order": ["fast", "medium", "hard"],
        })
        result = core.complete([{"role": "user", "content": "hi"}], "fast", [])
        assert result.content == "ok"
        assert (result.input_tokens, result.output_tokens, result.total_tokens) == (12, 5, 17)
        assert Handler.seen["path"] == "/v1/chat/completions"
        assert Handler.seen["auth"] == "Bearer test-secret"
        assert Handler.seen["body"]["model"] == "demo"
    finally:
        server.shutdown()
        thread.join(timeout=2)
        server.server_close()
