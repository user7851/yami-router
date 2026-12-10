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
        "defaults": {"profile": "medium", "max_steps": 8, "system": "You are a helpful assistant. Use tools when useful."},
        "modules": [],
        "mcp_config": "config/mcp.json",
        "mcp_profiles_dir": "config/mcp-profiles",
        "routes": [{"type": "answer", "to": "caller"}],
        "session_dir": "./data/sessions",
    },
}


def load_config(path: str | Path | None = None) -> dict[str, Any]:
    if path is None:
        path = os.environ.get("MODAGENT_CONFIG", "agent.config.json")
    file = Path(path)
    if not file.exists():
        return _merge(DEFAULT_CONFIG, {})
    with file.open("r", encoding="utf-8") as handle:
        user = json.load(handle)
    if not isinstance(user, dict):
        raise ValueError("Configuration root must be a JSON object")
    return _merge(DEFAULT_CONFIG, user)


def _merge(default: dict[str, Any], override: dict[str, Any]) -> dict[str, Any]:
    result = dict(default)
    for key, value in override.items():
        if isinstance(value, dict) and isinstance(result.get(key), dict):
            result[key] = _merge(result[key], value)
        else:
            result[key] = value
    return result
