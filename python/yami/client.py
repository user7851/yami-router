"""Symmetric client for one RouterLink connection; no implicit retries."""

import asyncio
from contextlib import suppress
import json
import os
from uuid import uuid4

import grpc

from . import router_link_pb2 as wire

_MAX_FRAME = 1024 * 1024
_METHOD = "/yami.router.v1.RouterLink/Connect"


class ConnectionClosed(ConnectionError):
    """The connection ended; outstanding calls may have executed."""


class RequestRejected(Exception):
    """The router rejected one request without closing the connection."""

    def __init__(self, reason):
        super().__init__(reason)
        self.reason = reason


def encode(value):
    return json.dumps(value, allow_nan=False, separators=(",", ":")).encode("utf-8")


class Peer:
    def __init__(self, socket, participant, token, *, operations=(), subscriptions=()):
        self._socket = socket
        self._hello = wire.Hello(participant=participant, token=token,
                                 operations=operations, subscriptions=subscriptions)
        self._channel = None
        self._stream = None
        self._reader = None
        self._writer = None
        self._write_lock = asyncio.Lock()
        self._pending = {}
        self._events = asyncio.Queue(maxsize=64)
        self.closed = asyncio.Event()
        self._failure = None
        self.snapshot = None

    @classmethod
    def from_env(cls, **options):
        endpoint = os.environ["YAMI_ADDRESS"] if os.name == "nt" else os.environ["YAMI_SOCKET"]
        return cls(endpoint, os.environ["YAMI_PARTICIPANT"],
                   os.environ["YAMI_TOKEN"], **options)

    async def __aenter__(self):
        if self._channel is not None:
            raise RuntimeError("Peer instances are single-use")
        target = self._socket if os.name == "nt" else f"unix:{self._socket}"
        self._channel = grpc.aio.insecure_channel(target, options=[
            # The Unix path selects the socket; its percent-encoded form is not
            # accepted as an HTTP/2 authority by the router's transport.
            ("grpc.default_authority", "localhost"),
            ("grpc.max_send_message_length", _MAX_FRAME),
            ("grpc.max_receive_message_length", _MAX_FRAME),
            ("grpc.enable_retries", 0),
        ])
        connect = self._channel.stream_stream(
            _METHOD, request_serializer=wire.ClientFrame.SerializeToString,
            response_deserializer=wire.ServerFrame.FromString,
        )
        try:
            self._stream = connect()
            async with asyncio.timeout(5):
                await self._stream.write(wire.ClientFrame(hello=self._hello))
                first = await self._stream.read()
                if first is grpc.aio.EOF or not first.HasField("snapshot"):
                    raise ConnectionClosed("router did not provide an initial snapshot")
                self.snapshot = first.snapshot
            self._reader = asyncio.create_task(self._read())
        except BaseException:
            await self._channel.close()
            raise
        return self

    async def __aexit__(self, *_):
        self._disconnect()
        self._stream.cancel()
        self._reader.cancel()
        with suppress(asyncio.CancelledError):
            await self._reader
        if self._writer is not None:
            await asyncio.gather(self._writer, return_exceptions=True)
        await self._channel.close()

    def _disconnect(self):
        self.closed.set()
        for future in self._pending.values():
            if not future.done():
                future.set_exception(ConnectionClosed("router connection closed"))

    async def _read(self):
        try:
            while (frame := await self._stream.read()) is not grpc.aio.EOF:
                kind = frame.WhichOneof("body")
                if kind in ("ack", "reply", "protocol_error"):
                    if kind == "protocol_error" and not frame.id:
                        raise ConnectionClosed(frame.protocol_error.reason)
                    future = self._pending.get(frame.id)
                    if future is not None and not future.done():
                        if kind == "protocol_error":
                            future.set_exception(RequestRejected(frame.protocol_error.reason))
                        else:
                            future.set_result(frame)
                else:
                    self._events.put_nowait(frame)
        except (grpc.RpcError, asyncio.QueueFull, ConnectionClosed) as error:
            self._failure = error
            self._stream.cancel()
        finally:
            self._disconnect()

    async def events(self):
        """Yield incoming events, variable/status changes and invocations (one consumer)."""
        while not self.closed.is_set() or not self._events.empty():
            get = asyncio.create_task(self._events.get())
            close = asyncio.create_task(self.closed.wait())
            try:
                await asyncio.wait((get, close), return_when=asyncio.FIRST_COMPLETED)
                frame = get.result() if get.done() else None
            finally:
                for task in (get, close):
                    task.cancel()
                await asyncio.gather(get, close, return_exceptions=True)
            if frame is not None:
                yield frame
        if self._failure is not None:
            raise ConnectionClosed("router event stream ended") from self._failure

    async def _write(self, frame):
        await self._write_lock.acquire()
        if self._reader is None or self.closed.is_set():
            self._write_lock.release()
            raise ConnectionClosed("router connection is not open")
        # Cancelling grpc.aio.write cancels Connect. Keep the in-flight write
        # and its lock owned by the connection when a caller stops waiting.
        self._writer = writer = asyncio.create_task(self._send(frame))
        writer.add_done_callback(self._finish_write)
        await asyncio.shield(writer)

    async def _send(self, frame):
        try:
            await self._stream.write(frame)
        except (grpc.RpcError, asyncio.InvalidStateError, asyncio.CancelledError) as error:
            raise ConnectionClosed("could not write to router connection") from error

    def _finish_write(self, writer):
        self._writer = None
        self._write_lock.release()
        # The caller may have left before the write raised.
        if not writer.cancelled():
            writer.exception()

    async def _request(self, *, timeout=5, **body):
        if len(self._pending) >= 1024:
            raise RuntimeError("too many pending requests")
        request_id = uuid4().hex
        future = asyncio.get_running_loop().create_future()
        self._pending[request_id] = future
        try:
            async with asyncio.timeout(timeout):
                await self._write(wire.ClientFrame(id=request_id, **body))
                return await future
        finally:
            self._pending.pop(request_id)
            if future.done() and not future.cancelled():
                future.exception()
            else:
                future.cancel()

    async def publish(self, messages):
        """Return ordered item outcomes; an invalid batch size raises RequestRejected."""
        publications = [wire.Publication(type=kind, json=encode(value)) for kind, value in messages]
        return (await self._request(publish=wire.Publish(messages=publications))).ack.outcomes

    async def subscribe(self, pattern):
        return (await self._request(subscribe=wire.Subscription(filter=pattern))).ack.outcomes[0]

    async def unsubscribe(self, pattern):
        return (await self._request(unsubscribe=wire.Subscription(filter=pattern))).ack.outcomes[0]

    async def set_variable(self, name, value=None, *, instance_lifetime=False, remove=False):
        update = wire.SetVariable(name=name, json=b"" if remove else encode(value),
                                  instance_lifetime=instance_lifetime, remove=remove)
        return (await self._request(set_variable=update)).ack.outcomes[0]

    async def call(self, operation, value, *, timeout_ms=5000):
        if not 1 <= timeout_ms <= 300_000:
            raise ValueError("timeout_ms must be between 1 and 300000")
        call = wire.Call(operation=operation, json=encode(value), timeout_ms=timeout_ms)
        return (await self._request(timeout=timeout_ms / 1000 + 5, call=call)).reply

    async def reply(self, invocation_id, value=None, *, succeeded=True):
        await self._write(wire.ClientFrame(id=invocation_id, reply=wire.Reply(
            outcome="succeeded" if succeeded else "failed", json=encode(value),
        )))
