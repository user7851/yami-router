"""Historical v1 smoke and shared process-boundary helpers for the Next smoke."""

import asyncio
from contextlib import aclosing
import ctypes
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import sys
import tempfile

from yami.cli import launch
from yami.client import Peer


async def worker():
    async with Peer.from_env(operations=["smoke.echo"], subscriptions=["*"]) as peer:
        async for frame in peer.events():
            if frame.HasField("event"):
                await peer.set_variable("smoke.shared", "worker")
                await peer.publish([("smoke.answer", json.loads(frame.event.message.json))])
            elif frame.HasField("invoke"):
                await peer.reply(frame.id, json.loads(frame.invoke.json))


async def exchange(binary, directory):
    journal = directory / "exchange.jsonl"
    modules = {
        "worker": {
            "command": [sys.executable, str(Path(__file__).resolve()), "--worker"],
            "access": {"publish": ["smoke.answer"], "subscribe": ["smoke.request"],
                       "provide": ["smoke.echo"]},
        },
        "failure": {"command": [sys.executable, "-c", "raise SystemExit(1)"], "restart_limit": 1},
    }
    async with launch(binary, journal, modules, subscriptions=["smoke.answer"]) as peer:
        async with asyncio.timeout(10):
            async with aclosing(peer.events()) as events:
                initially_present = any(p.id == "worker" and p.connected for p in peer.snapshot.participants)
                if not initially_present:
                    async for frame in events:
                        if frame.HasField("participant") and frame.participant.id == "worker" and frame.participant.connected:
                            break
                    else:
                        raise AssertionError("worker did not connect")
                update = await peer.set_variable("smoke.shared", "cli", instance_lifetime=True)
                assert update.outcome == "accepted"
                outcomes = await peer.publish([
                    ("smoke.private", "not authorized for worker"),
                    ("invalid!", None),
                    ("smoke.request", {"message": "hello"}),
                ])
                assert [(o.outcome, o.queued) for o in outcomes] == [
                    ("accepted", 0), ("rejected", 0), ("accepted", 1),
                ]
                owners = {}
                answer = None
                async for frame in events:
                    if frame.HasField("variable") and frame.variable.name == "smoke.shared":
                        owners[frame.variable.owner] = json.loads(frame.variable.json)
                    elif frame.HasField("event"):
                        answer = json.loads(frame.event.message.json)
                    if len(owners) == 2 and answer is not None:
                        break
                assert owners == {"cli": "cli", "worker": "worker"}
                assert answer == {"message": "hello"}
                reply = await peer.call("smoke.echo", [1, 2])
                assert reply.outcome == "succeeded" and json.loads(reply.json) == [1, 2]
                assert (await peer.call("smoke.missing", None)).outcome == "unavailable"
            await wait_restart_exhausted(journal)
    check_exchange_journal(journal)


async def wait_restart_exhausted(journal):
    while not any(row["action"] == "module.restart_exhausted" for row in read_journal(journal)):
        await asyncio.sleep(0.05)


def check_exchange_journal(journal):
    rows = read_journal(journal)
    assert rows[-1]["action"] == "router.stop"
    assert len([r for r in rows if r["action"] == "module.restart"]) == 1


def read_journal(path):
    text = path.read_text(encoding="utf-8")
    return [json.loads(line) for line in text.splitlines(keepends=True) if line.endswith("\n")]


def boundary_worker(ready):
    with subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"]) as child:
        pending = ready.with_suffix(".tmp")
        pending.write_text(json.dumps([os.getpid(), child.pid]), encoding="utf-8")
        pending.replace(ready)
        child.wait()


def direct_children(pid):
    return [int(child) for child in Path(f"/proc/{pid}/task/{pid}/children").read_text().split()]


def parent_pid(pid):
    stat = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return int(stat[1])


def exited(pidfd):
    poller = select.poll()
    poller.register(pidfd, select.POLLIN)
    return bool(poller.poll(0))


