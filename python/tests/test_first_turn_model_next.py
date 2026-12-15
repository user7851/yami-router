import asyncio
import json

import pytest

from yami import context_next, first_turn_model_next as model, router_link_next_pb2 as wire, tools_next
from yami.client import encode

from test_workers_next import expect_router_close, presence, router, send


def active(name, generation, *operations):
    return presence(name, generation, *operations) if operations else wire.Presence(
        peer=wire.PeerRef(participant=name, generation=generation), phase=wire.PHASE_ACTIVE,
    )


async def change(context, name, generation, phase):
    await send(context, peer_changed=wire.Presence(
        peer=wire.PeerRef(participant=name, generation=generation), phase=phase,
    ))


async def setup(requests, context):
    subscription = await anext(requests)
    assert subscription.subscription_change.add == b'{"first_turn":{"request":true}}'
    await send(context, request_id=subscription.request_id,
               change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_NO_CHANGE))
    activation = await anext(requests)
    assert activation.WhichOneof("body") == "activate" and not activation.activate.operations
    return activation.request_id


async def activated(context, request_id, generation):
    await send(context, request_id=request_id, change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_OK))
    await change(context, "model", generation, wire.PHASE_ACTIVE)


async def publication(requests, context, kind, **payload):
    request = await anext(requests)
    assert request.WhichOneof("body") == "publish"
    assert json.loads(request.publish.json) == {"first_turn": {kind: payload}}
    await send(context, request_id=request.request_id, publish_ack=wire.PublishAck(queued=1))


async def deliver(context, index, cli_generation, model_generation, *, sender="cli", **payload):
    document = {"first_turn": {"request": {
        "turn_id": f"{index:032x}", "text": "Straße", "model_generation": model_generation, **payload,
    }}}
    await send(context, delivery=wire.Delivery(sender=sender, sender_generation=cli_generation, json=encode(document)))


async def turn_messages(requests, context, index, cli_generation, *, output="Straße", prefix="Echo: ", **done):
    binding = {"turn_id": f"{index:032x}", "cli_generation": str(cli_generation)}
    await publication(requests, context, "delta", **binding, text=prefix)
    await publication(requests, context, "delta", **binding, text=output)
    await publication(requests, context, "done", **binding, **done)


@pytest.mark.parametrize("cli_first", [True, False])
def test_ready_order_and_reconnect_reject_stale_and_foreign_deliveries(cli_first):
    async def first(requests, context):
        activation = await setup(requests, context)
        if not cli_first:
            await activated(context, activation, 7)
            await change(context, "cli", 10, wire.PHASE_CONNECTED)
            await change(context, "cli", 10, wire.PHASE_ACTIVE)
        else:
            await activated(context, activation, 7)
        await publication(requests, context, "ready", cli_generation="10")
        await deliver(context, 2, 10, 7)  # Integer instead of canonical decimal string.
        await deliver(context, 3, 11, "7", sender="other", sender_generation="10")
        await deliver(context, 4, 10, "07")
        await deliver(context, 5, 10, "7", text=" ")
        await publication(requests, context, "error", turn_id=f"{5:032x}", cli_generation="10",
                          reason="invalid_text")

        await change(context, "cli", 10, wire.PHASE_DISCONNECTED)
        await change(context, "cli", 12, wire.PHASE_CONNECTED)
        await change(context, "cli", 12, wire.PHASE_ACTIVE)
        await publication(requests, context, "ready", cli_generation="12")
        await deliver(context, 6, 12, "7")
        await turn_messages(requests, context, 6, 12)

    async def replacement(requests, context):
        activation = await setup(requests, context)
        # Queue a legitimate old delivery while the application is blocked on its
        # own Activate. By the time it consumes it, that CLI has disconnected.
        await deliver(context, 7, 12, "13")
        await change(context, "cli", 12, wire.PHASE_DISCONNECTED)
        await change(context, "cli", 14, wire.PHASE_CONNECTED)
        await change(context, "cli", 14, wire.PHASE_ACTIVE)
        await activated(context, activation, 13)
        await publication(requests, context, "ready", cli_generation="14")
        await deliver(context, 8, 14, "7")  # A request routed to the previous model.
        await deliver(context, 9, 14, "13")
        await turn_messages(requests, context, 9, 14)

    async def check():
        others = [active("other", 11)]
        if cli_first:
            others.append(active("cli", 10))
        async with router("model", first, generation=7, others=others) as peer, peer:
            await expect_router_close(model.serve(peer))
        async with router("model", replacement, generation=13, others=[active("cli", 12)]) as peer, peer:
            await expect_router_close(model.serve(peer))

    asyncio.run(check())


