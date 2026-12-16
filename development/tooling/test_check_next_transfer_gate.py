import asyncio
from contextlib import asynccontextmanager
import json
from types import SimpleNamespace
from unittest.mock import Mock

import pytest

import check_next_transfer_gate as gate
from yami import router_link_next_pb2 as wire
from yami.client import Peer


def test_multipart_upload_uses_peer_state_write_document(monkeypatch):
    path = {"transfer_gate": {"fixture": True}}
    value = ["первая", 'quote" and newline\n']
    peer = Peer("unused", "test", "unused")
    submit = Mock()
    monkeypatch.setattr(peer, "_submit", submit)
    peer.state_write([{"address": path, "value": value}])
    canonical = submit.call_args.kwargs["write_data"]
    assert canonical == submit.call_args.args[0].state_write.json

    document = gate.state_write_json(path, value)
    assert document == canonical
    offset = 0
    index = 0
    parts = []
    while offset < len(document):
        data, size = gate.upload_frame(128, index, document, offset, 17)
        frame = wire.ClientFrame.FromString(data)
        offset += size
        assert frame.request_id == 128 and frame.upload_part.index == index
        assert frame.upload_part.last == (offset == len(document))
        parts.append(frame.upload_part.data)
        index += 1

    assert len(parts) > 1
    assert b"".join(parts) == canonical
    assert json.loads(b"".join(parts)) == {"edits": [{"address": path, "value": value}]}


@pytest.mark.parametrize("delivery_first", [True, False])
def test_snapshot_accepts_either_delivery_result_observation_order(monkeypatch, tmp_path, delivery_first):
    payload = gate.json_bytes(gate.publication("snapshot"))
    request = 2
    publication_request = 3
    first = wire.ServerFrame(request_id=request, result_part=wire.Chunk(index=0, data=b'{"results":['))
    final = wire.ServerFrame(
        request_id=request,
        result_part=wire.Chunk(index=1, data=b'{"status":"ok"}]}', last=True),
    )
    delivery = wire.ServerFrame(
        delivery=wire.Delivery(sender=gate.OWNER, sender_generation=7, json=payload),
    )
    ack = wire.ServerFrame(
        request_id=1,
        change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_OK),
    )
    publish_ack = wire.ServerFrame(
        request_id=publication_request,
        publish_ack=wire.PublishAck(queued=2, skipped=0),
    )

    class FakePeer:
        generation = 7

        def __init__(self):
            self.frames = iter(([delivery, final] if delivery_first else [final, delivery]) + [publish_ack])

        async def send(self, **body):
            if "subscription_change" in body:
                return 1
            return request if "state_read" in body else publication_request

        async def expect(self, request_id, body):
            if body == "change_ack":
                assert request_id == 1
                return ack.change_ack
            assert (request_id, body) == (request, "result_part")
            return first.result_part

        async def receive(self):
            return next(self.frames), 0

    peer = FakePeer()

    @asynccontextmanager
    async def fake_wire_peer(*args, **kwargs):
        yield peer

    async def no_wait(*args):
        return None

    monkeypatch.setattr(gate, "wire_peer", fake_wire_peer)
    monkeypatch.setattr(gate, "wait_marker", no_wait)
    monkeypatch.setattr(gate, "close_wire", no_wait)
    monkeypatch.setattr(gate, "verify_read", lambda value, hashes: (value, hashes))

    fixture = SimpleNamespace(path={"snapshot": True}, hashes=("A", "B"))
    asyncio.run(gate.gated_snapshot("unused", "unused", tmp_path, fixture, 0))


@pytest.mark.parametrize("delta", [-1, 0, 1])
def test_inline_boundary_is_an_edits_object_at_exact_serialized_size(delta):
    size = gate.MAX_FRAME + delta
    request_id = 128  # Include a multi-byte request-ID varint in the envelope.
    document = gate.boundary_write(request_id, size)
    frame = wire.ClientFrame(request_id=request_id, state_write=wire.StateWrite(json=document))
    assert len(frame.SerializeToString()) == size
    decoded = json.loads(document)
    assert set(decoded) == {"edits"}
    edit, = decoded["edits"]
    assert edit == {"address": {"boundary": True}, "value": "x" * len(edit["value"])}
