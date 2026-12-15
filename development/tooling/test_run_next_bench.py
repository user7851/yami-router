import asyncio
import json
import os
from types import SimpleNamespace

import grpc
import pytest

import run_next_bench as bench
from next_bench_memory import resident_memory
from summarize_next_bench_metrics import summarize
from yami import client_next, router_link_next_pb2 as wire


def test_state_observer_measures_frames_and_successful_json_decode():
    async def scenario():
        received = []
        peer = client_next.Peer("unused", "test", "unused")

        class Stream:
            async def read(self):
                return next(frames)

        frames = iter(wire.ServerFrame(request_id=5, result_part=wire.Chunk(
            index=index, last=bool(index), data=part,
        )).SerializeToString() for index, part in enumerate((b'{"ok":', b'true}')))
        peer._stream = Stream()
        request = client_next._Pending(client_next.Operation(peer, 5, None),
                                       wire.ClientFrame(state_read=wire.StateRead()), "result_part", False, None, None)
        request.started = True
        peer._pending[5] = request
        peer._state_observer = lambda *args: received.append(args)
        first = await peer._receive()
        assert received == [("part", 5, first.ByteSize(), False)]
        peer._correlate(first)
        assert not request.future.done()
        last = await peer._receive()
        peer._correlate(last)
        assert await request.operation.result() == {"ok": True}
        assert received[1:] == [("part", 5, last.ByteSize(), True), ("parsed", 5, 0, True)]

    asyncio.run(scenario())


@pytest.mark.parametrize("load,shared", [("P0", False), ("R0", False), ("RP", False), ("RWP", False),
                                        ("RWP", True), ("scalar", False)])
