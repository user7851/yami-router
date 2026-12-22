"""Next router smoke: exchange, managed ACL, restart budget and owner exit."""

import asyncio
from contextlib import aclosing
import json
from pathlib import Path
import sys

from yami import router_link_next_pb2 as wire
from yami._worker_next import peer_from_env

from smoke_next_common import (change, channel, denied, expect_delivery, expect_value, next_cli_command, owner,
                               publish, run_smoke, wait_presence, write)
from smoke_next_boundary import abrupt_exit, check_exchange_journal, wait_restart_exhausted, windows_owner_exit


SCRIPT = str(Path(__file__).resolve())
REQUEST = "smoke.request"
ANSWER = "smoke.answer"
ECHO = "smoke.echo"
MESSAGE = {"message": "hello", "extra": ["Straße", None]}


async def worker():
    async with asyncio.timeout(10), peer_from_env() as peer:
        await denied(peer.subscribe(channel("smoke.private")))
        await denied(peer.publish(channel("smoke.private", {})))
        await denied(peer.publish({"smoke": {"answer": {}, "private": {}}}))
        await denied(peer.call(ECHO, {}))
        await denied(peer.activate(["smoke.private"]))
        await change(peer.subscribe(channel(REQUEST)))
        await denied(peer.replace_subscription(channel(REQUEST), channel("smoke.private")))
        async with aclosing(peer.deliveries()) as deliveries, aclosing(peer.invocations()) as invocations:
            await change(peer.activate([ECHO]))
            cli = await wait_presence(peer, "cli", wire.PHASE_ACTIVE)
            await expect_delivery(deliveries, cli.peer, REQUEST, MESSAGE)
            await expect_value(peer, "smoke.shared", "cli")
            await write(peer, "smoke.shared", "worker")
            await publish(peer, ANSWER, MESSAGE, 1)
            invocation = await anext(invocations)
            assert invocation.operation == ECHO and invocation.caller == cli.peer
            await change(peer.complete(invocation, json.loads(invocation.json), succeeded=True))
            invocation = await anext(invocations)
            assert invocation.operation == ECHO and invocation.caller == cli.peer
            assert json.loads(invocation.json) == {"simulate": "no completion"}
            # Stay connected and deliberately withhold completion. The router
            # must report a post-handoff deadline even on a platform without SIGSTOP.
            followup = await anext(invocations)
            assert followup.operation == ECHO and followup.caller == cli.peer
            assert json.loads(followup.json) == "after deadline"
            await change(peer.complete(followup, "after deadline", succeeded=True))
            await peer.closed.wait()


async def exchange(binary, directory):
    journal = directory / "exchange.jsonl"
    modules = {
        "worker": {"command": [sys.executable, SCRIPT, "--worker"], "access": {
            "publish": [channel(ANSWER)], "subscribe": [channel(REQUEST)], "provide": [ECHO],
        }},
        "failure": {"command": [sys.executable, "-c", "raise SystemExit(1)"], "restart_limit": 1},
    }
    async with owner(binary, journal, modules, subscriptions=[channel(ANSWER)]) as peer:
        async with asyncio.timeout(10), aclosing(peer.deliveries()) as deliveries:
            await write(peer, "smoke.shared", "cli")
            await change(peer.activate())
            current = await wait_presence(peer, "worker", wire.PHASE_ACTIVE)
            assert list(current.operations) == [ECHO]
            await publish(peer, "smoke.private", "not authorized for worker", 0)
            mixed = await peer.publish({"smoke": {"request": MESSAGE}, "private": True}).result()
            assert (mixed.queued, mixed.skipped) == (0, 0), mixed
            await publish(peer, REQUEST, MESSAGE, 1)
            await expect_delivery(deliveries, current.peer, ANSWER, MESSAGE)
            await expect_value(peer, "smoke.shared", "worker")
            result = await peer.call(ECHO, [1, 2], target=current.peer).result()
            assert result.outcome == wire.CALL_OUTCOME_SUCCEEDED and result.executor == current.peer
            assert json.loads(result.json) == [1, 2]
            missing = await peer.call("smoke.missing", None).result()
            assert (missing.outcome, missing.reason) == (wire.CALL_OUTCOME_UNAVAILABLE, wire.CALL_REASON_NO_EXECUTOR)
            expired = await peer.call(ECHO, {"simulate": "no completion"}, target=current.peer,
                                      timeout_ms=500).result()
            assert (expired.outcome, expired.reason, expired.executor) == (
                wire.CALL_OUTCOME_UNKNOWN, wire.CALL_REASON_DEADLINE, current.peer,
            )
            followup = await peer.call(ECHO, "after deadline", target=current.peer).result()
            assert followup.outcome == wire.CALL_OUTCOME_SUCCEEDED and json.loads(followup.json) == "after deadline"
            await wait_restart_exhausted(journal)
    check_exchange_journal(journal)


async def smoke(binary, directory):
    await exchange(binary, directory)
    boundary = abrupt_exit if sys.platform == "linux" else windows_owner_exit
    await boundary(binary, directory, owner_command=next_cli_command,
                   owner_ready=lambda row: row.get("participant") == "cli" and row.get("phase") == "active")
    print("Next router smoke passed")


if __name__ == "__main__":
    if sys.argv[1:] == ["--worker"]:
        asyncio.run(worker())
    else:
        run_smoke(smoke, __doc__)
