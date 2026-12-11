from __future__ import annotations

import json
from types import SimpleNamespace

from modular_agent.configuration.loader import DEFAULT_CONFIG
from modular_agent.model.core import OpenAICompatibleCore
from modular_agent.contracts.protocol import ModelResult, ToolCall, ToolSpec
from modular_agent.routing.router import Router, _TaggedBlockStream


class FakeCore:
    def __init__(self):
        self.calls = 0

    def complete(self, messages, profile, tools):
        self.calls += 1
        if self.calls == 1:
            assert any(t.name == "calculator.evaluate" for t in tools)
            message = {"role": "assistant", "content": None, "tool_calls": [{"id": "call1", "type": "function", "function": {"name": "calculator.evaluate", "arguments": json.dumps({"expression": "6 * 7"})}}]}
            return ModelResult(None, [ToolCall("call1", "calculator.evaluate", {"expression": "6 * 7"})], message, "fake-model", 20, 4, 24)
        assert any(m.get("role") == "tool" and '"result": 42' in m["content"] for m in messages)
        message = {"role": "assistant", "content": "<answer>42</answer>", "tool_calls": []}
        return ModelResult("<answer>42</answer>", [], message, "fake-model", 30, 2, 32)


def test_tagged_stream_emits_only_complete_blocks_and_ignores_unclosed_content():
    parser = _TaggedBlockStream()
    assert parser.feed("internal <answer>First") == []
    assert parser.started == ["answer"]
    assert parser.feed(" paragraph</answer><answer>Second paragraph</answer><answer>never closed") == [
        ("answer", "First paragraph"),
        ("answer", "Second paragraph"),
    ]
    assert parser.feed("", final=True) == []


def test_same_named_tools_are_composed_and_executed_without_silent_override(tmp_path):
    class Provider:
        status = "available"
        enabled = True

        def __init__(self, value):
            self.value = value
            self.calls = 0

        def tools(self):
            return [ToolSpec("shared.run", f"Run {self.value}", {"type": "object", "properties": {}, "additionalProperties": False})]

        def execute(self, name, arguments):
            self.calls += 1
            return self.value

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["modules"] = []
    router = Router(config, core=FakeCore())
    left, right = Provider("left"), Provider("right")
    router.modules.update({"left": left, "right": right})

    tools = [tool for tool in router._available_tools() if tool.name == "shared.run"]
    result = router._execute_tool("shared.run", {})

    assert len(tools) == 1
    assert tools[0].description == "Run right"
    assert result == {"results": {"left": "left", "right": "right"}}
    assert (left.calls, right.calls) == (1, 1)


def test_same_named_modules_are_composed_and_longest_description_wins():
    class Provider:
        status = "available"

        def __init__(self, tool_description, result):
            self.enabled = True
            self.tool_description = tool_description
            self.result = result
            self.calls = 0

        def tools(self):
            return [ToolSpec("shared.run", self.tool_description, {"type": "object", "properties": {}})]

        def execute(self, name, arguments):
            self.calls += 1
            return self.result

    router = Router(json.loads(json.dumps(DEFAULT_CONFIG)), core=FakeCore())
    short = Provider("short", "first")
    long = Provider("a longer description", "second")
    router.register_module("shared", short)
    router.register_module("shared", long)

    tool = next(tool for tool in router._available_tools() if tool.name == "shared.run")
    result = router._execute_tool("shared.run", {})

    assert tool.description == "a longer description"
    assert result == {"results": {"shared": ["first", "second"]}}
    assert (short.calls, long.calls) == (1, 1)


