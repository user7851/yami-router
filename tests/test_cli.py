from __future__ import annotations

import json

from modular_agent import cli
from modular_agent.protocol import Block, Event


def test_cli_prints_block_then_finished_json(monkeypatch, capsys):
    class FakeRouter:
        def __init__(self, config):
            pass
        def run(self, request):
            yield Event("block", block=Block("answer", "hello", {}))
            yield Event("finished", status="completed", metadata={"run_id": "r"})

    monkeypatch.setattr(cli, "load_config", lambda path: {})
    monkeypatch.setattr(cli, "Router", FakeRouter)
    assert cli.main(["hello", "--json"]) == 0
    rows = [json.loads(line) for line in capsys.readouterr().out.splitlines()]
    assert [row["event"] for row in rows] == ["block", "finished"]
    assert rows[-1]["status"] == "completed"


def test_cli_uses_configured_session_default(monkeypatch, tmp_path):
    captured = {}

    class FakeRouter:
        def __init__(self, config):
            pass

        def run(self, request):
            captured["session_id"] = request.session_id
            yield Event("finished", status="completed", metadata={})

    config = {"router": {"defaults": {"session_id": "daily", "profile": "fast"}}}
    monkeypatch.setattr(cli, "load_config", lambda path: config)
    monkeypatch.setattr(cli, "Router", FakeRouter)

    assert cli.main(["hello"]) == 0
    assert captured["session_id"] == "daily"


def test_cli_new_session_ignores_configured_session(monkeypatch):
    captured = {}

    class FakeRouter:
        def __init__(self, config):
            pass

        def run(self, request):
            captured["session_id"] = request.session_id
            yield Event("finished", status="completed", metadata={})

    monkeypatch.setattr(cli, "load_config", lambda path: {"router": {"defaults": {"session_id": "daily"}}})
    monkeypatch.setattr(cli, "Router", FakeRouter)

    assert cli.main(["hello", "--new-session"]) == 0
    assert captured["session_id"] is None


def test_cli_reports_session_token_usage(tmp_path, capsys):
    session_file = tmp_path / "coding.jsonl"
    session_file.write_text(
        json.dumps({"event": "model_usage", "input_tokens": 30, "output_tokens": 7, "total_tokens": 37}) + "\n"
        + json.dumps({"event": "model_usage", "input_tokens": 12, "output_tokens": 3, "total_tokens": 15}) + "\n",
        encoding="utf-8",
    )
    config_file = tmp_path / "agent.json"
    config_file.write_text(json.dumps({"router": {"session_dir": str(tmp_path)}}), encoding="utf-8")
    assert cli.main(["--config", str(config_file), "--session", "coding", "--usage"]) == 0
    assert json.loads(capsys.readouterr().out)["usage"] == {
        "input_tokens": 42,
        "output_tokens": 10,
        "total_tokens": 52,
    }
