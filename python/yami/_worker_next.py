"""Shared transport setup and invocation loop for the bundled Next workers."""

import asyncio
import os

from . import router_link_next_pb2 as wire
from .client_next import Peer, ProtocolError


def peer_from_env():
    target = os.environ["YAMI_ADDRESS"] if os.name == "nt" else f'unix:{os.environ["YAMI_SOCKET"]}'
    return Peer(target, os.environ["YAMI_PARTICIPANT"], os.environ["YAMI_TOKEN"])


async def _drain_peer_changes(peer):
    # Workers don't make decisions from presence. Keep consuming the bounded
    # notification queue so unrelated peers can connect and disconnect freely.
    async for _ in peer.peer_changes():
        pass


async def serve_invocations(peer, operations, handle):
    async with asyncio.TaskGroup() as tasks:
        presence = tasks.create_task(_drain_peer_changes(peer))
        try:
            ack = await peer.activate(operations).result()
            if ack.status not in (wire.CHANGE_STATUS_OK, wire.CHANGE_STATUS_NO_CHANGE):
                raise ProtocolError("worker Activate was not acknowledged")
            async for invocation in peer.invocations():
                succeeded, value = await handle(invocation)
                ack = await peer.complete(invocation, value, succeeded=succeeded).result()
                if ack.status not in (wire.CHANGE_STATUS_OK, wire.CHANGE_STATUS_NOT_FOUND):
                    raise ProtocolError("unexpected worker Complete acknowledgement")
                # NOT_FOUND includes expired invocations. Never repeat a handler.
        finally:
            presence.cancel()