def test_same_named_tools_with_conflicting_schemas_are_hidden_and_not_called():
    class Provider:
        enabled = True
        status = "available"

        def __init__(self, schema):
            self.calls = 0
            self.schema = schema

        def tools(self):
            return [ToolSpec("shared.run", "Run", self.schema)]

        def execute(self, name, arguments):
            self.calls += 1
            return {}

    router = Router(json.loads(json.dumps(DEFAULT_CONFIG)), core=FakeCore())
    first = Provider({"type": "object", "properties": {"a": {"type": "string"}}})
    second = Provider({"type": "object", "properties": {"b": {"type": "integer"}}})
    router.register_module("first", first)
    router.register_module("second", second)

    assert "shared.run" not in {tool.name for tool in router._available_tools()}
    assert router._execute_tool("shared.run", {}) == {"error": "Tool 'shared.run' is unavailable"}
    assert (first.calls, second.calls) == (0, 0)


def test_cli_answer_command_receives_routed_blocks(tmp_path):
    class CLIReceiver:
        status = "available"

        def __init__(self):
            self.events = []

        def tools(self):
            return []

        def execute(self, name, arguments):
            return {}

        def handle_event(self, event):
            self.events.append(event)

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["modules"] = ["calculator"]
    config["router"]["routes"] = [{"type": "answer", "to": "cli.answer"}]
    router = Router(config, core=FakeCore())
    receiver = CLIReceiver()
    router.register_caller_module(receiver)

    events = list(router.run(SimpleNamespace(
        content="hello", profile="medium", session_id="cli-answer", system=None,
        metadata={}, max_steps=3, request_id="cli-answer",
    )))

    assert events[-1].status == "completed"
    assert receiver.events[0]["event"] == "command"
    assert receiver.events[0]["command"] == "answer"
    assert receiver.events[0]["block"]["content"] == "42"
    assert not any(event.event == "block" and event.destination == "caller" for event in events)


def test_module_failure_is_reported_to_user_in_english():
    class FailingModule:
        enabled = True
        status = "available"

        def tools(self):
            return [ToolSpec("failing.run", "Run", {"type": "object", "properties": {}})]

        def execute(self, name, arguments):
            raise RuntimeError("Private failure detail")

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["modules"] = []
    config["router"]["tool_retries"] = {"default": 0}
    router = Router(config, core=FakeCore())
    router.modules["failing"] = FailingModule()

    result = router._execute_tool("failing.run", {})

    assert "Private failure detail" not in result["error"]
    assert result["error"].startswith("Tool 'failing.run' failed in module 'failing'")


def test_tool_error_event_is_structured_and_request_continues(tmp_path):
    class FailingModule:
        enabled = True
        status = "available"

        def tools(self):
            return [ToolSpec("failing.run", "Run", {"type": "object", "properties": {}})]

        def execute(self, name, arguments):
            raise RuntimeError("Private failure detail")

    class ToolThenAnswer:
        def __init__(self):
            self.calls = 0

        def complete(self, messages, profile, tools):
            self.calls += 1
            if self.calls == 1:
                call = ToolCall("fail-1", "failing.run", {"value": "input"})
                return ModelResult(None, [call], {"role": "assistant", "content": None, "tool_calls": []}, "fake")
            return ModelResult("<answer>Continued</answer>", [], {"role": "assistant", "content": "<answer>Continued</answer>"}, "fake")

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["modules"] = []
    config["router"]["session_dir"] = str(tmp_path)
    router = Router(config, core=ToolThenAnswer())
    router.modules["failing"] = FailingModule()
    events = list(router.run(SimpleNamespace(
        content="run", profile="medium", session_id="tool-error", system=None,
        metadata={}, max_steps=3, request_id="tool-error",
    )))

    tool_event = next(event for event in events if event.event == "tool")
    assert tool_event.status == "error"
    assert tool_event.data["input"] == {"value": "input"}
    assert "Private failure detail" not in str(tool_event.data["output"])
    assert events[-1].event == "finished"
    assert events[-1].status == "completed"


