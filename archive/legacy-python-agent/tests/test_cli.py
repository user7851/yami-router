from __future__ import annotations

import json
import os
from pathlib import Path

import pytest

from modular_agent.interfaces import cli
from modular_agent.configuration import loader as config_module
from modular_agent.configuration.loader import load_config
from modular_agent.contracts.protocol import Block, Event


def test_default_config_paths_are_relative_to_installed_project(monkeypatch, tmp_path):
    project = tmp_path / "project"
    project.mkdir()
    monkeypatch.chdir(tmp_path)
    monkeypatch.delenv("MODAGENT_CONFIG", raising=False)
    monkeypatch.setattr(config_module, "project_root", lambda: project)
    (project / "modules.json").write_text('{"version": 1, "modules": [], "profiles": {}}', encoding="utf-8")

    config = load_config()
    root = project

    assert config["router"]["mcp_config"] is None
    assert config["router"]["mcp_catalog"] == str(root / "modules.json")
    assert config["router"]["mcp_profiles_dir"] == str(root / "mcp-profiles")
    assert config["router"]["session_dir"] == str(root / "data" / "sessions")
    assert config["router"]["mcp_cwd"] == str(root)


def test_manifest_supplies_routes_mcp_and_session_paths(monkeypatch, tmp_path):
    project = tmp_path / "project"
    project.mkdir()
    monkeypatch.chdir(tmp_path)
    monkeypatch.delenv("MODAGENT_CONFIG", raising=False)
    monkeypatch.setattr(config_module, "project_root", lambda: project)
    (project / "agent.manifest.json").write_text(json.dumps({
        "version": 1,
        "modules": [],
        "mcp": {"catalog": "modules.json", "default_config": "profiles/default.json", "profiles_dir": "profiles/custom"},
        "paths": {"sessions": "state/sessions", "memory": "data/memory", "context": "data/context", "prompts": "prompts"},
        "routes": [{"type": "answer", "to": "caller"}],
    }), encoding="utf-8")

    config = load_config(project / "agent.config.json")

    assert config["router"]["mcp_catalog"] == str(project / "modules.json")
    assert config["router"]["mcp_config"] == str(project / "profiles" / "default.json")
    assert config["router"]["mcp_profiles_dir"] == str(project / "profiles" / "custom")
    assert config["router"]["session_dir"] == str(project / "state" / "sessions")
    assert config["router"]["memory_dir"] == str(project / "data" / "memory")
    assert config["router"]["context_dir"] == str(project / "data" / "context")
    assert config["router"]["prompts_dir"] == str(project / "prompts")
    assert config["router"]["routes"] == [{"type": "answer", "to": "caller"}]


def test_user_config_overrides_manifest_paths(monkeypatch, tmp_path):
    project = tmp_path / "project"
    project.mkdir()
    monkeypatch.delenv("MODAGENT_CONFIG", raising=False)
    monkeypatch.setattr(config_module, "project_root", lambda: project)
    (project / "agent.manifest.json").write_text(json.dumps({
        "version": 1, "mcp": {"default_config": "manifest-mcp.json"},
        "paths": {"sessions": "manifest-sessions"}, "routes": [],
    }), encoding="utf-8")
    (project / "agent.config.json").write_text(json.dumps({"router": {
        "mcp_config": "user-mcp.json", "session_dir": "user-sessions",
    }}), encoding="utf-8")

    config = load_config()

    assert config["router"]["mcp_config"] == str(project / "user-mcp.json")
    assert config["router"]["session_dir"] == str(project / "user-sessions")
    assert config["router"]["routes"] == []


def test_rejects_invalid_manifest_module_visibility(monkeypatch, tmp_path):
    project = tmp_path / "project"
    project.mkdir()
    monkeypatch.delenv("MODAGENT_CONFIG", raising=False)
    monkeypatch.setattr(config_module, "project_root", lambda: project)
    (project / "agent.manifest.json").write_text(json.dumps({
        "version": 1, "modules": [{"name": "files", "visibility": "sometimes"}],
    }), encoding="utf-8")

    with pytest.raises(ValueError, match="Invalid visibility"):
        load_config(project / "agent.config.json")


def test_rejects_invalid_module_catalog(monkeypatch, tmp_path):
    project = tmp_path / "project"
    project.mkdir()
    monkeypatch.delenv("MODAGENT_CONFIG", raising=False)
    monkeypatch.setattr(config_module, "project_root", lambda: project)
    (project / "modules.json").write_text(json.dumps({
        "version": 1,
        "modules": [
            {"name": "duplicate", "kind": "mcp"},
            {"name": "duplicate", "kind": "mcp"},
        ],
    }), encoding="utf-8")
    (project / "agent.manifest.json").write_text(json.dumps({
        "version": 1,
        "mcp": {"catalog": "modules.json"},
    }), encoding="utf-8")

    with pytest.raises(ValueError, match="Duplicate module catalog name"):
        load_config(project / "agent.config.json")


