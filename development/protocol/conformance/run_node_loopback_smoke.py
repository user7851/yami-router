"""Check the installed router-native wheel against the independent Node gRPC module."""

import asyncio
import json
from pathlib import Path

from loopback_checks import TIMEOUT, check_loopback, output_mode_argument
from router_native import RouterInstance

MODULE = Path(__file__).resolve().parent / "node" / "loopback_module.cjs"


async def run_fixture(fixture_args, check_router):
    """Run a Node peer, then verify its final report against the client call IDs."""
    process = await asyncio.create_subprocess_exec(
        "node", str(MODULE), *fixture_args, stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE
    )
    try:
        startup = await asyncio.wait_for(process.stdout.readline(), TIMEOUT)
        assert startup, "Node module exited without announcing a port (see stderr)"
        port = json.loads(startup)["port"]
        assert isinstance(port, int) and 0 < port <= 65535, startup

        invocation_ids = await asyncio.wait_for(
            check_router(f"http://127.0.0.1:{port}"), TIMEOUT * 3
        )

        # EOF asks Node to drain gRPC and report its final wire count and IDs.
        # Only the valid calls should appear, even after draining.
        output, _ = await asyncio.wait_for(process.communicate(), TIMEOUT)
        assert process.returncode == 0, f"Node exited with {process.returncode}"
        observed = json.loads(output)
        assert observed == {
            "connections": 1,
            "handshake_received": True,
            "invocations": len(invocation_ids),
            "invocation_ids": invocation_ids,
            "disconnected": True,
        }, observed
    finally:
        if process.returncode is None:
            try:
                process.kill()
            except ProcessLookupError:
                pass  # Exited between the returncode check and kill.
            await asyncio.wait_for(process.wait(), TIMEOUT)


async def main(output_mode, sequence_error=None):
    fixture_args = [output_mode]
    if sequence_error:
        fixture_args.append(sequence_error)

    async def check_router(endpoint):
        router = RouterInstance(
            module_id="module-a",
            endpoint=endpoint,
            capability_id="lookup",
            operation_id="lookup",
            operation_version="1.0",
        )
        try:
            invocation_ids = await asyncio.wait_for(
                check_loopback(router, output_mode, sequence_error), TIMEOUT * 2
            )
        finally:
            await asyncio.wait_for(router.close(), TIMEOUT)
        assert not router.is_ready(), "router remained ready after close"
        return invocation_ids

    await run_fixture(fixture_args, check_router)

    if sequence_error:
        print(f"Node/gRPC B-06 {sequence_error}: accepted prefix, invocation error, healthy neighbor, close")
    elif output_mode == "events":
        print("Node/gRPC events loopback: two interleaved calls, contiguous sequences, one terminal each, close")
    else:
        print(
            "Node/gRPC loopback: Ack/Ready, schema rejection before dispatch, "
            "one correlated success, close"
        )


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run this smoke with assertions enabled (without -O).")
    asyncio.run(main(*output_mode_argument()))
