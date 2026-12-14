"""Exercise the typed Rust source-route fixture with independent grpcio peers."""

import argparse
import asyncio
import hashlib
import json
import os
from pathlib import Path

import grpc
import router_module_pb2 as wire
import router_module_pb2_grpc as rpc
from python_loopback_module import PROTOCOL, schema_document

TEST = (
    "tests::route_owner_tests::source_routing_tests::grpc::"
    "f_ordered_source_python_grpc_peer"
)
PROFILE = wire.ExtensionProfile(id="ordered-source", major=1, minor=0)
DELIVERY = "volatile-accepted-1"
SCHEMAS = {
    name: schema_document(
        name, properties={"name": {"type": "string"}},
        required=["name"], additionalProperties=False,
    )
    for name in ("source-event", "target-input", "target-output")
}
TARGETS = {
    "module-b": ("zero", "one", "fresh-zero"),
    "module-c": ("independent", "held", "sentinel"),
}


def ident(value):
    return wire.Id(value=value)


def payload(frame_bytes, schema):
    return wire.JsonPayload(
        utf8_json=frame_bytes, schema_id=schema.schema_id,
        schema_profile=schema.schema_profile, schema_digest=schema.canonical_schema_digest,
    )


def event_bytes(event_id):
    return json.dumps({"name": event_id}, separators=(",", ":")).encode()


class Peers(rpc.ModuleLinkServicer):
    def __init__(self, scenario):
        self.scenario = scenario
        self.connections = []
        self.completed = []
        self.errors = []
        self.receipts = []
        self.invocation_ids = set()
        self.held = asyncio.Event()
        self.barriers = {name: asyncio.Event() for name in (
            "initial-active", "source-retired", "replacement-active", "replacement-processed",
        )}

    async def Connect(self, requests, context):
        try:
            await self.connect(requests, context)
        except Exception as error:
            self.errors.append(repr(error))
            raise

    async def connect(self, requests, context):
        first = await anext(requests)
        assert first.WhichOneof("body") == "handshake"
        module = first.handshake.configured_module_id
        assert module in {"module-a", *TARGETS}
        source = module == "module-a"
        index = self.connections.count(module)
        assert index == 0 or (source and self.scenario == "negotiated" and index == 1)
        self.connections.append(module)
        generation = ident(f"generation-{module[-1]}")
        assert first.connection_generation == generation
        assert list(first.handshake.extensions) == ([PROFILE] if source else [])

        async def send(label, **body):
            await context.write(wire.ServerFrame(
                protocol=PROTOCOL, connection_generation=generation, message_id=ident(label), **body,
            ))

        async def receive(body):
            message = await anext(requests)
            assert message.protocol == PROTOCOL and message.connection_generation == generation
            assert message.WhichOneof("body") == body, message
            return getattr(message, body)

        await send("ack", handshake_ack=wire.HandshakeAck(
            selected_protocol=PROTOCOL, generation_id=generation,
            selected_extensions=[PROFILE] if source and self.scenario != "offer-only" else [],
            descriptor=wire.CapabilityDescriptor(
                module_id=module, implementation_name="python-ordered-source", implementation_version="1",
                capabilities=[wire.Capability(capability_id="lookup", semantic_version="1.0")],
                operations=[wire.OperationDescriptor(
                    operation_id=operation, semantic_version="1.0",
                    input_schema=SCHEMAS["target-input"],
                    output_schema=SCHEMAS["source-event" if source else "target-output"],
                    output_modes=["events"], supports_cancel=True, max_concurrency=1,
                ) for operation in (("lookup", "other-event") if source else ("lookup",))],
                max_concurrency=1,
            ),
        ))
        await send("ready", ready=wire.Ready(
            generation_id=ident("wrong-generation") if self.scenario == "wrong-ready" else generation,
        ))

        if self.scenario == "negotiated":
            if source:
                await self.source(index, send, receive)
            else:
                await self.target(module, send, receive)

        if not (source and self.scenario == "negotiated"):
            # Any extra invocation or source response before shutdown is a failure.
            extra = await anext(requests, None)
            assert extra is None, extra
        self.completed.append((module, index))

    async def source(self, index, send, receive):
        async def emit(event_id, operation, sequence):
            raw = event_bytes(event_id)
            event = wire.SourceEvent(
                event_id=ident(event_id), operation_id=operation, delivery_profile=DELIVERY,
                payload=payload(raw, SCHEMAS["source-event"]),
                payload_digest=wire.Digest(algorithm="sha-256", value=hashlib.sha256(raw).digest()),
            )
            if sequence is not None:
                event.source_sequence = sequence
            assert event.HasField("source_sequence") == (sequence is not None)
            await send(event_id, source_event=event)
            ack = await receive("event_ack")
            assert ack == wire.EventAck(event_id=event.event_id, accepted=True, ack_point=DELIVERY), ack
            self.receipts.append(event_id)

        if index == 0:
            await self.barriers["initial-active"].wait()
            await emit("zero", "lookup", 0)
            await emit("one", "lookup", 1)
            await emit("gap", "lookup", 3)
            await emit("stopped", "lookup", 2)
            await emit("independent", "other-event", None)
            await emit("held", "other-event", None)
            await self.held.wait()
            await emit("pending", "other-event", None)
            # Return from the RPC after observing the ACK, with the target still held.
        else:
            await self.barriers["replacement-active"].wait()
            await emit("fresh-zero", "lookup", 0)
            await emit("missing", "lookup", None)
            await emit("stopped-again", "lookup", 1)
            await emit("sentinel", "other-event", None)
            await self.barriers["replacement-processed"].wait()

    async def target(self, module, send, receive):
        for event_id in TARGETS[module]:
            invocation = await receive("invocation")
            invocation_id = invocation.invocation_id.value
            assert invocation_id and invocation_id not in self.invocation_ids
            self.invocation_ids.add(invocation_id)
            assert invocation.capability_id == invocation.operation_id == "lookup"
            assert invocation.operation_version == "1.0" and invocation.output_mode == "events"
            raw = event_bytes(event_id)
            assert invocation.input == payload(raw, SCHEMAS["target-input"]), invocation
            if event_id == "held":
                self.held.set()
                await self.barriers["source-retired"].wait()
            await send(f"terminal-{event_id}", terminal=wire.Terminal(
                invocation_id=invocation.invocation_id,
                outcome=wire.TerminalOutcome(
                    outcome=wire.SUCCEEDED, execution=wire.COMPLETED,
                    result=payload(raw, SCHEMAS["target-output"]),
                ),
            ))