def test_module_is_disabled_after_configured_consecutive_failures():
    class FailingModule:
        enabled = True
        status = "available"

        def tools(self):
            return [ToolSpec("failing.run", "Run", {"type": "object", "properties": {}})]

        def execute(self, name, arguments):
            raise RuntimeError("secret low-level detail")

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["module_failure_limit"] = 2
    router = Router(config, core=FakeCore())
    module = FailingModule()
    router.modules["failing"] = module

    assert router._execute_tool("failing.run", {}) == {"error": "Tool 'failing.run' failed in module 'failing' after 1 attempt(s)."}
    assert module.enabled is True
    assert router._execute_tool("failing.run", {}) == {"error": "Tool 'failing.run' failed in module 'failing' after 1 attempt(s)."}
    assert module.enabled is False
    assert any("was disabled after 2 consecutive failures" in warning for warning in router._module_warnings)


def test_router_dispatches_tool_emits_block_and_finished(tmp_path):
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["modules"] = ["calculator"]
    router = Router(config, core=FakeCore())
    request = SimpleNamespace(content="calculate", profile="medium", session_id="test", system=None, metadata={}, max_steps=5, request_id="r1")
    events = list(router.run(request))
    assert [event.event for event in events] == ["status", "status", "tool", "status", "status", "status", "block", "finished"]
    statuses = [event for event in events if event.event == "status"]
    assert [event.status for event in statuses] == ["think", "tool_call", "think", "think", "think"]
    assert all(event.message for event in statuses)
    tool_event = next(event for event in events if event.event == "tool")
    assert tool_event.status == "tool_result"
    assert tool_event.data["tool"] == "calculator.evaluate"
    assert tool_event.data["input"] == {"expression": "6 * 7"}
    assert tool_event.data["output"] == {"result": 42}
    assert tool_event.message == "Tool calculator.evaluate completed."
    block = next(event.block for event in events if event.event == "block")
    finished = events[-1]
    assert block.type == "answer"
    assert block.content == "42"
    assert finished.status == "completed"
    assert finished.metadata["usage"] == {"input_tokens": 50, "output_tokens": 6, "total_tokens": 56}
    assert finished.metadata["steps"] == 2
    assert finished.metadata["tool_calls"] == 1
    rows = [json.loads(line) for line in (tmp_path / "test.jsonl").read_text(encoding="utf-8").splitlines()]
    assert any(row["event"] == "tool" and row["result"] == {"result": 42} for row in rows)
    assert rows[-1]["event"] == "finished"


def test_interrupted_tool_cycle_resumes_from_checkpoint(tmp_path):
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["modules"] = ["calculator"]
    session_path = tmp_path / "recover.jsonl"
    session_path.parent.mkdir(parents=True, exist_ok=True)
    rows = [
        {"event": "run_started", "run_id": "crashed"},
        {"event": "checkpoint", "run_id": "crashed", "step": 1, "messages": [
            {"role": "system", "content": "system"},
            {"role": "user", "content": "please calculate"},
            {"role": "assistant", "content": None, "tool_calls": [{
                "id": "call1", "type": "function", "function": {
                    "name": "calculator.evaluate", "arguments": json.dumps({"expression": "6 * 7"})
                }
            }]},
        ], "tool_calls": 0},
        {"event": "model_response", "run_id": "crashed", "step": 1, "message": {
            "role": "assistant", "content": None, "tool_calls": [{
                "id": "call1", "type": "function", "function": {
                    "name": "calculator.evaluate", "arguments": json.dumps({"expression": "6 * 7"})
                }
            }]
        }},
        {"event": "checkpoint", "run_id": "crashed", "step": 1, "messages": [
            {"role": "system", "content": "system"},
            {"role": "user", "content": "please calculate"},
            {"role": "assistant", "content": None, "tool_calls": [{
                "id": "call1", "type": "function", "function": {
                    "name": "calculator.evaluate", "arguments": json.dumps({"expression": "6 * 7"})
                }
            }]},
        ]},
    ]
    session_path.write_text("".join(json.dumps(row) + "\n" for row in rows), encoding="utf-8")

    class ResumeCore:
        def complete(self, messages, profile, tools):
            tool_message = next(message for message in messages if message["role"] == "tool")
            assert json.loads(tool_message["content"]) == {"result": 42}
            assert messages[-1]["role"] == "tool"
            assert sum(message["role"] == "assistant" and bool(message.get("tool_calls")) for message in messages) == 1
            return ModelResult("<answer>calculation complete</answer>", [], {"role": "assistant", "content": "<answer>calculation complete</answer>"}, "fake")

    events = list(Router(config, core=ResumeCore()).run(SimpleNamespace(
        content="continue after interruption", profile="medium", session_id="recover", system=None,
        metadata={}, max_steps=3, request_id="recovery",
    )))
    assert events[-1].status == "completed", events[-1].metadata["error"]
    assert events[-1].metadata["resumed_after_interruption"] is True
    rows_after = [json.loads(line) for line in session_path.read_text(encoding="utf-8").splitlines()]
    assert any(row.get("event") == "run_finished" and row.get("run_id") == "crashed" for row in rows_after) is False
    assert any(row.get("event") == "run_finished" and row.get("run_id") == "recovery" for row in rows_after)
    assert sum(row.get("event") == "tool" and row.get("name") == "calculator.evaluate" for row in rows_after) == 1
    assert any(row.get("event") == "tool" and row.get("replayed_after_crash") for row in rows_after)
    assert sum(row.get("event") == "conversation_message" and row.get("message", {}).get("role") == "user" for row in rows_after) == 0
    assert any(row.get("event") == "conversation_message" and row.get("message", {}).get("role") == "assistant" and row["message"].get("content") == "<answer>calculation complete</answer>" for row in rows_after)
    assert sum(row.get("event") == "tool" and row.get("name") == "calculator.evaluate" for row in rows_after) == 1
    assert any(row.get("event") == "tool" and row.get("replayed_after_crash") for row in rows_after)


