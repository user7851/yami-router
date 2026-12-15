import asyncio
from contextlib import asynccontextmanager
import json
from types import SimpleNamespace

import grpc
import pytest

from yami import context as context_next, router_link_next_pb2 as wire, tools as tools_next
from yami.client import ConnectionClosed, OutcomeUnknown, Peer, encode


def presence(name, generation, *operations):
    return wire.Presence(peer=wire.PeerRef(participant=name, generation=generation),
                         phase=wire.PHASE_ACTIVE if operations else wire.PHASE_CONNECTED,
                         operations=operations)


async def send(context, **frame):
    await context.write(wire.ServerFrame(**frame).SerializeToString())


@asynccontextmanager
async def router(name, script, *, others=(), generation=1):
    finished = asyncio.Event()
    failures = []

    async def connect(requests, context):
        try:
            assert await anext(requests) == wire.ClientFrame(hello=wire.Hello(participant=name))
            await send(context, ready=wire.Ready(generation=generation, peers=[
                presence(name, generation), *others,
            ]))
            await script(requests, context)
        except Exception as error:
            failures.append(error)
            raise
        finally:
            finished.set()

    server = grpc.aio.server()
    server.add_generic_rpc_handlers((grpc.method_handlers_generic_handler("yami.router.v2.RouterLink", {
        "Connect": grpc.stream_stream_rpc_method_handler(connect, request_deserializer=wire.ClientFrame.FromString),
    }),))
    port = server.add_insecure_port("127.0.0.1:0")
    await server.start()
    try:
        async with asyncio.timeout(8):
            yield Peer(f"127.0.0.1:{port}", name, "")
            await finished.wait()
    finally:
        await server.stop(None)
        if failures:
            raise failures[0]


async def activate(requests, context, name, generation, *operations):
    request = await anext(requests)
    assert request.request_id == 1
    assert request.activate.operations == sorted(operations)
    await send(context, request_id=request.request_id, change_ack=wire.ChangeAck(status=wire.CHANGE_STATUS_OK))
    await send(context, peer_changed=presence(name, generation, *operations))


async def invoke(requests, context, request_id, operation, payload, *, late=False):
    invocation_id = request_id + 50
    await send(context, invoke=wire.Invoke(invocation_id=invocation_id, caller=presence("model", 2).peer,
                                           operation=operation, json=encode(payload), timeout_ms=500))
    reply = await anext(requests)
    assert reply.request_id == request_id and reply.complete.invocation_id == invocation_id
    status = wire.CHANGE_STATUS_NOT_FOUND if late else wire.CHANGE_STATUS_OK
    await send(context, request_id=reply.request_id, change_ack=wire.ChangeAck(status=status))
    return reply.complete


async def expect_router_close(worker):
    # Returning from the scripted server closes Connect. A worker exits with
    # failure so that the supervisor can apply the configured restart policy.
    with pytest.raises(ExceptionGroup) as failure:
        await worker
    closed, other = failure.value.split(ConnectionClosed)
    assert closed is not None and other is None


def test_context_next_reopens_sqlite_and_keeps_idempotence_after_late_complete(tmp_path):
    database = tmp_path / "history.sqlite3"
    turn = {"session_id": "one", "turn_id": "t1", "input": "hello", "output": "HELLO"}

    async def check():
        async def first(requests, context):
            await activate(requests, context, "context", 1, context_next.LOAD, context_next.APPEND)
            reply = await invoke(requests, context, 2, context_next.APPEND, turn, late=True)
            assert reply.succeeded and reply.json == b'{"inserted":true}'

        async def second(requests, context):
            await activate(requests, context, "context", 3, context_next.LOAD, context_next.APPEND)
            for request_id, operation, request, succeeded, result in (
                (2, context_next.APPEND, turn, True, {"inserted": False}),
                (3, context_next.APPEND, {**turn, "output": "changed"}, False, {"error": "turn_conflict"}),
                (4, context_next.APPEND, {**turn, "output": []}, False, {"error": "invalid_request"}),
                (5, context_next.LOAD, {"session_id": "one"}, True,
                 {"turns": [{"turn_id": "t1", "input": "hello", "output": "HELLO"}]}),
                (6, context_next.LOAD, {"session_id": "other"}, True, {"turns": []}),
            ):
                reply = await invoke(requests, context, request_id, operation, request)
                assert (reply.succeeded, reply.json) == (succeeded, encode(result))

        for generation, script in ((1, first), (3, second)):
            async with router("context", script, others=[presence("model", 2)], generation=generation) as peer:
                await expect_router_close(context_next.serve(database, peer=peer))

    asyncio.run(check())


