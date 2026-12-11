from __future__ import annotations

import argparse
import json
import os
import sys
import threading
import uuid
from dataclasses import asdict
from pathlib import Path
from typing import Any

from ..configuration.loader import load_config
from ..contracts.protocol import Request, ToolSpec
from ..routing.router import Router


class CLIModule:
    status = "available"

    def commands(self) -> list[str]:
        return ["answer"]

    def tools(self) -> list[ToolSpec]:
        return []

    def execute(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        return {"error": f"Unknown CLI command {name!r}"}

    def handle_event(self, event: dict[str, Any]) -> None:
        if event.get("event") == "command" and event.get("command") != "answer":
            raise ValueError(f"Unknown CLI command {event.get('command')!r}")


def _paint(text: str, code: str) -> str:
    if not sys.stdout.isatty() or os.environ.get("NO_COLOR") or os.environ.get("TERM") == "dumb":
        return text
    return f"\033[{code}m{text}\033[0m"


def _run_request(router: Router, request: Request, json_output: bool, interactive: bool = False) -> str:
    final_status = "error"
    status_lock = threading.Lock()
    status_line = {"active": False}

    def clear_status() -> None:
        if not status_line["active"]:
            return
        if sys.stdout.isatty() and not json_output:
            print("\r\033[2K", end="", flush=True)
        status_line["active"] = False

    def show_status(event: Any) -> None:
        message = event.message or event.status or "Working."
        with status_lock:
            if json_output:
                print(json.dumps({"event": event.event, "status": event.status, "message": event.message,
                                  "data": event.data, "metadata": event.metadata}, ensure_ascii=False), flush=True)
            elif interactive and sys.stdout.isatty():
                print(f"\r\033[2K{_paint(message, '2')}", end="", flush=True)
                status_line["active"] = True
            elif event.event == "tool":
                details = json.dumps({"input": event.data.get("input"), "output": event.data.get("output")}, ensure_ascii=False)
                print(f"[{event.status}: {message} {details}]", flush=True)
            else:
                print(f"[{event.status}: {message}]", flush=True)

    for event in router.run(request):
        if event.event in ("status", "tool"):
            show_status(event)
            continue
        with status_lock:
            clear_status()
        if event.event == "block":
            block = event.block
            if event.destination not in ("caller", "cli.answer"):
                continue
            if json_output:
                print(json.dumps({"event": "block", "block": asdict(block)}, ensure_ascii=False), flush=True)
            elif interactive:
                print(f"\n{_paint(block.content, '0;37')}\n", flush=True)
            else:
                print(block.content, flush=True)
        else:
            final_status = event.status or "error"
            warnings = event.metadata.get("warnings", [])
            if json_output:
                print(json.dumps({"event": "finished", "status": final_status, "message": event.message,
                                  "data": event.data, "metadata": event.metadata}, ensure_ascii=False), flush=True)
            else:
                for warning in warnings:
                    print(f"Warning: {warning}", file=sys.stderr, flush=True)
            if not json_output and (not interactive or final_status != "completed"):
                detail = event.metadata.get("error") or event.metadata.get("reason")
                suffix = f": {detail}" if detail else ""
                print(f"[finished: {final_status}{suffix}]", flush=True)
    return final_status


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="yami", description="Run a Yami coding agent request")
    parser.add_argument("prompt", nargs="?", help="Request text (omit for interactive prompt or JSON stdin)")
    parser.add_argument("--config", help="JSON configuration path")
    parser.add_argument("--mcp-profile", help="Named MCP module set from modules.json")
    parser.add_argument("--list-tools", action="store_true", help="List available tools for the selected MCP profile and exit")
    parser.add_argument("--profile", choices=["fast", "medium", "hard"])
    parser.add_argument("--session", help="Session id; omitted creates a new session")
    parser.add_argument("--json", action="store_true", help="Print protocol events as JSONL")
    parser.add_argument("--quiet-mcp", action="store_true", help="Hide MCP server diagnostic output")
    parser.add_argument("--safe-mode", action="store_true", help="Enable the router's additional safety instructions")
    parser.add_argument("--no-safe-mode", action="store_true", help="Disable the router's additional safety instructions")
    parser.add_argument("--usage", action="store_true", help="Show token usage totals stored in the session")
    parser.add_argument("--new-session", action="store_true", help="Start a fresh session instead of using configured session defaults")
    parser.add_argument("--version", action="version", version="yami 0.1.0")
    args = parser.parse_args(argv)
    try:
        config = load_config(args.config)
        if args.safe_mode and args.no_safe_mode:
            raise ValueError("--safe-mode and --no-safe-mode cannot be used together")
        if args.safe_mode or args.no_safe_mode:
            config.setdefault("router", {})["safe_mode"] = args.safe_mode
        if args.quiet_mcp:
            config.setdefault("router", {})["mcp_errlog"] = open(Path(os.devnull), "w", encoding="utf-8")
        if args.mcp_profile:
            profile_name = args.mcp_profile
            if Path(profile_name).name != profile_name or profile_name in (".", ".."):
                raise ValueError("MCP profile must be a simple profile name")
            config.setdefault("router", {})["mcp_profile"] = profile_name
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

        interactive = args.prompt is None and sys.stdin.isatty() and not args.json
        if interactive and not args.json and session_id is None:
            session_id = str(uuid.uuid4())

        router_config = config.setdefault("router", {})
        for route in router_config.get("routes", []):
            if route.get("type") == "answer" and route.get("to") == "caller":
                route["to"] = "cli.answer"
        router = Router(config, modules={"cli": CLIModule()})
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

        try:
            if interactive:
                print(_paint("Yami", "1;35") + _paint(" · coding assistant", "2"))
                print(_paint("/help", "1") + " for commands · " + _paint("/exit", "1") + " to quit.\n")
                while True:
                    try:
                        prompt = input("yami> ").strip()
                    except EOFError:
                        print()
                        break
                    except KeyboardInterrupt:
                        print("\nUse /exit to quit.\n")
                        continue
                    if not prompt:
                        continue
                    command = prompt.lower()
                    if command in ("/exit", "/quit"):
                        break
                    if command == "/help":
                        print("Enter a request to start a turn. Commands: /help, /clear, /exit, /quit\n")
                        continue
                    if command == "/clear":
                        session_id = str(uuid.uuid4())
                        print("Started a new conversation.\n")
                        continue
                    request = Request(
                        content=prompt,
                        profile=args.profile or router_defaults.get("profile"),
                        session_id=session_id,
                        max_steps=router_defaults.get("max_steps"),
                    )
                    _run_request(router, request, args.json, interactive=True)
                    print()
                return 0

            raw: dict[str, Any] = {}
            prompt = args.prompt
            if prompt is None:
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
            final_status = _run_request(router, request, args.json)
            return 0 if final_status == "completed" else 1
        finally:
            close = getattr(router, "close", None)
            if callable(close):
                close()
    except (OSError, ValueError, json.JSONDecodeError) as error:
        print(f"modagent: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
