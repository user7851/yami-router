import asyncio

import pytest

from yami import context, first_turn_model, tools
from yami.client import encode

from test_first_turn_model_next import activated, active, call_result, deliver, publication, setup
from test_workers_next import expect_router_close, router


def test_full_turn_uses_bounded_history_after_manager_reopen(tmp_path):
    pytest.importorskip("mcp.shared.memory", exc_type=ImportError)
    database = tmp_path / "history.sqlite3"
    provider = active("tools", 3, tools.CATALOG, tools.INVOKE).peer
    manager = active("context", 4, context.LOAD, context.APPEND).peer
    session_key = {"session_id": "fixed-demo"}

    async def script(requests, rpc):
        await activated(rpc, await setup(requests, rpc), 1)
        await publication(requests, rpc, "ready", cli_generation="2")
        async with tools.demo_session() as session:
            for index in range(1, 7):
                # Reopen for the next turn, as after a worker replacement.
                with context.open_history(database) as history:
                    await deliver(rpc, index, 2, "1", **({"tool": "uppercase"} if index == 1 else {}))
                    reply = history.load(session_key["session_id"])
                    await call_result(requests, rpc, context.LOAD, session_key, executor=manager, reply=reply)
                    fragments = ("Echo: ", "Straße")
                    if index == 1:
                        await call_result(requests, rpc, tools.CATALOG, {}, target=provider, executor=provider,
                                          reply=await tools.list_catalog(session))
                        invocation = {"name": "uppercase", "arguments": {"text": "Straße"}}
                        succeeded, result = await tools.invoke_tool(session, encode(invocation), 1000)
                        assert succeeded and result == {"text": "STRASSE"}
                        await call_result(requests, rpc, tools.INVOKE, invocation, target=provider,
                                          executor=provider, reply=result)
                        fragments = ("Uppercase: ", "STRASSE")

                    turn_id = f"{index:032x}"
                    binding = {"turn_id": turn_id, "cli_generation": "2"}
                    for text in fragments:
                        await publication(requests, rpc, "delta", **binding, text=text)
                    record = {"turn_id": turn_id, "input": "Straße", "output": "".join(fragments)}
                    append = {**session_key, **record}
                    persisted = history.handle(context.APPEND, encode(append))
                    assert persisted == (True, {"inserted": True})
                    await call_result(requests, rpc, context.APPEND, append, executor=manager, reply=persisted[1])
                    metadata = {"tool_outcome": "succeeded"} if index == 1 else {}
                    await publication(requests, rpc, "done", **binding,
                                      history_used=min(index - 1, 4), history_saved=True, **metadata)
        with context.open_history(database) as history:
            assert history.load(session_key["session_id"])["turns"][0]["output"] == "Uppercase: STRASSE"

    async def check():
        peers = [active("cli", 2), active("context", 4, context.LOAD, context.APPEND),
                 active("tools", 3, tools.CATALOG, tools.INVOKE)]
        async with router("model", script, others=peers) as peer, peer:
            await expect_router_close(first_turn_model.serve(peer, tools_owner="tools", session_id="fixed-demo"))

    asyncio.run(check())