def test_tools_next_initial_catalog_refresh_failure_recovery_and_real_mcp(tmp_path, monkeypatch):
    pytest.importorskip("mcp")
    flag = tmp_path / "disable-uppercase"
    original_listing = tools_next.list_catalog

    async def check():
        listings = asyncio.Queue()
        refresh_fails = False

        async def list_catalog(session):
            if refresh_fails:
                listings.put_nowait(None)
                raise TimeoutError
            result = await original_listing(session)
            listings.put_nowait(result)
            return result

        async def listing(expected):
            while await listings.get() != expected:
                pass

        async def script(requests, context):
            nonlocal refresh_fails
            await activate(requests, context, "tools", 1, tools_next.CATALOG, tools_next.INVOKE)
            initial = await listings.get()
            assert [tool["name"] for tool in initial["tools"]] == ["uppercase"]
            assert initial["tools"][0]["inputSchema"]["required"] == ["text"]
            for request_id, operation, request, succeeded, result in (
                (2, tools_next.CATALOG, {}, True, initial),
                (3, tools_next.CATALOG, [], False, {"error": "invalid_request"}),
                (4, tools_next.INVOKE, {"name": "uppercase", "arguments": {"text": "Straße"}}, True,
                 {"text": "STRASSE"}),
                (5, tools_next.INVOKE, {"name": "uppercase", "arguments": {"text": []}}, False,
                 {"error": "invalid_request"}),
                (6, tools_next.INVOKE, {"name": "not-a-tool", "arguments": {"text": "hello"}}, False,
                 {"error": "tool_failed"}),
                (7, tools_next.INVOKE, {"name": "uppercase", "arguments": {"text": "\u03b0" * 4096}}, False,
                 {"error": "tool_failed"}),
            ):
                reply = await invoke(requests, context, request_id, operation, request)
                assert (reply.succeeded, json.loads(reply.json)) == (succeeded, result)
            flag.touch()
            await listing({"tools": []})
            reply = await invoke(requests, context, 8, tools_next.CATALOG, {})
            assert reply.succeeded and reply.json == b'{"tools":[]}'
            reply = await invoke(requests, context, 9, tools_next.INVOKE,
                                 {"name": "uppercase", "arguments": {"text": "hello"}})
            assert not reply.succeeded and reply.json == b'{"error":"tool_failed"}'
            refresh_fails = True
            await listing(None)
            reply = await invoke(requests, context, 10, tools_next.CATALOG, {})
            assert not reply.succeeded and reply.json == b'{"error":"catalog_unavailable"}'
            refresh_fails = False
            flag.unlink()
            await listing(initial)
            reply = await invoke(requests, context, 11, tools_next.CATALOG, {})
            assert reply.succeeded and json.loads(reply.json) == initial

        monkeypatch.setattr(tools_next, "list_catalog", list_catalog)
        monkeypatch.setattr(tools_next, "_REFRESH_SECONDS", 0.01)
        async with router("tools", script, others=[presence("model", 2)]) as peer:
            await expect_router_close(tools_next.serve(flag, peer=peer))

    asyncio.run(check())


def test_catalog_requires_exact_live_owner_and_ignores_shared_tree():
    old = presence("tools", 2, tools_next.CATALOG, tools_next.INVOKE)
    new = presence("tools", 3, tools_next.CATALOG, tools_next.INVOKE)

    async def script(requests, context):
        first = await anext(requests)
        assert first.call == wire.Call(operation=tools_next.CATALOG, json=b'{}', timeout_ms=5000, target=old.peer)
        await send(context, request_id=first.request_id, call_result=wire.CallResult(
            outcome=wire.CALL_OUTCOME_SUCCEEDED, executor=old.peer, json=b'{"tools":[]}',
        ))
        outdated = await anext(requests)
        assert outdated.call.target == old.peer
        disconnected = presence("tools", 2)
        disconnected.phase = wire.PHASE_DISCONNECTED
        await send(context, peer_changed=disconnected)
        await send(context, peer_changed=presence("tools", 3))
        await send(context, peer_changed=new)
        await send(context, request_id=outdated.request_id, call_result=wire.CallResult(
            outcome=wire.CALL_OUTCOME_UNKNOWN, reason=wire.CALL_REASON_TARGET_DISCONNECTED, executor=old.peer,
        ))
        fresh = await anext(requests)
        assert fresh.call.target == new.peer
        await send(context, request_id=fresh.request_id, call_result=wire.CallResult(
            outcome=wire.CALL_OUTCOME_SUCCEEDED, executor=new.peer,
            json=b'{"tools":[{"name":"uppercase","inputSchema":{}}]}',
        ))
        await anext(requests, None)

    async def check():
        async with router("model", script, others=[old, presence("other", 4, tools_next.CATALOG)]) as peer, peer:
            assert await tools_next.read_catalog(peer, "missing") is None
            assert await tools_next.read_catalog(peer, "tools") == (old.peer, {"tools": []})
            assert await tools_next.read_catalog(peer, "tools") is None
            assert await tools_next.read_catalog(peer, "tools") == (
                new.peer, {"tools": [{"name": "uppercase", "inputSchema": {}}]},
            )

    asyncio.run(check())


@pytest.mark.parametrize("case", ["foreign", "replaced", "unknown", "malformed"])
def test_catalog_consumer_rejects_unusable_result_without_retry(case):
    provider = presence("tools", 2, tools_next.CATALOG)

    class ResultRace:
        peers = {"tools": provider}
        requests = 0

        def call(self, operation, payload, *, target, timeout_ms):
            self.requests += 1
            assert (operation, payload, target, timeout_ms) == (tools_next.CATALOG, {}, provider.peer, 5000)

            async def result():
                executor, payload = provider.peer, b'{"tools":[]}'
                if case == "unknown":
                    raise OutcomeUnknown(1)
                if case == "foreign":
                    executor = presence("other", 3).peer
                elif case == "replaced":
                    self.peers = {"tools": presence("tools", 4, tools_next.CATALOG)}
                elif case == "malformed":
                    payload = b'{"tools":[{"name":"uppercase"}]}'
                return wire.CallResult(outcome=wire.CALL_OUTCOME_SUCCEEDED, executor=executor, json=payload)

            return SimpleNamespace(result=result)

    peer = ResultRace()
    assert asyncio.run(tools_next.read_catalog(peer, "tools")) is None
    assert peer.requests == 1
