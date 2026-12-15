"""Shared smoke helpers for the documented post-cutover launcher contract."""

import argparse
import asyncio
from contextlib import aclosing, asynccontextmanager
import json
from pathlib import Path
import sys
import tempfile

import grpc

from yami import router_link_next_pb2 as wire
from yami.cli_next import launch
from yami.client_next import RequestRejected


@asynccontextmanager
async def owner(binary, journal, modules, *, subscriptions=()):
    try:
        async with launch(binary, journal, modules, subscriptions=subscriptions) as peer:
            yield peer
    except grpc.aio.AioRpcError as error:
        if error.code() == grpc.StatusCode.UNIMPLEMENTED:
            raise RuntimeError("Next smoke requires a production RouterLink v2 listener") from None
        raise


def next_cli_command(binary, journal, config):
    return [sys.executable, "-u", "-m", "yami.cli_next", "--router", str(binary),
            "--journal", str(journal), "--config", str(config)]


def channel(name, value=True):
    namespace, leaf = name.split(".")
    return {namespace: {leaf: value}}


async def change(operation):
    ack = await operation.result()
    assert ack.status in (wire.CHANGE_STATUS_OK, wire.CHANGE_STATUS_NO_CHANGE), ack


async def denied(operation):
    try:
        await operation.result()
    except RequestRejected as error:
        assert error.code == wire.ERROR_CODE_PERMISSION_DENIED, error.code
    else:
        raise AssertionError("expected PERMISSION_DENIED")


async def publish(peer, name, value, queued):
    ack = await peer.publish(channel(name, value)).result()
    assert (ack.queued, ack.skipped) == (queued, 0), ack


async def state(peer, name):
    result, = (await peer.state_read([channel(name)]).result())["results"]
    return result


async def write(peer, name, value):
    result = await peer.state_write([{"address": channel(name), "value": value}]).result()
    assert result == {"results": [{"status": "ok"}]}, result


async def expect_value(peer, name, value):
    assert await state(peer, name) == {"status": "ok", "value": value}


async def expect_delivery(events, source, name, value):
    delivery = await anext(events)
    assert (delivery.sender, delivery.sender_generation) == (source.participant, source.generation)
    assert json.loads(delivery.json) == channel(name, value)


async def wait_presence(peer, name, phase, *, generation=None):
    if phase != wire.PHASE_DISCONNECTED:
        current = peer.peers.get(name)
        if (current is not None and current.phase == phase
                and (generation is None or current.peer.generation == generation)):
            return current
    async with aclosing(peer.peer_changes()) as events:
        async for event in events:
            if (event.peer.participant == name and event.phase == phase
                    and (generation is None or event.peer.generation == generation)):
                return event
    raise AssertionError(f"connection ended while waiting for {name} lifecycle")


async def wait_file(path):
    while not path.exists():
        await asyncio.sleep(0.02)


def run_smoke(check, description):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("router", type=Path, help="prebuilt cutover yami-router executable")
    args = parser.parse_args()
    if sys.platform not in {"linux", "win32"}:
        parser.error("Linux or Windows is required")
    with tempfile.TemporaryDirectory(prefix="yami-next-smoke-") as directory:
        asyncio.run(check(str(args.router.resolve(strict=True)), Path(directory)))
