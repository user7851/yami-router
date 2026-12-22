import asyncio
import json

import pytest

from yami import first_turn_cli_next as cli, first_turn_model_next as model, router_link_next_pb2 as wire, tools_next
from yami.first_turn import RESPONSES

from test_first_turn_model_next import activated as model_activated, active, change, setup as setup_model
from test_workers_next import expect_router_close, presence, router, send


async def setup(requests, context):
    for kind in RESPONSES:
        request = await anext(requests)
        assert request.WhichOneof("body") == "subscription_change"
        assert json.loads(request.subscription_change.add) == {"first_turn": {kind.split(".")[1]: True}}
        await send(context, request_id=request.request_id,
                   change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_NO_CHANGE))
    activate = await anext(requests)
    assert activate.WhichOneof("body") == "activate" and not activate.activate.operations
    return activate.request_id


async def activated(context, request_id, generation):
    await send(context, request_id=request_id, change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_OK))
    await change(context, "cli", generation, wire.PHASE_ACTIVE)


async def deliver(context, kind, generation, cli_generation, *, sender="model", **value):
    await send(context, delivery=wire.Delivery(
        sender=sender, sender_generation=generation,
        json=json.dumps({"first_turn": {kind: {"cli_generation": cli_generation, **value}}}).encode(),
    ))


async def request(requests, text, generation, *, tool=None):
    frame = await anext(requests)
    assert frame.WhichOneof("body") == "publish"
    value = json.loads(frame.publish.json)["first_turn"]["request"]
    turn_id = value.pop("turn_id")
    expected = {"text": text, "model_generation": str(generation)}
    if tool is not None:
        expected["tool"] = tool
    assert value == expected
    return frame.request_id, turn_id


async def ack(context, request_id, queued=1):
    await send(context, request_id=request_id, publish_ack=wire.PublishAck(queued=queued))


async def read_lines(*values):
    for value in values:
        yield value


def rows(capsys):
    return [json.loads(line) for line in capsys.readouterr().out.splitlines()]


@pytest.mark.parametrize("model_first", [True, False])
def test_ready_order_disconnect_and_terminals_before_or_after_ack(model_first, capsys):
    async def scenario(requests, context):
        activate = await setup(requests, context)
        if model_first:
            # An old Ready is already queued when setup finishes.
            await deliver(context, "ready", 7, "3")
        await activated(context, activate, 4)
        if not model_first:
            await change(context, "model", 7, wire.PHASE_CONNECTED)
            await deliver(context, "ready", 7, "04")
            await change(context, "model", 7, wire.PHASE_ACTIVE)
        await deliver(context, "ready", 9, "4", sender="other")
        await deliver(context, "ready", 7, 4)
        await deliver(context, "ready", 7, "4")
        first_id, first = await request(requests, "Straße", 7, tool="uppercase")

        # Do not ack yet: disconnect must finish this turn independently.
        await change(context, "model", 7, wire.PHASE_DISCONNECTED)
        await change(context, "model", 8, wire.PHASE_CONNECTED)
        await change(context, "model", 8, wire.PHASE_ACTIVE)
        await deliver(context, "ready", 8, "4")
        second_id, second = await request(requests, "two", 8)
        await ack(context, first_id, queued=0)
        await deliver(context, "done", 8, "4", turn_id=first)
        await deliver(context, "done", 8, "3", turn_id=second)
        await deliver(context, "done", 9, "4", sender="other", turn_id=second)
        await deliver(context, "delta", 8, "4", turn_id=second, text="two")
        await deliver(context, "done", 8, "4", turn_id=second)
        await deliver(context, "error", 8, "4", turn_id=second, reason="duplicate")

        # The next request proves done was accepted without the ack.
        third_id, _ = await request(requests, "three", 8)
        await ack(context, second_id, queued=0)
        await ack(context, third_id, queued=0)
        await request(requests, "four", 8)
        await change(context, "model", 8, wire.PHASE_DISCONNECTED)
        await anext(requests, None)

    async def check():
        others = [active("other", 9), *([active("model", 7)] if model_first else [])]
        async with router("cli", scenario, generation=4, others=others) as peer, peer:
            await cli.run(peer, "model", lines=read_lines("", "/uppercase Straße", "two", "three", "four"))

    asyncio.run(check())
    output = rows(capsys)
    # Deliveries and peer changes have independent event streams. The CLI
    # preserves order within each stream, but the reader may dispatch a later
    # delivery before the presence watcher consumes an earlier disconnect.
    assert [row.get("type") or row["error"] for row in output].count("first_turn.ready") == 2
    assert [row.get("type") or row["error"] for row in output].count("first_turn.delta") == 1
    assert [row.get("type") or row["error"] for row in output].count("first_turn.done") == 1
    assert [row.get("type") or row["error"] for row in output].count("request_not_queued") == 1
    assert [row.get("type") or row["error"] for row in output].count("model_disconnected") == 2
    types = [row.get("type") or row["error"] for row in output]
    assert types.index("first_turn.ready") < types.index("first_turn.delta") < types.index("first_turn.done")


def test_cli_reconnect_rejects_old_ready_and_response(capsys):
    async def check():
        for generation in (3, 4):
            async def scenario(requests, context):
                await activated(context, await setup(requests, context), generation)
                await deliver(context, "ready", 7, str(generation - 1))
                await deliver(context, "ready", 7, str(generation))
                request_id, turn = await request(requests, "hello", 7)
                await ack(context, request_id)
                await deliver(context, "done", 7, str(generation - 1), turn_id=turn)
                await deliver(context, "error", 7, str(generation), turn_id=turn, reason="finished")
                await anext(requests, None)

            async with router("cli", scenario, generation=generation, others=[active("model", 7)]) as peer, peer:
                await cli.run(peer, "model", lines=read_lines("hello"))

    asyncio.run(check())
    output = rows(capsys)
    assert [(row["type"], row["value"]["cli_generation"]) for row in output] == [
        ("first_turn.ready", "3"), ("first_turn.error", "3"),
        ("first_turn.ready", "4"), ("first_turn.error", "4"),
    ]


