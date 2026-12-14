import asyncio
from contextlib import closing, redirect_stdout
import io
import json
import sqlite3
from unittest.mock import AsyncMock

import pytest

from yami import cli, context, router_link_pb2 as wire, tools
from yami.client import encode
from yami.first_turn import DELTA, DONE, REQUEST
from yami.first_turn_model import serve


def catalog(*names, owner="tools", removed=False):
    return wire.Variable(name=tools.CATALOG, owner=owner, removed=removed,
                         json=encode({"tools": [{"name": name} for name in names]}))


def request(index, *, tool=True):
    value = {"turn_id": f"{index:032x}", "text": "Straße"}
    if tool:
        value["tool"] = "uppercase"
    return wire.ServerFrame(event=wire.Event(sender="cli", message=wire.Publication(
        type=REQUEST, json=encode(value),
    )))


class ModelPeer:
    def __init__(self, *variables):
        self.snapshot = wire.Snapshot(variables=variables)
        self.frames = asyncio.Queue()
        self.messages = []

    async def events(self):
        while (frame := await self.frames.get()) is not None:
            yield frame

    async def publish(self, messages):
        self.messages.extend(messages)
        return [wire.ItemOutcome(outcome="accepted") for _ in messages]

    @property
    def done(self):
        return [value for kind, value in self.messages if kind == DONE]


def test_catalog_change_during_load_only_affects_next_turn():
    async def check():
        peer = ModelPeer(catalog("uppercase"))
        peer.frames.put_nowait(request(1))
        operations = []

        async def call(operation, value, *, timeout_ms):
            operations.append(operation)
            if operation == context.LOAD and len(operations) == 1:
                peer.frames.put_nowait(wire.ServerFrame(variable=catalog(removed=True)))
                peer.frames.put_nowait(wire.ServerFrame(variable=catalog("uppercase", owner="other")))
                peer.frames.put_nowait(request(2))
                peer.frames.put_nowait(None)
            if operation == tools.INVOKE:
                return wire.Reply(outcome="succeeded", json=b'{"text":"STRASSE"}')
            return wire.Reply(outcome="unavailable")

        peer.call = call
        async with asyncio.timeout(2):
            await serve(peer, tools_owner="tools", session_id="demo")
        assert operations == [context.LOAD, tools.INVOKE, context.APPEND, context.LOAD, context.APPEND]
        assert [value["tool_outcome"] for value in peer.done] == ["succeeded", "unavailable"]
        assert [value["text"] for kind, value in peer.messages if kind == DELTA] == [
            "Uppercase: ", "STRASSE", "Echo: ", "Straße",
        ]
        assert all(value["history_used"] == 0 and not value["history_saved"] for value in peer.done)

    asyncio.run(check())


def test_full_turn_uses_bounded_history_after_manager_reopen(tmp_path):
    pytest.importorskip("mcp.shared.memory", exc_type=ImportError)
    database = tmp_path / "history.sqlite3"

    async def turn(index, history, session, *, tool):
        peer = ModelPeer(catalog("uppercase"))
        peer.frames.put_nowait(request(index, tool=tool))
        peer.frames.put_nowait(None)
        calls = []

        async def call(operation, value, *, timeout_ms):
            calls.append((operation, value))
            assert 0 < timeout_ms < 5000
            if operation == tools.INVOKE:
                succeeded, reply = await tools.invoke_tool(session, encode(value), timeout_ms)
            else:
                assert value["session_id"] == "fixed-demo"
                succeeded, reply = history.handle(operation, encode(value))
            return wire.Reply(outcome="succeeded" if succeeded else "failed", json=encode(reply))

        peer.call = call
        await serve(peer, tools_owner="tools", session_id="fixed-demo")
        assert [operation for operation, _ in calls] == [
            context.LOAD, *([tools.INVOKE] if tool else []), context.APPEND,
        ]
        return peer.done[0], calls[-1][1]

    async def check():
        async with tools.demo_session() as session:
            with closing(sqlite3.connect(database)) as connection:
                history = context.History(connection)
                done, record = await turn(1, history, session, tool=True)
                assert done == {"turn_id": "0" * 31 + "1", "tool_outcome": "succeeded",
                                "history_used": 0, "history_saved": True}
                assert record["output"] == "Uppercase: STRASSE"

            with closing(sqlite3.connect(database)) as connection:
                history = context.History(connection)
                reopened = history.load("fixed-demo")["turns"]
                assert reopened == [{key: record[key] for key in ("turn_id", "input", "output")}]
                for index in range(2, 8):
                    done, _ = await turn(index, history, session, tool=False)
                    assert done["history_used"] == min(index - 1, 4)
                    assert done["history_saved"] is True

    asyncio.run(check())


def test_explicit_tool_request_surfaces_unknown_without_retry():
    async def check():
        worker = ModelPeer(catalog("uppercase"))
        worker.call = AsyncMock(return_value=wire.Reply(outcome="unknown", reason="target_disconnected"))
        demo = cli.FirstTurn("model")
        demo.ready.set()
        demo.generation = 1

        class CliPeer(ModelPeer):
            async def publish(self, messages):
                (kind, value), = messages
                assert kind == REQUEST and value["tool"] == "uppercase" and value["text"] == "Straße"
                worker.frames.put_nowait(wire.ServerFrame(event=wire.Event(sender="cli", message=wire.Publication(
                    type=kind, json=encode(value),
                ))))
                return [wire.ItemOutcome(outcome="accepted", queued=1)]

        client = CliPeer()

        async def forward(messages):
            for kind, value in messages:
                client.frames.put_nowait(wire.ServerFrame(event=wire.Event(
                    sender="model", generation=1, message=wire.Publication(type=kind, json=encode(value)),
                )))
            return await ModelPeer.publish(worker, messages)

        async def lines():
            yield "/uppercase Straße"

        worker.publish = forward
        output = io.StringIO()
        with redirect_stdout(output):
            async with asyncio.timeout(2), asyncio.TaskGroup() as tasks:
                tasks.create_task(serve(worker, tools_owner="tools"))
                tasks.create_task(cli._display(client, demo))
                await demo.run(client, lines())
                worker.frames.put_nowait(None)
                client.frames.put_nowait(None)

        worker.call.assert_awaited_once_with(
            tools.INVOKE, {"name": "uppercase", "arguments": {"text": "Straße"}}, timeout_ms=1000,
        )
        rows = [json.loads(line) for line in output.getvalue().splitlines()]
        assert [row["type"] for row in rows] == [DELTA, DELTA, DONE]
        assert "".join(row["value"]["text"] for row in rows[:-1]) == "Echo: Straße"
        assert rows[-1]["value"]["tool_outcome"] == "unknown"

    asyncio.run(check())
