import asyncio
from contextlib import asynccontextmanager, redirect_stdout
import io
import json
import subprocess
import sys
from textwrap import dedent
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from yami import cli, router_link_pb2 as wire
from yami.client import encode
from yami.first_turn import DELTA, DONE, ERROR, READY, REQUEST, RESPONSES
from yami.first_turn_model import response, serve


def event(sender, kind, value, generation=1):
    return wire.ServerFrame(event=wire.Event(
        sender=sender, generation=generation,
        message=wire.Publication(type=kind, json=encode(value)),
    ))


class LocalPeer:
    def __init__(self, name, snapshot):
        self.name = name
        self.snapshot = snapshot
        self.incoming = asyncio.Queue()

    async def events(self):
        while (frame := await self.incoming.get()) is not None:
            yield frame

    async def publish(self, messages):
        for kind, value in messages:
            self.other.incoming.put_nowait(event(self.name, kind, value))
        return [wire.ItemOutcome(outcome="accepted", queued=1) for _ in messages]


class FirstTurnTests(unittest.IsolatedAsyncioTestCase):
    async def test_monitor_does_not_read_stdin(self):
        client = LocalPeer("cli", wire.Snapshot())

        @asynccontextmanager
        async def launch(router, journal, modules, *, subscriptions):
            self.assertEqual(subscriptions, ["example.*"])
            client.incoming.put_nowait(None)
            yield client

        loop = asyncio.get_running_loop()
        with (
            patch.object(cli, "launch", launch),
            patch.object(cli, "stdin_lines") as lines,
            patch.object(loop, "add_signal_handler"),
            patch.object(loop, "remove_signal_handler"),
            self.assertRaisesRegex(RuntimeError, "router disconnected"),
        ):
            async with asyncio.timeout(2):
                await cli._run(SimpleNamespace(router=None, journal=None), {"subscriptions": ["example.*"]})
        lines.assert_not_called()

    async def test_two_turns_in_each_connection_order(self):
        for cli_first in (True, False):
            with self.subTest(cli_first=cli_first):
                await self.exchange(cli_first)

    async def exchange(self, cli_first):
        owner = wire.Participant(id="cli", connected=True, generation=1)
        model = wire.Participant(id="model", connected=True, generation=1)
        client = LocalPeer("cli", wire.Snapshot(participants=[owner, model]))
        worker = LocalPeer("model", wire.Snapshot(participants=[owner] if cli_first else []))
        client.other, worker.other = worker, client

        @asynccontextmanager
        async def launch(router, journal, modules, *, subscriptions):
            self.assertEqual(tuple(subscriptions), RESPONSES)
            task = asyncio.create_task(serve(worker))
            if not cli_first:
                worker.incoming.put_nowait(wire.ServerFrame(participant=owner))
            try:
                yield client
            finally:
                worker.incoming.put_nowait(None)
                await task

        async def lines():
            yield "первая"
            yield "\t"
            yield "second"

        output = io.StringIO()
        loop = asyncio.get_running_loop()
        with (
            patch.object(cli, "launch", launch),
            patch.object(cli, "stdin_lines", lines),
            patch.object(loop, "add_signal_handler"),
            patch.object(loop, "remove_signal_handler"),
            redirect_stdout(output),
        ):
            async with asyncio.timeout(2):
                await cli._run(SimpleNamespace(router=None, journal=None),
                               {"first_turn": "model", "modules": {"model": {}}})

        statuses, messages = [], []
        for line in output.getvalue().splitlines():
            row = json.loads(line)
            (statuses if "participant" in row else messages).append(row)
        self.assertEqual({row["participant"] for row in statuses}, {"cli", "model"})
        self.assertEqual([row["type"] for row in messages], [READY, DELTA, DELTA, DONE, DELTA, DELTA, DONE])
        self.assertTrue(all(row["sender"] == "model" for row in messages))
        first, second = messages[1:4], messages[4:7]
        ids = set()
        for turn, text in ((first, "первая"), (second, "second")):
            self.assertEqual("".join(row["value"]["text"] for row in turn[:2]), "Echo: " + text)
            turn_id = turn[-1]["value"]["turn_id"]
            self.assertTrue(all(row["value"]["turn_id"] == turn_id for row in turn))
            ids.add(turn_id)
        self.assertEqual(len(ids), 2)

    def test_invalid_request_has_terminal_error_only_when_correlatable(self):
        turn_id = "a" * 32
        self.assertEqual(list(response({"turn_id": "invalid", "text": "ok"})), [])
        self.assertEqual(list(response({"turn_id": turn_id, "text": " "})), [
            (ERROR, {"turn_id": turn_id, "reason": "invalid_text"}),
        ])

    async def test_connected_is_not_ready_and_disconnect_ends_pending_turn(self):
        demo = cli.FirstTurn("model")
        demo.participant(wire.Participant(id="model", connected=True, generation=1))
        self.assertFalse(demo.ready.is_set())
        self.assertFalse(demo.event(event("other", READY, {}).event, {}))
        self.assertTrue(demo.event(event("model", READY, {}).event, {}))
        completed = asyncio.get_running_loop().create_future()
        demo.pending = "active", completed
        wrong_turn = {"turn_id": "old"}
        self.assertFalse(demo.event(event("model", DONE, wrong_turn).event, wrong_turn))
        demo.participant(wire.Participant(id="model", connected=False, generation=1))
        self.assertEqual(completed.result(), "model_disconnected")
        self.assertFalse(demo.ready.is_set())


@unittest.skipUnless(sys.platform == "win32", "Windows stdin reader")
def test_stdin_cancellation_exits_with_pipe_open():
    script = dedent("""\
        import asyncio
        from contextlib import aclosing
        from yami.first_turn_cli import stdin_lines

        async def check():
            async with aclosing(stdin_lines()) as lines:
                async with asyncio.timeout(5):
                    assert await anext(lines) == "первая"
                try:
                    async with asyncio.timeout(0.25):
                        await anext(lines)
                except TimeoutError:
                    return
                raise AssertionError("expected to be waiting for input")

        asyncio.run(check())
        """)
    with subprocess.Popen([sys.executable, "-X", "utf8", "-c", script], stdin=subprocess.PIPE) as child:
        try:
            child.stdin.write("первая\r\npartial".encode("utf-8"))
            child.stdin.flush()
            # Keep stdin open while waiting for interpreter shutdown.
            assert child.wait(timeout=10) == 0
        finally:
            if child.poll() is None:
                child.kill()
