"""Single-use async Peer for the base RouterLink Next protocol.

Submit commands with the synchronous Peer methods, await Operation.result(),
and use Peer.cancel(operation) for explicit wire cancellation. Cancelling a
wait (including with asyncio.timeout) never cancels the operation or Connect.
All methods run on the event loop that opened the Peer.
"""

import asyncio
from collections import deque
from decimal import Decimal
import json

import grpc
from google.protobuf.message import DecodeError

from . import router_link_next_pb2 as wire

MAX_FRAME = 8 * 1024 * 1024
_METHOD = "/yami.router.v2.RouterLink/Connect"
_MAX_ID = (1 << 64) - 1
_OPTIONS = (
    ("grpc.default_authority", "localhost"),
    ("grpc.max_send_message_length", MAX_FRAME),
    ("grpc.max_receive_message_length", MAX_FRAME),
    ("grpc.enable_retries", 0),
)


class ConnectionClosed(ConnectionError):
    """Connect ended, or a command could not be submitted locally."""


class OutcomeUnknown(Exception):
    """A mutating command may have reached the router without a usable terminal."""

    def __init__(self, request_id):
        self.request_id = request_id
        super().__init__(f"outcome unknown for request {request_id}")


class ProtocolError(ConnectionClosed):
    """The router violated the Next wire contract."""


class FrameTooLarge(ValueError):
    """The command cannot be sent in a single Next envelope."""


class RequestRejected(Exception):
    """A well-formed RequestError terminal; state edits did not commit."""

    def __init__(self, request_id, code):
        self.request_id = request_id
        self.code = code
        super().__init__(f"request {request_id}: {wire.ErrorCode.Name(code)}")


def _encode(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False,
                      separators=(",", ":")).encode("utf-8")


def _pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def _invalid_constant(_):
    raise ValueError("invalid JSON constant")


def _integer(text):
    try:
        return int(text)
    except ValueError:  # Python may limit decimal-to-int conversion by length.
        return Decimal(text)


def _decode(data):
    # A strict UTF-8 decode rules out json.loads' UTF-16/32 autodetection.
    value = json.loads(data.decode("utf-8"), object_pairs_hook=_pairs,
                       parse_constant=_invalid_constant, parse_float=Decimal,
                       parse_int=_integer)
    # Escaped lone surrogates can survive json.loads even with valid UTF-8 input.
    stack = [value]
    while stack:
        item = stack.pop()
        if isinstance(item, str):
            item.encode("utf-8")
        elif isinstance(item, dict):
            for key, child in item.items():
                key.encode("utf-8")
                stack.append(child)
        elif isinstance(item, list):
            stack.extend(item)
    return value


def _serialize(frame):
    data = frame.SerializeToString()
    if len(data) > MAX_FRAME:
        raise FrameTooLarge("Next envelope exceeds 8 MiB")
    return data


def _upload_frame(request_id, index, remaining, part_bytes):
    def frame(size):
        return wire.ClientFrame(request_id=request_id, upload_part=wire.Chunk(
            index=index, data=bytes(remaining[:size]), last=size == len(remaining),
        ))

    size = min(part_bytes, len(remaining))
    candidate = frame(size)
    excess = candidate.ByteSize() - MAX_FRAME
    if excess <= 0:
        return candidate
    # If a final part did not fit, all candidates below have last=false.
    # Removing `excess` data bytes also cannot grow a protobuf length prefix.
    low, high = size - excess, size - 1
    while low < high:
        mid = (low + high + 1) // 2
        if frame(mid).ByteSize() <= MAX_FRAME:
            low = mid
        else:
            high = mid - 1
    return frame(low)


class Operation:
    """One ticket in the connection's command order."""

    def __init__(self, peer, request_id):
        self._peer = peer
        self._request_id = request_id
        self._result = asyncio.get_running_loop().create_future()
        # A caller may stop waiting or never await this ticket at all.
        self._result.add_done_callback(lambda future: future.exception())

    @property
    def request_id(self):
        return self._request_id

    async def result(self):
        """Return a protobuf ack or the assembled JSON (fractions as Decimal)."""
        # wait() never cancels its input when the calling task is cancelled.
        if not self._result.done():
            await asyncio.wait((self._result,))
        return self._result.result()


class _Pending:
    def __init__(self, operation, response, mutating, upload, cancel_target):
        self.operation = operation
        self.response = response
        self.mutating = mutating
        self.started = False
        self.upload = memoryview(upload) if upload is not None else None
        self.offset = 0
        self.upload_index = 0
        self.parts = bytearray()
        self.result_index = 0
        self.cancel_target = cancel_target

    @property
    def future(self):
        return self.operation._result

    def lost(self, cause):
        error = (OutcomeUnknown(self.operation.request_id) if self.started and self.mutating
                 else ConnectionClosed("router connection closed"))
        error.__cause__ = cause
        self.future.set_exception(error)


