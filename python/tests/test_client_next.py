import asyncio
from contextlib import aclosing, asynccontextmanager
from decimal import Decimal
import json
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import grpc
from grpc._cython.cygrpc import ExecuteBatchError

from yami import client_next as client
from yami import router_link_next_pb2 as wire


CAP = 8_388_608
CONNECTED, ACTIVE, DISCONNECTED = wire.PHASE_CONNECTED, wire.PHASE_ACTIVE, wire.PHASE_DISCONNECTED


def presence(name, generation, phase=CONNECTED, *operations):
    return wire.Presence(peer=wire.PeerRef(participant=name, generation=generation),
                         phase=phase, operations=operations)


def ready(generation, *peers):
    return wire.ServerFrame(ready=wire.Ready(generation=generation, peers=[
        presence("test", generation), *peers,
    ]))


READY = ready(1, presence("x", 128), presence("pub", 2))


def response(request, **body):
    return wire.ServerFrame(request_id=request.request_id, **body)


async def send(context, frame):
    await context.write(frame.SerializeToString())


class NextPeerTests(unittest.IsolatedAsyncioTestCase):
    @asynccontextmanager
    async def router(self, scenario, *, first=READY, **peer_options):
        async with self.router_target(scenario, first=first) as target:
            yield client.Peer(target, "test", "", **peer_options)

    @asynccontextmanager
    async def router_target(self, scenario, *, first=READY):
        failures = []

        async def connect(requests, context):
            try:
                hello = await anext(requests)
                self.assertEqual(hello, wire.ClientFrame(hello=wire.Hello(participant="test")))
                if first is not None:
                    await context.write(first.SerializeToString())
                await scenario(requests, context)
            except Exception as error:
                failures.append(error)
                raise

        server = grpc.aio.server(options=[("grpc.max_send_message_length", CAP + 1),
                                          ("grpc.max_receive_message_length", CAP)])
        handler = grpc.stream_stream_rpc_method_handler(
            connect, request_deserializer=wire.ClientFrame.FromString,
        )
        server.add_generic_rpc_handlers((grpc.method_handlers_generic_handler(
            "yami.router.v2.RouterLink", {"Connect": handler},
        ),))
        port = server.add_insecure_port("127.0.0.1:0")
        await server.start()
        try:
            async with asyncio.timeout(15):
                yield f"127.0.0.1:{port}"
        finally:
            await server.stop(None)
            if failures:
                raise failures[0]

    async def test_handshake_rejects_wrong_first_frame_and_is_single_use(self):
        async def scenario(requests, _):
            self.assertIsNone(await anext(requests, None))

        for first in (wire.ServerFrame(request_id=1, ready=wire.Ready()),
                      wire.ServerFrame(delivery=wire.Delivery(json=b"null")),
                      wire.ServerFrame(ready=wire.Ready()),
                      ready(1, presence("test", 2)),
                      ready(1, presence("gone", 2, DISCONNECTED))):
            async with self.router(scenario, first=first) as peer:
                with self.assertRaises(client.ProtocolError):
                    async with peer:
                        self.fail("accepted invalid Ready")
                with self.assertRaises(RuntimeError):
                    async with peer:
                        self.fail("reused Peer")

    async def test_exact_envelope_limits_and_framing(self):
        async def scenario(requests, context):
            for size in (CAP - 1, CAP):
                publish = await anext(requests)
                self.assertEqual(publish.ByteSize(), size)
                self.assertEqual(publish.WhichOneof("body"), "publish")
                await context.write(response(publish, publish_ack=wire.PublishAck()).SerializeToString())
                delivery = wire.ServerFrame(delivery=wire.Delivery(
                    sender="x", sender_generation=128, json=b'"' + b'x' * (size - 18) + b'"',
                ))
                payload = delivery.SerializeToString()
                self.assertEqual(len(payload), size)
                await context.write(payload)
            read = await anext(requests)
            self.assertEqual(read.request_id, 3)
            oversized = wire.ServerFrame(delivery=wire.Delivery(
                sender="x", sender_generation=128, json=b'"' + b'x' * (CAP + 1 - 18) + b'"',
            )).SerializeToString()
            self.assertEqual(len(oversized), CAP + 1)
            try:
                await context.write(oversized)
            except ExecuteBatchError:
                # The client may reject the message and cancel before the
                # server's write completes. Assert RESOURCE_EXHAUSTED below.
                pass

        async with self.router(scenario) as peer, peer:
            deliveries = peer.deliveries()
            for size in (CAP - 1, CAP):
                self.assertEqual(await peer.publish("x" * (size - 14)).result(), wire.PublishAck())
                self.assertEqual((await anext(deliveries)).ByteSize(), size - 5)
            with self.assertRaises(client.FrameTooLarge):
                peer.publish("x" * (CAP + 1 - 14))
            with self.assertRaises(client.ConnectionClosed) as failure:
                await peer.state_read([True]).result()
            self.assertEqual(failure.exception.__cause__.code(), grpc.StatusCode.RESOURCE_EXHAUSTED)
            await deliveries.aclose()

    async def test_state_write_matches_legacy_frames_at_inline_and_upload_boundaries(self):
        edits = [{"address": True, "value": ""}]
        prefix = client.encode({"edits": edits}, ensure_ascii=False)
        for request_id in (127, 128):
            # At these lengths both protobuf length prefixes are four bytes.
            overhead = 10 + (2 if request_id == 127 else 3)
            for json_size in (CAP - overhead, CAP - overhead + 1, CAP, CAP + 1):
                with self.subTest(request_id=request_id, json_size=json_size):
                    peer = client.Peer("unused", "test", "", part_bytes=CAP)
                    peer._workers = [object()]
                    peer._next_id = request_id
                    edits[0]["value"] = "x" * (json_size - len(prefix))
                    data = client.encode({"edits": edits}, ensure_ascii=False)
                    self.assertEqual(len(data), json_size)
                    legacy = wire.ClientFrame(request_id=request_id, state_write=wire.StateWrite(json=data))
                    inline_size = legacy.ByteSize()
                    self.assertEqual(inline_size, json_size + overhead)
                    multipart = inline_size > CAP
                    if multipart:
                        legacy.state_write.upload_bytes = len(data)

                    with patch.object(wire, "StateWrite", wraps=wire.StateWrite) as constructor:
                        ticket = peer.state_write(edits)
                    if json_size > CAP:
                        constructor.assert_called_once_with(upload_bytes=json_size)
                    else:
                        constructor.assert_called_once_with(json=data)
                    self.assertEqual(ticket.request_id, request_id)
                    # Mutation after submit must not change either wire representation.
                    edits[0]["value"] = "changed"
                    sent = []

                    async def write(payload):
                        sent.append(payload)
                        if not multipart or len(sent) == 3:
                            peer.closed.set()

                    peer._stream = SimpleNamespace(write=write)
                    async with asyncio.timeout(5):
                        await peer._writer()

                    self.assertEqual(sent[0], legacy.SerializeToString())
                    if multipart:
                        self.assertEqual(len(sent), 3)
                        remaining = memoryview(data)
                        for index, payload in enumerate(sent[1:]):
                            part = client._upload_frame(request_id, index, remaining, CAP)
                            self.assertEqual(payload, part.SerializeToString())
                            self.assertLessEqual(len(payload), CAP)
                            self.assertEqual(part.upload_part.last, index == 1)
                            remaining = remaining[len(part.upload_part.data):]
                        self.assertFalse(remaining)
                    else:
                        self.assertEqual(len(sent), 1)
                        self.assertEqual(len(sent[0]), CAP)

    async def test_oversized_state_write_keeps_synchronous_error_precedence(self):
        peer = client.Peer("unused", "test", "", max_pending=1)
        edits = [{"address": True, "value": "x" * CAP}]
        invalid = [*edits, {"address": False, "value": float("nan")}]

        with self.assertRaises(ValueError):
            peer.state_write(invalid)
        with self.assertRaises(client.ConnectionClosed):
            peer.state_write(edits)

        peer._workers = [object()]
        peer.publish(None)
        with self.assertRaises(ValueError):
            peer.state_write(invalid)
        with self.assertRaisesRegex(RuntimeError, "too many pending Next commands"):
            peer.state_write(edits)
        self.assertEqual(peer._next_id, 2)
        self.assertEqual([request_id for request_id, _ in peer._commands], [1])

    async def test_uploads_round_robin_and_results_interleave_with_delivery(self):
        observed = []
        frames_sent = []

        async def receive(requests):
            frame = await anext(requests)
            if not frame.HasField("publish"):
                frames_sent.append(("send", frame.request_id, frame.ByteSize(), False))
            return frame

        async def scenario(requests, context):
            uploads = {}
            docs = {}
            trace = []
            for index in range(3):
                opening = await receive(requests)
                trace.append((opening.request_id, opening.WhichOneof("body")))
                if index < 2:
                    self.assertEqual(opening.state_write.WhichOneof("input"), "upload_bytes")
                    uploads[opening.request_id] = opening.state_write.upload_bytes
                    docs[opening.request_id] = bytearray()
                    part = await receive(requests)
                    trace.append((part.request_id, part.WhichOneof("body")))
                    self.assertEqual(part.upload_part.index, index)
                    docs[part.request_id].extend(part.upload_part.data)
            self.assertEqual(trace, [(1, "state_write"), (1, "upload_part"),
                                     (2, "state_write"), (1, "upload_part"), (3, "publish")])
            await context.write(response(opening, publish_ack=wire.PublishAck(queued=1)).SerializeToString())
            indices = {1: 2, 2: 0}
            next_id = 2
            while uploads:
                part = await receive(requests)
                self.assertEqual(part.WhichOneof("body"), "upload_part")
                self.assertEqual(part.request_id, next_id)
                chunk = part.upload_part
                self.assertEqual(chunk.index, indices[next_id])
                indices[next_id] += 1
                docs[next_id].extend(chunk.data)
                if chunk.last:
                    self.assertEqual(uploads.pop(next_id), len(docs[next_id]))
                    doc = json.loads(docs[next_id])
                    self.assertEqual(doc["edits"][0]["value"], "é" * (CAP // 2 + next_id))
                expected_next = 3 - next_id
                if expected_next in uploads:
                    next_id = expected_next
            script = [
                wire.ServerFrame(request_id=1, result_part=wire.Chunk(data=b'{"value":"\xc3')),
                wire.ServerFrame(request_id=2, result_part=wire.Chunk(data=b'{"value":')),
                wire.ServerFrame(delivery=wire.Delivery(sender="pub", sender_generation=2,
                                                        json=b'{"delivered":true}')),
                wire.ServerFrame(request_id=2, result_part=wire.Chunk(index=1, data=b'0.1}', last=True)),
                wire.ServerFrame(request_id=1, result_part=wire.Chunk(index=1, data=b'\xa9"}', last=True)),
            ]
            for frame in script:
                await context.write(frame.SerializeToString())

        def write(peer, index):
            return peer.state_write([{"address": {"x": True}, "value": "é" * (CAP // 2 + index)}])

        async with self.router(scenario, part_bytes=CAP // 4) as peer, peer:
            peer._state_observer = lambda *event: observed.append(event)
            one, two = write(peer, 1), write(peer, 2)
            publish = peer.publish({"event": 1})
            self.assertEqual((await publish.result()).queued, 1)
            deliveries = peer.deliveries()
            self.assertEqual(await anext(deliveries), wire.Delivery(sender="pub", sender_generation=2,
                                                                  json=b'{"delivered":true}'))
            self.assertEqual(await two.result(), {"value": Decimal("0.1")})
            self.assertEqual(await one.result(), {"value": "é"})
            self.assertEqual([event for event in observed if event[0] == "send"], frames_sent)
            for ticket in (one, two):
                events = [event[0] for event in observed if event[1] == ticket.request_id]
                self.assertEqual(events[-3:], ["part", "part", "parsed"])
            self.assertFalse(any(event[1] == publish.request_id for event in observed))
            await deliveries.aclose()

    async def test_part_sizing_rechecks_last_and_variable_width_fields(self):
        for request_id, index in ((1, 0), (128, 128), (2**64 - 1, 2**64 - 1)):
            remaining = memoryview(b'x' * CAP)
            part = client._upload_frame(request_id, index, remaining, CAP)
            self.assertFalse(part.upload_part.last)
            self.assertEqual(len(part.SerializeToString()), CAP)
            final = client._upload_frame(request_id, index, remaining[:len(part.upload_part.data) - 2], CAP)
            self.assertTrue(final.upload_part.last)
            self.assertEqual(len(final.SerializeToString()), CAP)

    async def test_cancelling_wait_does_not_cancel_writer_and_wire_cancel_is_separate(self):
        async def scenario(requests, context):
            read = await anext(requests)
            self.assertEqual(read.WhichOneof("body"), "state_read")
            await context.write(response(read, result_part=wire.Chunk(data=b'{')).SerializeToString())
            cancel = await anext(requests)
            self.assertEqual(cancel, wire.ClientFrame(request_id=2, cancel=wire.Cancel(target_id=1)))
            await context.write(response(read, request_error=wire.RequestError(
                code=wire.ERROR_CODE_CANCELLED,
            )).SerializeToString())
            await context.write(response(cancel, cancel_ack=wire.CancelAck(
                status=wire.CANCEL_STATUS_CANCELLED,
            )).SerializeToString())
            publish = await anext(requests)
            await context.write(response(publish, publish_ack=wire.PublishAck()).SerializeToString())

        async with self.router(scenario, max_pending=1) as peer, peer:
            entered, unblock = asyncio.Event(), asyncio.Event()
            original_write = peer._stream.write

            async def gated_write(payload):
                entered.set()
                await unblock.wait()
                await original_write(payload)

            with patch.object(peer._stream, "write", gated_write):
                read = peer.state_read([True])
                waiter = asyncio.create_task(read.result())
                try:
                    await entered.wait()
                    waiter.cancel()
                    with self.assertRaises(asyncio.CancelledError):
                        await waiter
                    cancel = peer.cancel(read)
                finally:
                    unblock.set()
                self.assertEqual((await cancel.result()).status, wire.CANCEL_STATUS_CANCELLED)
                with self.assertRaises(client.RequestRejected) as rejected:
                    await read.result()
                self.assertEqual(rejected.exception.code, wire.ERROR_CODE_CANCELLED)
                self.assertEqual(await peer.publish(42).result(), wire.PublishAck())

    async def test_subscription_delete_and_inline_write(self):
        async def scenario(requests, context):
            for kind in ("add", "replace", "remove"):
                change = await anext(requests)
                self.assertEqual(change.subscription_change.WhichOneof("change"), kind)
                await context.write(response(change, change_ack=wire.ChangeAck(
                    status=wire.CHANGE_STATUS_OK,
                )).SerializeToString())
            for kind in ("state_delete", "state_write"):
                edit = await anext(requests)
                self.assertEqual(edit.WhichOneof("body"), kind)
                self.assertEqual(json.loads(getattr(edit, kind).json)["edits"][0]["address"], True)
                await context.write(response(edit, result_part=wire.Chunk(
                    data=b'{"results":[{"status":"ok"}]}', last=True,
                )).SerializeToString())

        async with self.router(scenario) as peer, peer:
            for operation in (peer.subscribe(True), peer.replace_subscription(True, {"a": True}),
                              peer.unsubscribe({"a": True})):
                self.assertEqual((await operation.result()).status, wire.CHANGE_STATUS_OK)
            for operation in (peer.state_delete([{"address": True}]),
                              peer.state_write([{"address": True, "value": None}])):
                self.assertEqual(await operation.result(), {"results": [{"status": "ok"}]})

    async def test_cancel_stops_upload_after_target_terminal(self):
        async def scenario(requests, context):
            write = await anext(requests)
            self.assertGreater(write.state_write.upload_bytes, CAP)
            part = await anext(requests)
            self.assertEqual(part.request_id, write.request_id)
            self.assertFalse(part.upload_part.last)
            cancel = await anext(requests)
            self.assertEqual(cancel.cancel.target_id, write.request_id)
            await context.write(response(write, request_error=wire.RequestError(
                code=wire.ERROR_CODE_CANCELLED,
            )).SerializeToString())
            await context.write(response(cancel, cancel_ack=wire.CancelAck(
                status=wire.CANCEL_STATUS_CANCELLED,
            )).SerializeToString())
            # One part was already selected while the server decided Cancel.
            part = await anext(requests)
            self.assertEqual(part.request_id, write.request_id)
            publish = await anext(requests)
            self.assertEqual(publish.WhichOneof("body"), "publish")
            await context.write(response(publish, publish_ack=wire.PublishAck()).SerializeToString())
            self.assertIsNone(await anext(requests, None))

        async with self.router(scenario, part_bytes=CAP // 8) as peer, peer:
            unblock = asyncio.Event()
            original_write = peer._stream.write

            async def gated_write(payload):
                frame = wire.ClientFrame.FromString(payload)
                if frame.HasField("upload_part") and frame.upload_part.index == 1:
                    await unblock.wait()
                await original_write(payload)

            with patch.object(peer._stream, "write", gated_write):
                write = peer.state_write([{"address": {"key": True}, "value": "x" * CAP}])
                cancel = peer.cancel(write)
                try:
                    self.assertEqual((await cancel.result()).status, wire.CANCEL_STATUS_CANCELLED)
                    with self.assertRaises(client.RequestRejected) as rejected:
                        await write.result()
                    self.assertEqual(rejected.exception.code, wire.ERROR_CODE_CANCELLED)
                finally:
                    unblock.set()
                self.assertEqual(await peer.publish(True).result(), wire.PublishAck())

    async def test_read_larger_than_one_envelope(self):
        first_part_received = asyncio.Event()

        async def scenario(requests, context):
            read = await anext(requests)
            await context.write(response(read, result_part=wire.Chunk(
                data=b'"' + b'x' * (CAP - 32) + b'\xc3',
            )).SerializeToString())
            publish = await anext(requests)
            await context.write(response(publish, publish_ack=wire.PublishAck()).SerializeToString())
            await first_part_received.wait()
            await context.write(response(read, result_part=wire.Chunk(
                index=1, data=b'\xa9' + b'x' * 64 + b'"', last=True,
            )).SerializeToString())

        async with self.router(scenario) as peer, peer:
            read = peer.state_read([True])
            waiter = asyncio.create_task(read.result())
            self.assertEqual(await peer.publish(True).result(), wire.PublishAck())
            self.assertFalse(waiter.done())
            first_part_received.set()
            self.assertEqual(await waiter, "x" * (CAP - 32) + "é" + "x" * 64)

    async def test_result_gap_or_invalid_final_json_closes_connect(self):
        for chunk in (wire.Chunk(index=2, data=b']', last=True),
                      wire.Chunk(index=1, data=b'NaN]', last=True),
                      wire.Chunk(index=1, data=b'"\\uD800"]', last=True),
                      wire.Chunk(index=1, data=b'{"x":1,"x":2}]', last=True)):
            async def scenario(requests, context):
                read = await anext(requests)
                await context.write(response(read, result_part=wire.Chunk(data=b'[')).SerializeToString())
                await context.write(response(read, result_part=chunk).SerializeToString())
                await peer.closed.wait()

            async with self.router(scenario) as peer, peer:
                with self.assertRaises(client.ConnectionClosed) as failure:
                    await peer.state_read([True]).result()
                self.assertIsInstance(failure.exception.__cause__, client.ProtocolError)
                self.assertTrue(peer.closed.is_set())

    async def test_lost_write_terminal_is_unknown_and_never_retried(self):
        observed = []

        async def scenario(requests, context):
            write = await anext(requests)
            observed.append(write)
            self.assertEqual(write.state_write.WhichOneof("input"), "json")
            # The server may have committed already; partial results say nothing.
            await context.write(response(write, result_part=wire.Chunk(data=b'{')).SerializeToString())

        async with self.router(scenario) as peer, peer:
            write = peer.state_write([{"address": {"key": True}, "value": 1}])
            with self.assertRaises(client.OutcomeUnknown) as failure:
                await write.result()
            self.assertEqual(failure.exception.request_id, write.request_id)
            with self.assertRaises(client.ConnectionClosed):
                peer.state_read([True])
        self.assertEqual(len(observed), 1)

    async def test_lifecycle_authenticated_sources_and_exact_targets_across_reconnect(self):
        old = presence("worker", 7, ACTIVE, "example.echo")
        new = presence("worker", 9, ACTIVE, "example.echo")
        reconnects = 0

        async def scenario(requests, context):
            nonlocal reconnects
            reconnects += 1
            if reconnects == 2:
                # A restarted router can reuse its numbers; no prior state is inherited.
                await send(context, ready(1))
                await anext(requests, None)
                return
            await send(context, ready(1, old))
            call = await anext(requests)
            self.assertEqual(call.call.target, old.peer)
            await send(context, wire.ServerFrame(delivery=wire.Delivery(
                sender="worker", sender_generation=7, json=b'{"sender_generation":"9"}',
            )))
            await send(context, wire.ServerFrame(peer_changed=presence("worker", 7, DISCONNECTED)))
            await send(context, response(call, call_result=wire.CallResult(
                outcome=wire.CALL_OUTCOME_UNKNOWN, reason=wire.CALL_REASON_TARGET_DISCONNECTED,
                executor=old.peer,
            )))
            await send(context, wire.ServerFrame(peer_changed=presence("worker", 9)))
            await send(context, wire.ServerFrame(peer_changed=new))
            await send(context, wire.ServerFrame(delivery=wire.Delivery(
                sender="worker", sender_generation=9, json=b'null',
            )))
            call = await anext(requests)
            self.assertEqual(call.call.target, new.peer)
            await send(context, response(call, call_result=wire.CallResult(
                outcome=wire.CALL_OUTCOME_SUCCEEDED, executor=new.peer, json=b'null',
            )))
            await anext(requests, None)

        async with self.router_target(scenario, first=None) as target:
            async with client.Peer(target, "test", "") as peer:
                self.assertEqual(peer.generation, 1)
                snapshot = peer.peers
                self.assertEqual(snapshot["worker"], old)
                snapshot["worker"].peer.generation = 99
                self.assertEqual(peer.peers["worker"], old)
                async with aclosing(peer.deliveries()) as deliveries, aclosing(peer.peer_changes()) as changes:
                    result = await peer.call("example.echo", None, target=old.peer).result()
                    self.assertEqual(result.outcome, wire.CALL_OUTCOME_UNKNOWN)
                    self.assertEqual(result.executor, old.peer)
                    first = await anext(deliveries)
                    self.assertEqual((first.sender_generation, first.json), (7, b'{"sender_generation":"9"}'))
                    self.assertEqual((await anext(changes)).phase, DISCONNECTED)
                    self.assertEqual(await anext(changes), presence("worker", 9))
                    self.assertEqual(await anext(changes), new)
                    self.assertEqual((await anext(deliveries)).sender_generation, 9)
                    result = await peer.call("example.echo", {}, target=peer.peers["worker"].peer).result()
                    self.assertEqual((result.outcome, result.executor, result.json),
                                     (wire.CALL_OUTCOME_SUCCEEDED, new.peer, b'null'))
            self.assertIsNone(peer.generation)
            self.assertEqual(peer.peers, {})
            async with client.Peer(target, "test", "") as fresh:
                self.assertEqual(fresh.generation, 1)
                self.assertEqual(set(fresh.peers), {"test"})

    async def test_activate_invoke_complete_and_application_failure(self):
        caller = presence("caller", 3)

        async def scenario(requests, context):
            subscribe = await anext(requests)
            self.assertEqual(subscribe.subscription_change.add, b'true')
            await send(context, response(subscribe, change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_OK)))
            activate = await anext(requests)
            self.assertEqual(list(activate.activate.operations), ["example.echo"])
            await send(context, response(activate, change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_OK)))
            await send(context, wire.ServerFrame(peer_changed=presence("test", 1, ACTIVE, "example.echo")))
            await send(context, wire.ServerFrame(invoke=wire.Invoke(
                invocation_id=51, caller=caller.peer, operation="example.echo", json=b'{}', timeout_ms=8,
            )))
            complete = await anext(requests)
            self.assertEqual(complete.request_id, 3)
            self.assertEqual(complete.complete, wire.Complete(invocation_id=51, json=b'{"error":"bad args"}'))
            await send(context, response(complete, change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_OK)))
            late = await anext(requests)
            self.assertEqual(late.complete.invocation_id, 51)
            await send(context, response(late, change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_NOT_FOUND)))
            call = await anext(requests)
            self.assertFalse(call.call.HasField("target"))
            await send(context, response(call, call_result=wire.CallResult(
                outcome=wire.CALL_OUTCOME_FAILED, executor=presence("test", 1).peer, json=b'null',
            )))

        async with self.router(scenario, first=ready(1, caller)) as peer, peer:
            self.assertEqual((await peer.subscribe(True).result()).status, wire.CHANGE_STATUS_OK)
            self.assertEqual((await peer.activate(["example.echo", "example.echo"]).result()).status,
                             wire.CHANGE_STATUS_OK)
            async with aclosing(peer.invocations()) as invocations:
                job = await anext(invocations)
            self.assertEqual(peer.peers["test"].phase, ACTIVE)
            self.assertEqual((job.caller, job.json, job.timeout_ms), (caller.peer, b'{}', 8))
            self.assertEqual((await peer.complete(job, {"error": "bad args"}, succeeded=False).result()).status,
                             wire.CHANGE_STATUS_OK)
            other = client.Peer("unused", "test", "")
            with self.assertRaises(ValueError):
                other.complete(job, None, succeeded=True)
            self.assertEqual((await peer.complete(job, None, succeeded=True).result()).status,
                             wire.CHANGE_STATUS_NOT_FOUND)
            result = await peer.call("example.echo", {}).result()
            self.assertEqual((result.outcome, result.json), (wire.CALL_OUTCOME_FAILED, b'null'))

    async def test_invocation_overflow_aborts_without_running_queued_handlers(self):
        caller = presence("caller", 3)

        async def scenario(requests, context):
            activate = await anext(requests)
            await send(context, response(activate, change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_OK)))
            await send(context, wire.ServerFrame(peer_changed=presence("test", 1, ACTIVE, "example.echo")))
            for invocation_id in (51, 52):
                await send(context, wire.ServerFrame(invoke=wire.Invoke(
                    invocation_id=invocation_id, caller=caller.peer, operation="example.echo",
                    json=b'null', timeout_ms=80,
                )))
            self.assertIsNone(await anext(requests, None))

        async with self.router(scenario, first=ready(1, caller), max_invocations=1) as peer, peer:
            await peer.activate(["example.echo"]).result()
            await peer.closed.wait()
            self.assertEqual(peer.peers, {})
            async with aclosing(peer.invocations()) as invocations:
                with self.assertRaises(client.ConnectionClosed) as error:
                    await anext(invocations)
                self.assertIn("invoke queue is full", str(error.exception.__cause__))

    async def test_call_timeout_keeps_late_terminal_correlated(self):
        sent = asyncio.Event()
        worker = presence("worker", 2, ACTIVE, "example.echo")

        async def scenario(requests, context):
            first = await anext(requests)
            sent.set()
            cancel = await anext(requests)
            self.assertEqual(cancel.cancel.target_id, first.request_id)
            await send(context, response(cancel, cancel_ack=wire.CancelAck(status=wire.CANCEL_STATUS_NOT_CANCELLABLE)))
            second = await anext(requests)
            await send(context, response(second, call_result=wire.CallResult(
                outcome=wire.CALL_OUTCOME_UNAVAILABLE, reason=wire.CALL_REASON_NO_EXECUTOR,
            )))
            await send(context, response(first, call_result=wire.CallResult(
                outcome=wire.CALL_OUTCOME_UNKNOWN, reason=wire.CALL_REASON_DEADLINE, executor=worker.peer,
            )))
            publish = await anext(requests)
            await send(context, response(publish, publish_ack=wire.PublishAck()))

        async with self.router(scenario, first=ready(1, worker)) as peer, peer:
            slow = peer.call("example.echo", {}, timeout_ms=20)
            await sent.wait()
            with self.assertRaises(client.OutcomeUnknown) as failure:
                await slow.result(timeout=0)
            self.assertEqual(failure.exception.request_id, slow.request_id)
            self.assertEqual((await peer.cancel(slow).result()).status, wire.CANCEL_STATUS_NOT_CANCELLABLE)
            other = await peer.call("missing", None).result()
            self.assertEqual(other.outcome, wire.CALL_OUTCOME_UNAVAILABLE)
            late = await slow.result()
            self.assertEqual((late.outcome, late.reason), (wire.CALL_OUTCOME_UNKNOWN, wire.CALL_REASON_DEADLINE))
            self.assertEqual(await peer.publish(None).result(), wire.PublishAck())

    async def test_call_timeout_before_writer_does_not_send(self):
        async def scenario(requests, context):
            first = await anext(requests)
            self.assertEqual((first.request_id, first.WhichOneof("body")), (1, "publish"))
            await send(context, response(first, publish_ack=wire.PublishAck()))
            following = await anext(requests)
            self.assertEqual((following.request_id, following.WhichOneof("body")), (3, "publish"))
            await send(context, response(following, publish_ack=wire.PublishAck()))

        async with self.router(scenario) as peer, peer:
            unblock = asyncio.Event()
            original_write = peer._stream.write

            async def gated_write(payload):
                await unblock.wait()
                await original_write(payload)

            with patch.object(peer._stream, "write", gated_write):
                first = peer.publish(None)
                missed = peer.call("example.echo", None)
                try:
                    with self.assertRaises(client.CallNotSent):
                        await missed.result(timeout=0)
                finally:
                    unblock.set()
                await first.result()
                await peer.publish(None).result()

    async def test_call_request_rejected_and_disconnect_with_inflight_call(self):
        async def scenario(requests, context):
            forbidden = await anext(requests)
            await send(context, response(forbidden, request_error=wire.RequestError(
                code=wire.ERROR_CODE_PERMISSION_DENIED,
            )))
            self.assertEqual((await anext(requests)).call.operation, "example.echo")

        async with self.router(scenario) as peer, peer:
            with self.assertRaises(client.RequestRejected) as rejection:
                await peer.call("forbidden", None).result()
            self.assertEqual(rejection.exception.code, wire.ERROR_CODE_PERMISSION_DENIED)
            with self.assertRaises(client.OutcomeUnknown):
                await peer.call("example.echo", {}).result()

    async def test_malformed_lifecycle_and_event_overflow_invalidate_cache(self):
        worker = presence("worker", 2)
        cases = [
            [wire.ServerFrame(peer_changed=presence("worker", 3, DISCONNECTED))],
            [wire.ServerFrame(peer_changed=presence("worker", 3))],
            [wire.ServerFrame(peer_changed=presence("test", 1, ACTIVE))],
            [wire.ServerFrame(delivery=wire.Delivery(sender="worker", json=b'null'))],
            [wire.ServerFrame(peer_changed=presence("worker", 2, ACTIVE, "example.echo")),
             wire.ServerFrame(peer_changed=presence("worker", 2, DISCONNECTED))],
        ]
        for frames in cases:
            async def scenario(requests, context):
                for frame in frames:
                    await send(context, frame)
                await anext(requests, None)

            async with self.router(scenario, first=ready(1, worker), max_peer_changes=1) as peer, peer:
                await peer.closed.wait()
                self.assertEqual(peer.peers, {})
                self.assertIsNone(peer.generation)
                async with aclosing(peer.peer_changes()) as changes:
                    with self.assertRaises(client.ConnectionClosed):
                        await anext(changes)

    async def test_invalid_call_terminal_is_unknown_not_failure(self):
        expected = presence("worker", 2, ACTIVE, "example.echo")
        for terminal in (
            wire.CallResult(outcome=wire.CALL_OUTCOME_FAILED, json=b'null', executor=presence("worker", 3).peer),
            wire.CallResult(outcome=wire.CALL_OUTCOME_FAILED, json=b'NaN', executor=expected.peer),
            wire.CallResult(outcome=wire.CALL_OUTCOME_UNKNOWN, reason=wire.CALL_REASON_DEADLINE),
        ):
            async def scenario(requests, context):
                await send(context, response(await anext(requests), call_result=terminal))
                await anext(requests, None)

            async with self.router(scenario, first=ready(1, expected)) as peer, peer:
                with self.assertRaises(client.OutcomeUnknown) as outcome:
                    await peer.call("example.echo", {}, target=expected.peer).result()
                self.assertIsInstance(outcome.exception.__cause__, client.ProtocolError)
                self.assertTrue(peer.closed.is_set())
