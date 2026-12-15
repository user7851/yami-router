"""Platform subprocess bootstrap and command-line argument handling."""

import argparse
import asyncio
from contextlib import asynccontextmanager
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
import threading

import grpc

from .client_next import encode


@asynccontextmanager
async def router_process(binary, journal, modules):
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


def run_cli(run, *, prog, description, load_config, extra_errors=()):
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
