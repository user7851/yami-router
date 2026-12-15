"""Run the deterministic first-turn demo worker under yami-router."""

import argparse
import asyncio
from functools import partial
import json

from .client import Peer, encode
from .context import APPEND, LOAD
from .first_turn import DELTA, DEMO_TOOL, DONE, ERROR, MAX_TEXT, READY, REQUEST, valid_turn_id
from .tools import CATALOG, INVOKE


_HISTORY_TURNS = 4
# Leave room for the manager's single-row history envelope and session key.
_TURN_TEXT_JSON = 59 * 1024
CALL_TIMEOUT_MS = 1000
CALL_WAIT_SECONDS = 1.5


def catalog_names(variable):
    if variable.removed:
        return set()
    value = json.loads(variable.json)
    listing = value.get("tools") if isinstance(value, dict) else None
    if not isinstance(listing, list):
        return set()
    return {item["name"] for item in listing
            if isinstance(item, dict) and isinstance(item.get("name"), str)}


def response(request):
    if not isinstance(request, dict) or not valid_turn_id(request.get("turn_id")):
        return
    turn_id = request["turn_id"]
    text = request.get("text")
    if not isinstance(text, str) or len(text) > MAX_TEXT or not text.strip():
        yield ERROR, {"turn_id": turn_id, "reason": "invalid_text"}
        return
    yield DELTA, {"turn_id": turn_id, "text": "Echo: "}
    yield DELTA, {"turn_id": turn_id, "text": text}
    yield DONE, {"turn_id": turn_id}


async def publish(peer, kind, value):
    result, = await peer.publish([(kind, value)])
    if result.outcome != "accepted":
        raise RuntimeError(f"{kind} rejected: {result.reason}")


async def call_once(peer, operation, request):
    try:
        async with asyncio.timeout(CALL_WAIT_SECONDS):
            reply = await peer.call(operation, request, timeout_ms=CALL_TIMEOUT_MS)
    except TimeoutError:
        return "unknown", {}
    if reply.outcome != "succeeded":
        return reply.outcome, {}
    return decode_reply(reply.json)


def decode_reply(payload):
    value = json.loads(payload) if payload else None
    return ("succeeded", value) if isinstance(value, dict) else ("failed", {})


async def run_turn(peer, request, catalog, session_id):
    async def invoke_demo_tool(tool, arguments):
        if tool not in catalog:
            return "unavailable", {}
        return await call_once(peer, INVOKE, {"name": tool, "arguments": arguments})

    await emit_turn(request, session_id, partial(publish, peer), partial(call_once, peer), invoke_demo_tool)


async def emit_turn(request, session_id, send, call_context, invoke_demo_tool):
    messages = list(response(request))
    if not messages:
        return
    if messages[0][0] == ERROR:
        await send(*messages[0])
        return
    turn_id, text = request["turn_id"], request["text"]
    done = messages[-1][1]
    if session_id is not None:
        _, value = await call_context(LOAD, {"session_id": session_id})
        turns = value.get("turns")
        # For the deterministic stub, use only the size of its recent history window.
        done["history_used"] = min(len(turns), _HISTORY_TURNS) if isinstance(turns, list) else 0

    tool = request.get("tool")
    if tool is not None:
        outcome = "unavailable"
        if tool == DEMO_TOOL:
            outcome, value = await invoke_demo_tool(tool, {"text": text})
            if outcome == "succeeded":
                result = value.get("text")
                prefix = "Uppercase: "
                if isinstance(result, str) and len(encode([text, prefix + result])) <= _TURN_TEXT_JSON:
                    messages[0][1]["text"] = prefix
                    messages[1][1]["text"] = result
                else:
                    outcome = "failed"
        done["tool_outcome"] = outcome

    for kind, value in messages[:-1]:
        await send(kind, value)
    if session_id is not None:
        output = "".join(value["text"] for _, value in messages[:-1])
        record = {"session_id": session_id, "turn_id": turn_id, "input": text, "output": output}
        outcome, _ = await call_context(APPEND, record)
        done["history_saved"] = outcome == "succeeded"
    await send(DONE, done)


async def serve(peer, *, tools_owner=None, session_id=None):
    catalog = set()
    if tools_owner is not None:
        for variable in peer.snapshot.variables:
            if variable.name == CATALOG and variable.owner == tools_owner:
                catalog = catalog_names(variable)
    # CLI installs its subscriptions in Hello. Announce only to an already
    # connected CLI, including when the worker connects first.
    if any(p.id == "cli" and p.connected for p in peer.snapshot.participants):
        await publish(peer, READY, {})
    async for frame in peer.events():
        if frame.HasField("participant"):
            if frame.participant.id == "cli" and frame.participant.connected:
                await publish(peer, READY, {})
        elif frame.HasField("variable"):
            variable = frame.variable
            if variable.name == CATALOG and variable.owner == tools_owner:
                catalog = catalog_names(variable)
        elif frame.HasField("event"):
            event = frame.event
            if event.sender == "cli" and event.message.type == REQUEST:
                # A single consumer applies queued updates in router order between turns.
                await run_turn(peer, json.loads(event.message.json), catalog.copy(), session_id)


async def main(*, tools_owner=None, session_id=None):
    async with Peer.from_env(subscriptions=[REQUEST]) as peer:
        await serve(peer, tools_owner=tools_owner, session_id=session_id)


def model_args(description):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("--tools-owner", help="participant that provides the local demo catalog")
    parser.add_argument("--session-id", help="fixed history key; omit to disable history")
    args = parser.parse_args()
    if args.session_id is not None and (not args.session_id or len(encode(args.session_id)) > 256):
        parser.error("--session-id must be nonempty and fit in 256 JSON bytes")
    return vars(args)


if __name__ == "__main__":
    asyncio.run(main(**model_args(__doc__)))
