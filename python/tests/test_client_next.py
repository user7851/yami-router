import asyncio
from contextlib import asynccontextmanager
from decimal import Decimal
import json
import unittest
from unittest.mock import patch

import grpc

from yami import client_next as client
from yami import router_link_next_pb2 as wire


CAP = 8_388_608
READY = wire.ServerFrame(ready=wire.Ready())


def response(request, **body):
    return wire.ServerFrame(request_id=request.request_id, **body)


class NextPeerTests(unittest.IsolatedAsyncioTestCase):
    @asynccontextmanager
    async def router(self, scenario, *, first=READY, **peer_options):
        failures = []

        async def connect(requests, context):
            try:
                hello = await anext(requests)
                self.assertEqual(hello, wire.ClientFrame(hello=wire.Hello(participant="test")))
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
                yield client.Peer(f"127.0.0.1:{port}", "test", "", **peer_options)
        finally:
            await server.stop(None)
            if failures:
                raise failures[0]

    async def test_handshake_rejects_wrong_first_frame_and_is_single_use(self):
        async def scenario(requests, _):
            self.assertIsNone(await anext(requests, None))

        for first in (wire.ServerFrame(request_id=1, ready=wire.Ready()),
                      wire.ServerFrame(delivery=wire.Delivery(json=b"null"))):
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
                    sender="x", json=b'"' + b'x' * (size - 15) + b'"',
                ))
                payload = delivery.SerializeToString()
                self.assertEqual(len(payload), size)
                await context.write(payload)
            read = await anext(requests)
            self.assertEqual(read.request_id, 3)
            oversized = wire.ServerFrame(delivery=wire.Delivery(
                sender="x", json=b'"' + b'x' * (CAP + 1 - 15) + b'"',
            )).SerializeToString()
            self.assertEqual(len(oversized), CAP + 1)
            await context.write(oversized)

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

    async def test_uploads_round_robin_and_results_interleave_with_delivery(self):
        async def scenario(requests, context):
            uploads = {}
            docs = {}
            trace = []
            for index in range(3):
                opening = await anext(requests)
                trace.append((opening.request_id, opening.WhichOneof("body")))
                if index < 2:
                    self.assertEqual(opening.state_write.WhichOneof("input"), "upload_bytes")
                    uploads[opening.request_id] = opening.state_write.upload_bytes
                    docs[opening.request_id] = bytearray()
                    part = await anext(requests)
                    trace.append((part.request_id, part.WhichOneof("body")))
                    self.assertEqual(part.upload_part.index, index)
                    docs[part.request_id].extend(part.upload_part.data)
            self.assertEqual(trace, [(1, "state_write"), (1, "upload_part"),
                                     (2, "state_write"), (1, "upload_part"), (3, "publish")])
            await context.write(response(opening, publish_ack=wire.PublishAck(queued=1)).SerializeToString())
            indices = {1: 2, 2: 0}
            next_id = 2
            while uploads:
                part = await anext(requests)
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
                wire.ServerFrame(delivery=wire.Delivery(sender="pub", json=b'{"delivered":true}')),
                wire.ServerFrame(request_id=2, result_part=wire.Chunk(index=1, data=b'0.1}', last=True)),
                wire.ServerFrame(request_id=1, result_part=wire.Chunk(index=1, data=b'\xa9"}', last=True)),
            ]
            for frame in script:
                await context.write(frame.SerializeToString())

        def write(peer, index):
            return peer.state_write([{"address": {"x": True}, "value": "é" * (CAP // 2 + index)}])

        async with self.router(scenario, part_bytes=CAP // 4) as peer, peer:
            one, two = write(peer, 1), write(peer, 2)
            publish = peer.publish({"event": 1})
            self.assertEqual((await publish.result()).queued, 1)
            deliveries = peer.deliveries()
            self.assertEqual(await anext(deliveries), wire.Delivery(sender="pub", json=b'{"delivered":true}'))
            self.assertEqual(await two.result(), {"value": Decimal("0.1")})
            self.assertEqual(await one.result(), {"value": "é"})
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