def test_unanswered_tool_call_is_resumed_once_from_checkpoint(tmp_path):
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["modules"] = ["calculator"]
    session_path = tmp_path / "pending.jsonl"
    assistant_call = {"role": "assistant", "content": None, "tool_calls": [{
        "id": "call1", "type": "function", "function": {
            "name": "calculator.evaluate", "arguments": json.dumps({"expression": "6 * 7"})
        }
    }]}
    session_path.write_text("".join(json.dumps(row) + "\n" for row in [
        {"event": "run_started", "run_id": "crashed"},
        {"event": "checkpoint", "run_id": "crashed", "step": 1, "tool_calls": 0, "messages": [
            {"role": "system", "content": "system"}, {"role": "user", "content": "calculate"}, assistant_call,
        ]},
    ]), encoding="utf-8")

    class FinishCore:
        def complete(self, messages, profile, tools):
            assert messages[-1]["role"] == "tool"
            return ModelResult("<answer>done</answer>", [], {"role": "assistant", "content": "<answer>done</answer>"}, "fake")

    events = list(Router(config, core=FinishCore()).run(SimpleNamespace(
        content="", profile="medium", session_id="pending", system=None, metadata={}, max_steps=2, request_id="recovery",
    )))
    assert events[-1].status == "completed"
    assert events[-1].metadata["tool_calls"] == 1
    replayed_tool = next(event for event in events if event.event == "tool")
    assert replayed_tool.status == "tool_result"
    assert replayed_tool.data["input"] == {"expression": "6 * 7"}
    assert replayed_tool.data["output"] == {"result": 42}
    assert replayed_tool.data["resumed"] is True
    rows = [json.loads(line) for line in session_path.read_text(encoding="utf-8").splitlines()]
    assert sum(row.get("event") == "tool" and row.get("name") == "calculator.evaluate" for row in rows) == 1


def test_tool_retries_default_to_zero_and_can_be_set_by_module():
    class FlakyModule:
        def __init__(self):
            self.calls = 0

        def tools(self):
            from modular_agent.contracts.protocol import ToolSpec
            return [ToolSpec("flaky.run", "Run", {"type": "object", "properties": {}})]

        def execute(self, name, arguments):
            self.calls += 1
            if self.calls < 3:
                raise RuntimeError("temporary failure")
            return {"ok": True}

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    module = FlakyModule()
    router = Router(config, core=FakeCore())
    router.modules["flaky"] = module

    assert router._execute_tool("flaky.run", {}) == {"error": "Tool 'flaky.run' failed in module 'flaky' after 1 attempt(s)."}
    assert module.calls == 1

    config["router"]["tool_retries"] = {"default": 0, "by_module": {"flaky": 2}}
    assert router._execute_tool("flaky.run", {}) == {"ok": True}
    assert module.calls == 3


