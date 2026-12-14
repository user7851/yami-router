"""Drive the existing Rust D-09 fixture with independent Python/gRPC peers."""

import argparse
import asyncio
import os
from pathlib import Path

import grpc
import router_module_pb2 as wire
import router_module_pb2_grpc as rpc
from python_loopback_module import PROTOCOL, schema_document

PROFILE = wire.ExtensionProfile(id="route-cancel", major=1, minor=0)
REQUEST_ID = wire.Id(value="python-route-request")
SCHEMA = schema_document(
    "profile", properties={"name": {"type": "string"}},
    required=["name"], additionalProperties=False,
)
TEST = "tests::route_dispatch_tests::d09_python_grpc_peer"


class Peers(rpc.ModuleLinkServicer):
    def __init__(self, negotiated):
        self.negotiated = negotiated
        self.seen = set()
        self.parent = None
        self.target_invocation = asyncio.Event()
        self.target_cancel = None
        self.response = None
        self.extra_frames = []

    async def Connect(self, requests, context):
        first = await anext(requests)
        assert first.WhichOneof("body") == "handshake"
        module = first.handshake.configured_module_id
        assert module in {"module-a", "module-b"} and module not in self.seen
        self.seen.add(module)
        source = module == "module-a"
        assert list(first.handshake.extensions) == ([PROFILE] if source else [])
        generation = first.connection_generation

        def frame(label, **body):
            return wire.ServerFrame(
                protocol=PROTOCOL, connection_generation=generation,
                message_id=wire.Id(value=label), **body,
            )

        async def receive(body):
            message = await anext(requests)
            assert message.protocol == PROTOCOL and message.connection_generation == generation
            assert message.WhichOneof("body") == body, message
            return getattr(message, body)

        yield frame("ack", handshake_ack=wire.HandshakeAck(
            selected_protocol=PROTOCOL, generation_id=generation,
            selected_extensions=[PROFILE] if source and self.negotiated else [],
            descriptor=wire.CapabilityDescriptor(
                module_id=module, implementation_name="python-route-cancel", implementation_version="1",
                capabilities=[wire.Capability(capability_id="lookup", semantic_version="1.0")],
                operations=[wire.OperationDescriptor(
                    operation_id="lookup", semantic_version="1.0", input_schema=SCHEMA,
                    output_schema=SCHEMA, output_modes=["events"], supports_cancel=True,
                    max_concurrency=1,
                )],
                max_concurrency=1,
            ),
        ))
        yield frame("ready", ready=wire.Ready(generation_id=generation))

        invocation = await receive("invocation")
        success = wire.TerminalOutcome(
            outcome=wire.SUCCEEDED, execution=wire.COMPLETED, result=invocation.input,
        )
        if source:
            self.parent = invocation
            assert invocation.causal.runtime_id.value and invocation.invocation_id.value
            yield frame("route", route_request=wire.RouteRequest(
                request_id=REQUEST_ID, route_id="route", payload=invocation.input,
                causal=wire.CausalContext(
                    runtime_id=invocation.causal.runtime_id,
                    parent_invocation_id=invocation.invocation_id,
                    remaining_budget_ms=invocation.causal.remaining_budget_ms,
                ),
            ))
            if self.negotiated:
                # Only cancel once the target has received this admitted request.
                await self.target_invocation.wait()
                yield frame("route-cancel", route_cancel=wire.RouteCancel(request_id=REQUEST_ID))
            response = await receive("route_response")
            assert response.request_id == REQUEST_ID
            if self.negotiated:
                assert self.target_cancel is not None
                assert (response.outcome.outcome, response.outcome.cause, response.outcome.execution) == (
                    wire.UNKNOWN, wire.CANCELLED_CAUSE, wire.POSSIBLY_STARTED,
                ), response
                assert not response.outcome.HasField("result")
            else:
                assert response.outcome == success, response
            self.response = response
        else:
            assert invocation.invocation_id.value and invocation.invocation_id != self.parent.invocation_id
            assert invocation.causal.parent_invocation_id == self.parent.invocation_id
            assert invocation.causal.runtime_id == self.parent.causal.runtime_id
            assert invocation.input == self.parent.input
            if self.negotiated:
                self.target_invocation.set()
                cancel = await receive("cancel")
                assert cancel.invocation_id == invocation.invocation_id, cancel
                self.target_cancel = cancel
                # Withhold the terminal so the router reports the cancellation grace outcome.

        if source or not self.negotiated:
            yield frame("terminal", terminal=wire.Terminal(
                invocation_id=invocation.invocation_id, outcome=success,
            ))
        async for extra in requests:
            self.extra_frames.append(extra)


async def run(test_binary, negotiated):
    peers = Peers(negotiated)
    server = grpc.aio.server()
    rpc.add_ModuleLinkServicer_to_server(peers, server)
    port = server.add_insecure_port("127.0.0.1:0")
    try:
        await asyncio.wait_for(server.start(), 5)
        process = await asyncio.create_subprocess_exec(
            str(test_binary), "--ignored", "--exact", TEST,
            env={**os.environ, "ROUTER_D09_PEER_PORT": str(port)},
            stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT,
        )
        try:
            output, _ = await asyncio.wait_for(process.communicate(), 15)
        finally:
            if process.returncode is None:
                process.kill()
                await process.wait()
        assert process.returncode == 0, output.decode(errors="replace")
        assert peers.seen == {"module-a", "module-b"} and peers.response is not None
    finally:
        await asyncio.wait_for(server.stop(grace=None), 5)
    assert not peers.extra_frames, peers.extra_frames
    print(f"Python/gRPC D-09: {'negotiated cancellation' if negotiated else 'legacy success'}")


async def main(test_binary):
    for negotiated in (True, False):
        await run(test_binary, negotiated)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run this smoke with assertions enabled (without -O).")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("test_binary", type=Path, help="compiled router-transport library test binary")
    asyncio.run(main(parser.parse_args().test_binary.resolve(strict=True)))
