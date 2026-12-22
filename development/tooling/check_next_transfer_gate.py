"""Exercise standalone Next transfer sequencing and full protobuf frame limits."""

import argparse
import asyncio
from contextlib import aclosing, asynccontextmanager
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
from tempfile import TemporaryDirectory

import grpc

from yami import router_link_next_pb2 as wire
from yami.client import MAX_FRAME, Peer, encode

from run_next_bench import address, digest, fixtures, json_bytes, verify_read


OWNER = "transfer-gate-owner"
OBSERVER = "observer"
CHANNEL = address("transfer_gate", "barrier")
CONNECT = "/yami.router.v2.RouterLink/Connect"
WRITE_OK = {"results": [{"status": "ok"}]}


@asynccontextmanager
async def router_process(binary, directory, part_bytes, modules):
    token = secrets.token_hex(32)
    journal = directory / "router.jsonl"
    settings = {"journal": str(journal), "owner": OWNER, "token": token, "modules": modules}
    if part_bytes is not None:
        settings["result_part_bytes"] = part_bytes
    windows = sys.platform == "win32"
    if not windows:
        socket = directory / "router.sock"
        assert len(os.fsencode(socket)) < 108, "use a shorter scratch directory for the UDS"
        settings["socket"] = str(socket)
    process = await asyncio.create_subprocess_exec(
        str(binary), *([] if windows else [str(os.getpid())]),
        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        **({"creationflags": subprocess.CREATE_NO_WINDOW} if windows else {"start_new_session": True}),
    )
    try:
        process.stdin.write(json_bytes(settings) + b"\n")
        await process.stdin.drain()
        if not windows:
            process.stdin.close()
        ready = await asyncio.wait_for(process.stdout.readline(), 10)
        if windows:
            match = re.fullmatch(rb"ready (127\.0\.0\.1:[0-9]+)\r?\n", ready)
            assert match, "router did not report Windows readiness"
            endpoint = match[1].decode("ascii")
        else:
            assert ready == b"ready\n", "router did not report Linux readiness"
            endpoint = f"unix:{socket}"
        yield endpoint, token
    finally:
        process.stdin.close()
        if not windows and process.returncode is None:
            try:
                process.terminate()
            except ProcessLookupError:
                pass
        try:
            await asyncio.wait_for(process.wait(), 10)
        except TimeoutError:
            try:
                process.kill()
            except ProcessLookupError:
                pass
            await process.wait()
            raise
    assert process.returncode == 0
    assert json.loads(journal.read_bytes().splitlines()[-1])["action"] == "router.stop"


class WirePeer:
    """Local wire sequencing only; no automatic sending or response draining."""

    def __init__(self, call):
        self.call = call
        self.id = 0

    async def send(self, **body):
        self.id += 1
        await self.call.write(wire.ClientFrame(request_id=self.id, **body).SerializeToString())
        return self.id

    async def receive(self):
        while True:
            data = await self.call.read()
            assert data is not grpc.aio.EOF, "unexpected Connect EOF"
            frame = wire.ServerFrame.FromString(data)
            if not frame.HasField("peer_changed"):
                return frame, len(data)

    async def expect(self, request_id, body):
        frame, _ = await self.receive()
        assert (frame.request_id, frame.WhichOneof("body")) == (request_id, body), (
            request_id, body, frame.request_id, frame.WhichOneof("body"),
        )
        return getattr(frame, body)


@asynccontextmanager
async def wire_peer(endpoint, token, participant=OWNER):
    async with grpc.aio.insecure_channel(endpoint, options=(
        ("grpc.default_authority", "localhost"), ("grpc.enable_retries", 0),
        ("grpc.max_send_message_length", MAX_FRAME + 1),
        ("grpc.max_receive_message_length", MAX_FRAME + 1),
    ), compression=grpc.Compression.NoCompression) as channel:
        connect = channel.stream_stream(CONNECT)
        try:
            hello = wire.ClientFrame(hello=wire.Hello(participant=participant, token=token)).SerializeToString()
            # Public Peer closes by cancellation; the old generation can still
            # be departing. Retry admission only, before submitting any work.
            while True:
                call = connect()
                peer = WirePeer(call)
                try:
                    await call.write(hello)
                    peer.generation = (await peer.expect(0, "ready")).generation
                    break
                except grpc.aio.AioRpcError as error:
                    if error.code() != grpc.StatusCode.ALREADY_EXISTS:
                        raise
                    call.cancel()
                    await asyncio.sleep(0.01)
            yield peer
        finally:
            call.cancel()


async def subscribe_wire(peer, selector):
    change = wire.SubscriptionChange(add=json_bytes(selector))
    request = await peer.send(subscription_change=change)
    assert (await peer.expect(request, "change_ack")).status == wire.CHANGE_STATUS_OK