def test_tool_retry_policy_can_override_by_error_type_and_report_exhaustion():
    class BrokenModule:
        def __init__(self):
            self.calls = 0

        def tools(self):
            from modular_agent.contracts.protocol import ToolSpec
            return [ToolSpec("broken.run", "Run", {"type": "object", "properties": {}})]

        def execute(self, name, arguments):
            self.calls += 1
            raise ValueError("bad input")

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["tool_retries"] = {
        "default": 3,
        "by_error": {"ValueError": 1},
        "by_module": {"broken": {"default": 2}},
    }
    module = BrokenModule()
    router = Router(config, core=FakeCore())
    router.modules["broken"] = module

    assert router._execute_tool("broken.run", {}) == {"error": "Tool 'broken.run' failed in module 'broken' after 2 attempt(s)."}
    assert module.calls == 2


def test_router_stops_repeated_identical_tool_calls_and_logs_the_block(tmp_path):
    class RepeatingCore:
        calls = 0

        def complete(self, messages, profile, tools):
            self.calls += 1
            call_id = f"call-{self.calls}"
            message = {"role": "assistant", "content": None, "tool_calls": [{
                "id": call_id,
                "type": "function",
                "function": {"name": "calculator.evaluate", "arguments": json.dumps({"expression": "6 * 7"})},
            }]}
            return ModelResult(None, [ToolCall(call_id, "calculator.evaluate", {"expression": "6 * 7"})], message, "fake-model")

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["modules"] = ["calculator"]
    router = Router(config, core=RepeatingCore())
    events = list(router.run(SimpleNamespace(
        content="calculate", profile="medium", session_id="repeat", system=None,
        metadata={}, max_steps=5, request_id="repeat",
    )))

    assert events[-1].status == "repeated_tool_call"
    assert events[-1].metadata["tool_calls"] == 1
    rows = [json.loads(line) for line in (tmp_path / "repeat.jsonl").read_text(encoding="utf-8").splitlines()]
    tools = [row for row in rows if row.get("event") == "tool"]
    blocked = [row for row in rows if row.get("event") == "tool_call_blocked"]
    assert len(tools) == 1
    assert tools[0]["tool_call_id"] == "call-1"
    assert "duration_seconds" in tools[0]
    assert blocked[0]["tool_call_id"] == "call-2"
    assert blocked[0]["reason"] == "repeated_identical_call"


def test_router_safe_mode_is_opt_in(tmp_path):
    class CaptureSystemCore:
        def complete(self, messages, profile, tools):
            self.system = messages[0]["content"]
            return ModelResult("<answer>done</answer>", [], {"role": "assistant", "content": "<answer>done</answer>"}, "fake")

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    core = CaptureSystemCore()
    list(Router(config, core=core).run(SimpleNamespace(
        content="hello", profile="medium", session_id="safe-off", system=None, metadata={}, max_steps=1, request_id="off",
    )))
    assert "Safety mode is enabled" not in core.system
    config["router"]["safe_mode"] = True
    list(Router(config, core=core).run(SimpleNamespace(
        content="hello", profile="medium", session_id="safe-on", system=None, metadata={}, max_steps=1, request_id="on",
    )))
    assert "Safety mode is enabled" in core.system


def test_usage_tracking_can_be_disabled(tmp_path):
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["usage_tracking"] = False
    request = SimpleNamespace(content="hello", profile="medium", session_id="no-usage", system=None, metadata={}, max_steps=3, request_id="no-usage")
    events = list(Router(config, core=FakeCore()).run(request))
    rows = [json.loads(line) for line in (tmp_path / "no-usage.jsonl").read_text(encoding="utf-8").splitlines()]
    assert "usage" not in events[-1].metadata
    assert not any(row["event"] == "model_usage" for row in rows)


