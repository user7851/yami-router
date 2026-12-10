from __future__ import annotations

import copy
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
        "manifest": "agent.manifest.json",
        "mcp_config": "mcp.json",
        "mcp_profiles_dir": "mcp-profiles",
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
    router = config.setdefault("router", {})
    user_router = user.get("router", {})
    if not isinstance(user_router, dict):
        user_router = {}
    manifest_path = Path(router.get("manifest", "agent.manifest.json"))
    if not manifest_path.is_absolute():
        manifest_path = base_dir / manifest_path
    manifest: dict[str, Any] = {}
    if manifest_path.is_file():
        with manifest_path.open("r", encoding="utf-8") as handle:
            loaded_manifest = json.load(handle)
        if not isinstance(loaded_manifest, dict):
            raise ValueError("Manifest root must be a JSON object")
        manifest = loaded_manifest
    if manifest.get("version", 1) != 1:
        raise ValueError(f"Unsupported manifest version: {manifest.get('version')!r}")
    _validate_manifest(manifest)
    router["manifest_path"] = str(manifest_path.resolve())
    router["manifest_data"] = manifest
    if "routes" not in user_router and isinstance(manifest.get("routes"), list):
        router["routes"] = manifest["routes"]
    mcp = manifest.get("mcp", {})
    if isinstance(mcp, dict):
        if "mcp_config" not in user_router and isinstance(mcp.get("default_config"), str):
            router["mcp_config"] = mcp["default_config"]
        if "mcp_profiles_dir" not in user_router and isinstance(mcp.get("profiles_dir"), str):
            router["mcp_profiles_dir"] = mcp["profiles_dir"]
    paths = manifest.get("paths", {})
    if isinstance(paths, dict):
        path_keys = {"sessions": "session_dir", "memory": "memory_dir", "context": "context_dir", "prompts": "prompts_dir"}
        resolved_paths = {}
        for manifest_key, config_key in path_keys.items():
            value = paths.get(manifest_key)
            if isinstance(value, str) and value:
                resolved_paths[manifest_key] = value
                if config_key not in user_router:
                    router[config_key] = value
        router["manifest_paths"] = resolved_paths
    router["mcp_cwd"] = str(base_dir.resolve())
    for key in ("manifest", "manifest_path", "mcp_config", "mcp_profiles_dir", "session_dir", "memory_dir", "context_dir", "prompts_dir"):
        value = router.get(key)
        if isinstance(value, str) and value and not Path(value).is_absolute():
            router[key] = str((base_dir / value).resolve())
    router["manifest_data"] = manifest
    return config


def _validate_manifest(manifest: dict[str, Any]) -> None:
    if "version" in manifest and (not isinstance(manifest["version"], int) or isinstance(manifest["version"], bool)):
        raise ValueError("Manifest 'version' must be an integer")
    modules = manifest.get("modules", [])
    if not isinstance(modules, list):
        raise ValueError("Manifest 'modules' must be a list")
    names: set[str] = set()
    for module in modules:
        if not isinstance(module, dict):
            raise ValueError("Each manifest module must be an object")
        name = module.get("name")
        if not isinstance(name, str) or not name or "." in name:
            raise ValueError(f"Invalid manifest module name: {name!r}")
        if name in names:
            raise ValueError(f"Duplicate manifest module name: {name!r}")
        names.add(name)
        if module.get("visibility", "on_demand") not in ("always", "on_demand", "hidden"):
            raise ValueError(f"Invalid visibility for module {name!r}")
        kind = module.get("kind")
        if kind is not None and kind not in ("output", "mcp", "python", "legacy"):
            raise ValueError(f"Invalid kind for module {name!r}: {kind!r}")
        if "description" in module and not isinstance(module["description"], str):
            raise ValueError(f"Manifest module {name!r} description must be a string")
        if "implementation" in module and not isinstance(module["implementation"], str):
            raise ValueError(f"Manifest module {name!r} implementation must be a string")
        if "enabled" in module and not isinstance(module["enabled"], bool):
            raise ValueError(f"Manifest module {name!r} enabled must be a boolean")
        if "tools" in module and (not isinstance(module["tools"], list) or not all(isinstance(tool, str) for tool in module["tools"])):
            raise ValueError(f"Manifest module {name!r} tools must be a list of names")
    for key in ("mcp", "paths"):
        if key in manifest and not isinstance(manifest[key], dict):
            raise ValueError(f"Manifest '{key}' must be an object")
    if "routes" in manifest and not isinstance(manifest["routes"], list):
        raise ValueError("Manifest 'routes' must be a list")
    for route in manifest.get("routes", []):
        if not isinstance(route, dict) or not isinstance(route.get("type"), str) or not isinstance(route.get("to"), str):
            raise ValueError("Each manifest route needs string 'type' and 'to' fields")
    mcp = manifest.get("mcp", {})
    for key in ("default_config", "profiles_dir"):
        if key in mcp and not isinstance(mcp[key], str):
            raise ValueError(f"Manifest mcp.{key} must be a string")
    for key, value in manifest.get("paths", {}).items():
        if not isinstance(key, str) or not isinstance(value, str):
            raise ValueError("Manifest path names and values must be strings")


def _merge(default: dict[str, Any], override: dict[str, Any]) -> dict[str, Any]:
    result = copy.deepcopy(default)
    for key, value in override.items():
        if isinstance(value, dict) and isinstance(result.get(key), dict):
            result[key] = _merge(result[key], value)
        else:
            result[key] = value
    return result
