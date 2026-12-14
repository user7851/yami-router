"""Check connection-scoped state and access on the same router instance."""

import asyncio
from contextlib import aclosing
import json
from pathlib import Path
import sys
import tempfile

from yami.cli import launch
from yami.client import Peer


async def next_frame(events, kind, matches=lambda _: True):
    async for frame in events:
        if frame.HasField(kind):
            body = getattr(frame, kind)
            if matches(body):
                return body
    raise AssertionError(f"connection ended while waiting for {kind}")


async def send_status(peer, status):
    result, = await peer.publish([("reconnect.status", status)])
    assert (result.outcome, result.queued) == ("accepted", 1), result


async def expect_status(events, status):
    event = await next_frame(events, "event", lambda e: e.message.type == "reconnect.status")
    assert (event.sender, json.loads(event.message.json)) == ("worker", status), event
    return event.generation


async def worker(reconnect_gate):
    async with asyncio.timeout(10):
        async with Peer.from_env(subscriptions=["reconnect.old"]) as first:
            initial = next(p for p in first.snapshot.participants if p.id == "worker")
            assert not first.snapshot.variables
            update = await first.set_variable("reconnect.transient", "first")
            assert update.outcome == "accepted", update
            async with aclosing(first.events()) as events:
                event = await next_frame(events, "event")
                assert event.message.type == "reconnect.old", event

        # Let the owner observe the disconnect before sending a second Hello.
        while not reconnect_gate.exists():
            await asyncio.sleep(0.01)

        async with Peer.from_env() as second:
            current = next(p for p in second.snapshot.participants if p.id == "worker")
            assert current.connected and current.generation > initial.generation, current
            snapshot = [(v.name, v.owner, json.loads(v.json)) for v in second.snapshot.variables]
            assert snapshot == [("reconnect.visible", "cli", "fresh")], snapshot
            async with aclosing(second.events()) as events:
                await send_status(second, "connected")
                await next_frame(events, "variable", lambda v: v.name == "reconnect.visible")
                update = await second.subscribe("reconnect.next.*")
                assert update.outcome == "accepted", update
                await send_status(second, "subscribed")
                event = await next_frame(events, "event")
                assert (event.sender, event.message.type, json.loads(event.message.json)) == (
                    "cli", "reconnect.next.allowed", "second",
                ), event
            await send_status(second, "done")


async def reconnect(binary, directory):
    gate = directory / "reconnect"
    modules = {
        "worker": {
            "command": [sys.executable, str(Path(__file__).resolve()), "--worker", str(gate)],
            "access": {
                "publish": ["reconnect.status"],
                "subscribe": ["reconnect.old", "reconnect.next.allowed"],
                "read_variables": ["reconnect.visible"],
            },
        },
    }
    async with launch(binary, directory / "reconnect.jsonl", modules,
                      subscriptions=["reconnect.status"]) as owner:
        async with asyncio.timeout(10), aclosing(owner.events()) as events:
            transient = await next_frame(
                events, "variable", lambda v: v.name == "reconnect.transient",
            )
            assert transient.owner == "worker" and json.loads(transient.json) == "first"
            for name in ("reconnect.visible", "reconnect.private"):
                update = await owner.set_variable(name, "fresh", instance_lifetime=True)
                assert update.outcome == "accepted", update
            old, = await owner.publish([("reconnect.old", "first")])
            assert (old.outcome, old.queued) == ("accepted", 1), old
            disconnected = await next_frame(
                events, "participant", lambda p: p.id == "worker" and not p.connected,
            )
            assert disconnected.generation == transient.generation
            expired = await next_frame(
                events, "variable", lambda v: v.name == transient.name and v.removed,
            )
            assert (expired.owner, expired.generation) == (transient.owner, transient.generation)
            gate.touch()

            generation = await expect_status(events, "connected")
            assert generation > disconnected.generation
            outcomes = await owner.publish([
                ("reconnect.old", "stale subscription"),
                ("reconnect.next.allowed", "before subscribing"),
            ])
            # Acknowledgments give deterministic negative delivery checks.
            assert [(o.outcome, o.queued, o.skipped) for o in outcomes] == [
                ("accepted", 0, 0), ("accepted", 0, 0),
            ], outcomes
            update = await owner.set_variable(
                "reconnect.visible", "subscribe now", instance_lifetime=True,
            )
            assert update.outcome == "accepted", update
            subscribed = await expect_status(events, "subscribed")
            assert subscribed == generation
            outcomes = await owner.publish([
                ("reconnect.next.denied", "outside grants"),
                ("reconnect.next.allowed", "second"),
            ])
            assert [(o.outcome, o.queued, o.skipped) for o in outcomes] == [
                ("accepted", 0, 0), ("accepted", 1, 0),
            ], outcomes
            done = await expect_status(events, "done")
            assert done == generation


async def main(binary):
    with tempfile.TemporaryDirectory(prefix="yami-reconnect-") as directory:
        await reconnect(Path(binary).resolve(), Path(directory))
    print("Yami reconnect smoke passed")


if __name__ == "__main__":
    if sys.argv[1] == "--worker":
        asyncio.run(worker(Path(sys.argv[2])))
    else:
        asyncio.run(main(sys.argv[1]))