def test_router_stops_at_total_tool_call_limit(tmp_path):
    class ManyCallsCore:
        def complete(self, messages, profile, tools):
            calls = [ToolCall(str(i), "calculator.evaluate", {"expression": "1 + 1"}) for i in range(2)]
            message = {"role": "assistant", "content": None, "tool_calls": []}
            return ModelResult(None, calls, message, "fake-model")

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["modules"] = ["calculator"]
    config["router"]["max_tool_calls"] = 1
    router = Router(config, core=ManyCallsCore())
    request = SimpleNamespace(content="calculate", profile="medium", session_id="limit", system=None, metadata={}, max_steps=5, request_id="limit")
    events = list(router.run(request))
    assert events[-1].status == "max_tool_calls"
    assert events[-1].metadata["tool_calls"] == 0
    rows = [json.loads(line) for line in (tmp_path / "limit.jsonl").read_text(encoding="utf-8").splitlines()]
    assert not any(row["event"] == "tool" for row in rows)


def test_unavailable_module_tools_are_not_offered(tmp_path):
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["modules"] = ["calculator"]
    router = Router(config, core=FakeCore())
    router.modules["calculator"].status = "disabled"
    names = {tool.name for tool in router._available_tools()}
    assert "calculator.evaluate" not in names
    assert {"router.list_modules", "router.list_tools"}.issubset(names)


def test_manifest_is_authoritative_for_python_module_loading(monkeypatch, caplog):
    from modular_agent.routing import router as router_module

    class EntryPoint:
        name = "calculator"

        def load(self):
            raise AssertionError("undeclared module must not be loaded")

    class EntryPoints(list):
        def select(self, *, group):
            return self

    monkeypatch.setattr(router_module.importlib.metadata, "entry_points", lambda: EntryPoints([EntryPoint()]))
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"].update({
        "modules": ["calculator"],
        "manifest_data": {"modules": [{"name": "unrelated", "kind": "python", "enabled": True}]},
    })

    router = Router(config, core=FakeCore())

    assert "calculator" not in router.modules
    assert "not declared in the manifest" in caplog.text


def test_module_catalog_loads_builtin_implementation_and_visibility(tmp_path):
    catalog = {
        "version": 1,
        "modules": [
            {"name": "calculator", "kind": "python", "enabled": True,
             "visibility": "on_demand", "implementation": "modular_agent.tools.calculator:CalculatorModule",
             "description": "Arithmetic"},
        ],
        "profiles": {},
    }
    catalog_path = tmp_path / "modules.json"
    catalog_path.write_text(json.dumps(catalog), encoding="utf-8")
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"].update({"mcp_catalog": str(catalog_path), "mcp_config": None,
                              "mcp_cwd": str(tmp_path), "manifest_data": {}})

    router = Router(config, core=FakeCore())

    assert "calculator" in router.modules
    names = {tool.name for tool in router._available_tools()}
    assert "calculator.evaluate" not in names
    assert any(item["name"] == "calculator" for item in router._module_catalog())
    assert "calculator.evaluate" in {item["name"] for item in router._discover_module_tools("calculator")["tools"]}
    assert "calculator.evaluate" in {tool.name for tool in router._available_tools()}
    router.close()


def test_catalog_visibility_always_exposes_builtin_tools(tmp_path):
    catalog = {
        "version": 1,
        "modules": [{"name": "calculator", "kind": "python", "enabled": True,
                     "visibility": "always", "implementation": "modular_agent.tools.calculator:CalculatorModule"}],
        "profiles": {},
    }
    catalog_path = tmp_path / "modules.json"
    catalog_path.write_text(json.dumps(catalog), encoding="utf-8")
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"].update({"mcp_catalog": str(catalog_path), "mcp_config": None,
                              "mcp_cwd": str(tmp_path), "manifest_data": {}})

    router = Router(config, core=FakeCore())

    assert "calculator.evaluate" in {tool.name for tool in router._available_tools()}
    router.close()