def edits(path, value):
    return [{"address": path, "value": value}]


def state_write_json(path, value):
    return encode({"edits": edits(path, value)}, ensure_ascii=False)


def upload_frame(request, index, document, offset, target):
    size = min(target, len(document) - offset)
    frame = wire.ClientFrame(request_id=request, upload_part=wire.Chunk(index=index))
    chunk = frame.upload_part
    chunk.data = document[offset:offset + size]
    chunk.last = offset + size == len(document)
    excess = frame.ByteSize() - MAX_FRAME
    if excess > 0:
        size -= excess
        chunk.data = document[offset:offset + size]
        chunk.last = False
    assert size > 0 and frame.ByteSize() <= MAX_FRAME
    return frame.SerializeToString(), size


async def result(peer, request):
    data = bytearray()
    index = 0
    while True:
        chunk = await peer.expect(request, "result_part")
        assert chunk.index == index and chunk.data
        data.extend(chunk.data)
        if chunk.last:
            return json.loads(data)
        index += 1


async def wait_marker(directory, name):
    while not (directory / name).exists():
        await asyncio.sleep(0.01)


def publication(phase):
    return {"transfer_gate": {"barrier": phase}}


async def observer(directory, corpus, profile, payload_bytes=None):
    fixture = load_fixture(corpus, profile)
    if payload_bytes is not None:
        fixture = payload_fixture(payload_bytes)
    endpoint = os.environ["YAMI_ADDRESS"] if sys.platform == "win32" else f'unix:{os.environ["YAMI_SOCKET"]}'
    async with Peer(endpoint, os.environ["YAMI_PARTICIPANT"], os.environ["YAMI_TOKEN"]) as peer:
        async with aclosing(peer.deliveries()) as deliveries:
            assert (await peer.subscribe(CHANNEL).result()).status == wire.CHANGE_STATUS_OK
            (directory / "ready").touch()
            for phase in ("abort", "commit", "snapshot"):
                delivery = await anext(deliveries)
                assert delivery.sender == OWNER and json.loads(delivery.json) == publication(phase)
                if phase == "snapshot":
                    assert await peer.state_write(edits(fixture.path, fixture.values[0])).result() == WRITE_OK
                (directory / phase).touch()
            await peer.closed.wait()


async def readback(endpoint, token, fixture, revision, *, seed=False):
    async with Peer(endpoint, OWNER, token) as peer:
        if seed:
            assert await peer.state_write(edits(fixture.path, fixture.values[revision])).result() == WRITE_OK
        verify_read(await peer.state_read([fixture.path]).result(), (fixture.hashes[revision],))


async def close_wire(peer):
    await peer.call.done_writing()
    while (data := await peer.call.read()) is not grpc.aio.EOF:
        assert wire.ServerFrame.FromString(data).HasField("peer_changed"), "unexpected terminal after client EOF"
    assert await peer.call.code() == grpc.StatusCode.OK


async def gated_upload(endpoint, token, directory, document, target, *, commit):
    phase = "commit" if commit else "abort"
    async with wire_peer(endpoint, token) as peer:
        request = await peer.send(state_write=wire.StateWrite(upload_bytes=len(document)))
        frame, offset = upload_frame(request, 0, document, 0, target)
        assert offset < len(document)
        await peer.call.write(frame)
        publication_id = await peer.send(publish=wire.Publish(json=json_bytes(publication(phase))))
        ack = await peer.expect(publication_id, "publish_ack")
        assert (ack.queued, ack.skipped) == (1, 0)
        await wait_marker(directory, phase)
        if commit:
            index = 1
            while offset < len(document):
                frame, size = upload_frame(request, index, document, offset, target)
                await peer.call.write(frame)
                offset += size
                index += 1
            assert await result(peer, request) == WRITE_OK
        await close_wire(peer)


async def gated_snapshot(endpoint, token, directory, fixture, slow_reader_ms):
    async with wire_peer(endpoint, token) as peer:
        await subscribe_wire(peer, CHANNEL)
        document = encode({"addresses": [fixture.path]}, ensure_ascii=False)
        request = await peer.send(state_read=wire.StateRead(json=document))
        first = await peer.expect(request, "result_part")
        assert first.index == 0 and first.data and not first.last

        # Do not consume more responses until the other Peer has seen the
        # publication and committed its edit. gRPC may already buffer frames.
        payload = json_bytes(publication("snapshot"))
        publication_id = await peer.send(publish=wire.Publish(json=payload))
        await wait_marker(directory, "snapshot")
        data = bytearray(first.data)
        index = 1
        delivered = acknowledged = finished = False
        while not (finished and acknowledged):
            if slow_reader_ms:
                await asyncio.sleep(slow_reader_ms / 1000)
            frame, _ = await peer.receive()
            body = frame.WhichOneof("body")
            if body == "delivery":
                assert not delivered, "duplicate same-Connect Delivery"
                delivery = frame.delivery
                assert (frame.request_id, delivery.sender, delivery.sender_generation, delivery.json) == (
                    0, OWNER, peer.generation, payload,
                )
                delivered = True
            elif body == "publish_ack":
                assert not acknowledged and frame.request_id == publication_id
                assert (frame.publish_ack.queued, frame.publish_ack.skipped) == (2, 0)
                acknowledged = True
            else:
                assert body == "result_part" and frame.request_id == request and not finished, body
                chunk = frame.result_part
                assert chunk.index == index and chunk.data
                index += 1
                data.extend(chunk.data)
                if chunk.last:
                    finished = True
        assert delivered and finished, "same-Connect Delivery and final ResultPart are both required"
        verify_read(json.loads(data), (fixture.hashes[1],))
        await close_wire(peer)


