import asyncio

import grpc
import pytest

from yami import router_link_next_pb2 as wire
from yami.client import OutcomeUnknown, Peer, ProtocolError, RequestRejected

from test_workers_next import router, send


def test_correlated_request_error_rejects_only_its_publish():
    async def script(requests, context):
        rejected, accepted = await anext(requests), await anext(requests)
        await send(context, request_id=rejected.request_id, request_error=wire.RequestError(
            code=wire.ERROR_CODE_PERMISSION_DENIED,
        ))
        await send(context, request_id=accepted.request_id, publish_ack=wire.PublishAck(queued=1))
        follow_up = await anext(requests)
        await send(context, request_id=follow_up.request_id, publish_ack=wire.PublishAck(queued=1))
        await anext(requests, None)

    async def check():
        async with router("test", script) as peer, peer:
            assert isinstance(peer, Peer)
            rejected = peer.publish({"event": {"denied": 1}})
            accepted = peer.publish({"event": {"allowed": 1}})
            with pytest.raises(RequestRejected) as error:
                await rejected.result()
            assert error.value.request_id == rejected.request_id
            assert error.value.code == wire.ERROR_CODE_PERMISSION_DENIED
            assert (await accepted.result()).queued == 1
            assert (await peer.publish({"event": {"allowed": 2}}).result()).queued == 1
            assert not peer.closed.is_set()

    asyncio.run(check())


@pytest.mark.parametrize("uncorrelated_error", [False, True])
def test_eof_or_uncorrelated_error_settles_all_inflight_commands(uncorrelated_error):
    async def script(requests, context):
        await anext(requests)
        await anext(requests)
        if uncorrelated_error:
            await send(context, request_error=wire.RequestError(code=wire.ERROR_CODE_PERMISSION_DENIED))
            await anext(requests, None)

    async def check():
        async with router("test", script) as peer, peer:
            pending = [peer.call("echo", value, timeout_ms=1000) for value in (1, 2)]
            for operation in pending:
                with pytest.raises(OutcomeUnknown) as error:
                    await operation.result()
                assert error.value.request_id == operation.request_id
                if uncorrelated_error:
                    assert isinstance(error.value.__cause__, ProtocolError)
            assert peer.closed.is_set()

    asyncio.run(check())


def test_v1_only_endpoint_fails_without_fallback():
    async def check():
        legacy_connects = []

        async def legacy(requests, context):
            legacy_connects.append(await anext(requests))
            await context.abort(grpc.StatusCode.FAILED_PRECONDITION, "unexpected v1 Connect")

        server = grpc.aio.server()
        handler = grpc.stream_stream_rpc_method_handler(legacy)
        server.add_generic_rpc_handlers((grpc.method_handlers_generic_handler(
            "yami.router.v1.RouterLink", {"Connect": handler},
        ),))
        port = server.add_insecure_port("127.0.0.1:0")
        await server.start()
        try:
            peer = Peer(f"127.0.0.1:{port}", "cli", "")
            with pytest.raises(grpc.aio.AioRpcError) as error:
                async with peer:
                    pytest.fail("v1-only endpoint opened a Next peer")
            assert error.value.code() == grpc.StatusCode.UNIMPLEMENTED
            assert peer.closed.is_set()
            assert not legacy_connects
        finally:
            await server.stop(None)

    asyncio.run(check())
