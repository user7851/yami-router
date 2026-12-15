"""Optional, persistent chat history participant: python -m yami.context DATABASE."""

import argparse
import asyncio
from contextlib import closing, contextmanager
import json
from pathlib import Path
import sqlite3

from .client import Peer, encode


LOAD = "chat.context.load"
APPEND = "chat.context.append"
_MAX_TURNS = 16
_MAX_ID_JSON = 256
# The router caps each JSON value at 64 KiB. Keep room for the reply wrapper.
_MAX_HISTORY_JSON = 60 * 1024


def _valid_id(value):
    return (isinstance(value, str) and bool(value) and len(value.encode("utf-8")) <= _MAX_ID_JSON
            and len(encode(value)) <= _MAX_ID_JSON)


def _turn(turn_id, text, output):
    return {"turn_id": turn_id, "input": text, "output": output}


class History:
    def __init__(self, connection):
        self._connection = connection
        with connection:
            connection.execute("PRAGMA synchronous = FULL")
            connection.execute("""
                CREATE TABLE IF NOT EXISTS turns (
                    sequence INTEGER PRIMARY KEY,
                    session_id TEXT NOT NULL,
                    turn_id TEXT NOT NULL,
                    input TEXT NOT NULL,
                    output TEXT NOT NULL,
                    UNIQUE (session_id, turn_id)
                )
            """)
            connection.execute("""
                CREATE INDEX IF NOT EXISTS turns_by_session ON turns (session_id, sequence)
            """)

    def load(self, session_id):
        rows = self._connection.execute("""
            SELECT turn_id, input, output FROM turns WHERE session_id = ?
            ORDER BY sequence DESC LIMIT ?
        """, (session_id, _MAX_TURNS)).fetchall()
        turns = []
        size = len(encode({"turns": []}))
        for row in rows:
            turn = _turn(*row)
            size += len(encode(turn)) + bool(turns)  # Include the comma between rows.
            if size > _MAX_HISTORY_JSON:
                break
            turns.append(turn)
        return {"turns": turns[::-1]}

    def append(self, session_id, turn_id, text, output):
        with self._connection as connection:
            inserted = connection.execute("""
                INSERT INTO turns (session_id, turn_id, input, output) VALUES (?, ?, ?, ?)
                ON CONFLICT (session_id, turn_id) DO NOTHING
            """, (session_id, turn_id, text, output)).rowcount == 1
            if not inserted:
                original = connection.execute("""
                    SELECT input, output FROM turns WHERE session_id = ? AND turn_id = ?
                """, (session_id, turn_id)).fetchone()
                if original != (text, output):
                    return False, {"error": "turn_conflict"}
        return True, {"inserted": inserted}

    def handle(self, operation, payload):
        fields = {"session_id"}
        if operation == APPEND:
            fields.update(("turn_id", "input", "output"))
        elif operation != LOAD:
            return False, {"error": "unsupported_operation"}
        try:
            request = json.loads(payload)
            if (not isinstance(request, dict) or request.keys() != fields
                    or not _valid_id(request["session_id"])):
                return False, {"error": "invalid_request"}
            if operation == APPEND:
                turn_id, text, output = request["turn_id"], request["input"], request["output"]
                if not _valid_id(turn_id) or not isinstance(text, str) or not isinstance(output, str):
                    return False, {"error": "invalid_request"}
                text.encode("utf-8")
                output.encode("utf-8")
                if len(encode({"turns": [_turn(turn_id, text, output)]})) > _MAX_HISTORY_JSON:
                    return False, {"error": "invalid_request"}
        except (ValueError, RecursionError):
            return False, {"error": "invalid_request"}
        try:
            if operation == LOAD:
                return True, self.load(request["session_id"])
            return self.append(request["session_id"], turn_id, text, output)
        except sqlite3.Error:
            return False, {"error": "storage_error"}


@contextmanager
def open_history(database):
    # A bounded lock wait keeps a competing writer from stalling this participant indefinitely.
    with closing(sqlite3.connect(database, timeout=0.25)) as connection:
        yield History(connection)


async def serve(database):
    with open_history(database) as history:
        async with Peer.from_env(operations=[LOAD, APPEND]) as peer:
            async for frame in peer.events():
                if frame.HasField("invoke"):
                    succeeded, result = history.handle(frame.invoke.operation, frame.invoke.json)
                    await peer.reply(frame.id, result, succeeded=succeeded)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path, help="persistent SQLite file (existing parent directory)")
    args = parser.parse_args()
    asyncio.run(serve(args.database.resolve()))


if __name__ == "__main__":
    main()
