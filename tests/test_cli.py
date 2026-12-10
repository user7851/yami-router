from __future__ import annotations

import json
import os
from pathlib import Path

from modular_agent import cli
from modular_agent.config import load_config
from modular_agent import config as config_module
from modular_agent.protocol import Block, Event


def test_default_config_paths_are_relative_to_installed_project(monkeypatch, tmp_path):
    monkeypatch.chdir(tmp_path)
    monkeypatch.delenv("MODAGENT_CONFIG", raising=False)
    monkeypatch.setattr(config_module, "project_root", lambda: tmp_path)
    (tmp_path / "config").mkdir()
    (tmp_path / "config" / "mcp.json").write_text('{"servers": []}', encoding="utf-8")

    config = load_config()
    root = tmp_path

    assert config["router"]["mcp_config"] == str(root / "config" / "mcp.json")
    assert config["router"]["mcp_profiles_dir"] == str(root / "config" / "mcp-profiles")
    assert config["router"]["session_dir"] == str(root / "data" / "sessions")
    assert config["router"]["mcp_cwd"] == str(root)


def test_loads_project_env_without_overriding_existing_environment(monkeypatch, tmp_path):
    monkeypatch.setattr(config_module, "project_root", lambda: tmp_path)
    (tmp_path / "agent.config.json").write_text("{}", encoding="utf-8")
    (tmp_path / ".env").write_text('YAMI_TEST_ENV="file-value"\nYAMI_EXISTING_ENV=file-value\n', encoding="utf-8")
    monkeypatch.setenv("YAMI_EXISTING_ENV", "environment-value")
    monkeypatch.delenv("YAMI_TEST_ENV", raising=False)

    load_config()

    assert os.environ["YAMI_TEST_ENV"] == "file-value"
    assert os.environ["YAMI_EXISTING_ENV"] == "environment-value"


def test_custom_config_relative_paths_use_config_directory(monkeypatch, tmp_path):
    monkeypatch.delenv("MODAGENT_CONFIG", raising=False)
    config_dir = tmp_path / "project"
    config_dir.mkdir()
    config_file = config_dir / "agent.json"
    config_file.write_text(json.dumps({"router": {"mcp_config": "settings/mcp.json", "session_dir": "data/sessions"}}), encoding="utf-8")
    monkeypatch.chdir(tmp_path)

    config = load_config(config_file)

    assert config["router"]["mcp_config"] == str(config_dir / "settings" / "mcp.json")
    assert config["router"]["session_dir"] == str(config_dir / "data" / "sessions")
    assert config["router"]["mcp_cwd"] == str(config_dir)


def test_cli_interactive_prompt_without_arguments(monkeypatch, capsys):
    captured = {}

    class FakeRouter:
        def __init__(self, config):
            pass

        def run(self, request):
            captured["content"] = request.content
            yield Event("finished", status="completed", metadata={})

    class InteractiveInput:
        def isatty(self):
            return True

    monkeypatch.setattr(cli, "load_config", lambda path: {})
    monkeypatch.setattr(cli, "Router", FakeRouter)
    monkeypatch.setattr(cli.sys, "stdin", InteractiveInput())
    monkeypatch.setattr("builtins.input", lambda prompt: " Приветик ")

    assert cli.main([]) == 0
    assert captured["content"] == "Приветик"
    assert "[finished: completed]" in capsys.readouterr().out


def test_cli_returns_cleanly_on_interactive_eof(monkeypatch):
    class InteractiveInput:
        def isatty(self):
            return True

    monkeypatch.setattr(cli, "load_config", lambda path: {})
    monkeypatch.setattr(cli.sys, "stdin", InteractiveInput())
    monkeypatch.setattr("builtins.input", lambda prompt: (_ for _ in ()).throw(EOFError()))

    assert cli.main([]) == 0


def test_cli_noninteractive_stdin_reads_json(monkeypatch, capsys):
    captured = {}

    class FakeRouter:
        def __init__(self, config):
            pass

        def run(self, request):
            captured["content"] = request.content
            yield Event("finished", status="completed", metadata={})

    class PipedInput:
        def isatty(self):
            return False

    monkeypatch.setattr(cli, "load_config", lambda path: {})
    monkeypatch.setattr(cli, "Router", FakeRouter)
    monkeypatch.setattr(cli.sys, "stdin", PipedInput())
    monkeypatch.setattr(cli.json, "load", lambda stream: {"content": "piped prompt"})

    assert cli.main([]) == 0
    assert captured["content"] == "piped prompt"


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