def load_fixture(corpus, profile):
    if profile == "scalar":
        return fixtures(corpus, "L", "scalar")[0]["L"]
    return fixtures(corpus, profile, "F")[0][profile]


def payload_fixture(size):
    from run_next_bench import Fixture
    import hashlib
    path = address("transfer_gate", "payload", str(size))
    base = len(state_write_json(path, ""))
    values = ("A" * (size - base), "B" * (size - base))
    assert all(len(state_write_json(path, value)) == size for value in values)
    return Fixture(path, values, tuple(hashlib.sha256(json_bytes(v)).hexdigest() for v in values))


async def scenario_f(args, directory):
    fixture = payload_fixture(args.payload_bytes) if args.payload_bytes else load_fixture(args.corpus, args.profile)
    document = state_write_json(fixture.path, fixture.values[1])
    if args.payload_bytes:
        assert len(document) == args.payload_bytes
        print(f"payload_bytes={len(document)} parts={-(-len(document) // args.part_bytes)} part_bytes={args.part_bytes}", flush=True)
    else:
        assert len(document) > MAX_FRAME
    modules = {OBSERVER: {
        "command": [sys.executable, "-B", str(Path(__file__).resolve()), "_observer",
                    str(directory), str(args.corpus), args.profile,
                    *([str(args.payload_bytes)] if args.payload_bytes else [])],
        "access": {"subscribe": [CHANNEL]},
    }}
    async with router_process(args.router, directory, args.part_bytes, modules) as (endpoint, token):
        await wait_marker(directory, "ready")
        target = args.part_bytes if args.part_bytes is not None else 64 * 1024
        await readback(endpoint, token, fixture, 0, seed=True)
        neighbor = address("transfer_gate", "neighbor", str(args.payload_bytes)) if args.payload_bytes else None
        if neighbor:
            async with Peer(endpoint, OWNER, token) as seed_peer:
                assert await seed_peer.state_write(edits(neighbor, {"sentinel": "neighbor-kept"})).result() == WRITE_OK
        await gated_upload(endpoint, token, directory, document, target, commit=False)
        await readback(endpoint, token, fixture, 0)
        await gated_upload(endpoint, token, directory, document, target, commit=True)
        await readback(endpoint, token, fixture, 1)
        if neighbor:
            async with Peer(endpoint, OWNER, token) as verify_peer:
                result = (await verify_peer.state_read([neighbor]).result())["results"]
                assert result == [{"status": "ok", "value": {"sentinel": "neighbor-kept"}}]
        await gated_snapshot(endpoint, token, directory, fixture, args.slow_reader_ms)
        await readback(endpoint, token, fixture, 0)
        print("F: abort preserved A; commit B; same-Connect Delivery overlapped held snapshot; B then A readbacks")

def sized_json(target, measure, document):
    # The nested protobuf length varints have a constant width in this range.
    padding = MAX_FRAME - 256
    seed = document("x" * padding)
    payload = document("x" * (padding + target - measure(seed)))
    assert measure(payload) == target, "fixture does not hit requested protobuf bytes"
    return payload


def boundary_write(request_id, size):
    path = {"boundary": True}

    def input_size(payload):
        command = wire.StateWrite(json=payload)
        return wire.ClientFrame(request_id=request_id, state_write=command).ByteSize()

    return sized_json(size, input_size, lambda value: state_write_json(path, value))


