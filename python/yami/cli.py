"""Start a local router for the lifetime of this CLI process."""

import argparse
import asyncio
from contextlib import aclosing, asynccontextmanager
import json
import os
from pathlib import Path
import secrets
import signal
import subprocess
import sys
import tempfile
import threading

import grpc

from .client import Peer, encode
from .first_turn import RESPONSES
from .first_turn_cli import FirstTurn, stdin_lines
from .tools import CATALOG


@asynccontextmanager
async def launch(binary, journal, modules, *, subscriptions=()):
    async with _router_process(binary, journal, modules) as (endpoint, token):
        async with Peer(endpoint, "cli", token, subscriptions=subscriptions) as peer:
            yield peer


@asynccontextmanager
async def _router_process(binary, journal, modules):
    if sys.platform not in {"linux", "win32"} or threading.current_thread() is not threading.main_thread():
        raise RuntimeError("start yami-router from the main thread on Linux or Windows")
    windows = sys.platform == "win32"
    journal = Path(journal).resolve()
    journal.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="yami-") as directory:
        socket = str(Path(directory) / "router.sock")
        if not windows and len(os.fsencode(socket)) >= 108:
            raise ValueError("router socket path is too long; use a shorter TMPDIR")
        token = secrets.token_hex(32)
        settings = {"journal": str(journal), "owner": "cli", "token": token, "modules": modules}
        if not windows:
            settings["socket"] = socket
        bootstrap = encode(settings) + b"\n"
        if len(bootstrap) > 256 * 1024:
            raise ValueError("router bootstrap exceeds 256 KiB")
        process = await asyncio.create_subprocess_exec(
            os.fspath(binary), *([] if windows else [str(os.getpid())]),
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
            **({"creationflags": subprocess.CREATE_NO_WINDOW} if windows
               else {"start_new_session": True}),
        )
        try:
            async with asyncio.timeout(5):
                process.stdin.write(bootstrap)
                await process.stdin.drain()
                if not windows:
                    process.stdin.close()
                line = await process.stdout.readline()
                if windows and line.startswith(b"ready 127.0.0.1:"):
                    address = line.strip().decode("ascii").removeprefix("ready ")
                    port = address.removeprefix("127.0.0.1:")
                    if not port.isdecimal() or not 1 <= int(port) <= 65535:
                        raise RuntimeError("router returned an invalid loopback address")
                    socket = address
                elif windows or line != b"ready\n":
                    raise RuntimeError("router exited before startup completed")
            yield socket, token
        finally:
            if process.stdin is not None:
                process.stdin.close()
            if not windows and process.returncode is None:
                try:
                    process.terminate()
                except ProcessLookupError:
                    pass
            try:
                await asyncio.wait_for(process.wait(), timeout=3)
            except TimeoutError:
                try:
                    process.kill()
                except ProcessLookupError:
                    pass
                await process.wait()


async def _run(options, config):
    if not isinstance(config, dict) or config.keys() - {"modules", "variables", "subscriptions", "first_turn"}:
        raise ValueError("config accepts modules, variables, subscriptions and first_turn")
    modules = config.get("modules", {})
    variables = config.get("variables", {})
    subscriptions = config.get("subscriptions", [])
    if not isinstance(modules, dict) or not isinstance(variables, dict) or not isinstance(subscriptions, list):
        raise ValueError("modules and variables must be objects; subscriptions must be a list")
    demo = None
    if "first_turn" in config:
        model = config["first_turn"]
        if not isinstance(model, str) or model not in modules:
            raise ValueError("first_turn must name a configured model module")
        demo = FirstTurn(model)
        if "*" not in subscriptions and "first_turn.*" not in subscriptions:
            subscriptions = [*subscriptions, *(kind for kind in RESPONSES if kind not in subscriptions)]
    stopped = asyncio.Event()
    loop = asyncio.get_running_loop()
    signals = (signal.SIGINT, signal.SIGTERM) if sys.platform == "linux" else ()
    for sig in signals:
        loop.add_signal_handler(sig, stopped.set)
    try:
        async with launch(options.router, options.journal, modules, subscriptions=subscriptions) as peer:
            for name, value in variables.items():
                result = await peer.set_variable(name, value, instance_lifetime=True)
                if result.outcome != "accepted":
                    raise RuntimeError(f"initial variable rejected: {result.reason}")
            for participant in peer.snapshot.participants:
                _show_participant(participant)
            if demo is not None:
                for variable in peer.snapshot.variables:
                    _show_catalog(variable)
            stop = asyncio.create_task(stopped.wait())
            display = asyncio.create_task(_display(peer, demo))
            tasks = [stop, display]
            if demo is not None:
                tasks.append(asyncio.create_task(_read_turns(peer, demo)))
            try:
                await asyncio.wait(tasks, return_when=asyncio.FIRST_COMPLETED)
                if display.done():
                    await display
                    if not stopped.is_set():
                        raise RuntimeError("router disconnected")
                if demo is not None and tasks[-1].done():
                    await tasks[-1]
            finally:
                for task in tasks:
                    task.cancel()
                await asyncio.gather(*tasks, return_exceptions=True)
    finally:
        for sig in signals:
            loop.remove_signal_handler(sig)


def _show_participant(participant):
    print(json.dumps({"participant": participant.id, "connected": participant.connected}), flush=True)


def _show_catalog(variable):
    if variable.name == CATALOG:
        print(json.dumps({"variable": CATALOG, "owner": variable.owner,
                          "value": None if variable.removed else json.loads(variable.json)}), flush=True)


async def _read_turns(peer, demo):
    async with aclosing(stdin_lines()) as lines:
        await demo.run(peer, lines)


async def _display(peer, demo=None):
    async for frame in peer.events():
        if frame.HasField("participant"):
            _show_participant(frame.participant)
            if demo is not None:
                demo.participant(frame.participant)
        elif frame.HasField("variable") and demo is not None:
            _show_catalog(frame.variable)
        elif frame.HasField("event"):
            event = frame.event
            kind = event.message.type
            value = json.loads(event.message.json)
            if demo is not None and kind in RESPONSES and not demo.event(event, value):
                continue
            print(json.dumps({"sender": event.sender, "type": kind, "value": value},
                             ensure_ascii=False), flush=True)


def _main(run, *, prog, description, extra_errors=(), load_config=json.loads):
    parser = argparse.ArgumentParser(prog=prog, description=description)
    parser.add_argument("--router", default="yami-router", help="path to standalone router executable")
    parser.add_argument("--journal", type=Path, default=Path("yami-router.jsonl"))
    parser.add_argument("--config", type=Path, help="JSON configuration for the local instance")
    options = parser.parse_args()
    if sys.platform not in {"linux", "win32"}:
        parser.exit(1, f"{prog}: Linux or Windows is required\n")
    try:
        config = load_config(options.config.read_text(encoding="utf-8")) if options.config else {}
        asyncio.run(run(options, config))
    except KeyboardInterrupt:
        pass
    except TimeoutError:
        parser.exit(1, f"{prog}: timed out waiting for the router\n")
    except (OSError, ValueError, TypeError, RuntimeError, grpc.RpcError, *extra_errors) as error:
        parser.exit(1, f"{prog}: {error}\n")


def main():
    _main(_run, prog="yami", description=__doc__)


if __name__ == "__main__":
    main()
