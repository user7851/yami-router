"""Single-use async Peer for RouterLink Next.

Submit commands with the synchronous Peer methods, await Operation.result(),
and use Peer.cancel(operation) for explicit wire cancellation. Cancelling a
wait (including with asyncio.timeout) never cancels the operation or Connect.
Call tickets also support a local result timeout with outcome classification.
All methods run on the event loop that opened the Peer.
"""

import asyncio
from collections import deque
from dataclasses import dataclass, field
from decimal import Decimal
import json
import re

import grpc
from google.protobuf.message import DecodeError

from . import router_link_next_pb2 as wire

MAX_FRAME = 8 * 1024 * 1024
_METHOD = "/yami.router.v2.RouterLink/Connect"
_MAX_ID = (1 << 64) - 1
_NAME = re.compile(r"[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*")
_CONNECTED, _ACTIVE, _DISCONNECTED = (
    wire.PHASE_CONNECTED, wire.PHASE_ACTIVE, wire.PHASE_DISCONNECTED,
)
_CALL_REPLIES = {wire.CALL_OUTCOME_SUCCEEDED, wire.CALL_OUTCOME_FAILED}
_CALL_REASONS = {
    wire.CALL_OUTCOME_SUCCEEDED: {wire.CALL_REASON_NONE},
    wire.CALL_OUTCOME_FAILED: {wire.CALL_REASON_NONE},
    wire.CALL_OUTCOME_UNAVAILABLE: {wire.CALL_REASON_NO_EXECUTOR, wire.CALL_REASON_TARGET_QUEUE_CLOSED},
    wire.CALL_OUTCOME_AMBIGUOUS: {wire.CALL_REASON_MULTIPLE_EXECUTORS},
    wire.CALL_OUTCOME_UNKNOWN: {wire.CALL_REASON_DEADLINE, wire.CALL_REASON_TARGET_DISCONNECTED},
    wire.CALL_OUTCOME_RESOURCE_EXHAUSTED: {wire.CALL_REASON_PENDING_CAPACITY},
}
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


class CallNotSent(TimeoutError):
    """The local wait expired while the Call was still queued; it was removed."""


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