async def reap_boundary_children():
    # The smoke runner is a subreaper and owns only this fixture's children here.
    # Killing one level at a time also catches unreported descendants on startup failure.
    reaped = []
    async with asyncio.timeout(5):
        while True:
            try:
                ended, _ = os.waitpid(-1, os.WNOHANG)
            except ChildProcessError:
                return reaped
            if ended:
                reaped.append(ended)
                continue
            for pid in direct_children(os.getpid()):
                try:
                    os.kill(pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            await asyncio.sleep(0.05)


async def abrupt_exit(binary, directory, *, owner_command=None, owner_ready=None):
    # Adopt this fixture's orphans so we can reap them even if PID 1 in CI does not.
    pr_set_child_subreaper = 36
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.prctl(pr_set_child_subreaper, 1, 0, 0, 0):
        error = ctypes.get_errno()
        raise OSError(error, os.strerror(error))

    journal = directory / "abrupt.jsonl"
    ready = directory / "boundary-pids.json"
    config = directory / "abrupt-config.json"
    config.write_text(json.dumps({"modules": {"boundary": {
        "command": [sys.executable, str(Path(__file__).resolve()), "--boundary-worker", str(ready)],
        "restart_limit": 0,
    }}}), encoding="utf-8")
    command = (owner_command or cli_owner_command)(binary, journal, config)
    if owner_ready is None:
        owner_ready = lambda row: row == {"participant": "cli", "connected": True}
    process = await asyncio.create_subprocess_exec(
        *command,
        stdout=asyncio.subprocess.PIPE, env={**os.environ, "TMPDIR": str(directory)},
    )
    tracked = {}
    try:
        async with asyncio.timeout(10):
            await wait_owner_ready(process, owner_ready)
            router_pid, = direct_children(process.pid)
            while not ready.exists():
                await asyncio.sleep(0.05)
            module_pid, child_pid = json.loads(ready.read_text(encoding="utf-8"))
            for name, pid, parent in (
                ("router", router_pid, process.pid),
                ("module", module_pid, router_pid),
                ("module child", child_pid, module_pid),
            ):
                pidfd = os.pidfd_open(pid)
                tracked[name] = (pid, pidfd)
                assert parent_pid(pid) == parent and not exited(pidfd), (name, pid)

            print(f"Abrupt exit PIDs: cli={process.pid}, router={router_pid}, "
                  f"module={module_pid}, module child={child_pid}", flush=True)
            process.send_signal(signal.SIGKILL)
            returncode = await process.wait()
            assert returncode == -signal.SIGKILL, returncode
        try:
            async with asyncio.timeout(5):
                while not all(exited(tracked[name][1]) for name in ("router", "module")):
                    await asyncio.sleep(0.05)
        except TimeoutError as error:
            survivors = [f"{name}={pid}" for name, (pid, pidfd) in tracked.items()
                         if name != "module child" and not exited(pidfd)]
            raise AssertionError(f"Still alive after CLI SIGKILL: {', '.join(survivors)}") from error
        finally:
            observation = "exited" if exited(tracked["module child"][1]) else "survived"
            print(f"Module child {child_pid} {observation} before cleanup", flush=True)
        assert not any(row["action"] == "router.stop" for row in read_journal(journal))
    finally:
        try:
            if process.returncode is None:
                try:
                    process.kill()
                except ProcessLookupError:
                    pass
            await asyncio.wait_for(process.wait(), timeout=5)
            reaped = await reap_boundary_children()
            for name, (pid, pidfd) in tracked.items():
                assert exited(pidfd), f"Still alive after cleanup: {name}={pid}"
            print(f"Abrupt exit cleanup verified: cli={process.pid}; reaped={sorted(reaped)}", flush=True)
        finally:
            for _, pidfd in tracked.values():
                os.close(pidfd)


def cli_owner_command(binary, journal, config):
    return [sys.executable, "-m", "yami.cli", "--router", binary, "--journal", str(journal),
            "--config", str(config)]


async def wait_owner_ready(process, matches):
    while line := await process.stdout.readline():
        if matches(json.loads(line)):
            return
    raise AssertionError("CLI exited before connecting")


async def windows_owner_exit(binary, directory, *, owner_command=None, owner_ready=None):
    from ctypes import wintypes

    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.OpenProcess.argtypes = (wintypes.DWORD, wintypes.BOOL, wintypes.DWORD)
    kernel.OpenProcess.restype = wintypes.HANDLE
    kernel.WaitForSingleObject.argtypes = (wintypes.HANDLE, wintypes.DWORD)
    kernel.WaitForSingleObject.restype = wintypes.DWORD
    kernel.CloseHandle.argtypes = (wintypes.HANDLE,)
    kernel.CloseHandle.restype = wintypes.BOOL

    journal = directory / "owner-exit.jsonl"
    ready = directory / "boundary-pids.json"
    config = directory / "boundary-config.json"
    config.write_text(json.dumps({"modules": {"boundary": {
        "command": [sys.executable, str(Path(__file__).resolve()), "--boundary-worker", str(ready)],
    }}}), encoding="utf-8")
    command = (owner_command or cli_owner_command)(binary, journal, config)
    owner = await asyncio.create_subprocess_exec(*command, stdout=asyncio.subprocess.PIPE)
    tracked = {}
    try:
        async with asyncio.timeout(10):
            if owner_ready is not None:
                await wait_owner_ready(owner, owner_ready)
            while not ready.exists():
                if owner.returncode is not None:
                    raise AssertionError("owner exited before the module started")
                await asyncio.sleep(0.05)
            for pid in json.loads(ready.read_text(encoding="utf-8")):
                handle = kernel.OpenProcess(0x00100000, False, pid)  # SYNCHRONIZE
                if not handle:
                    raise ctypes.WinError(ctypes.get_last_error())
                tracked[pid] = handle
                assert kernel.WaitForSingleObject(handle, 0) == 258  # WAIT_TIMEOUT
        owner.kill()
        await asyncio.wait_for(owner.wait(), timeout=5)
        for pid, handle in tracked.items():
            assert kernel.WaitForSingleObject(handle, 5000) == 0, f"process survived: {pid}"
        assert read_journal(journal)[-1]["action"] == "router.stop"
    finally:
        if owner.returncode is None:
            owner.kill()
        await asyncio.wait_for(owner.wait(), timeout=5)
        for handle in tracked.values():
            kernel.CloseHandle(handle)


async def main(binary):
    binary = str(Path(binary).resolve())
    with tempfile.TemporaryDirectory(prefix="yami-smoke-") as directory:
        await exchange(binary, Path(directory))
        if sys.platform == "linux":
            await abrupt_exit(binary, Path(directory))
        elif sys.platform == "win32":
            await windows_owner_exit(binary, Path(directory))
    print("Yami router smoke passed")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--boundary-worker":
        boundary_worker(Path(sys.argv[2]))
    else:
        raise SystemExit("This smoke entry point is for RouterLink v1. Run smoke_router_next.py <router>.")
