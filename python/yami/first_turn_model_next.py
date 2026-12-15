"""Run the deterministic first-turn demo worker over RouterLink Next."""

import asyncio
from functools import partial
import json

from . import router_link_next_pb2 as wire
from ._worker_next import peer_from_env
from .client_next import CallNotSent, ConnectionClosed, OutcomeUnknown, ProtocolError, RequestRejected
from .first_turn import READY, REQUEST
from .first_turn_model import CALL_TIMEOUT_MS, CALL_WAIT_SECONDS, decode_reply, emit_turn, model_args
from .tools_next import INVOKE, read_catalog


_CALL_OUTCOMES = {
    wire.CALL_OUTCOME_FAILED: "failed",
    wire.CALL_OUTCOME_UNAVAILABLE: "unavailable",
    wire.CALL_OUTCOME_AMBIGUOUS: "ambiguous",
    wire.CALL_OUTCOME_UNKNOWN: "unknown",
    wire.CALL_OUTCOME_RESOURCE_EXHAUSTED: "resource_exhausted",
}


def _channel(kind, value):
    namespace, key = kind.split(".")
    return {namespace: {key: value}}


def _active_cli(peer):
    cli = peer.peers.get("cli")
    if cli is not None and cli.phase == wire.PHASE_ACTIVE:
        return cli.peer.generation
    return None


async def _publish(peer, cli_generation, kind, value):
    await peer.publish(_channel(kind, {**value, "cli_generation": str(cli_generation)})).result()


async def _announce_ready(peer):
    announced = None

    async def announce_current():
        nonlocal announced
        current = _active_cli(peer)
        if current is not None and current != announced:
            await _publish(peer, current, READY, {})
            announced = current

    await announce_current()
    async for change in peer.peer_changes():
        if change.peer.participant == "cli":
            # Use the current view: this notification may have queued before Activate.
            await announce_current()


def _request(peer, delivery):
    if delivery.sender != "cli" or delivery.sender_generation != _active_cli(peer):
        return None
    try:
        document = json.loads(delivery.json)
    except (ValueError, RecursionError):
        return None
    if not isinstance(document, dict) or document.keys() != {"first_turn"}:
        return None
    channel = document["first_turn"]
    if not isinstance(channel, dict) or channel.keys() != {"request"}:
        return None
    request = channel["request"]
    if isinstance(request, dict) and request.get("model_generation") == str(peer.generation):
        return request
    return None


async def _call_once(peer, operation, request, *, target=None):
    try:
        result = await peer.call(operation, request, target=target, timeout_ms=CALL_TIMEOUT_MS).result(
            timeout=CALL_WAIT_SECONDS,
        )
    except OutcomeUnknown:
        return "unknown", {}
    except (CallNotSent, ConnectionClosed, RequestRejected):
        return "unavailable", {}
    if result.outcome == wire.CALL_OUTCOME_SUCCEEDED:
        return decode_reply(result.json)
    return _CALL_OUTCOMES[result.outcome], {}


async def serve(peer, *, tools_owner=None, session_id=None):
    """Serve one opened Connect; a replacement starts with a fresh Peer."""
    async def invoke_demo_tool(tool, arguments):
        if tools_owner is None:
            return "unavailable", {}
        try:
            async with asyncio.timeout(CALL_WAIT_SECONDS):
                listing = await read_catalog(peer, tools_owner, timeout_ms=CALL_TIMEOUT_MS)
        except TimeoutError:
            return "unavailable", {}
        if listing is not None:
            target, catalog = listing
            if any(item["name"] == tool for item in catalog["tools"]):
                return await _call_once(peer, INVOKE, {"name": tool, "arguments": arguments}, target=target)
        return "unavailable", {}

    for command in (partial(peer.subscribe, _channel(REQUEST, True)), peer.activate):
        ack = await command().result()
        if ack.status not in (wire.CHANGE_STATUS_OK, wire.CHANGE_STATUS_NO_CHANGE):
            raise ProtocolError("first-turn model setup was not acknowledged")

    async with asyncio.TaskGroup() as tasks:
        readiness = tasks.create_task(_announce_ready(peer))
        try:
            async for delivery in peer.deliveries():
                request = _request(peer, delivery)
                if request is not None:
                    send = partial(_publish, peer, delivery.sender_generation)
                    await emit_turn(request, session_id, send, partial(_call_once, peer), invoke_demo_tool)
        finally:
            readiness.cancel()


async def main(*, tools_owner=None, session_id=None):
    async with peer_from_env() as peer:
        await serve(peer, tools_owner=tools_owner, session_id=session_id)


if __name__ == "__main__":
    asyncio.run(main(**model_args(__doc__)))
