"""Local MCP worker for Next: python -m yami.tools_next (install yami[tools])."""

import argparse
import asyncio
import json
from pathlib import Path

from . import router_link_next_pb2 as wire, tools
from ._worker_next import peer_from_env, serve_invocations
from .client_next import CallNotSent, ConnectionClosed, OutcomeUnknown, RequestRejected

CATALOG = "chat.tools.catalog"
INVOKE = tools.INVOKE


def _active_provider(peer, owner):
    presence = peer.peers.get(owner)
    if presence is not None and presence.phase == wire.PHASE_ACTIVE and CATALOG in presence.operations:
        return presence.peer
    return None


async def read_catalog(peer, owner, *, timeout_ms=5000):
    """Return (executor PeerRef, catalog) from the configured live provider, or None.

    Pass the returned executor as the exact target when invoking a tool chosen
    from this catalog. An empty tools list is a successful answer.
    """
    target = _active_provider(peer, owner)
    if target is None:
        return None
    try:
        result = await peer.call(CATALOG, {}, target=target, timeout_ms=timeout_ms).result()
    except (CallNotSent, ConnectionClosed, OutcomeUnknown, RequestRejected):
        return None
    if (result.outcome != wire.CALL_OUTCOME_SUCCEEDED or result.executor != target
            or _active_provider(peer, owner) != target):
        return None
    try:
        catalog = json.loads(result.json)
    except (ValueError, RecursionError):
        return None
    if not isinstance(catalog, dict) or catalog.keys() != {"tools"} or not isinstance(catalog["tools"], list):
        return None
    names = set()
    for tool in catalog["tools"]:
        if not isinstance(tool, dict) or not isinstance(tool.get("inputSchema"), dict):
            return None
        name = tool.get("name")
        if not isinstance(name, str) or not name or name in names:
            return None
        names.add(name)
    return target, catalog


async def serve(disable_flag=None, *, peer=None):
    from mcp import MCPError

    async with tools.demo_session(disable_flag) as session:
        catalog = await tools.list_catalog(session)

        async def refresh_catalog():
            nonlocal catalog
            while True:
                await asyncio.sleep(tools._REFRESH_SECONDS)
                try:
                    catalog = await tools.list_catalog(session)
                except (MCPError, TimeoutError):
                    # A failed MCP refresh must not leave a trusted stale list.
                    catalog = None

        async def handle(invocation):
            if invocation.operation == INVOKE:
                return await tools.invoke_tool(session, invocation.json, invocation.timeout_ms)
            if invocation.operation == CATALOG:
                # Invoke JSON has already been validated by Peer. Require {}.
                if json.loads(invocation.json) != {}:
                    return False, {"error": "invalid_request"}
                if catalog is None:
                    return False, {"error": "catalog_unavailable"}
                return True, catalog
            return False, {"error": "unsupported_operation"}

        async with (peer_from_env() if peer is None else peer) as connection:
            async with asyncio.TaskGroup() as tasks:
                refresh = tasks.create_task(refresh_catalog()) if disable_flag is not None else None
                try:
                    await serve_invocations(connection, [CATALOG, INVOKE], handle)
                finally:
                    if refresh is not None:
                        refresh.cancel()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--disable-flag", type=Path, help="hide the demo tool while this path exists")
    args = parser.parse_args()
    asyncio.run(serve(args.disable_flag))


if __name__ == "__main__":
    main()