def test_rejects_invalid_module_catalog_visibility(monkeypatch, tmp_path):
    project = tmp_path / "project"
    project.mkdir()
    monkeypatch.delenv("MODAGENT_CONFIG", raising=False)
    monkeypatch.setattr(config_module, "project_root", lambda: project)
    (project / "modules.json").write_text(json.dumps({
        "version": 1,
        "modules": [{"name": "files", "kind": "mcp", "visibility": "sometimes"}],
    }), encoding="utf-8")
    (project / "agent.manifest.json").write_text(json.dumps({
        "version": 1, "mcp": {"catalog": "modules.json"},
    }), encoding="utf-8")

    with pytest.raises(ValueError, match="Invalid visibility"):
        load_config(project / "agent.config.json")


def test_rejects_invalid_module_catalog_profile_visibility(monkeypatch, tmp_path):
    project = tmp_path / "project"
    project.mkdir()
    monkeypatch.delenv("MODAGENT_CONFIG", raising=False)
    monkeypatch.setattr(config_module, "project_root", lambda: project)
    (project / "modules.json").write_text(json.dumps({
        "version": 1,
        "modules": [{"name": "files", "kind": "mcp"}],
        "profiles": {"development": {"modules": {"files": {"visibility": "sometimes"}}}},
    }), encoding="utf-8")
    (project / "agent.manifest.json").write_text(json.dumps({
        "version": 1, "mcp": {"catalog": "modules.json"},
    }), encoding="utf-8")

    with pytest.raises(ValueError, match="Invalid profile visibility"):
        load_config(project / "agent.config.json")


def test_rejects_invalid_module_catalog_profile_name(monkeypatch, tmp_path):
    project = tmp_path / "project"
    project.mkdir()
    monkeypatch.delenv("MODAGENT_CONFIG", raising=False)
    monkeypatch.setattr(config_module, "project_root", lambda: project)
    (project / "agent.manifest.json").write_text(json.dumps({
        "version": 1,
        "profiles": {"../outside": {"modules": {}}},
    }), encoding="utf-8")

    with pytest.raises(ValueError, match="Invalid module catalog profile name"):
        load_config(project / "agent.config.json")


def test_rejects_unsupported_manifest_version(monkeypatch, tmp_path):
    project = tmp_path / "project"
    project.mkdir()
    monkeypatch.delenv("MODAGENT_CONFIG", raising=False)
    monkeypatch.setattr(config_module, "project_root", lambda: project)
    (project / "agent.manifest.json").write_text('{"version": 2}', encoding="utf-8")

    with pytest.raises(ValueError, match="Unsupported manifest version"):
        load_config(project / "agent.config.json")


def test_loads_project_env_without_overriding_existing_environment(monkeypatch, tmp_path):
    project = tmp_path / "project"
    project.mkdir()
    monkeypatch.setattr(config_module, "project_root", lambda: project)
    (project / "agent.config.json").write_text("{}", encoding="utf-8")
    (project / ".env").write_text('YAMI_TEST_ENV="file-value"\nYAMI_EXISTING_ENV=file-value\n', encoding="utf-8")
    monkeypatch.setenv("YAMI_EXISTING_ENV", "environment-value")
    monkeypatch.delenv("YAMI_TEST_ENV", raising=False)

    load_config()

    assert os.environ["YAMI_TEST_ENV"] == "file-value"
    assert os.environ["YAMI_EXISTING_ENV"] == "environment-value"


def test_custom_config_relative_paths_use_config_directory(monkeypatch, tmp_path):
    monkeypatch.delenv("MODAGENT_CONFIG", raising=False)
    config_dir = tmp_path / "project" / "config"
    config_dir.mkdir(parents=True)
    config_file = config_dir / "agent.json"
    config_file.write_text(json.dumps({"router": {"mcp_config": "settings/mcp.json", "session_dir": "data/sessions"}}), encoding="utf-8")
    monkeypatch.chdir(tmp_path)

    config = load_config(config_file)

    assert config["router"]["mcp_config"] == str(config_dir / "settings" / "mcp.json")
    assert config["router"]["session_dir"] == str(config_dir / "data" / "sessions")
    assert config["router"]["mcp_cwd"] == str(config_dir)


def test_cli_interactive_chat_keeps_running_until_exit(monkeypatch, capsys):
    captured = []

    class FakeRouter:
        def __init__(self, config, modules=None):
            pass

        def run(self, request):
            captured.append((request.content, request.session_id))
            yield Event("block", block=Block("answer", f"reply to {request.content}", {}))
            yield Event("finished", status="completed", metadata={})

        def close(self):
            captured.append(("closed", None))

    class InteractiveInput:
        def isatty(self):
            return True

    answers = iter([" Приветик ", "следующий вопрос", "/exit"])
    monkeypatch.setattr(cli, "load_config", lambda path: {})
    monkeypatch.setattr(cli, "Router", FakeRouter)
    monkeypatch.setattr(cli.sys, "stdin", InteractiveInput())
    monkeypatch.setattr("builtins.input", lambda prompt: next(answers))

    assert cli.main([]) == 0
    assert [content for content, _ in captured[:2]] == ["Приветик", "следующий вопрос"]
    assert captured[0][1] and captured[0][1] == captured[1][1]
    output = capsys.readouterr().out
    assert "reply to Приветик" in output
    assert "reply to следующий вопрос" in output
    assert "[finished: completed]" not in output
    assert captured[-1] == ("closed", None)


