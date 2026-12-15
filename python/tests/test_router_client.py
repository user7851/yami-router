import asyncio
from contextlib import asynccontextmanager

import grpc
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
async def running_peer(stream=None):
    peer = Peer("unused", "caller", "unused")
    if stream is None:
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


def test_cancelling_call_during_write_leaves_connect_open():
    class BlockingStream(StubStream):
        def __init__(self):
            super().__init__()
            self.writing = asyncio.Event()
            self.resume = asyncio.Event()

        async def write(self, frame):
            assert not self.cancelled
            if frame.HasField("call"):
                self.writing.set()
                try:
                    await self.resume.wait()
                except asyncio.CancelledError:
                    # grpc.aio cancels the whole RPC if its write is cancelled.
                    self.cancel()
                    raise
            await super().write(frame)

    async def check():
        stream = BlockingStream()
        async with running_peer(stream) as (peer, _), asyncio.TaskGroup() as tasks:
            cancelled = tasks.create_task(peer.call("echo", 1))
            await stream.writing.wait()
            cancelled.cancel()
            try:
                with pytest.raises(asyncio.CancelledError):
                    await cancelled
                assert not stream.cancelled
                assert not peer._pending

                follow_up = tasks.create_task(peer.publish([("event", 2)]))
                await asyncio.sleep(0)
                assert stream.requests.empty()
            finally:
                stream.resume.set()

            old = await stream.requests.get()
            new = await stream.requests.get()
            assert old.HasField("call") and new.HasField("publish")
            stream.responses.put_nowait(wire.ServerFrame(
                id=old.id, reply=wire.Reply(outcome="succeeded"),
            ))
            ack = wire.Ack(outcomes=[wire.ItemOutcome(outcome="accepted", queued=1)])
            stream.responses.put_nowait(wire.ServerFrame(id=new.id, ack=ack))
            assert list(await follow_up) == list(ack.outcomes)
            assert not peer.closed.is_set()

    asyncio.run(check())


def test_connect_eof_fails_all_pending_requests():
    async def check():
        async with running_peer() as (peer, stream):
            pending = [asyncio.create_task(peer.call("echo", value)) for value in (1, 2)]
            for _ in pending:
                await stream.requests.get()
            stream.responses.put_nowait(grpc.aio.EOF)
            for call in pending:
                with pytest.raises(ConnectionClosed):
                    await call
            assert peer.closed.is_set()
            assert not peer._pending
            assert [frame async for frame in peer.events()] == []

    asyncio.run(check())