class Peer:
    """Connect to an explicit gRPC target (e.g. localhost:1234 or unix:/path)."""

    def __init__(self, target, participant, token, *, part_bytes=256 * 1024,
                 handshake_timeout=5, max_pending=1024, max_deliveries=64):
        if not 1 <= part_bytes <= MAX_FRAME:
            raise ValueError("part_bytes must be between 1 and 8 MiB")
        if max_pending < 1 or max_deliveries < 1:
            raise ValueError("queue bounds must be positive")
        self._target = target
        self._hello = wire.ClientFrame(hello=wire.Hello(participant=participant, token=token))
        self._handshake_timeout = handshake_timeout
        self._part_bytes = part_bytes
        self._max_pending = max_pending
        self._max_deliveries = max_deliveries
        self._channel = None
        self._stream = None
        self._workers = ()
        self._decoders = set()
        self._next_id = 1
        self._pending = {}
        self._commands = deque()
        self._uploads = deque()
        self._writable = asyncio.Event()
        self._deliveries = deque()
        self._delivery_ready = asyncio.Event()
        self.closed = asyncio.Event()
        self._failure = None

    async def __aenter__(self):
        if self._hello is None:
            raise RuntimeError("Peer instances are single-use")
        hello, self._hello = self._hello, None
        payload = _serialize(hello)
        self._channel = grpc.aio.insecure_channel(self._target, options=_OPTIONS,
                                                  compression=grpc.Compression.NoCompression)
        try:
            self._stream = self._channel.stream_stream(_METHOD)()
            async with asyncio.timeout(self._handshake_timeout):
                await self._stream.write(payload)
                first = await self._receive()
                if first.request_id or first.WhichOneof("body") != "ready":
                    raise ProtocolError("expected Ready with request_id=0")
        except BaseException:
            self._abort()
            await self._channel.close()
            raise
        self._workers = (asyncio.create_task(self._reader()), asyncio.create_task(self._writer()))
        return self

    async def __aexit__(self, *_):
        self._abort()
        try:
            await asyncio.gather(*self._workers)
            # Valid terminals already read from the wire still get decoded.
            await asyncio.gather(*self._decoders)
        finally:
            await self._channel.close()

    def _abort(self, cause=None):
        if self.closed.is_set():
            return
        self._failure = cause
        self.closed.set()
        self._writable.set()
        self._delivery_ready.set()
        for request in self._pending.values():
            request.lost(cause)
        self._pending.clear()
        self._commands.clear()
        self._uploads.clear()
        if self._stream is not None:
            self._stream.cancel()

    def _submit(self, frame, response, *, mutating=True, write_data=None, cancel_target=None):
        if not self._workers or self.closed.is_set():
            raise ConnectionClosed("router connection is not open") from self._failure
        # Reserve a control slot so an upload can be cancelled even when
        # ordinary commands fill the queue.
        limit = self._max_pending + (cancel_target is not None)
        if len(self._pending) + len(self._decoders) >= limit:
            raise RuntimeError("too many pending Next commands")
        request_id = self._next_id
        if request_id > _MAX_ID:
            raise RuntimeError("Next request IDs exhausted")
        frame.request_id = request_id
        upload = None
        if write_data is not None and frame.ByteSize() > MAX_FRAME:
            frame.state_write.upload_bytes = len(write_data)
            upload = write_data
        payload = _serialize(frame)
        operation = Operation(self, request_id)
        self._pending[request_id] = _Pending(operation, response, mutating, upload, cancel_target)
        self._next_id += 1
        self._commands.append((request_id, payload))
        self._writable.set()
        return operation

    def publish(self, value):
        return self._submit(wire.ClientFrame(publish=wire.Publish(json=_encode(value))),
                            "publish_ack")

    def subscribe(self, address):
        change = wire.SubscriptionChange(add=_encode(address))
        return self._submit(wire.ClientFrame(subscription_change=change), "change_ack")

    def unsubscribe(self, address):
        change = wire.SubscriptionChange(remove=_encode(address))
        return self._submit(wire.ClientFrame(subscription_change=change), "change_ack")

    def replace_subscription(self, old, new):
        change = wire.SubscriptionChange(replace=wire.Replacement(old=_encode(old), new=_encode(new)))
        return self._submit(wire.ClientFrame(subscription_change=change), "change_ack")

    def state_read(self, addresses):
        body = wire.StateRead(json=_encode({"addresses": list(addresses)}))
        return self._submit(wire.ClientFrame(state_read=body), "result_part", mutating=False)

    def state_write(self, edits):
        data = _encode({"edits": list(edits)})
        return self._submit(wire.ClientFrame(state_write=wire.StateWrite(json=data)),
                            "result_part", write_data=data)

    def state_delete(self, edits):
        body = wire.StateDelete(json=_encode({"edits": list(edits)}))
        return self._submit(wire.ClientFrame(state_delete=body), "result_part")

    def cancel(self, target):
        """Submit a separate Cancel; the target gets its own terminal."""
        if not isinstance(target, Operation) or target._peer is not self:
            raise ValueError("Cancel requires an operation from this Peer")
        return self._submit(wire.ClientFrame(cancel=wire.Cancel(target_id=target.request_id)),
                            "cancel_ack", cancel_target=target)

    async def _writer(self):
        prefer_upload = False
        try:
            while not self.closed.is_set():
                if self._uploads and (prefer_upload or not self._commands):
                    request_id = self._uploads.popleft()
                    request = self._pending.get(request_id)
                    if request is None:
                        continue  # Rejected or cancelled since the previous part.
                    frame = _upload_frame(request_id, request.upload_index,
                                          request.upload[request.offset:], self._part_bytes)
                    payload = _serialize(frame)
                    request.offset += len(frame.upload_part.data)
                    request.upload_index += 1
                    if frame.upload_part.last:
                        request.upload = None
                    else:
                        self._uploads.append(request_id)
                    del frame
                    prefer_upload = False
                elif self._commands:
                    request_id, payload = self._commands.popleft()
                    request = self._pending[request_id]
                    # A failed grpc write is not proof the server saw nothing.
                    request.started = True
                    if request.upload is not None:
                        self._uploads.append(request_id)
                    prefer_upload = True
                else:
                    self._writable.clear()
                    await self._writable.wait()
                    continue
                del request
                await self._stream.write(payload)
                del payload
                # grpc may finish writes synchronously while buffers have room.
                await asyncio.sleep(0)
        except asyncio.CancelledError as error:
            self._abort(error)
        except Exception as error:
            self._abort(error)

    async def _receive(self):
        data = await self._stream.read()
        if data is grpc.aio.EOF:
            raise ConnectionClosed("router ended Connect")
        if len(data) > MAX_FRAME:
            raise ProtocolError("server envelope exceeds 8 MiB")
        try:
            return wire.ServerFrame.FromString(data)
        except DecodeError as error:
            raise ProtocolError("malformed server protobuf") from error

    async def _reader(self):
        try:
            while not self.closed.is_set():
                frame = await self._receive()
                if self.closed.is_set():
                    break
                if frame.WhichOneof("body") == "delivery":
                    if frame.request_id:
                        raise ProtocolError("Delivery must have request_id=0")
                    if len(self._deliveries) == self._max_deliveries:
                        raise ConnectionClosed("Next delivery queue is full")
                    self._deliveries.append(frame.delivery)
                    self._delivery_ready.set()
                else:
                    self._correlate(frame)
        except asyncio.CancelledError as error:
            self._abort(error)
        except Exception as error:
            self._abort(error)

    def _correlate(self, frame):
        request_id = frame.request_id
        kind = frame.WhichOneof("body")
        request = self._pending.get(request_id)
        if request is None or not request.started:
            raise ProtocolError("server response for inactive request ID")
        if kind == "request_error":
            code = frame.request_error.code
            if not code or code not in wire.ErrorCode.values():
                raise ProtocolError("invalid RequestError code")
            del self._pending[request_id]
            request.future.set_exception(RequestRejected(request_id, code))
            return
        if kind != request.response:
            raise ProtocolError("unexpected response kind for request")
        if kind == "result_part":
            chunk = frame.result_part
            if request.upload is not None or chunk.index != request.result_index or not chunk.data:
                raise ProtocolError("invalid ResultPart sequence")
            request.parts.extend(chunk.data)
            request.result_index += 1
            if chunk.last:
                del self._pending[request_id]
                task = asyncio.create_task(self._finish_result(request))
                self._decoders.add(task)
                task.add_done_callback(self._decoders.discard)
            return
        ack = getattr(frame, kind)
        statuses = {"change_ack": wire.ChangeStatus, "cancel_ack": wire.CancelStatus}.get(kind)
        if statuses is not None and (not ack.status or ack.status not in statuses.values()):
            raise ProtocolError("invalid acknowledgement status")
        if kind == "cancel_ack" and ack.status == wire.CANCEL_STATUS_CANCELLED:
            target = request.cancel_target._result
            rejection = target.exception() if target.done() else None
            if not isinstance(rejection, RequestRejected) or rejection.code != wire.ERROR_CODE_CANCELLED:
                raise ProtocolError("CancelAck arrived without a cancelled target terminal")
        del self._pending[request_id]
        request.future.set_result(ack)

    async def _finish_result(self, request):
        try:
            result = await asyncio.to_thread(_decode, request.parts)
        except Exception as error:
            cause = ProtocolError("invalid JSON in state result")
            cause.__cause__ = error
            request.lost(cause)
            self._abort(cause)
        else:
            request.future.set_result(result)

    async def deliveries(self):
        """Yield Delivery messages in wire order (sender and original JSON bytes).

        Use one consumer. A slow consumer that fills the bounded queue closes
        Connect rather than blocking command terminals behind deliveries.
        """
        while True:
            if self._deliveries:
                yield self._deliveries.popleft()
            elif self.closed.is_set():
                if self._failure is not None:
                    raise ConnectionClosed("Next delivery stream ended") from self._failure
                return
            else:
                self._delivery_ready.clear()
                await self._delivery_ready.wait()