def test_turn_timeout_ignores_late_terminal_and_does_not_republish(monkeypatch, capsys):
    monkeypatch.setattr(cli, "_TURN_SECONDS", 0.25)

    async def scenario(requests, context):
        await activated(context, await setup(requests, context), 4)
        await deliver(context, "ready", 7, "4")
        first_id, first = await request(requests, "slow", 7)
        second_id, second = await request(requests, "next", 7)
        await ack(context, first_id)
        await deliver(context, "done", 7, "4", turn_id=first)
        await ack(context, second_id)
        await deliver(context, "done", 7, "4", turn_id=second)
        await anext(requests, None)

    async def check():
        async with router("cli", scenario, generation=4, others=[active("model", 7)]) as peer, peer:
            await cli.run(peer, "model", lines=read_lines("slow", "next"))

    asyncio.run(check())
    output = rows(capsys)
    assert [row.get("type") or row["error"] for row in output] == ["first_turn.ready", "turn_timeout", "first_turn.done"]
    assert output[1]["turn_id"] != output[2]["value"]["turn_id"]


def test_cli_exchanges_turn_with_next_model(capsys):
    async def check():
        cli_to_model = asyncio.Queue()
        model_to_cli = asyncio.Queue()

        async def cli_router(requests, context):
            await activated(context, await setup(requests, context), 4)
            await change(context, "model", 7, wire.PHASE_ACTIVE)
            await send(context, delivery=await model_to_cli.get())
            frame = await anext(requests)
            assert frame.HasField("publish")
            await ack(context, frame.request_id)
            cli_to_model.put_nowait(wire.Delivery(sender="cli", sender_generation=4, json=frame.publish.json))
            for _ in range(3):
                await send(context, delivery=await model_to_cli.get())
            await anext(requests, None)

        async def model_router(requests, context):
            await model_activated(context, await setup_model(requests, context), 7)
            for index in range(4):
                frame = await anext(requests)
                assert frame.HasField("publish")
                await ack(context, frame.request_id)
                model_to_cli.put_nowait(wire.Delivery(sender="model", sender_generation=7, json=frame.publish.json))
                if index == 0:
                    await send(context, delivery=await cli_to_model.get())

        async with (
            router("cli", cli_router, generation=4, others=[presence("model", 7)]) as cli_peer,
            router("model", model_router, generation=7, others=[active("cli", 4)]) as model_peer,
            model_peer,
            asyncio.TaskGroup() as tasks,
        ):
            tasks.create_task(expect_router_close(model.serve(model_peer)))
            async with cli_peer:
                await cli.run(cli_peer, "model", lines=read_lines("первая"))

    asyncio.run(check())
    output = rows(capsys)
    assert [row["type"] for row in output] == ["first_turn.ready", "first_turn.delta", "first_turn.delta", "first_turn.done"]
    assert "".join(row["value"]["text"] for row in output[1:3]) == "Echo: первая"


def test_catalog_uses_configured_owner_and_invalidates_on_replacement(monkeypatch, capsys):
    monkeypatch.setattr(cli, "_CATALOG_INTERVAL", 0.01)
    operation = tools_next.CATALOG
    old, new = active("tools", 2, operation), active("tools", 3, operation)
    listing = {"tools": [{"name": "uppercase", "inputSchema": {}}]}

    async def lookup(requests, target):
        frame = await anext(requests)
        assert frame.call == wire.Call(operation=operation, target=target, json=b"{}", timeout_ms=1000)
        return frame.request_id

    async def result(context, request_id, executor, value):
        await send(context, request_id=request_id, call_result=wire.CallResult(
            outcome=wire.CALL_OUTCOME_SUCCEEDED, executor=executor, json=json.dumps(value).encode(),
        ))

    async def check():
        displayed = asyncio.Event()
        original = cli.show_row

        def show(row):
            original(row)
            if row.get("value") == {"tools": []}:
                displayed.set()

        monkeypatch.setattr(cli, "show_row", show)

        async def scenario(requests, context):
            await activated(context, await setup(requests, context), 1)
            await result(context, await lookup(requests, old.peer), old.peer, listing)
            stale = await lookup(requests, old.peer)
            await change(context, "tools", 2, wire.PHASE_DISCONNECTED)
            await change(context, "tools", 3, wire.PHASE_CONNECTED)
            await send(context, peer_changed=new)
            await send(context, request_id=stale, call_result=wire.CallResult(
                outcome=wire.CALL_OUTCOME_UNKNOWN, reason=wire.CALL_REASON_TARGET_DISCONNECTED, executor=old.peer,
            ))
            await result(context, await lookup(requests, new.peer), new.peer, {"tools": []})
            await anext(requests, None)

        async def lines():
            await displayed.wait()
            yield ""

        async with router("cli", scenario, others=[old, active("other", 5, operation)]) as peer, peer:
            await cli.run(peer, "model", tools_owner="tools", lines=lines())

    asyncio.run(check())
    assert rows(capsys) == [{"variable": "chat.tools", "owner": "tools", "value": value}
                           for value in (listing, None, {"tools": []})]
