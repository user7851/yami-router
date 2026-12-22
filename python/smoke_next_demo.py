"""Demo process and profile checks for the Next first-turn smoke."""

import asyncio
from contextlib import asynccontextmanager
import json
import os
from pathlib import Path
import signal
import sys
import tempfile


EXAMPLES = Path(__file__).resolve().parent / "examples"


def read_journal(path):
    # The journal may receive another entry while the reader is open.
    return [json.loads(line) for line in path.read_bytes().split(b"\n")[:-1]]


@asynccontextmanager
async def launch_demo(command, config, *, demo=None):
    with tempfile.TemporaryDirectory(prefix="yami-app-smoke-") as directory:
        work = Path(directory)
        (work / "config.json").write_text(json.dumps(config), encoding="utf-8")
        process = await asyncio.create_subprocess_exec(
            *command, cwd=work,
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
        )
        app = (demo or Demo)(process, work)
        completed = False
        try:
            await app.until(app.is_ready)
            yield app
            completed = True
        finally:
            process.stdin.close()
            try:
                await asyncio.wait_for(process.communicate(), timeout=10)
            except TimeoutError:
                if process.returncode is None:
                    process.kill()
                await process.wait()
                raise
            if completed:
                if process.returncode != 0:
                    raise RuntimeError(f"demo exited with code {process.returncode}")
                assert read_journal(app.journal)[-1]["action"] == "router.stop"


class Demo:
    def __init__(self, process, work):
        self.process = process
        self.work = work
        self.journal = work / "journal.jsonl"
        self.participants = {}
        self.catalog = None

    def is_ready(self, row):
        return row.get("type") == "first_turn.ready"

    def is_active(self, row, participant):
        return row.get("participant") == participant and row["connected"]

    async def until(self, condition):
        async with asyncio.timeout(10):
            while (line := await self.process.stdout.readline()):
                row = json.loads(line)
                if "error" in row or row.get("type") == "first_turn.error":
                    raise RuntimeError(f"turn failed: {row}")
                if "participant" in row:
                    self.participants[row["participant"]] = self.is_active(row, row["participant"])
                if row.get("variable") == "chat.tools" and row["owner"] == "tools":
                    self.catalog = row["value"]
                if condition(row):
                    return row
        raise RuntimeError("demo exited before the expected event")

    async def turn(self, text, expected, *, ending="\n", **metadata):
        self.process.stdin.write((text + ending).encode("utf-8"))
        await self.process.stdin.drain()
        if not ending:
            self.process.stdin.close()
        fragments = []

        def received(row):
            if row.get("type") == "first_turn.delta":
                fragments.append(row["value"])
            return row.get("type") == "first_turn.done"

        done = (await self.until(received))["value"]
        self.check_turn(fragments, done, metadata)
        assert "".join(part["text"] for part in fragments) == expected, fragments

    def check_turn(self, fragments, done, metadata):
        assert all(part["turn_id"] == done["turn_id"] for part in fragments), fragments
        assert done == {"turn_id": done["turn_id"], **metadata}, done

    def pid(self, module):
        return next(row["details"]["pid"] for row in reversed(read_journal(self.journal))
                    if row["action"] == "module.start" and row["details"]["id"] == module)


async def check_profiles(router, *, start):
    async with start(router, "minimal") as app:
        await app.turn("hello-minimal", "Echo: hello-minimal", ending="\r\n")
        await app.turn("eof-minimal", "Echo: eof-minimal", ending="")
    print("minimal profile, CRLF and unterminated line at EOF: OK", flush=True)

    async with start(router, "full") as app:
        if not (app.participants.get("context") and app.catalog and app.catalog["tools"]):
            await app.until(lambda _: app.participants.get("context") and app.catalog and app.catalog["tools"])
        await app.turn("/uppercase private-smoke-input", "Uppercase: PRIVATE-SMOKE-INPUT",
                       tool_outcome="succeeded", history_used=0, history_saved=True)

        if sys.platform == "linux":
            # Terminate the actual manager and wait for its supervised replacement.
            os.kill(app.pid("context"), signal.SIGKILL)
            await app.until(lambda row: row.get("participant") == "context" and not row["connected"])
            await app.until(lambda row: app.is_active(row, "context"))
        flag = app.work / "disable-uppercase"
        flag.touch()
        await app.until(lambda _: app.catalog == {"tools": []})
        await app.turn("/uppercase disabled", "Echo: disabled",
                       tool_outcome="unavailable", history_used=1, history_saved=True)

        flag.unlink()
        await app.until(lambda _: app.catalog and app.catalog["tools"])
        await app.turn("/uppercase restored", "Uppercase: RESTORED",
                       tool_outcome="succeeded", history_used=2, history_saved=True)
        assert b"private-smoke-input" not in app.journal.read_bytes().lower()
    print("full profile, history and catalog change: OK", flush=True)
    if sys.platform == "linux":
        print("manager restart: OK", flush=True)