async def receive_call(requests, operation, payload, target):
    frame = await anext(requests)
    assert frame.WhichOneof("body") == "call"
    assert frame.call.operation == operation and json.loads(frame.call.json) == payload
    assert frame.call.timeout_ms == 1000
    assert frame.call.HasField("target") == (target is not None)
    if target is not None:
        assert frame.call.target == target
    return frame


async def call_result(requests, context, operation, payload, *, target=None, executor=None, reply=None,
                      outcome=wire.CALL_OUTCOME_SUCCEEDED, reason=wire.CALL_REASON_NONE):
    frame = await receive_call(requests, operation, payload, target)
    await send(context, request_id=frame.request_id, call_result=wire.CallResult(
        outcome=outcome, reason=reason, executor=executor, json=b"" if reply is None else encode(reply),
    ))


def test_full_model_uses_exact_catalog_target_and_does_not_replay_unknown():
    provider = active("tools", 3, tools_next.CATALOG, tools_next.INVOKE)
    replacement = active("tools", 8, tools_next.CATALOG, tools_next.INVOKE)
    history = active("context", 4, context_next.LOAD, context_next.APPEND)
    catalog = {"tools": [{"name": "uppercase", "inputSchema": {}}]}
    arguments = {"name": "uppercase", "arguments": {"text": "Straße"}}

    async def script(requests, context):
        tools = provider.peer
        await activated(context, await setup(requests, context), 1)
        await publication(requests, context, "ready", cli_generation="2")
        for index in range(1, 7):
            await deliver(context, index, 2, "1", **({"tool": "uppercase"} if index != 4 else {}))
            await call_result(requests, context, context_next.LOAD, {"session_id": "demo"},
                              executor=history.peer, reply={"turns": [{}] * 6})
            if index != 4:
                if index == 3:
                    lookup = await receive_call(requests, tools_next.CATALOG, {}, tools)
                    await change(context, "tools", 3, wire.PHASE_DISCONNECTED)
                    await change(context, "tools", 8, wire.PHASE_CONNECTED)
                    await send(context, peer_changed=replacement)
                    await send(context, request_id=lookup.request_id, call_result=wire.CallResult(
                        outcome=wire.CALL_OUTCOME_UNKNOWN, reason=wire.CALL_REASON_TARGET_DISCONNECTED,
                        executor=tools,
                    ))
                    tools = replacement.peer
                else:
                    reply = {"tools": []} if index == 5 else catalog
                    await call_result(requests, context, tools_next.CATALOG, {}, target=tools, executor=tools,
                                      reply=reply)
            late = None
            if index == 1:
                await call_result(requests, context, tools_next.INVOKE, arguments, target=tools, executor=tools,
                                  outcome=wire.CALL_OUTCOME_UNKNOWN, reason=wire.CALL_REASON_DEADLINE)
            elif index == 2:
                await call_result(requests, context, tools_next.INVOKE, arguments, target=tools, executor=tools,
                                  reply={"text": "STRASSE"})
            elif index == 6:
                late = await receive_call(requests, tools_next.INVOKE, arguments, tools)

            binding = {"turn_id": f"{index:032x}", "cli_generation": "2"}
            prefix, text = ("Uppercase: ", "STRASSE") if index == 2 else ("Echo: ", "Straße")
            await publication(requests, context, "delta", **binding, text=prefix)
            if late is not None:
                await send(context, request_id=late.request_id, call_result=wire.CallResult(
                    outcome=wire.CALL_OUTCOME_SUCCEEDED, executor=tools, json=b'{"text":"STRASSE"}',
                ))
            await publication(requests, context, "delta", **binding, text=text)
            saved = index != 1
            await call_result(requests, context, context_next.APPEND, {
                "session_id": "demo", "turn_id": binding["turn_id"], "input": "Straße", "output": prefix + text,
            }, executor=history.peer, reply={"inserted": True} if saved else None,
                outcome=wire.CALL_OUTCOME_SUCCEEDED if saved else wire.CALL_OUTCOME_UNKNOWN,
                reason=wire.CALL_REASON_NONE if saved else wire.CALL_REASON_DEADLINE)
            outcomes = {1: "unknown", 2: "succeeded", 3: "unavailable", 5: "unavailable", 6: "unknown"}
            tool = {"tool_outcome": outcomes[index]} if index in outcomes else {}
            await publication(requests, context, "done", **binding, history_used=4, history_saved=saved, **tool)

    async def check():
        async with router("model", script, others=[active("cli", 2), history, provider,
                         active("other", 5, tools_next.CATALOG, tools_next.INVOKE)]) as peer, peer:
            await expect_router_close(model.serve(peer, tools_owner="tools", session_id="demo"))

    asyncio.run(check())
