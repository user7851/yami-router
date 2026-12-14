import asyncio
from contextlib import asynccontextmanager

import pytest

from yami import router_link_pb2 as wire
from yami.client import ConnectionClosed, Peer, RequestRejected


class StubStream:
    def __init__(self):
        self.requests = asyncio.Queue()
        self.responses = asyncio.Queue()
        self.cancelled = False

    async def write(self, frame):
        self.requests.put_nowait(frame)

    async def read(self):
        return await self.responses.get()

    def cancel(self):
        self.cancelled = True


@asynccontextmanager
async def running_peer():
    peer = Peer("unused", "caller", "unused")
    stream = StubStream()
    peer._stream = stream
    async with asyncio.timeout(2), asyncio.TaskGroup() as tasks:
        reader = peer._reader = tasks.create_task(peer._read())
        try:
            yield peer, stream
        finally:
            reader.cancel()


def test_correlated_protocol_error_rejects_only_its_publish():
    async def check():
        async with running_peer() as (peer, stream):
            rejected = asyncio.create_task(peer.publish([]))
            invalid = await stream.requests.get()
            accepted = asyncio.create_task(peer.publish([("event", 1)]))
            valid = await stream.requests.get()
            stream.responses.put_nowait(wire.ServerFrame(
                id=invalid.id, protocol_error=wire.ProtocolError(reason="invalid_batch_size"),
            ))
            with pytest.raises(RequestRejected, match="^invalid_batch_size$") as error:
                await rejected
            assert error.value.reason == "invalid_batch_size"
            assert not accepted.done()
            assert not peer.closed.is_set() and not stream.cancelled

            ack = wire.Ack(outcomes=[wire.ItemOutcome(outcome="accepted", queued=1)])
            stream.responses.put_nowait(wire.ServerFrame(id=valid.id, ack=ack))
            assert list(await accepted) == list(ack.outcomes)

            follow_up = asyncio.create_task(peer.publish([("event", 2)]))
            request = await stream.requests.get()
            stream.responses.put_nowait(wire.ServerFrame(id=request.id, ack=ack))
            assert list(await follow_up) == list(ack.outcomes)

    asyncio.run(check())


def test_uncorrelated_protocol_error_remains_connection_fatal():
    async def check():
        async with running_peer() as (peer, stream):
            pending = asyncio.create_task(peer.publish([("event", 1)]))
            await stream.requests.get()
            stream.responses.put_nowait(wire.ServerFrame(protocol_error=wire.ProtocolError(
                reason="invalid_or_duplicate_request_id",
            )))
            with pytest.raises(ConnectionClosed):
                await pending
            assert peer.closed.is_set() and stream.cancelled

    asyncio.run(check())
