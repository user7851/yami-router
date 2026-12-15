import json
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
