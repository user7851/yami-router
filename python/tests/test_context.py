from contextlib import closing
import sqlite3

from yami import context
from yami.client import encode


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