def test_cli_returns_cleanly_on_interactive_eof(monkeypatch):
    class InteractiveInput:
        def isatty(self):
            return True

    monkeypatch.setattr(cli, "load_config", lambda path: {})
    monkeypatch.setattr(cli.sys, "stdin", InteractiveInput())
    monkeypatch.setattr("builtins.input", lambda prompt: (_ for _ in ()).throw(EOFError()))

    assert cli.main([]) == 0


def test_cli_interactive_help_does_not_call_model(monkeypatch, capsys):
    class FakeRouter:
        def __init__(self, config, modules=None):
            pass

        def run(self, request):
            raise AssertionError("help should not run a model request")

        def close(self):
            pass

    class InteractiveInput:
        def isatty(self):
            return True

    answers = iter(["/help", "/quit"])
    monkeypatch.setattr(cli, "load_config", lambda path: {})
    monkeypatch.setattr(cli, "Router", FakeRouter)
    monkeypatch.setattr(cli.sys, "stdin", InteractiveInput())
    monkeypatch.setattr("builtins.input", lambda prompt: next(answers))

    assert cli.main([]) == 0
    assert "/help, /clear, /exit, /quit" in capsys.readouterr().out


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
        def __init__(self, config, modules=None):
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
        def __init__(self, config, modules=None):
            pass
        def run(self, request):
            yield Event("status", status="think", message="Waiting for the model response.",
                        data={"phase": "model", "step": 1})
            yield Event("tool", status="tool_result", message="Tool demo.run completed.",
                        data={"tool": "demo.run", "input": {"x": 1}, "output": {"y": 2}})
            yield Event("block", block=Block("answer", "hello", {}))
            yield Event("finished", status="completed", message="Request completed.",
                        data={"steps": 1}, metadata={"run_id": "r"})

    monkeypatch.setattr(cli, "load_config", lambda path: {})
    monkeypatch.setattr(cli, "Router", FakeRouter)
    assert cli.main(["hello", "--json"]) == 0
    rows = [json.loads(line) for line in capsys.readouterr().out.splitlines()]
    assert [row["event"] for row in rows] == ["status", "tool", "block", "finished"]
    assert rows[0]["status"] == "think"
    assert rows[0]["message"] == "Waiting for the model response."
    assert rows[1]["status"] == "tool_result"
    assert rows[1]["data"]["input"] == {"x": 1}
    assert rows[1]["data"]["output"] == {"y": 2}
    assert rows[-1]["status"] == "completed"
    assert rows[-1]["message"] == "Request completed."


def test_cli_prints_module_warnings_to_stderr(monkeypatch, capsys):
    class FakeRouter:
        def __init__(self, config, modules=None):
            pass

        def run(self, request):
            yield Event("finished", status="completed", metadata={"warnings": ["Module 'broken' failed with RuntimeError."]})

        def close(self):
            pass

    monkeypatch.setattr(cli, "load_config", lambda path: {})
    monkeypatch.setattr(cli, "Router", FakeRouter)

    assert cli.main(["hello"]) == 0
    assert capsys.readouterr().err.strip() == "Warning: Module 'broken' failed with RuntimeError."


def test_cli_passes_interface_module_to_router(monkeypatch):
    captured = {}

    class FakeRouter:
        def __init__(self, config, modules=None):
            captured["route"] = config["router"]["routes"][0]["to"]
            captured["module"] = modules["cli"]

        def register_caller_module(self, module):
            captured["module"] = module

        def run(self, request):
            yield Event("finished", status="completed", metadata={})

        def close(self):
            pass

    monkeypatch.setattr(cli, "load_config", lambda path: {"router": {"routes": [{"type": "answer", "to": "caller"}]}})
    monkeypatch.setattr(cli, "Router", FakeRouter)

    assert cli.main(["hello"]) == 0
    assert isinstance(captured["module"], cli.CLIModule)
    assert captured["module"].commands() == ["answer"]
    assert captured["route"] == "cli.answer"
    assert captured["module"].tools() == []


def test_cli_safe_mode_flag_configures_router(monkeypatch):
    captured = {}

    class FakeRouter:
        def __init__(self, config, modules=None):
            captured["safe_mode"] = config["router"]["safe_mode"]

        def run(self, request):
            yield Event("finished", status="completed", metadata={})

        def close(self):
            pass

    monkeypatch.setattr(cli, "load_config", lambda path: {"router": {"safe_mode": False}})
    monkeypatch.setattr(cli, "Router", FakeRouter)

    assert cli.main(["hello", "--safe-mode"]) == 0
    assert captured["safe_mode"] is True
    assert cli.main(["hello", "--no-safe-mode"]) == 0
    assert captured["safe_mode"] is False


def test_cli_uses_configured_session_default(monkeypatch, tmp_path):
    captured = {}

    class FakeRouter:
        def __init__(self, config, modules=None):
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
        def __init__(self, config, modules=None):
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
