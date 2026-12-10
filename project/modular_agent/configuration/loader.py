from __future__ import annotations

import json
import os
from pathlib import Path
from typing import Any


DEFAULT_CONFIG: dict[str, Any] = {
    "core": {
        "base_url": "https://api.openai.com/v1",
        "api_key_env": "OPENAI_API_KEY",
        "models": {"fast": "[model]-4o-mini", "medium": "[model]-4o", "hard": "o1"},
        "profile_order": ["fast", "medium", "hard"],
        "timeout": 90,
    },
    "router": {
        "defaults": {
            "profile": "medium",
            "max_steps": 32,
            "system": (
                "You are Yami, an autonomous coding agent. Start each task by forming a concise plan. "
                "Use available tools to inspect and modify the project, run relevant checks, examine "
                "each result, and reassess or revise your plan before continuing until the task is complete "
                "or you need information you cannot obtain. Do not claim checks passed "
                "unless you ran them. Keep changes focused and report what changed, what you verified, "
                "and any remaining blockers. Use tools only through their normal structured calls, never by "
                "writing tool-call JSON into prose. Output user-facing text only inside an explicit tag such as "
                "<answer>...</answer>; anything outside tags is internal reasoning and must not be shown. "
                "Use <answer> for the final response so it is delivered to the same caller that sent the request. "
                "Put every answer paragraph or self-contained meaningful unit in its own <answer>...</answer> tag; "
                "close each tag promptly so the router can deliver that complete block immediately. "
                "Use other output tags only when requested and routed; do not put tool calls inside answer tags."
            ),
        },
        "max_steps": 32,
        "max_tool_calls": 128,
        "max_repeated_tool_calls": 1,
        "safe_mode": False,
        "max_runtime_seconds": 1800,
        "usage_tracking": True,
        "modules": [],
        "mcp_config": "mcp-profiles/default-mcp.json",
        "mcp_profiles_dir": "mcp-profiles/custom",
        "routes": [{"type": "answer", "to": "caller"}],
        "session_dir": "./data/sessions",
    },
}


def project_root() -> Path:
    source = Path(__file__).resolve()
    for parent in source.parents:
        if (parent / "pyproject.toml").is_file():
            return parent
        if (parent / "project" / "pyproject.toml").is_file():
            return parent / "project"
    return source.parents[1]


def _load_project_env(path: Path) -> None:
    if not path.is_file():
        return
    for line in path.read_text(encoding="utf-8").splitlines():
        entry = line.strip()
        if not entry or entry.startswith("#") or "=" not in entry:
            continue
        key, value = entry.removeprefix("export ").split("=", 1)
        os.environ.setdefault(key.strip(), value.strip().strip("\"'").strip())


def load_config(path: str | Path | None = None) -> dict[str, Any]:
    configured_path = path if path is not None else os.environ.get("MODAGENT_CONFIG")
    if configured_path is None:
        base_dir = project_root()
        file = base_dir / "agent.config.json"
    else:
        file = Path(configured_path).expanduser().resolve()
        base_dir = file.parent
    env_file = base_dir / ".env"
    if env_file == project_root() / ".env":
        _load_project_env(env_file)
    user: dict[str, Any] = {}
    if file.exists():
        with file.open("r", encoding="utf-8") as handle:
            loaded = json.load(handle)
        if not isinstance(loaded, dict):
            raise ValueError("Configuration root must be a JSON object")
        user = loaded
    config = _merge(DEFAULT_CONFIG, user)
    router = config.get("router", {})
    router["mcp_cwd"] = str(base_dir.resolve())
    for key in ("mcp_config", "mcp_profiles_dir", "session_dir"):
        value = router.get(key)
        if isinstance(value, str) and value and not Path(value).is_absolute():
            router[key] = str((base_dir / value).resolve())
    return config


def _merge(default: dict[str, Any], override: dict[str, Any]) -> dict[str, Any]:
    result = dict(default)
    for key, value in override.items():
        if isinstance(value, dict) and isinstance(result.get(key), dict):
            result[key] = _merge(result[key], value)
        else:
            result[key] = value
    return result
