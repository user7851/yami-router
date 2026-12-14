import asyncio
from importlib.metadata import PackageNotFoundError, version
from types import SimpleNamespace

import pytest

from yami import router_link_pb2 as wire
from yami import tools
from yami.client import encode


try:
    mcp_version = version("mcp")
except PackageNotFoundError:
    pytest.skip("install yami[tools] to test the MCP participant", allow_module_level=True)
if tuple(map(int, mcp_version.split(".")[:2])) < (2, 3):
    pytest.skip("install yami[tools] to test the MCP participant", allow_module_level=True)


def test_participant_lists_and_invokes_real_mcp_and_refreshes_its_catalog(tmp_path, monkeypatch):
    flag = tmp_path / "disable-uppercase"
    publications = []
    replies = []

    async def check():
        published = asyncio.Queue()

        class FakePeer:
            @classmethod
            def from_env(cls, *, operations):
                assert operations == ["chat.tools.invoke"]
                return cls()

            async def __aenter__(self):
                return self

            async def __aexit__(self, *_):
                pass

            async def set_variable(self, name, value):
                assert name == "chat.tools"
                publications.append(value)
                published.put_nowait(value)
                return SimpleNamespace(outcome="accepted")

            async def events(self):
                def invocation(id, arguments, name="uppercase"):
                    return wire.ServerFrame(id=id, invoke=wire.Invoke(
                        operation=tools.INVOKE,
                        json=encode({"name": name, "arguments": arguments}), timeout_ms=500,
                    ))

                catalog = await published.get()
                assert [tool["name"] for tool in catalog["tools"]] == ["uppercase"]
                assert catalog["tools"][0]["inputSchema"]["required"] == ["text"]
                yield invocation("ok", {"text": "Straße"})
                yield invocation("invalid", {"text": ["hello"]})
                yield invocation("unknown", {"text": "hello"}, name="not-a-tool")
                yield invocation("expanded", {"text": "\u03b0" * 4096})

                flag.touch()
                assert await published.get() == {"tools": []}
                yield invocation("disabled", {"text": "hello"})

                flag.unlink()
                assert await published.get() == catalog
                yield invocation("recovered", {"text": "hello"})

            async def reply(self, invocation_id, result, *, succeeded):
                replies.append((invocation_id, succeeded, result))

        monkeypatch.setattr(tools, "Peer", FakePeer)
        monkeypatch.setattr(tools, "_REFRESH_SECONDS", 0.01)
        async with asyncio.timeout(5):
            await tools.serve(flag)

    asyncio.run(check())
    assert len(publications) == 3
    assert replies == [
        ("ok", True, {"text": "STRASSE"}),
        ("invalid", False, {"error": "invalid_request"}),
        ("unknown", False, {"error": "tool_failed"}),
        ("expanded", False, {"error": "tool_failed"}),
        ("disabled", False, {"error": "tool_failed"}),
        ("recovered", True, {"text": "HELLO"}),
    ]


def test_mcp_timeout_does_not_retry():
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
