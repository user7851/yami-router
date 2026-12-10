from __future__ import annotations

import json
from types import SimpleNamespace

from modular_agent.config import DEFAULT_CONFIG
from modular_agent.core import OpenAICompatibleCore
from modular_agent.protocol import ModelResult, ToolCall
from modular_agent.router import Router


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
        message = {"role": "assistant", "content": "42", "tool_calls": []}
        return ModelResult("42", [], message, "fake-model", 30, 2, 32)


def test_router_dispatches_tool_emits_block_and_finished(tmp_path):
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["modules"] = ["calculator"]
    router = Router(config, core=FakeCore())
    request = SimpleNamespace(content="calculate", profile="medium", session_id="test", system=None, metadata={}, max_steps=5, request_id="r1")
    events = list(router.run(request))
    assert [event.event for event in events] == ["block", "finished"]
    assert events[0].block.type == "answer"
    assert events[0].block.content == "42"
    assert events[1].status == "completed"
    assert events[1].metadata["usage"] == {"input_tokens": 50, "output_tokens": 6, "total_tokens": 56}
    assert events[1].metadata["steps"] == 2
    assert events[1].metadata["tool_calls"] == 1
    rows = [json.loads(line) for line in (tmp_path / "test.jsonl").read_text(encoding="utf-8").splitlines()]
    assert any(row["event"] == "tool" and row["result"] == {"result": 42} for row in rows)
    assert rows[-1]["event"] == "finished"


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
    assert router._available_tools() == []


def test_profile_fallback_uses_configured_higher_capability():
    core = OpenAICompatibleCore({"models": {"fast": "f", "hard": "h"}, "profile_order": ["fast", "medium", "hard"]})
    assert core.select_model("medium") == ("h", "Profile 'medium' unavailable; using 'hard'")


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
    assert [event.event for event in events] == ["finished"]
    assert sink.seen["block"]["content"] == "42"


def test_unmatched_configured_route_does_not_send_to_caller(tmp_path):
    config = json.loads(json.dumps(DEFAULT_CONFIG))
    config["router"]["session_dir"] = str(tmp_path)
    config["router"]["routes"] = [{"type": "notice", "to": "caller"}]
    router = Router(config, core=FakeCore())
    events = list(router.run(SimpleNamespace(content="hello", profile="medium", session_id="unmatched", system=None, metadata={}, max_steps=3, request_id="r3")))
    assert [event.event for event in events] == ["finished"]
