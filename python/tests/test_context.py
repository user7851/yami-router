import asyncio
from contextlib import closing
import sqlite3

from yami import context
from yami import router_link_pb2 as wire
from yami.client import encode


def test_participant_reopens_history_and_replays_safely(tmp_path, monkeypatch):
    database = tmp_path / "history.sqlite3"
    turn = {"session_id": "one", "turn_id": "t1", "input": "hello", "output": "HELLO"}

    async def run(*calls):
        replies = []

        class FakePeer:
            @classmethod
            def from_env(cls, *, operations):
                assert operations == ["chat.context.load", "chat.context.append"]
                return cls()

            async def __aenter__(self):
                return self

            async def __aexit__(self, *_):
                pass

            async def events(self):
                for index, (operation, request) in enumerate(calls):
                    yield wire.ServerFrame(id=str(index), invoke=wire.Invoke(
                        operation=operation, json=encode(request), timeout_ms=500,
                    ))

            async def reply(self, invocation_id, result, *, succeeded):
                assert invocation_id == str(len(replies))
                replies.append((succeeded, result))

        monkeypatch.setattr(context, "Peer", FakePeer)
        await context.serve(database)
        return replies

    assert asyncio.run(run((context.APPEND, turn))) == [(True, {"inserted": True})]
    assert asyncio.run(run(
        (context.APPEND, turn),
        (context.APPEND, {**turn, "output": "changed"}),
        (context.LOAD, {"session_id": "one"}),
        (context.LOAD, {"session_id": "other"}),
        (context.APPEND, {**turn, "session_id": "other"}),
    )) == [
        (True, {"inserted": False}),
        (False, {"error": "turn_conflict"}),
        (True, {"turns": [{"turn_id": "t1", "input": "hello", "output": "HELLO"}]}),
        (True, {"turns": []}),
        (True, {"inserted": True}),
    ]


def test_history_load_is_bounded_and_chronological():
    with closing(sqlite3.connect(":memory:")) as connection:
        history = context.History(connection)
        for index in range(20):
            request = {"session_id": "s", "turn_id": str(index), "input": "x", "output": ""}
            assert history.handle(context.APPEND, encode(request)) == (True, {"inserted": True})
        success, result = history.handle(context.LOAD, b'{"session_id":"s"}')
        assert success
        assert [turn["turn_id"] for turn in result["turns"]] == [str(n) for n in range(4, 20)]

        for index in range(3):
            request = {"session_id": "large", "turn_id": str(index),
                       "input": "☃" * 5000, "output": "x"}
            assert history.handle(context.APPEND, encode(request)) == (True, {"inserted": True})
        success, result = history.handle(context.LOAD, b'{"session_id":"large"}')
        assert success
        assert [turn["turn_id"] for turn in result["turns"]] == ["1", "2"]
        assert len(encode(result)) <= 60 * 1024


def test_invalid_requests_and_storage_failure_are_domain_errors(tmp_path):
    database = tmp_path / "history.sqlite3"
    with closing(sqlite3.connect(database, timeout=0)) as connection:
        history = context.History(connection)
        assert history.handle(context.LOAD, b"{") == (False, {"error": "invalid_request"})
        assert history.handle(context.LOAD, b'{"session_id":"\\ud800"}') == (
            False, {"error": "invalid_request"},
        )
        request = {"session_id": "s", "turn_id": "t", "input": "x" * (60 * 1024), "output": ""}
        assert history.handle(context.APPEND, encode(request)) == (False, {"error": "invalid_request"})
        request["input"] = "x"
        with closing(sqlite3.connect(database)) as competitor:
            competitor.execute("BEGIN EXCLUSIVE")
            assert history.handle(context.APPEND, encode(request)) == (False, {"error": "storage_error"})
        assert history.handle(context.APPEND, encode(request)) == (True, {"inserted": True})