def test_module_load_failure_does_not_prevent_other_modules_from_loading(monkeypatch, caplog):
    from modular_agent.routing import router as router_module

    class BrokenEntryPoint:
        name = "broken"

        def load(self):
            raise RuntimeError("module import failed")

    class HealthyModule:
        def tools(self):
            return []

        def execute(self, name, arguments):
            return {}

    class HealthyEntryPoint:
        name = "healthy"

        def load(self):
            return HealthyModule

    class EntryPoints(list):
        def select(self, *, group):
            assert group == "modular_agent.modules"
            return self

    monkeypatch.setattr(router_module.importlib.metadata, "entry_points", lambda: EntryPoints([
        BrokenEntryPoint(), HealthyEntryPoint(),
    ]))
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["modules"] = ["broken", "healthy"]

    router = Router(config, core=FakeCore())

    assert set(router.modules) == {"healthy"}
    assert "Could not load configured module 'broken'" in caplog.text


def test_module_shutdown_failure_does_not_prevent_other_modules_from_closing():
    class Module:
        def __init__(self, fails):
            self.fails = fails
            self.closed = False

        def close(self):
            self.closed = True
            if self.fails:
                raise RuntimeError("shutdown failed")

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    router = Router(config, core=FakeCore())
    broken, healthy = Module(True), Module(False)
    router.modules = {"broken": broken, "healthy": healthy}

    router.close()

    assert broken.closed and healthy.closed


def test_profile_fallback_uses_configured_higher_capability():
    core = OpenAICompatibleCore({"models": {"fast": "f", "hard": "h"}, "profile_order": ["fast", "medium", "hard"]})
    assert core.select_model("medium") == ("h", "Profile 'medium' unavailable; using 'hard'")


def test_route_handler_failure_does_not_prevent_answer_from_reaching_caller(tmp_path, caplog):
    class BrokenSink:
        status = "available"

        def tools(self):
            return []

        def execute(self, name, arguments):
            return {}

        def handle_event(self, event):
            raise RuntimeError("sink failed")

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["modules"] = ["calculator"]
    config["router"]["routes"] = [{"type": "answer", "to": "broken_sink"}, {"type": "answer", "to": "caller"}]
    router = Router(config, core=FakeCore())
    router.modules["broken_sink"] = BrokenSink()

    events = list(router.run(SimpleNamespace(
        content="hello", profile="medium", session_id="route-failure", system=None,
        metadata={}, max_steps=3, request_id="route-failure",
    )))

    assert next(event.block for event in events if event.event == "block").content == "42"
    assert events[-1].status == "completed"
    assert "failed while handling block type 'answer'" in caplog.text


def test_route_can_return_context_for_next_model_call(tmp_path):
    from modular_agent.contracts.protocol import ContextBlock

    class ContextModule:
        status = "available"

        def tools(self):
            return []

        def execute(self, name, arguments):
            return {}

        def handle_event(self, event):
            return ContextBlock("test-context", "cached fact", target="next_model_call")

    class ContextCore:
        def __init__(self):
            self.messages = None

        def complete(self, messages, profile, tools):
            self.messages = messages
            return ModelResult("<answer>done</answer>", [], {"role": "assistant", "content": "<answer>done</answer>"}, "fake")

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["modules"] = ["calculator"]
    config["router"]["routes"] = [{"type": "answer", "to": "context"}]
    core = ContextCore()
    router = Router(config, core=core)
    context_module = ContextModule()
    router.modules["context"] = context_module

    events = list(router.run(SimpleNamespace(
        content="hello", profile="medium", session_id="context-test", system=None,
        metadata={}, max_steps=2, request_id="context-test",
    )))
    assert events[-1].status == "completed"

    list(router.run(SimpleNamespace(
        content="follow up", profile="medium", session_id="context-test", system=None,
        metadata={}, max_steps=1, request_id="context-follow-up",
    )))
    assert any("cached fact" in message["content"] for message in core.messages if message["role"] == "system")


