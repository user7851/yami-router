"""Exercise Transfer using an independent grpcio ModuleLink consumer."""

import argparse
import asyncio
import hashlib
import os
from pathlib import Path

import grpc
import router_module_pb2 as wire
import router_module_pb2_grpc as rpc
from python_loopback_module import PROTOCOL, schema_document

PROFILES = [wire.ExtensionProfile(id=name, major=1) for name in (
    "transfer-result", "transfer-grant-ready",
)]
AUTH = "Bearer fixture-router"
DATA = b"abcd"
MEDIA_TYPE = "application/octet-stream"
DIGEST = wire.Digest(algorithm="sha256", value=hashlib.sha256(DATA).digest())
SCHEMA = schema_document(
    "profile", properties={"name": {"type": "string"}},
    required=["name"], additionalProperties=False,
)
TEST = "tests::transfer_grant_tests::result_rpc_tests::python_grpc_transfer_peer"


class TransferModule(rpc.ModuleLinkServicer):
    """One authenticated test Connect and one result slot; no retained payload queue."""

    def __init__(self, mode, *, installed_owner=False):
        self.mode = mode
        self.installed_owner = installed_owner
        self.connects = 0
        self.opens = 0
        self.receipts = 0
        self.session = None
        self.grant = None
        self.last_grant = None
        self.receipt_expiry = None
        self.receipt_observed = asyncio.Event()

    @staticmethod
    async def authenticate(context):
        if [value for key, value in context.invocation_metadata() if key == "authorization"] != [AUTH]:
            await context.abort(grpc.StatusCode.UNAUTHENTICATED, "unauthenticated test peer")

    async def Connect(self, requests, context):
        await self.authenticate(context)
        self.connects += 1
        if self.connects != 1:
            await context.abort(grpc.StatusCode.FAILED_PRECONDITION, "expected one Connect")
        first = await anext(requests)
        assert first.WhichOneof("body") == "handshake"
        assert first.handshake.configured_module_id == "module-a"
        assert list(first.handshake.extensions) == [
            wire.ExtensionProfile(id=profile.id, major=1, required=self.installed_owner)
            for profile in PROFILES
        ]
        generation = first.connection_generation

        def frame(label, **body):
            return wire.ServerFrame(
                protocol=PROTOCOL, connection_generation=generation,
                message_id=wire.Id(value=label), **body,
            )

        async def receive(body):
            message = await anext(requests)
            assert message.protocol == PROTOCOL and message.connection_generation == generation
            assert message.WhichOneof("body") == body
            return getattr(message, body)

        session = asyncio.Event()
        self.session = session
        try:
            yield frame("ack", handshake_ack=wire.HandshakeAck(
                generation_id=generation, selected_protocol=PROTOCOL,
                selected_extensions=PROFILES,
                descriptor=wire.CapabilityDescriptor(
                    module_id="module-a", implementation_name="python-transfer", implementation_version="1",
                    capabilities=[wire.Capability(capability_id="lookup", semantic_version="1.0")],
                    operations=[wire.OperationDescriptor(
                        operation_id="lookup", semantic_version="1.0", input_schema=SCHEMA,
                        output_schema=SCHEMA, output_modes=["events"], max_concurrency=1,
                        media=[wire.MediaCapability(
                            media_kind="binary", media_types=[MEDIA_TYPE], encodings=["identity"],
                            supports_transfer=True, extension_profile="transfer-result",
                        )],
                    )],
                    extensions=PROFILES, max_concurrency=1,
                ),
            ))
            yield frame("ready", ready=wire.Ready(generation_id=generation))
            invocation = await receive("invocation")
            grant = await receive("transfer_grant")
            assert grant.invocation_id == invocation.invocation_id
            assert grant.runtime_id == invocation.causal.runtime_id
            assert grant.max_bytes == len(DATA) and 0 < grant.remaining_ttl_ms <= 5000
            deadline = asyncio.get_running_loop().time() + grant.remaining_ttl_ms / 1000
            self.grant = (session, grant, deadline)
            self.last_grant = grant
            yield frame("grant-ready", transfer_grant_ready=wire.TransferGrantReady(
                transfer_id=grant.transfer_id, runtime_id=grant.runtime_id,
                invocation_id=grant.invocation_id,
            ))
            if self.mode != "receipt-error":
                if self.mode == "early-reference":
                    await self.receipt_observed.wait()
                else:
                    committed = await receive("transfer_result_committed")
                    assert committed.transfer_id == grant.transfer_id
                    assert committed.runtime_id == grant.runtime_id
                    assert committed.invocation_id == grant.invocation_id
                assert self.receipt_expiry is not None
                yield frame("reference", operation_event=wire.OperationEvent(
                    invocation_id=grant.invocation_id, sequence=0, event_kind="result",
                    data=[wire.DataPart(
                        media_kind="binary", media_type=MEDIA_TYPE, encoding="identity",
                        length=len(DATA) + (self.mode == "wrong-reference"), digest=DIGEST,
                        transfer_id=grant.transfer_id, expires_unix_ms=self.receipt_expiry,
                    )],
                ))
                if self.installed_owner and self.mode in ("success", "expiry", "close"):
                    yield frame("terminal", terminal=wire.Terminal(
                        invocation_id=grant.invocation_id,
                        outcome=wire.TerminalOutcome(outcome=wire.SUCCEEDED, execution=wire.COMPLETED),
                    ))
            if self.installed_owner:
                async for message in requests:
                    if message.WhichOneof("body") == "cancel":
                        assert message.cancel.invocation_id == grant.invocation_id
                    else:
                        assert message.WhichOneof("body") == "invocation"
                        assert not message.invocation.HasField("causal")
                        yield frame("second-terminal", terminal=wire.Terminal(
                            invocation_id=message.invocation.invocation_id,
                            outcome=wire.TerminalOutcome(outcome=wire.SUCCEEDED, execution=wire.COMPLETED),
                        ))
                return
            async for _ in requests:
                raise AssertionError("unexpected Connect frame after grant acknowledgment")
        finally:
            # grpc.aio handlers share one event loop. No suspension between these
            # mutations, or between Transfer's authorization check and consume.
            self.session = None
            self.grant = None
            session.set()

    async def Transfer(self, requests, context):
        await self.authenticate(context)
        self.opens += 1
        open_frame = await anext(requests, None)
        pending = self.grant
        if open_frame is None or pending is None:
            await context.abort(grpc.StatusCode.PERMISSION_DENIED, "no live grant")
        session, grant, deadline = pending
        if (
            self.session is not session or asyncio.get_running_loop().time() >= deadline
            or open_frame.WhichOneof("body") != "open" or open_frame.sequence != 0
            or open_frame.transfer_id != grant.transfer_id or open_frame.runtime_id != grant.runtime_id
            or open_frame.related_invocation_id != grant.invocation_id
        ):
            await context.abort(grpc.StatusCode.PERMISSION_DENIED, "wrong grant scope")
        self.grant = None
        metadata = open_frame.open
        if (
            metadata.direction != "module-to-router" or metadata.media_type != MEDIA_TYPE
            or metadata.declared_length != len(DATA) or metadata.declared_length > grant.max_bytes
            or metadata.declared_digest != DIGEST
            or not 0 < metadata.chunk_limit <= (1024 * 1024 if self.installed_owner else len(DATA))
        ):
            await context.abort(grpc.StatusCode.INVALID_ARGUMENT, "invalid Open metadata")

        def frame(**body):
            return wire.TransferFrame(
                transfer_id=grant.transfer_id, runtime_id=grant.runtime_id,
                related_invocation_id=grant.invocation_id, **body,
            )

        async def exchange():
            for seq, offset in enumerate(range(0, len(DATA), metadata.chunk_limit)):
                await context.write(frame(sequence=seq, chunk=DATA[offset:offset + metadata.chunk_limit]))
            await context.write(frame(finish=wire.TransferFinish(actual_length=len(DATA), actual_digest=DIGEST)))
            receipt = await anext(requests, None)
            assert receipt is not None and receipt == frame(receipt=receipt.receipt)
            assert receipt.receipt.complete and not receipt.receipt.failure and receipt.receipt.expires_unix_ms > 0
            assert await anext(requests, None) is None
            self.receipts += 1
            self.receipt_expiry = receipt.receipt.expires_unix_ms
            self.receipt_observed.set()
            if self.mode == "early-reference":
                # Keep trailers behind the test's Connect close, so the event
                # reaches the Router while the receipt is still provisional.
                await session.wait()

        work = asyncio.create_task(exchange())
        revoked = asyncio.create_task(session.wait())
        try:
            done, _ = await asyncio.wait(
                (work, revoked), timeout=max(0, deadline - asyncio.get_running_loop().time()),
                return_when=asyncio.FIRST_COMPLETED,
            )
            if revoked in done:
                await context.abort(grpc.StatusCode.CANCELLED, "Connect closed")
            if work not in done:
                await context.abort(grpc.StatusCode.DEADLINE_EXCEEDED, "grant expired")
            await work
            if self.mode == "receipt-error":
                await context.abort(grpc.StatusCode.DATA_LOSS, "fixture did not accept Receipt")
        finally:
            for task in (work, revoked):
                task.cancel()
            await asyncio.gather(work, revoked, return_exceptions=True)


