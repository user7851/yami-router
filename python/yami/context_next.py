"""Persistent chat history worker for Next: python -m yami.context_next DATABASE."""

import argparse
import asyncio
from pathlib import Path

from ._worker_next import peer_from_env, serve_invocations
from .context import APPEND, LOAD, open_history


async def serve(database, *, peer=None):
    with open_history(database) as history:
        async def handle(invocation):
            return history.handle(invocation.operation, invocation.json)

        async with (peer_from_env() if peer is None else peer) as connection:
            await serve_invocations(connection, [LOAD, APPEND], handle)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path, help="persistent SQLite file (existing parent directory)")
    args = parser.parse_args()
    asyncio.run(serve(args.database.resolve()))


if __name__ == "__main__":
    main()
