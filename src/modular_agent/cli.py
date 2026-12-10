from __future__ import annotations

import argparse
import json
import os
import sys
from pathlib import Path
from dataclasses import asdict
from typing import Any

from .config import load_config
from .protocol import Request
from .router import Router


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="yami", description="Run a Yami coding agent request")
    parser.add_argument("prompt", nargs="?", help="Request text (omit for interactive prompt or JSON stdin)")
    parser.add_argument("--config", help="JSON configuration path")
    parser.add_argument("--mcp-profile", help="Named MCP server profile from the project config/mcp-profiles directory")
    parser.add_argument("--list-tools", action="store_true", help="List available tools for the selected MCP profile and exit")
    parser.add_argument("--profile", choices=["fast", "medium", "hard"])
    parser.add_argument("--session", help="Session id; omitted creates a new session")
    parser.add_argument("--json", action="store_true", help="Print protocol events as JSONL")
    parser.add_argument("--quiet-mcp", action="store_true", help="Hide MCP server diagnostic output")
    parser.add_argument("--usage", action="store_true", help="Show token usage totals stored in the session")
    parser.add_argument("--new-session", action="store_true", help="Start a fresh session instead of using configured session defaults")
    args = parser.parse_args(argv)
    try:
        config = load_config(args.config)
        if args.quiet_mcp:
            config.setdefault("router", {})["mcp_errlog"] = open(Path(os.devnull), "w", encoding="utf-8")
        if args.mcp_profile:
            profiles_dir = config.get("router", {}).get("mcp_profiles_dir", "config/mcp-profiles")
            profile_name = args.mcp_profile
            if Path(profile_name).name != profile_name or profile_name in (".", ".."):
                raise ValueError("MCP profile must be a simple profile name")
            config.setdefault("router", {})["mcp_config"] = str(Path(profiles_dir) / f"{profile_name}.json")
        router_defaults = config.get("router", {}).get("defaults", {})
        default_session = router_defaults.get("session_id")
        session_id = args.session or (None if args.new_session else default_session)
        if args.new_session and args.session:
            raise ValueError("--new-session cannot be combined with --session")
        if args.usage:
            if not session_id:
                raise ValueError("--usage requires --session ID")
            router_config = config.get("router", {})
            session_dir = Path(router_config.get("session_dir", "./data/sessions"))
            safe_id = "".join(char for char in session_id if char.isalnum() or char in "-_.") or "session"
            usage = {"input_tokens": 0, "output_tokens": 0, "total_tokens": 0}
            path = session_dir / f"{safe_id}.jsonl"
            if path.exists():
                for line in path.read_text(encoding="utf-8").splitlines():
                    row = json.loads(line)
                    if row.get("event") == "model_usage":
                        for key in usage:
                            value = row.get(key)
                            if isinstance(value, int):
                                usage[key] += value
            print(json.dumps({"session_id": session_id, "usage": usage}, ensure_ascii=False, indent=2))
            return 0
        router = Router(config)
        if args.list_tools:
            try:
                tools = router._available_tools()
                print(json.dumps([
                    {"name": tool.name, "description": tool.description, "parameters": tool.parameters}
                    for tool in tools
                ], ensure_ascii=False, indent=2))
            finally:
                close = getattr(router, "close", None)
                if callable(close):
                    close()
            return 0
        raw: dict[str, Any] = {}
        prompt = args.prompt
        if prompt is None:
            if sys.stdin.isatty():
                try:
                    prompt = input("yami> ").strip()
                except EOFError:
                    return 0
                if not prompt:
                    return 0
            else:
                raw = json.load(sys.stdin)
        content = prompt or raw.get("content")
        if not isinstance(content, str) or not content.strip():
            parser.error("a non-empty prompt or JSON stdin field 'content' is required")
        request = Request(
            content=content,
            profile=args.profile or raw.get("profile") or router_defaults.get("profile"),
            session_id=session_id if args.new_session else session_id or raw.get("session_id"),
            system=raw.get("system"),
            metadata=raw.get("metadata", {}),
            max_steps=raw.get("max_steps", router_defaults.get("max_steps")),
            request_id=raw.get("request_id"),
        )
        final_status = "error"
        try:
            for event in router.run(request):
                if event.event == "block":
                    block = event.block
                    if event.destination != "caller":
                        continue
                    if args.json:
                        print(json.dumps({"event": "block", "block": asdict(block)}, ensure_ascii=False), flush=True)
                    else:
                        print(block.content, flush=True)
                else:
                    final_status = event.status or "error"
                    if args.json:
                        print(json.dumps({"event": "finished", "status": final_status, "metadata": event.metadata}, ensure_ascii=False), flush=True)
                    else:
                        print(f"[finished: {final_status}]", flush=True)
        finally:
            close = getattr(router, "close", None)
            if callable(close):
                close()
        return 0 if final_status == "completed" else 1
    except (OSError, ValueError, json.JSONDecodeError) as error:
        print(f"modagent: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