def test_benchmark_over_grpc(load, shared, monkeypatch):
    async def scenario():
        peers, tree, background, sent, state_writes = {}, {}, set(), [], []
        active = set()
        subscribed = asyncio.Event()
        profile = "L" if load == "scalar" else "M" if shared else "S"

        async def connect(requests, context):
            hello = (await anext(requests)).hello
            assert hello.token == "credential-not-in-rows"
            name = hello.participant
            generation = len(peers) + 1
            presence = wire.Presence(peer=wire.PeerRef(participant=name, generation=generation),
                                     phase=wire.PHASE_CONNECTED)
            queue = asyncio.Queue()
            for info, other in peers.values():
                other.put_nowait(wire.ServerFrame(peer_changed=presence))
            peers[name] = presence, queue
            queue.put_nowait(wire.ServerFrame(ready=wire.Ready(
                generation=generation, peers=[info for info, _ in peers.values()],
            )))

            def respond(request_id, **body):
                queue.put_nowait(wire.ServerFrame(request_id=request_id, **body))

            async def parts(request_id, result):
                data = bench.json_bytes({"results": [result]})
                for index, chunk in enumerate((data[:8], data[8:])):
                    respond(request_id, result_part=wire.Chunk(index=index, data=chunk, last=bool(index)))
                    await asyncio.sleep(0.001)

            async def read_requests():
                async for frame in requests:
                    kind = frame.WhichOneof("body")
                    if kind in ("subscription_change", "activate"):
                        respond(frame.request_id, change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_OK))
                        if kind == "subscription_change":
                            assert json.loads(frame.subscription_change.add) == bench.SUBSCRIPTION
                            subscribed.set()
                        else:
                            active.add(name)
                            presence.phase = wire.PHASE_ACTIVE
                            for _, other in peers.values():
                                other.put_nowait(wire.ServerFrame(peer_changed=presence))
                    elif kind == "state_write":
                        edit, = json.loads(frame.state_write.json)["edits"]
                        tree[bench.json_bytes(edit["address"])] = edit["value"]
                        state_writes.append(edit["value"])
                        task = asyncio.create_task(parts(frame.request_id, {"status": "ok"}))
                        background.add(task)
                        task.add_done_callback(background.discard)
                    elif kind == "state_read":
                        path, = json.loads(frame.state_read.json)["addresses"]
                        value = tree[bench.json_bytes(path)]
                        task = asyncio.create_task(parts(frame.request_id, {"status": "ok", "value": value}))
                        background.add(task)
                        task.add_done_callback(background.discard)
                    elif kind == "publish":
                        assert subscribed.is_set() and {name, "subscriber"} <= active
                        payload = frame.publish.json
                        assert len(payload) == 256
                        seq = json.loads(payload)["next_bench"]["sample"]["seq"]
                        sent.append(seq)
                        respond(frame.request_id, publish_ack=wire.PublishAck(queued=1))
                        delivery = wire.ServerFrame(delivery=wire.Delivery(
                            sender=name, sender_generation=generation, json=payload,
                        ))
                        peers["subscriber"][1].put_nowait(delivery)
                        if seq == 6:
                            peers["subscriber"][1].put_nowait(delivery)
                    else:
                        raise AssertionError(kind)

            reader = asyncio.create_task(read_requests())
            try:
                while True:
                    pending = asyncio.create_task(queue.get())
                    try:
                        await asyncio.wait((pending, reader), return_when=asyncio.FIRST_COMPLETED)
                        if reader.done():
                            await reader
                            return
                        await context.write(pending.result().SerializeToString())
                    finally:
                        pending.cancel()
            finally:
                reader.cancel()
                await asyncio.gather(reader, return_exceptions=True)

        server = grpc.aio.server()
        server.add_generic_rpc_handlers((grpc.method_handlers_generic_handler("yami.router.v2.RouterLink", {
            "Connect": grpc.stream_stream_rpc_method_handler(connect, request_deserializer=wire.ClientFrame.FromString),
        }),))
        endpoint = f"127.0.0.1:{server.add_insecure_port('127.0.0.1:0')}"
        await server.start()
        roles = bench.role_map(load, shared)
        for role in set(roles.values()):
            monkeypatch.setenv(f"YAMI_BENCH_{role.upper()}_PARTICIPANT", role)
            monkeypatch.setenv(f"YAMI_BENCH_{role.upper()}_TOKEN", "credential-not-in-rows")
        values = ("synthetic A", "synthetic B") if load == "scalar" else ([{"v": "A"}], [{"v": "B"}])
        corpus = {name: bench.Fixture(bench.address("fixture", name), values,
                                     tuple(bench.digest(bench.json_bytes(value)) for value in values))
                  for name in ("S", "M", "L")}
        args = SimpleNamespace(load=load, shared=shared, profile=profile, endpoint=endpoint,
                               part_bytes=65536, seed=True, router_pid=os.getpid(), warmup=2, count=6)
        try:
            async with asyncio.timeout(5):
                rows = await bench.benchmark(args, corpus, {"kind": "run"})
        finally:
            await server.stop(None)
            await asyncio.gather(*background)
        identity = dict(os="synthetic", profile=profile, load=load, part_bytes=args.part_bytes,
                        variant="test", repeat=1)
        lines = [json.dumps(identity | row) for row in rows]
        assert "credential-not-in-rows" not in "".join(lines)
        report, = summarize(lines)["cells"]
        assert report["repeats"][0]["memory"]["router"]["idle_bytes"] > 0
        for row in rows:
            if row.get("op") in ("read", "write"):
                assert row["status"] == "ok"
                assert row["parts"] == 2
                assert len(row["request_frame_bytes"]) == 1
                assert row["wire_bytes"] == sum(row["frame_bytes"])
            if row.get("op") == "read":
                assert 0 < row["first_ns"] < row["last_part_ns"] <= row["elapsed_ns"]
        if load in bench.LOADED:
            assert sent == list(range(8))
            delivery = report["repeats"][0]["operations"]["publish_delivery"]
            assert delivery["counts"]["duplicate"] == 1
            assert delivery["counts"]["ok"] == 5
            assert len(peers) == len(set(roles.values()))
        if load in ("RWP", "scalar"):
            writes = state_writes[3:]
            assert len(writes) >= 2
            assert all(value == values[(index + 1) % 2] for index, value in enumerate(writes))

    asyncio.run(scenario())


def test_sample_local_process_and_fail_for_missing_pid():
    with resident_memory(os.getpid()) as sample:
        rss, hwm = sample()
        assert 0 < rss <= hwm
    with pytest.raises(OSError):
        with resident_memory(0x7FFFFFFF) as sample:
            sample()