def encode(value, *, ensure_ascii=True):
    """Encode compact JSON, escaping non-ASCII by default for application byte budgets."""
    return json.dumps(value, ensure_ascii=ensure_ascii, allow_nan=False,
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


def _valid_name(name):
    return isinstance(name, str) and len(name) <= 128 and _NAME.fullmatch(name) is not None


def _valid_ref(ref):
    return bool(ref.generation) and _valid_name(ref.participant)


def _valid_budget(timeout_ms):
    return type(timeout_ms) is int and 1 <= timeout_ms <= 300_000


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


@dataclass(frozen=True)
class Invocation:
    """Router-authenticated invocation, completable only on its original Peer."""

    invocation_id: int
    caller: wire.PeerRef
    operation: str
    json: bytes
    timeout_ms: int
    _peer: "Peer" = field(repr=False, compare=False)


class Operation:
    """One ticket in the connection's command order."""

    def __init__(self, peer, request_id, call_timeout):
        self._peer = peer
        self._request_id = request_id
        self._call_timeout = call_timeout
        self._result = asyncio.get_running_loop().create_future()
        # A caller may stop waiting or never await this ticket at all.
        self._result.add_done_callback(lambda future: future.exception())

    @property
    def request_id(self):
        return self._request_id

    async def result(self, *, timeout=None):
        """Return an ack, a validated CallResult, or assembled state JSON.

        Only Call tickets accept a local timeout override (seconds). Their
        default wait budget is the requested handoff timeout plus five seconds.
        A sent Call can still deliver its terminal after OutcomeUnknown.
        """
        if timeout is not None and self._call_timeout is None:
            raise ValueError("local result timeout is only supported for Call")
        # wait() never cancels its input when the calling task is cancelled.
        if not self._result.done():
            await asyncio.wait((self._result,), timeout=self._call_timeout if timeout is None else timeout)
        if not self._result.done():
            self._peer._call_wait_expired(self)
        return self._result.result()


class _Pending:
    def __init__(self, operation, frame, response, mutating, upload, cancel_target):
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
        self.command = frame.WhichOneof("body")
        self.called_operation = frame.call.operation if self.command == "call" else None
        self.call_target = (wire.PeerRef(participant=frame.call.target.participant,
                                         generation=frame.call.target.generation)
                            if self.command == "call" and frame.call.HasField("target") else None)
        self.activated_operations = frozenset(frame.activate.operations) if self.command == "activate" else None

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

    # Private dev instrumentation. Callbacks must be synchronous and non-raising.
    # Arguments: event, request ID, serialized protobuf bytes (zero for parsed), last.
    _state_observer = None

    def __init__(self, target, participant, token, *, part_bytes=256 * 1024,
                 handshake_timeout=5, max_pending=1024, max_deliveries=64,
                 max_invocations=64, max_peer_changes=64):
        if not 1 <= part_bytes <= MAX_FRAME:
            raise ValueError("part_bytes must be between 1 and 8 MiB")
        if min(max_pending, max_deliveries, max_invocations, max_peer_changes) < 1:
            raise ValueError("queue bounds must be positive")
        self._target = target
        self._participant = participant
        self._generation = None
        self._peers = {}
        self._activated_operations = None
        self._hello = wire.ClientFrame(hello=wire.Hello(participant=participant, token=token))
        self._handshake_timeout = handshake_timeout
        self._part_bytes = part_bytes
        self._max_pending = max_pending
        self._event_limits = {"delivery": max_deliveries, "invoke": max_invocations,
                              "peer_changed": max_peer_changes}
        self._channel = None
        self._stream = None
        self._workers = ()
        self._decoders = set()
        self._next_id = 1
        self._pending = {}
        self._commands = deque()
        self._uploads = deque()
        self._writable = asyncio.Event()
        self._events = {kind: deque() for kind in self._event_limits}
        self._event_ready = {kind: asyncio.Event() for kind in self._event_limits}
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
                self._accept_ready(first.ready)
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
        self._generation = None
        self._peers.clear()
        self._activated_operations = None
        for kind, ready in self._event_ready.items():
            if kind != "delivery":
                self._events[kind].clear()
            ready.set()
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
        if write_data is not None and (frame.state_write.HasField("upload_bytes") or
                                       frame.ByteSize() > MAX_FRAME):
            frame.state_write.upload_bytes = len(write_data)
            upload = write_data
        payload = _serialize(frame)
        call_timeout = frame.call.timeout_ms / 1000 + 5 if response == "call_result" else None
        operation = Operation(self, request_id, call_timeout)
        self._pending[request_id] = _Pending(operation, frame, response, mutating, upload, cancel_target)
        self._next_id += 1
        self._commands.append((request_id, payload))
        self._writable.set()
        return operation

    def _call_wait_expired(self, operation):
        request = self._pending.get(operation.request_id)
        if request is None or request.started:
            # Already handed to the writer or decoding a received terminal.
            # Keep its correlation so a late reply cannot poison the stream.
            raise OutcomeUnknown(operation.request_id)
        for queued in self._commands:
            if queued[0] == operation.request_id:
                self._commands.remove(queued)
                break
        del self._pending[operation.request_id]
        operation._result.set_exception(CallNotSent(f"Call {operation.request_id} was not sent"))

    def activate(self, operations=()):
        """Announce operations once handlers and subscriptions are ready."""
        if isinstance(operations, str):
            raise ValueError("Activate expects a collection of operation names")
        names = set()
        for name in operations:
            if not _valid_name(name):
                raise ValueError("invalid operation name")
            names.add(name)
            if len(names) > 32:
                raise ValueError("Activate supports up to 32 distinct operations")
        return self._submit(wire.ClientFrame(activate=wire.Activate(operations=sorted(names))),
                            "change_ack")

    def call(self, operation, value, *, timeout_ms=5000, target=None):
        """Call an operation, optionally bound to an exact PeerRef from this router.

        A router-reported UNKNOWN is a CallResult, distinct from FAILED and
        from the local OutcomeUnknown raised without a usable terminal.
        """
        if not _valid_name(operation):
            raise ValueError("invalid operation name")
        if not _valid_budget(timeout_ms):
            raise ValueError("timeout_ms must be between 1 and 300000")
        body = wire.Call(operation=operation, json=encode(value, ensure_ascii=False), timeout_ms=timeout_ms)
        if target is not None:
            if not isinstance(target, wire.PeerRef) or not _valid_ref(target):
                raise ValueError("target must be a valid PeerRef")
            body.target.CopyFrom(target)
        return self._submit(wire.ClientFrame(call=body), "call_result")

    def complete(self, invocation, value, *, succeeded):
        """Reply to an Invoke; NOT_FOUND means the router did not accept the reply."""
        if not isinstance(invocation, Invocation) or invocation._peer is not self:
            raise ValueError("Complete requires an invocation from this Peer")
        body = wire.Complete(invocation_id=invocation.invocation_id, json=encode(value, ensure_ascii=False),
                             succeeded=succeeded)
        return self._submit(wire.ClientFrame(complete=body), "change_ack")

    def publish(self, value):
        return self._submit(wire.ClientFrame(publish=wire.Publish(json=encode(value, ensure_ascii=False))),
                            "publish_ack")

    def subscribe(self, address):
        change = wire.SubscriptionChange(add=encode(address, ensure_ascii=False))
        return self._submit(wire.ClientFrame(subscription_change=change), "change_ack")

    def unsubscribe(self, address):
        change = wire.SubscriptionChange(remove=encode(address, ensure_ascii=False))
        return self._submit(wire.ClientFrame(subscription_change=change), "change_ack")

    def replace_subscription(self, old, new):
        change = wire.SubscriptionChange(replace=wire.Replacement(
            old=encode(old, ensure_ascii=False), new=encode(new, ensure_ascii=False),
        ))
        return self._submit(wire.ClientFrame(subscription_change=change), "change_ack")

    def state_read(self, addresses):
        body = wire.StateRead(json=encode({"addresses": list(addresses)}, ensure_ascii=False))
        return self._submit(wire.ClientFrame(state_read=body), "result_part", mutating=False)

    def state_write(self, edits):
        data = encode({"edits": list(edits)}, ensure_ascii=False)
        # If the JSON alone exceeds the cap, the inline envelope cannot fit.
        if len(data) > MAX_FRAME:
            body = wire.StateWrite(upload_bytes=len(data))
        else:
            body = wire.StateWrite(json=data)
        return self._submit(wire.ClientFrame(state_write=body), "result_part", write_data=data)

    def state_delete(self, edits):
        body = wire.StateDelete(json=encode({"edits": list(edits)}, ensure_ascii=False))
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
                if self._state_observer is not None and request.command in ("state_read", "state_write"):
                    self._state_observer("send", request_id, len(payload), False)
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
            frame = wire.ServerFrame.FromString(data)
        except DecodeError as error:
            raise ProtocolError("malformed server protobuf") from error
        if self._state_observer is not None and frame.HasField("result_part"):
            self._state_observer("part", frame.request_id, len(data), frame.result_part.last)
        return frame

    @property
    def generation(self):
        """This connection's generation, or None outside a live Connect."""
        return self._generation

    @property
    def peers(self):
        """Current presence by participant; returned messages are independent copies."""
        return {name: wire.Presence.FromString(presence.SerializeToString())
                for name, presence in self._peers.items()}

    @staticmethod
    def _check_presence(presence):
        if not _valid_ref(presence.peer) or presence.phase not in (_CONNECTED, _ACTIVE, _DISCONNECTED):
            raise ProtocolError("invalid peer presence")
        operations = set(presence.operations)
        if (len(operations) != len(presence.operations) or len(operations) > 32
                or not all(map(_valid_name, operations)) or (operations and presence.phase != _ACTIVE)):
            raise ProtocolError("invalid presence operations")

    def _accept_ready(self, ready):
        for presence in ready.peers:
            self._check_presence(presence)
            name = presence.peer.participant
            if name in self._peers or presence.phase == _DISCONNECTED:
                raise ProtocolError("invalid Ready peers")
            self._peers[name] = presence
        own = self._peers.get(self._participant)
        if own is None or own.peer.generation != ready.generation or own.phase != _CONNECTED:
            raise ProtocolError("Ready must include this connection and generation")
        self._generation = ready.generation

    def _peer_changed(self, presence):
        self._check_presence(presence)
        name = presence.peer.participant
        current = self._peers.get(name)
        if presence.phase == _CONNECTED:
            if current is not None:
                raise ProtocolError("CONNECTED arrived before prior generation disconnected")
        elif current is None or current.peer != presence.peer:
            raise ProtocolError("lifecycle for an unregistered generation")
        elif presence.phase == _DISCONNECTED:
            if name == self._participant:
                raise ProtocolError("own DISCONNECTED on a live Connect")
            del self._peers[name]
            return
        elif current.phase != _CONNECTED:
            raise ProtocolError("duplicate ACTIVE lifecycle transition")
        elif name == self._participant and set(presence.operations) != self._activated_operations:
            raise ProtocolError("own ACTIVE arrived without a matching Activate acknowledgement")
        self._peers[name] = wire.Presence.FromString(presence.SerializeToString())

    def _require_current(self, participant, generation):
        current = self._peers.get(participant)
        if current is None or generation != current.peer.generation:
            raise ProtocolError("unsolicited frame has an unregistered source generation")

    async def _unsolicited(self, frame, kind):
        if frame.request_id:
            raise ProtocolError("unsolicited frame must have request_id=0")
        event = getattr(frame, kind)
        if kind == "peer_changed":
            self._peer_changed(event)
        elif kind == "delivery":
            self._require_current(event.sender, event.sender_generation)
        else:
            self._require_current(event.caller.participant, event.caller.generation)
            own = self._peers[self._participant]
            if (not event.invocation_id or own.phase != _ACTIVE or event.operation not in own.operations
                    or not _valid_budget(event.timeout_ms)):
                raise ProtocolError("invalid Invoke")
            try:
                await asyncio.to_thread(_decode, event.json)
            except Exception as error:
                raise ProtocolError("invalid Invoke JSON") from error
            event = Invocation(event.invocation_id, event.caller, event.operation,
                               event.json, event.timeout_ms, self)
        if self.closed.is_set():
            return
        queue = self._events[kind]
        if len(queue) == self._event_limits[kind]:
            raise ConnectionClosed(f"Next {kind} queue is full")
        queue.append(event)
        self._event_ready[kind].set()

    async def _reader(self):
        try:
            while not self.closed.is_set():
                frame = await self._receive()
                if self.closed.is_set():
                    break
                kind = frame.WhichOneof("body")
                if kind in self._events:
                    await self._unsolicited(frame, kind)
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
                self._decode_terminal(request, request.parts)
            return
        if kind == "call_result":
            result = frame.call_result
            self._check_call_result(request, result)
            if result.json:
                self._decode_terminal(request, result.json, result)
            else:
                del self._pending[request_id]
                request.future.set_result(result)
            return
        ack = getattr(frame, kind)
        statuses = {"change_ack": wire.ChangeStatus, "cancel_ack": wire.CancelStatus}.get(kind)
        if statuses is not None and (not ack.status or ack.status not in statuses.values()):
            raise ProtocolError("invalid acknowledgement status")
        if request.command == "activate":
            if ack.status == wire.CHANGE_STATUS_OK and self._activated_operations is None:
                self._activated_operations = request.activated_operations
            elif (ack.status != wire.CHANGE_STATUS_NO_CHANGE
                  or self._activated_operations != request.activated_operations):
                raise ProtocolError("unexpected Activate acknowledgement")
        if request.command == "complete" and ack.status == wire.CHANGE_STATUS_NO_CHANGE:
            raise ProtocolError("unexpected Complete acknowledgement")
        if kind == "cancel_ack" and ack.status == wire.CANCEL_STATUS_CANCELLED:
            target = request.cancel_target._result
            rejection = target.exception() if target.done() else None
            if not isinstance(rejection, RequestRejected) or rejection.code != wire.ERROR_CODE_CANCELLED:
                raise ProtocolError("CancelAck arrived without a cancelled target terminal")
        del self._pending[request_id]
        request.future.set_result(ack)

    def _check_call_result(self, request, result):
        if result.reason not in _CALL_REASONS.get(result.outcome, ()):
            raise ProtocolError("invalid CallResult outcome or reason")
        has_reply = result.outcome in _CALL_REPLIES
        has_executor = has_reply or result.outcome == wire.CALL_OUTCOME_UNKNOWN
        if bool(result.json) != has_reply or result.HasField("executor") != has_executor:
            raise ProtocolError("invalid CallResult payload or executor presence")
        if has_executor and (not _valid_ref(result.executor)
                             or (request.call_target is not None and request.call_target != result.executor)):
            raise ProtocolError("invalid CallResult executor")
        if has_reply:
            executor = self._peers.get(result.executor.participant)
            if (executor is None or executor.peer != result.executor or executor.phase != _ACTIVE
                    or request.called_operation not in executor.operations):
                raise ProtocolError("CallResult reply is not from the current executor")

    def _decode_terminal(self, request, data, call_result=None):
        del self._pending[request.operation.request_id]
        task = asyncio.create_task(self._finish_result(request, data, call_result))
        self._decoders.add(task)
        task.add_done_callback(self._decoders.discard)

    async def _finish_result(self, request, data, call_result):
        try:
            result = await asyncio.to_thread(_decode, data)
        except Exception as error:
            cause = ProtocolError("invalid JSON in terminal result")
            cause.__cause__ = error
            request.lost(cause)
            self._abort(cause)
        else:
            if self._state_observer is not None and request.command in ("state_read", "state_write"):
                self._state_observer("parsed", request.operation.request_id, 0, True)
            request.future.set_result(result if call_result is None else call_result)

    async def deliveries(self):
        """Yield original JSON bytes and the router-authenticated sender and generation."""
        async for event in self._event_stream("delivery"):
            yield event

    async def peer_changes(self):
        """Yield lifecycle changes in wire order; Peer.peers is already updated."""
        async for event in self._event_stream("peer_changed"):
            yield event

    async def invocations(self):
        """Yield Invoke tickets in wire order; pending tickets are dropped on disconnect."""
        async for event in self._event_stream("invoke"):
            yield event

    async def _event_stream(self, kind):
        # One consumer per stream; overflow aborts rather than dropping events.
        queue, ready = self._events[kind], self._event_ready[kind]
        while True:
            if queue:
                yield queue.popleft()
            elif self.closed.is_set():
                if self._failure is not None:
                    raise ConnectionClosed(f"Next {kind} stream ended") from self._failure
                return
            else:
                ready.clear()
                await ready.wait()