async def run(binary, mode):
    module = TransferModule(mode)
    server = grpc.aio.server(options=[("grpc.max_receive_message_length", 16_384)], maximum_concurrent_rpcs=2)
    rpc.add_ModuleLinkServicer_to_server(module, server)
    port = server.add_insecure_port("127.0.0.1:0")
    try:
        await server.start()
        process = await asyncio.create_subprocess_exec(
            str(binary), "--ignored", "--exact", TEST,
            env={**os.environ, "ROUTER_TRANSFER_PEER_PORT": str(port), "ROUTER_TRANSFER_PEER_MODE": mode},
            stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT,
        )
        try:
            output, _ = await asyncio.wait_for(process.communicate(), 15)
        finally:
            if process.returncode is None:
                process.kill()
                await process.wait()
        assert process.returncode == 0, output.decode(errors="replace")
        assert (module.connects, module.opens, module.receipts) == (1, 1, 1)
    finally:
        await server.stop(grace=None)
    print(f"Python/gRPC Transfer: {mode}")


async def main(binary):
    for mode in ("success", "receipt-error", "wrong-reference", "early-reference"):
        await run(binary, mode)


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run with assertions enabled (without -O).")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("test_binary", type=Path)
    asyncio.run(main(parser.parse_args().test_binary.resolve(strict=True)))
