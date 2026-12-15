from pathlib import Path
import unittest

from yami import router_link_next_pb2 as wire
from yami import router_link_pb2 as v1


MAX_FRAME = 8 * 1024 * 1024
GOLDEN = Path(__file__).resolve().parents[2] / "development/protocol/router_link_next_golden.txt"


class RouterLinkNextWireTests(unittest.TestCase):
    def test_parallel_service_and_enum_numbers(self):
        service = wire.DESCRIPTOR.services_by_name["RouterLink"]
        connect = service.methods_by_name["Connect"]
        self.assertEqual(v1.DESCRIPTOR.package, "yami.router.v1")
        self.assertEqual(service.full_name, "yami.router.v2.RouterLink")
        self.assertTrue(connect.client_streaming and connect.server_streaming)
        self.assertEqual(connect.input_type, wire.ClientFrame.DESCRIPTOR)
        self.assertEqual(connect.output_type, wire.ServerFrame.DESCRIPTOR)

        for enum, prefix, names in (
            (wire.ChangeStatus, "CHANGE_STATUS", "UNSPECIFIED OK NO_CHANGE NOT_FOUND"),
            (wire.CancelStatus, "CANCEL_STATUS", "UNSPECIFIED CANCELLED NOT_ACTIVE NOT_CANCELLABLE"),
            (wire.ErrorCode, "ERROR_CODE", "UNSPECIFIED INVALID_COMMAND INVALID_JSON INVALID_ADDRESS "
             "INVALID_MULTIPART CANCELLED TRANSFER_TIMEOUT FRAME_TOO_LARGE RESOURCE_EXHAUSTED INTERNAL"),
        ):
            self.assertEqual(enum.items(), [(f"{prefix}_{name}", i) for i, name in enumerate(names.split())])

    def test_frames_match_shared_golden_bytes(self):
        client, server = wire.ClientFrame, wire.ServerFrame
        edits = b'{"edits":[]}'
        frames = {
            "hello": client(hello=wire.Hello(participant="a", token="t")),
            "ready": server(ready=wire.Ready()),
            "add": client(request_id=125, subscription_change=wire.SubscriptionChange(add=b"true")),
            "remove": client(request_id=126, subscription_change=wire.SubscriptionChange(remove=b"true")),
            "replace": client(request_id=127, subscription_change=wire.SubscriptionChange(
                replace=wire.Replacement(old=b"true", new=b'{"x":true}'),
            )),
            "write_start": client(request_id=128, state_write=wire.StateWrite(upload_bytes=4)),
            "upload_first": client(request_id=128, upload_part=wire.Chunk(data=b'"\xc3')),
            "publish": client(request_id=129, publish=wire.Publish(json=b"true")),
            "upload_last": client(request_id=128, upload_part=wire.Chunk(index=1, data=b'\xa9"', last=True)),
            "delivery": server(delivery=wire.Delivery(sender="a", json=b"true")),
            "publish_ack": server(request_id=129, publish_ack=wire.PublishAck(queued=1, skipped=2)),
            "result_last": server(request_id=128, result_part=wire.Chunk(data=b"null", last=True)),
            "cancel": client(request_id=130, cancel=wire.Cancel(target_id=128)),
            "cancelled_error": server(request_id=128, request_error=wire.RequestError(code=wire.ERROR_CODE_CANCELLED)),
            "cancel_ack": server(request_id=130, cancel_ack=wire.CancelAck(status=wire.CANCEL_STATUS_CANCELLED)),
            "change_ack": server(request_id=127, change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_NO_CHANGE)),
            "read": client(request_id=131, state_read=wire.StateRead(json=b'{"addresses":[true]}')),
            "write_inline": client(request_id=132, state_write=wire.StateWrite(json=edits)),
            "delete": client(request_id=133, state_delete=wire.StateDelete(json=edits)),
        }
        golden = dict(line.split() for line in GOLDEN.read_text(encoding="ascii").splitlines())
        self.assertEqual(frames.keys(), golden.keys())
        for name, frame in frames.items():
            with self.subTest(name=name):
                encoded = bytes.fromhex(golden[name])
                self.assertEqual(frame.SerializeToString(), encoded)
                self.assertEqual(type(frame).FromString(encoded), frame)

    def assert_encoded_size(self, frame, size):
        self.assertEqual(frame.ByteSize(), size)
        self.assertEqual(len(frame.SerializeToString()), size)

    def test_complete_envelopes_hit_both_sides_of_the_frame_limit(self):
        for request_id, index, last, overhead in (
            (1, 0, True, 14), (127, 127, False, 14), (128, 128, True, 18),
            (2**64 - 1, 128, True, 26),
        ):
            for size in range(MAX_FRAME - 1, MAX_FRAME + 2):
                with self.subTest(request_id=request_id, size=size):
                    data = b'"' + b"a" * (size - overhead - 2) + b'"'
                    chunk = wire.Chunk(index=index, data=data, last=last)
                    self.assert_encoded_size(wire.ClientFrame(request_id=request_id, upload_part=chunk), size)
                    self.assert_encoded_size(wire.ServerFrame(request_id=request_id, result_part=chunk), size)

        data = b'"' + b"a" * (MAX_FRAME - 14) + b'"'
        self.assert_encoded_size(wire.ClientFrame(request_id=1, publish=wire.Publish(json=data)), MAX_FRAME)
        self.assert_encoded_size(wire.ServerFrame(delivery=wire.Delivery(sender="module", json=data)), MAX_FRAME + 6)