async def run(test_binary, scenario):
    peers = Peers(scenario)
    server = grpc.aio.server()
    rpc.add_ModuleLinkServicer_to_server(peers, server)
    port = server.add_insecure_port("127.0.0.1:0")
    output = []
    try:
        await asyncio.wait_for(server.start(), 5)
        process = await asyncio.create_subprocess_exec(
            str(test_binary), "--ignored", "--exact", TEST, "--nocapture",
            env={**os.environ, "ROUTER_F_PEER_PORT": str(port), "ROUTER_F_PEER_SCENARIO": scenario},
            stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT,
        )

        async def read_output():
            async for line in process.stdout:
                text = line.decode(errors="replace").strip()
                output.append(text)
                if text.startswith("F_PEER "):
                    peers.barriers[text.removeprefix("F_PEER ")].set()
            return await process.wait()

        try:
            status = await asyncio.wait_for(read_output(), 25)
        except TimeoutError as error:
            raise AssertionError((scenario, output, peers.errors)) from error
        finally:
            if process.returncode is None:
                process.kill()
                await process.wait()
        assert status == 0 and "running 1 test" in output, (scenario, output, peers.errors)
        # Wait for server handlers to observe stream shutdown before inspecting extras.
        await asyncio.wait_for(server.stop(grace=2), 5)
        assert not peers.errors, (scenario, peers.errors)
        expected = [("module-a", 0)]
        if scenario != "wrong-ready":
            expected += [("module-b", 0), ("module-c", 0)]
        if scenario == "negotiated":
            expected.append(("module-a", 1))
            assert peers.receipts == [
                "zero", "one", "gap", "stopped", "independent", "held", "pending",
                "fresh-zero", "missing", "stopped-again", "sentinel",
            ]
            assert len(peers.invocation_ids) == sum(map(len, TARGETS.values()))
        else:
            assert not peers.receipts and not peers.invocation_ids
        assert sorted(peers.completed) == sorted(expected), (scenario, peers.completed, output)
    finally:
        await asyncio.wait_for(server.stop(grace=None), 5)
    print(f"Python/gRPC F ordered-source: {scenario}")


async def main(test_binary):
    for scenario in ("wrong-ready", "offer-only", "negotiated"):
        await run(test_binary, scenario)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run this smoke with assertions enabled (without -O).")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("test_binary", type=Path, help="compiled router-transport library test binary")
    asyncio.run(main(parser.parse_args().test_binary.resolve(strict=True)))