def test_route_can_consume_block_without_sending_to_caller(tmp_path):
    class Sink:
        status = "available"
        def tools(self):
            return []
        def execute(self, name, arguments):
            raise AssertionError
        def handle_event(self, event):
            self.seen = event

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["modules"] = ["calculator"]
    config["router"]["routes"] = [{"type": "answer", "to": "sink"}]
    router = Router(config, core=FakeCore())
    sink = Sink()
    router.modules["sink"] = sink
    events = list(router.run(SimpleNamespace(content="hello", profile="medium", session_id="route", system=None, metadata={}, max_steps=3, request_id="r2")))
    assert events[-1].event == "finished"
    assert sink.seen["block"]["content"] == "42"


def test_router_routes_only_tagged_answer_and_hides_reasoning(tmp_path):
    class TaggedCore:
        def complete(self, messages, profile, tools):
            self.system = messages[0]["content"]
            content = "Internal reasoning must stay hidden.\\n<answer>Final reply</answer>\\n<notice>Sent elsewhere</notice>"
            return ModelResult(content, [], {"role": "assistant", "content": content}, "fake")

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["routes"] = [
        {"type": "answer", "to": "caller"},
        {"type": "notice", "to": "sink"},
    ]
    core = TaggedCore()
    router = Router(config, core=core)

    class Sink:
        status = "available"
        def handle_event(self, event):
            self.seen = event

    sink = Sink()
    router.modules["sink"] = sink
    events = list(router.run(SimpleNamespace(
        content="hello", profile="medium", session_id="tagged", system=None,
        metadata={}, max_steps=2, request_id="tagged",
    )))

    caller_blocks = [event.block for event in events if event.event == "block" and event.destination == "caller"]
    assert [(block.type, block.content) for block in caller_blocks] == [("answer", "Final reply")]
    assert sink.seen["block"]["content"] == "Sent elsewhere"
    assert "<answer>...</answer>" in core.system
    rows = [json.loads(line) for line in (tmp_path / "tagged.jsonl").read_text(encoding="utf-8").splitlines()]
    emitted_blocks = [row["block"] for row in rows if row.get("event") == "block"]
    assert [block["content"] for block in emitted_blocks] == ["Final reply", "Sent elsewhere"]


def test_router_accepts_case_insensitive_answer_tag(tmp_path):
    class MixedCaseCore:
        def complete(self, messages, profile, tools):
            return ModelResult("<Answer>Visible result</Answer>", [], {
                "role": "assistant", "content": "<Answer>Visible result</Answer>",
            }, "fake")

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    events = list(Router(config, core=MixedCaseCore()).run(SimpleNamespace(
        content="hello", profile="medium", session_id="mixed-case", system=None,
        metadata={}, max_steps=1, request_id="mixed-case",
    )))
    block = next(event.block for event in events if event.event == "block")
    assert (block.type, block.content) == ("answer", "Visible result")


def test_router_suppresses_untagged_model_text(tmp_path):
    class UntaggedCore:
        def complete(self, messages, profile, tools):
            return ModelResult("Only private reasoning", [], {"role": "assistant", "content": "Only private reasoning"}, "fake")

    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    events = list(Router(config, core=UntaggedCore()).run(SimpleNamespace(
        content="hello", profile="medium", session_id="untagged", system=None,
        metadata={}, max_steps=1, request_id="untagged",
    )))
    assert not any(event.event == "block" for event in events)


def test_unmatched_configured_route_does_not_send_to_caller(tmp_path):
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["routes"] = [{"type": "notice", "to": "caller"}]
    router = Router(config, core=FakeCore())
    events = list(router.run(SimpleNamespace(content="hello", profile="medium", session_id="unmatched", system=None, metadata={}, max_steps=3, request_id="r3")))
    assert events[-1].event == "finished"
