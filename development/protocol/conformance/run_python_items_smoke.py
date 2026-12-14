"""Exercise installed-wheel items negotiation and sequencing against the Python/gRPC peer."""

import asyncio

import grpc
import router_module_pb2_grpc as rpc
from loopback_checks import TIMEOUT, check_completion, check_events_call, check_protocol_failure
from python_loopback_module import (
    CAPABILITY_ID, MODULE_ID, OPERATION_ID, OPERATION_VERSION, LoopbackModule,
)
from router_native import EndpointConfig, RouterInstance


async def check_items(call, first_sequence, first_value):
    for offset in range(2):
        update = await call.next_update()
        assert update == {
            "type": "item", "invocation_id": call.invocation_id,
            "sequence": first_sequence + offset, "payload": {"value": first_value + offset},
        }, update


async def check_case(mode, *, offer, select=False, expect_ready=True, sequence_error=None):
    peer = LoopbackModule(mode, sequence_error, offer_items=offer, select_items=select)
    server = grpc.aio.server()
    rpc.add_ModuleLinkServicer_to_server(peer, server)
    port = server.add_insecure_port("127.0.0.1:0")
    settings = dict(
        module_id=MODULE_ID, endpoint=f"http://127.0.0.1:{port}",
        capability_id=CAPABILITY_ID, operation_id=OPERATION_ID,
        operation_version=OPERATION_VERSION, timeout_seconds=TIMEOUT,
    )
    config = EndpointConfig(**settings, enable_items=True) if offer else EndpointConfig(**settings)
    await server.start()
    try:
        invocation_ids = {}
        try:
            router = await RouterInstance.create_from_config(config)
        except RuntimeError as error:
            assert not expect_ready and "failed before Ready" in str(error), error
        else:
            try:
                assert expect_ready and router.is_ready()
                if mode != "items":
                    try:
                        await router.invoke({"query": "hello"}, output_mode="items")
                    except ValueError as error:
                        assert "output_mode='items'" in str(error), error
                    else:
                        raise AssertionError("items invocation accepted on legacy operation")
                if mode == "events" or sequence_error:
                    alpha, beta = await asyncio.gather(
                        router.invoke({"query": "alpha"}, output_mode=mode),
                        router.invoke({"query": "beta"}, output_mode=mode),
                    )
                    assert alpha.invocation_id != beta.invocation_id
                    invocation_ids = {"alpha": alpha.invocation_id, "beta": beta.invocation_id}
                    if mode == "events":
                        await check_events_call(alpha, "alpha", 7)
                        await check_events_call(beta, "beta", 20)
                    else:
                        await check_items(alpha, 7, 1)
                        await check_protocol_failure(alpha)
                        await check_items(beta, 20, 11)
                        await check_completion(beta, "beta")
                        assert router.is_ready(), "item sequence rejection ended the session"
                else:
                    if mode == "items":
                        call = await router.invoke({"query": "hello"}, output_mode="items")
                        await check_items(call, 7, 1)
                    else:
                        call = await router.invoke({"query": "hello"})
                    await check_completion(call, "hello")
                    invocation_ids = {"hello": call.invocation_id}
            finally:
                await asyncio.wait_for(router.close(), TIMEOUT)
            assert not router.is_ready(), "router remained ready after close"
        await asyncio.wait_for(peer.disconnected.wait(), TIMEOUT)
        assert peer.connections == 1 and peer.handshake_received
        assert peer.invocations == len(invocation_ids), (peer.invocations, invocation_ids)
        assert peer.invocation_ids == invocation_ids, (peer.invocation_ids, invocation_ids)
    finally:
        await asyncio.wait_for(server.stop(grace=None), TIMEOUT)


async def main():
    await check_case("items", offer=True, select=True)
    await check_case("items", offer=True, expect_ready=False)
    await check_case("items", offer=False, expect_ready=False)
    await check_case("items", offer=False, select=True, expect_ready=False)
    for mode in ("unary", "events"):
        await check_case(mode, offer=False)
        await check_case(mode, offer=True)
    print("Python/gRPC items: JSON prefix and terminal, missing negotiation rejected, legacy unary/events preserved")
    for sequence_error in ("gap", "duplicate", "out-of-order"):
        await check_case("items", offer=True, select=True, sequence_error=sequence_error)
        print(f"Python/gRPC items {sequence_error}: accepted prefix, invocation error, healthy neighbor, close")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run this smoke with assertions enabled (without -O).")
    asyncio.run(asyncio.wait_for(main(), TIMEOUT * 10))
