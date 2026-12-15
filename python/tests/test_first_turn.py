import subprocess
import sys
from textwrap import dedent
import unittest

from yami.first_turn import ERROR
from yami.first_turn_model import response


def test_invalid_request_has_terminal_error_only_when_correlatable():
    turn_id = "a" * 32
    assert list(response({"turn_id": "invalid", "text": "ok"})) == []
    assert list(response({"turn_id": turn_id, "text": " "})) == [
        (ERROR, {"turn_id": turn_id, "reason": "invalid_text"}),
    ]


@unittest.skipUnless(sys.platform == "win32", "Windows stdin reader")
def test_stdin_cancellation_exits_with_pipe_open():
    script = dedent("""\
        import asyncio
        from contextlib import aclosing
        from yami.first_turn_cli import stdin_lines

        async def check():
            async with aclosing(stdin_lines()) as lines:
                async with asyncio.timeout(5):
                    assert await anext(lines) == "первая"
                try:
                    async with asyncio.timeout(0.25):
                        await anext(lines)
                except TimeoutError:
                    return
                raise AssertionError("expected to be waiting for input")

        asyncio.run(check())
        """)
    with subprocess.Popen([sys.executable, "-X", "utf8", "-c", script], stdin=subprocess.PIPE) as child:
        try:
            child.stdin.write("первая\r\npartial".encode("utf-8"))
            child.stdin.flush()
            # Keep stdin open while waiting for interpreter shutdown.
            assert child.wait(timeout=10) == 0
        finally:
            if child.poll() is None:
                child.kill()
