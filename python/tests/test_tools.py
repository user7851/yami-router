import asyncio

import pytest

from yami import tools
from yami.client import encode


def test_mcp_timeout_does_not_retry():
    pytest.importorskip("mcp.shared.memory", exc_type=ImportError)
    attempts = []

    class TimeoutSession:
        async def call_tool(self, name, arguments, *, read_timeout_seconds):
            attempts.append((name, arguments, read_timeout_seconds))
            raise TimeoutError

    request = encode({"name": "uppercase", "arguments": {"text": "hello"}})
    assert asyncio.run(tools.invoke_tool(TimeoutSession(), request, 100)) == (
        False, {"error": "tool_failed"},
    )
    assert attempts == [("uppercase", {"text": "hello"}, 0.1)]
