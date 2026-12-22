"""Exercise interrupted Next transfers; server resource cleanup remains unmeasured."""

import argparse
import asyncio
import json
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory

import grpc

from check_next_transfer_gate import (
    CHANNEL, MAX_FRAME, OBSERVER, OWNER, address, json_bytes, load_fixture,
    readback, router_process, state_write_json, subscribe_wire, upload_frame,
    wait_marker, wire, wire_peer,
)


BURST_CHANNEL = address("transfer_gate", "endurance")
BURST_COUNT = 4
BURST_PAYLOAD = "x" * (1024 * 1024)
CYCLE_TIMEOUT = 20  # Below the router's 30-second transfer idle timeout.


async def receive_raw(peer):
    data = await peer.call.read()
    assert data is not grpc.aio.EOF, "observer Connect ended unexpectedly"
    return wire.ServerFrame.FromString(data)


async def observer(directory, interruptions):
    endpoint = (os.environ["YAMI_ADDRESS"] if sys.platform == "win32"
                else f'unix:{os.environ["YAMI_SOCKET"]}')
    async with wire_peer(endpoint, os.environ["YAMI_TOKEN"], OBSERVER) as peer:
        await subscribe_wire(peer, CHANNEL)
        (directory / "ready").touch()
        for cycle in range(1, interruptions + 1):
            delivery, _ = await peer.receive()
            assert delivery.HasField("delivery") and delivery.request_id == 0
            assert delivery.delivery.sender == OWNER
            assert json.loads(delivery.delivery.json) == {"transfer_gate": {"barrier": cycle}}
            generation = delivery.delivery.sender_generation
            # The parent saw the earlier PublishAck before any burst can race it.
            await wait_marker(directory, f"{cycle}.arm")
            for index in range(BURST_COUNT):
                payload = json_bytes({"transfer_gate": {"endurance": [cycle, index, BURST_PAYLOAD]}})
                request = await peer.send(publish=wire.Publish(json=payload))
                ack = await peer.expect(request, "publish_ack")
                assert (ack.queued, ack.skipped) == (1, 0), f"burst {index}: {ack}"
            (directory / f"{cycle}.queued").touch()
            while True:
                frame = await receive_raw(peer)
                assert frame.HasField("peer_changed"), "unexpected frame awaiting disconnect"
                presence = frame.peer_changed
                if presence.phase == wire.PHASE_DISCONNECTED:
                    assert (presence.peer.participant, presence.peer.generation) == (OWNER, generation)
                    (directory / f"{cycle}.{generation}.departed").touch()
                    break
        # Stay supervised until the parent has completed readback and stops the router.
        await peer.call.code()


async def interrupt(endpoint, token, directory, document, part_bytes, cycle):
    async with wire_peer(endpoint, token) as peer:
        await subscribe_wire(peer, BURST_CHANNEL)
        upload_id = await peer.send(state_write=wire.StateWrite(upload_bytes=len(document)))
        frame, size = upload_frame(upload_id, 0, document, 0, part_bytes)
        assert 0 < size < len(document), "the upload must remain incomplete"
        await peer.call.write(frame)
        request = await peer.send(publish=wire.Publish(json=json_bytes({"transfer_gate": {"barrier": cycle}})))
        ack = await peer.expect(request, "publish_ack")
        assert (ack.queued, ack.skipped) == (1, 0)
        (directory / f"{cycle}.arm").touch()
        await wait_marker(directory, f"{cycle}.queued")
        generation = peer.generation
        assert peer.call.cancel(), "Connect already ended before the intended interruption"
    # A generation-specific path also verifies that the observer saw the same session.
    await wait_marker(directory, f"{cycle}.{generation}.departed")
    return generation, upload_id, size


async def run(args, directory):
    fixture = load_fixture(args.corpus, args.profile)
    document = state_write_json(fixture.path, fixture.values[1])
    assert len(document) > MAX_FRAME
    modules = {OBSERVER: {
        "command": [sys.executable, "-E", "-s", "-B", str(Path(__file__).resolve()),
                    "_observer", str(directory), str(args.interruptions)],
        "access": {"subscribe": [CHANNEL], "publish": [BURST_CHANNEL]},
    }}
    async with router_process(args.router, directory, args.part_bytes, modules) as (endpoint, token):
        async with asyncio.timeout(args.timeout):
            await wait_marker(directory, "ready")
            await readback(endpoint, token, fixture, 0, seed=True)
            previous_generation = 0
            for cycle in range(1, args.interruptions + 1):
                try:
                    async with asyncio.timeout(CYCLE_TIMEOUT):
                        generation, upload_id, size = await interrupt(
                            endpoint, token, directory, document, args.part_bytes, cycle,
                        )
                    assert generation > previous_generation, "generation did not advance"
                    await readback(endpoint, token, fixture, 0)
                except Exception as error:
                    raise RuntimeError(f"endurance cycle {cycle} failed: {type(error).__name__}: {error}") from error
                previous_generation = generation
                print(json.dumps({"event": "functional_interruption", "cycle": cycle,
                                  "generation": generation, "upload_request_id": upload_id,
                                  "upload_part_data_bytes": size,
                                  "burst_queued": BURST_COUNT, "disconnected_observed": True,
                                  "readback_sha256": fixture.hashes[0]}), flush=True)


def main():
    if not __debug__:
        raise SystemExit("assertions must be enabled")
    if len(sys.argv) == 4 and sys.argv[1] == "_observer":
        asyncio.run(observer(Path(sys.argv[2]), int(sys.argv[3])))
        return
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("router", type=Path, help="matching prebuilt standalone executable")
    parser.add_argument("--scratch-parent", type=Path, required=True, help="existing private directory")
    parser.add_argument("--corpus", type=Path, required=True, help="generated corpus, read-only")
    parser.add_argument("--profile", choices=("M", "L"), default="M")
    parser.add_argument("--part-bytes", type=int, required=True, help="explicit upload and result target")
    parser.add_argument("--interruptions", type=int, default=100, help="1–99 for functional smoke only")
    parser.add_argument("--timeout", type=int, default=600, help="series timeout, excluding router cleanup")
    args = parser.parse_args()
    if sys.platform not in {"linux", "win32"}:
        parser.error("Linux or Windows is required")
    if not 1 <= args.part_bytes <= MAX_FRAME:
        parser.error("--part-bytes must be between 1 and 8388608")
    if not 1 <= args.interruptions <= 100 or args.timeout < 1:
        parser.error("--interruptions must be between 1 and 100 and --timeout must be positive")
    args.router = args.router.resolve(strict=True)
    args.corpus = args.corpus.resolve(strict=True)
    print(json.dumps({"event": "start", "profile": args.profile, "part_bytes": args.part_bytes,
                      "interruptions": args.interruptions, "server_cleanup": "unmeasured"}), flush=True)
    with TemporaryDirectory(prefix="next-end-", dir=args.scratch_parent.resolve(strict=True)) as directory:
        asyncio.run(run(args, Path(directory)))
    print(json.dumps({"event": "complete", "functional_interruptions": args.interruptions,
                      "router_stopped": True, "scratch_removed": True,
                      "server_cleanup": "unmeasured", "gate_result": "not_assessed"}), flush=True)


if __name__ == "__main__":
    main()