async def check_limits(binary, directory):
    async with router_process(binary, directory, None, {}) as (endpoint, token):
        async with wire_peer(endpoint, token) as peer:
            await subscribe_wire(peer, CHANNEL)

            def delivery_size(payload):
                return wire.ServerFrame(delivery=wire.Delivery(
                    sender=OWNER, sender_generation=peer.generation, json=payload,
                )).ByteSize()

            for size in (MAX_FRAME - 1, MAX_FRAME, MAX_FRAME + 1):
                payload = sized_json(size, delivery_size, lambda value: json_bytes(publication(value)))
                command = wire.Publish(json=payload)
                assert wire.ClientFrame(request_id=peer.id + 1, publish=command).ByteSize() <= MAX_FRAME
                request = await peer.send(publish=command)
                if size > MAX_FRAME:
                    assert (await peer.expect(request, "request_error")).code == wire.ERROR_CODE_FRAME_TOO_LARGE
                    continue
                # Delivery and ack are independent frames; accept either order.
                seen = set()
                for _ in range(2):
                    frame, measured = await peer.receive()
                    body = frame.WhichOneof("body")
                    assert body not in seen
                    seen.add(body)
                    if body == "delivery":
                        assert measured == size and frame.request_id == 0
                        assert (frame.delivery.sender, frame.delivery.sender_generation, frame.delivery.json) == (
                            OWNER, peer.generation, payload,
                        )
                    else:
                        assert body == "publish_ack" and frame.request_id == request
                        assert (frame.publish_ack.queued, frame.publish_ack.skipped) == (1, 0)

            for size in (MAX_FRAME - 1, MAX_FRAME, MAX_FRAME + 1):
                payload = boundary_write(peer.id + 1, size)
                try:
                    request = await peer.send(state_write=wire.StateWrite(json=payload))
                    if size <= MAX_FRAME:
                        assert await result(peer, request) == WRITE_OK
                        committed = json.loads(payload)["edits"][0]["value"]
                    else:
                        await peer.receive()
                        raise AssertionError("oversized inbound envelope returned a response")
                except grpc.aio.AioRpcError as error:
                    assert size == MAX_FRAME + 1 and error.code() == grpc.StatusCode.OUT_OF_RANGE, error.code()
        async with Peer(endpoint, OWNER, token) as verifier:
            stored = (await verifier.state_read([{"boundary": True}]).result())["results"]
            assert stored == [{"status": "ok", "value": committed}]
    print(f"Frames: {MAX_FRAME - 1}, {MAX_FRAME}, {MAX_FRAME + 1} protobuf bytes in each direction; "
          "inbound oversize OUT_OF_RANGE without commit; outbound oversize FRAME_TOO_LARGE without delivery")


async def run(args, directory):
    async with asyncio.timeout(args.timeout):
        if args.check == "f":
            await scenario_f(args, directory)
        else:
            await check_limits(args.router, directory)


def main():
    if len(sys.argv) in (5, 6) and sys.argv[1] == "_observer":
        asyncio.run(observer(Path(sys.argv[2]), Path(sys.argv[3]), sys.argv[4], int(sys.argv[5]) if len(sys.argv) == 6 else None))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("router", type=Path, help="matching prebuilt standalone executable")
    parser.add_argument("check", choices=("f", "frames"))
    parser.add_argument("--scratch-parent", type=Path, required=True, help="existing private scratch parent")
    parser.add_argument("--corpus", type=Path, help="generated corpus directory (required for f; read-only)")
    parser.add_argument("--profile", choices=("M", "L", "scalar"), default="M")
    parser.add_argument("--part-bytes", type=int, help="result and upload target; omit for server default")
    parser.add_argument("--payload-bytes", type=int, help="exact JSON upload payload size; requires 65536-byte parts")
    parser.add_argument("--slow-reader-ms", type=int, default=0, help="optional delay between reads after the barrier")
    parser.add_argument("--timeout", type=int, default=120, help="overall case timeout in seconds (excludes cleanup)")
    args = parser.parse_args()
    if not __debug__:
        parser.error("assertions must be enabled")
    if sys.platform not in {"linux", "win32"}:
        parser.error("Linux or Windows is required")
    if args.check == "f" and args.corpus is None:
        parser.error("f requires --corpus")
    if args.check == "frames" and (args.corpus is not None or args.part_bytes is not None or args.slow_reader_ms):
        parser.error("--corpus, --part-bytes and --slow-reader-ms apply only to f")
    if args.part_bytes is not None and not 1 <= args.part_bytes <= MAX_FRAME:
        parser.error("--part-bytes must be between 1 and 8388608")
    if args.payload_bytes is not None and (args.check != "f" or args.part_bytes != 65536 or not 65536 < args.payload_bytes <= 2 * 1024 * 1024):
        parser.error("--payload-bytes requires f, 65536-byte parts, and payload >64 KiB up to 2 MiB")
    args.router = args.router.resolve(strict=True)
    if args.corpus is not None:
        args.corpus = args.corpus.resolve(strict=True)
    with TemporaryDirectory(prefix="next-gate-", dir=args.scratch_parent.resolve(strict=True)) as directory:
        asyncio.run(run(args, Path(directory)))


if __name__ == "__main__":
    main()
