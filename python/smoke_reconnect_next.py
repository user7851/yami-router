"""Check connection-scoped subscriptions and router-scoped state on Next."""

import asyncio
from contextlib import aclosing
from pathlib import Path
import sys

from yami import router_link_next_pb2 as wire
from yami._worker_next import peer_from_env

from smoke_next_common import (change, channel, denied, expect_delivery, expect_value, owner,
                               publish, run_smoke, state, wait_file, wait_presence, write)
from smoke_next_boundary import read_journal


OLD = "reconnect.old"
ALLOWED = "reconnect.allowed"
DENIED = "reconnect.denied"
STATUS = "reconnect.status"
VALUE = "reconnect.value"
SAVED = {"from": "first connection", "values": [1, None, "é"]}


async def worker(reconnect_gate, subscribe_gate, finish_gate):
    async with asyncio.timeout(15):
        async with peer_from_env() as first, aclosing(first.deliveries()) as deliveries:
            first_generation = first.generation
            assert await state(first, VALUE) == {"status": "not_found"}
            await write(first, VALUE, SAVED)
            await change(first.subscribe(channel(OLD)))
            await change(first.activate())
            cli = await wait_presence(first, "cli", wire.PHASE_ACTIVE)
            await expect_delivery(deliveries, cli.peer, OLD, "first")

        await wait_file(reconnect_gate)
        async with peer_from_env() as second, aclosing(second.deliveries()) as deliveries:
            assert second.generation > first_generation
            await expect_value(second, VALUE, SAVED)
            await change(second.activate())
            cli = await wait_presence(second, "cli", wire.PHASE_ACTIVE)
            await publish(second, STATUS, "connected", 1)
            await wait_file(subscribe_gate)
            await denied(second.subscribe(channel(DENIED)))
            await change(second.subscribe(channel(ALLOWED)))
            await publish(second, STATUS, "subscribed", 1)
            await expect_delivery(deliveries, cli.peer, ALLOWED, "second")
            await publish(second, STATUS, "done", 1)
            await wait_file(finish_gate)


async def expect_worker_subscription(peer, name=None):
    mirror = await state(peer, "router.subscriptions")
    assert mirror["status"] == "ok", mirror
    assert mirror["value"].get("worker", []) == ([channel(name)] if name else []), mirror


async def smoke(binary, directory):
    reconnect_gate, subscribe_gate, finish_gate = (directory / name for name in ("reconnect", "subscribe", "finish"))
    command = [sys.executable, str(Path(__file__).resolve()), "--worker",
               str(reconnect_gate), str(subscribe_gate), str(finish_gate)]
    modules = {"worker": {"command": command, "access": {
        "publish": [channel(STATUS)], "subscribe": [channel(OLD), channel(ALLOWED)],
    }}}
    journal = directory / "reconnect.jsonl"
    async with owner(binary, journal, modules, subscriptions=[channel(STATUS)]) as peer:
        async with asyncio.timeout(15), aclosing(peer.deliveries()) as deliveries:
            await change(peer.activate())
            first = await wait_presence(peer, "worker", wire.PHASE_ACTIVE)
            await expect_value(peer, VALUE, SAVED)
            await expect_worker_subscription(peer, OLD)
            await publish(peer, OLD, "first", 1)
            await wait_presence(peer, "worker", wire.PHASE_DISCONNECTED, generation=first.peer.generation)
            await expect_value(peer, VALUE, SAVED)
            await expect_worker_subscription(peer)
            await publish(peer, OLD, "after disconnect", 0)
            reconnect_gate.touch()

            second = await wait_presence(peer, "worker", wire.PHASE_ACTIVE)
            assert second.peer.generation > first.peer.generation
            await expect_delivery(deliveries, second.peer, STATUS, "connected")
            await expect_worker_subscription(peer)
            await publish(peer, OLD, "stale subscription", 0)
            await publish(peer, ALLOWED, "before subscribing", 0)
            subscribe_gate.touch()
            await expect_delivery(deliveries, second.peer, STATUS, "subscribed")
            await expect_worker_subscription(peer, ALLOWED)
            await publish(peer, DENIED, "outside grants", 0)
            await publish(peer, OLD, "still not subscribed", 0)
            await publish(peer, ALLOWED, "second", 1)
            await expect_delivery(deliveries, second.peer, STATUS, "done")
            finish_gate.touch()
            await wait_presence(peer, "worker", wire.PHASE_DISCONNECTED, generation=second.peer.generation)
            await expect_value(peer, VALUE, SAVED)
    assert read_journal(journal)[-1]["action"] == "router.stop"

    # Reopen the same journal. It is diagnostic, not a state recovery log.
    async with owner(binary, journal, {}) as peer:
        async with asyncio.timeout(10):
            assert set(peer.peers) == {"cli"}
            assert await state(peer, VALUE) == {"status": "not_found"}
            await expect_value(peer, "router.subscriptions", {})
            await change(peer.activate())
            await publish(peer, STATUS, "no replay", 0)
    actions = [row["action"] for row in read_journal(journal)]
    assert actions.count("router.start") == actions.count("router.stop") == 2 and actions[-1] == "router.stop"
    print("Next reconnect and router restart smoke passed")


if __name__ == "__main__":
    if len(sys.argv) == 5 and sys.argv[1] == "--worker":
        asyncio.run(worker(*(Path(path) for path in sys.argv[2:])))
    else:
        run_smoke(smoke, __doc__)
