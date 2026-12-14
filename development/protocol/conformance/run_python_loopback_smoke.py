"""Check the installed router-native wheel against the independent Python module."""

import asyncio

import grpc
import router_module_pb2_grpc as rpc
from loopback_checks import TIMEOUT, check_loopback, output_mode_argument
from python_loopback_module import (
    CAPABILITY_ID,
    MODULE_ID,
    OPERATION_ID,
    OPERATION_VERSION,
    LoopbackModule,
)
from router_native import RouterInstance


async def main(output_mode, sequence_error=None):
    module = LoopbackModule(output_mode, sequence_error)
    server = grpc.aio.server()
    rpc.add_ModuleLinkServicer_to_server(module, server)
    port = server.add_insecure_port("127.0.0.1:0")
    try:
        await asyncio.wait_for(server.start(), TIMEOUT)
        router = RouterInstance(
            module_id=MODULE_ID,
            endpoint=f"http://127.0.0.1:{port}",
            capability_id=CAPABILITY_ID,
            operation_id=OPERATION_ID,
            operation_version=OPERATION_VERSION,
        )
        try:
            invocation_ids = await asyncio.wait_for(
                check_loopback(router, output_mode, sequence_error), TIMEOUT * 2
            )
        finally:
            await asyncio.wait_for(router.close(), TIMEOUT)
        assert not router.is_ready(), "router remained ready after close"
        # Recheck after Connect ends to catch frames racing with the first count check.
        await asyncio.wait_for(module.disconnected.wait(), TIMEOUT)
        assert module.connections == 1 and module.invocations == len(invocation_ids), (
            f"module saw {module.connections} Connect streams and {module.invocations} invocations"
        )
        assert module.invocation_ids == invocation_ids, (module.invocation_ids, invocation_ids)
    finally:
        await asyncio.wait_for(server.stop(grace=None), TIMEOUT)
    if sequence_error:
        print(f"Python/gRPC B-06 {sequence_error}: accepted prefix, invocation error, healthy neighbor, close")
    elif output_mode == "events":
        print("Python/gRPC events loopback: two interleaved calls, contiguous sequences, one terminal each, close")
    else:
        print(
            "Python/gRPC loopback: Ack/Ready, schema rejection before dispatch, "
            "one correlated success, close"
        )


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run this smoke with assertions enabled (without -O).")
    asyncio.run(main(*output_mode_argument()))
