"""Exercise the Rust causal-work owner over TLS with independent grpcio peers."""

import argparse
import asyncio
import datetime
import os
from pathlib import Path
import tempfile

import grpc
from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.x509.oid import NameOID

import router_module_pb2 as wire
import router_module_pb2_grpc as rpc
from python_loopback_module import PROTOCOL, schema_document


TEST = "tests::route_owner_tests::causal_work_tests::grpc::e_causal_work_python_grpc_peer"
AUTH = "Bearer causal-work-fixture-token"
BASE = wire.ExtensionProfile(id="causal-work", major=1)
STATUS = wire.ExtensionProfile(id="causal-work-status", major=1)
SCHEMA = schema_document(
    "profile", properties={"name": {"type": "string"}}, required=["name"],
    additionalProperties=False,
)
PAYLOAD = wire.JsonPayload(
    utf8_json=b'{"name":"x"}', schema_id=SCHEMA.schema_id,
    schema_profile=SCHEMA.schema_profile, schema_digest=SCHEMA.canonical_schema_digest,
)
SUCCESS = wire.TerminalOutcome(outcome=wire.SUCCEEDED, execution=wire.COMPLETED, result=PAYLOAD)


def ident(value):
    return wire.Id(value=value)


def identity():
    key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "localhost")])
    now = datetime.datetime.now(datetime.timezone.utc)
    cert = (
        x509.CertificateBuilder().subject_name(name).issuer_name(name).public_key(key.public_key())
        .serial_number(x509.random_serial_number()).not_valid_before(now - datetime.timedelta(minutes=5))
        .not_valid_after(now + datetime.timedelta(hours=1))
        .add_extension(x509.SubjectAlternativeName([x509.DNSName("localhost")]), critical=False)
        .sign(key, hashes.SHA256()).public_bytes(serialization.Encoding.PEM)
    )
    pem = key.private_bytes(
        serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8, serialization.NoEncryption(),
    )
    return cert, grpc.ssl_server_credentials([(pem, cert)])


class Stream:
    def __init__(self, requests, context, generation):
        self.requests = requests
        self.context = context
        self.generation = generation

    async def send(self, label, **body):
        await self.context.write(wire.ServerFrame(
            protocol=PROTOCOL, connection_generation=self.generation, message_id=ident(label), **body,
        ))

    async def frame(self):
        frame = await anext(self.requests)
        assert frame.protocol == PROTOCOL and frame.connection_generation == self.generation, frame
        return frame

    async def receive(self, body):
        frame = await self.frame()
        assert frame.WhichOneof("body") == body, frame
        return getattr(frame, body)

    async def invocation(self):
        invocation = await self.receive("invocation")
        assert invocation.invocation_id.value and invocation.input == PAYLOAD, invocation
        assert invocation.capability_id == invocation.operation_id == "lookup", invocation
        assert invocation.operation_version == "1.0" and invocation.output_mode == "unary", invocation
        return invocation

    async def finish(self, invocation):
        await self.send("terminal", terminal=wire.Terminal(
            invocation_id=invocation.invocation_id, outcome=SUCCESS,
        ))

    async def attempt(self, label, task, *, cancel=False):
        if cancel:
            await self.send(label, runtime_cancel=wire.RuntimeCancel(task_id=task, reason="fixture stop"))
        else:
            await self.send(label, runtime_query=wire.RuntimeQuery(task_id=task))

    async def expect_end(self):
        extra = await anext(self.requests, None)
        assert extra is None, extra


class Peers(rpc.ModuleLinkServicer):
    def __init__(self, scenario):
        self.scenario = scenario
        self.connections = []
        self.completed = []
        self.errors = []
        self.barriers = {label: asyncio.Event() for label in (
            "children-running", "parent-settled", "replacement-active",
        )}
        self.foreign_task = asyncio.Future()
        self.foreign_checked = asyncio.Event()
        self.children = []

    async def Connect(self, requests, context):
        try:
            if dict(context.invocation_metadata()).get("authorization") != AUTH:
                await context.abort(grpc.StatusCode.UNAUTHENTICATED, "missing fixture authorization")
            await self.connect(requests, context)
        except Exception as error:
            self.errors.append(repr(error))
            raise

    async def connect(self, requests, context):
        first = await anext(requests)
        assert first.WhichOneof("body") == "handshake"
        module = first.handshake.configured_module_id
        assert module in ("module-a", "module-b", "module-c"), module
        generation = ident(f"generation-{module[-1]}")
        assert first.connection_generation == generation
        assert list(first.handshake.extensions) == [BASE, STATUS]
        index = self.connections.count(module)
        assert index == 0 or (index == 1 and module == "module-a" and self.scenario == "negotiated")
        self.connections.append(module)
        stream = Stream(requests, context, generation)
        selected = []
        if self.scenario == "negotiated" and module in ("module-a", "module-b"):
            selected = [BASE, STATUS]
        elif self.scenario == "base-only" and module == "module-a":
            selected = [BASE]
        await stream.send("ack", handshake_ack=wire.HandshakeAck(
            selected_protocol=PROTOCOL, generation_id=generation, selected_extensions=selected,
            descriptor=wire.CapabilityDescriptor(
                module_id=module, implementation_name="python-causal-work", implementation_version="1",
                capabilities=[wire.Capability(capability_id="lookup", semantic_version="1.0")],
                operations=[wire.OperationDescriptor(
                    operation_id="lookup", semantic_version="1.0", input_schema=SCHEMA,
                    output_schema=SCHEMA, output_modes=["unary"], supports_cancel=True, max_concurrency=1,
                )],
                max_concurrency=1,
            ),
        ))
        await stream.send("ready", ready=wire.Ready(generation_id=generation))

        if module == "module-a" and index == 0:
            await self.source(stream)
        elif module == "module-a":
            await self.barriers["replacement-active"].wait()
            # The original session was closed after proving both records existed.
            # Reuse the module, generation and credential and try both operations.
            await self.check_denied(stream, "replacement", self.children[0].task_id, self.children[1].task_id)
            # End this RPC after its correlated denials so the owner can retire it.
        else:
            if module == "module-b" and self.scenario != "legacy":
                await stream.finish(await stream.invocation())
                if self.scenario == "negotiated":
                    task = await self.foreign_task
                    await self.check_denied(stream, "foreign", task, task)
                    self.foreign_checked.set()
            await stream.expect_end()
        self.completed.append((module, index))

    async def check_denied(self, stream, prefix, query_task, cancel_task):
        attempts = {f"{prefix}-query": query_task, f"{prefix}-cancel": cancel_task,
                    f"{prefix}-missing": ident("missing-task")}
        for label, task in attempts.items():
            await stream.attempt(label, task, cancel=label.endswith("-cancel"))
        while attempts:
            reply = await stream.receive("runtime_status")
            assert reply.task_id == attempts.pop(reply.request_message_id.value), reply
            assert reply.WhichOneof("result") == "failure", reply
            assert reply.failure == wire.RUNTIME_LOOKUP_FAILURE_NOT_FOUND, reply

    async def source(self, stream):
        parent = await stream.invocation()
        assert parent.causal.runtime_id.value and parent.causal.remaining_budget_ms > 0, parent
        causal = wire.CausalContext(
            runtime_id=parent.causal.runtime_id, parent_invocation_id=parent.invocation_id,
            remaining_budget_ms=parent.causal.remaining_budget_ms,
        )
        group = wire.BranchGroupRequest(
            group_id=ident("group"), causal=causal, join=wire.JOIN_ALL, max_parallelism=1,
            branches=[wire.BranchCall(branch_id=ident("branch"), route_id="a-to-b", payload=PAYLOAD)],
        )
        if self.scenario != "legacy":
            await stream.send("group-attempt", branch_group_request=group)
            assert await stream.receive("branch_group_result") == wire.BranchGroupResult(
                group_id=group.group_id, request_message_id=ident("group-attempt"), join_satisfied=True,
                outcomes=[wire.BranchOutcome(branch_id=ident("branch"), outcome=SUCCESS)],
            )

        if self.scenario != "negotiated":
            await stream.finish(parent)
            await self.barriers["parent-settled"].wait()
            if self.scenario == "legacy":
                await stream.send("unselected-base", branch_group_request=group)
            else:
                await stream.attempt("unselected-status", ident("missing-task"))
            await stream.expect_end()
            return

        for index in range(2):
            label = f"create-{index}"
            request_id = ident(f"child-{index}")
            await stream.send(label, create_runtime=wire.CreateRuntime(
                request_id=request_id, parent=causal, input=PAYLOAD,
                allowed_profile_id="profile", idempotency_key=request_id.value,
            ))
            accepted = await stream.receive("runtime_accepted")
            assert accepted.request_id == request_id and accepted.request_message_id == ident(label), accepted
            assert accepted.task_id.value and accepted.runtime_id.value, accepted
            self.children.append(accepted)
        first, second = self.children
        assert first.task_id != second.task_id and first.runtime_id != second.runtime_id
        await self.barriers["children-running"].wait()
        self.foreign_task.set_result(first.task_id)
        await self.foreign_checked.wait()

        async def snapshots(expected, *, terminal_notice=False):
            notice = None
            replies = {}
            while expected or (terminal_notice and notice is None):
                frame = await stream.frame()
                if frame.WhichOneof("body") == "runtime_notice":
                    assert terminal_notice and notice is None, frame
                    notice = frame.runtime_notice
                    assert notice.task_id == first.task_id and notice.runtime_id == first.runtime_id, notice
                    assert notice.sequence == 1 and notice.terminal.outcome == wire.CANCELLED, notice
                    continue
                assert frame.WhichOneof("body") == "runtime_status", frame
                reply = frame.runtime_status
                label = reply.request_message_id.value
                child, phase = expected.pop(label)
                assert reply.task_id == child.task_id and reply.WhichOneof("result") == "snapshot", reply
                snapshot = reply.snapshot
                assert snapshot.runtime_id == child.runtime_id and snapshot.phase == phase, reply
                assert snapshot.HasField("terminal") == (phase == wire.RUNTIME_PHASE_CANCELLED), reply
                replies[label] = snapshot
            return replies, notice

        running = wire.RUNTIME_PHASE_RUNNING
        await stream.attempt("query-first", first.task_id)
        await stream.attempt("query-first-again", first.task_id)
        await snapshots({"query-first": (first, running), "query-first-again": (first, running)})
        await stream.attempt("cancel-first", first.task_id, cancel=True)
        await stream.attempt("query-sibling", second.task_id)
        _, notice = await snapshots({
            "cancel-first": (first, wire.RUNTIME_PHASE_CANCELLING), "query-sibling": (second, running),
        }, terminal_notice=True)

        await stream.finish(parent)
        await self.barriers["parent-settled"].wait()
        await stream.attempt("retained-query", first.task_id)
        await stream.attempt("retained-cancel", first.task_id, cancel=True)
        await stream.attempt("sibling-after-parent", second.task_id)
        cancelled = wire.RUNTIME_PHASE_CANCELLED
        retained, _ = await snapshots({
            "retained-query": (first, cancelled), "retained-cancel": (first, cancelled),
            "sibling-after-parent": (second, running),
        })
        assert retained["retained-query"] == retained["retained-cancel"]
        assert retained["retained-query"].terminal == notice.terminal
        # Ending this RPC retires the exact session before the replacement opens.


async def run(test_binary, port, ca, peers):
    process = await asyncio.create_subprocess_exec(
        str(test_binary), "--ignored", "--exact", TEST, "--nocapture",
        env={**os.environ, "ROUTER_E_PEER_PORT": str(port), "ROUTER_E_PEER_CA": str(ca),
             "ROUTER_E_PEER_SCENARIO": peers.scenario},
        stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.STDOUT,
    )
    output = []

    async def read_output():
        async for line in process.stdout:
            text = line.decode(errors="replace").strip()
            output.append(text)
            if text.startswith("E_PEER "):
                peers.barriers[text.removeprefix("E_PEER ")].set()
        return await process.wait()

    try:
        status = await asyncio.wait_for(read_output(), 30)
        assert status == 0 and "running 1 test" in output, (peers.scenario, output, peers.errors)
    except TimeoutError as error:
        raise AssertionError((peers.scenario, output, peers.errors)) from error
    finally:
        if process.returncode is None:
            process.kill()
            await process.wait()


async def main(test_binary):
    cert, credentials = identity()
    with tempfile.TemporaryDirectory(prefix="router-e-peer-") as directory:
        ca = Path(directory) / "public-cert.pem"
        ca.write_bytes(cert)
        for scenario in ("legacy", "base-only", "negotiated"):
            peers = Peers(scenario)
            server = grpc.aio.server()
            rpc.add_ModuleLinkServicer_to_server(peers, server)
            port = server.add_secure_port("localhost:0", credentials)
            try:
                await asyncio.wait_for(server.start(), 5)
                await run(test_binary, port, ca, peers)
                await asyncio.wait_for(server.stop(grace=2), 5)
                assert not peers.errors, (scenario, peers.errors)
                expected = [("module-a", 0), ("module-b", 0), ("module-c", 0)]
                if scenario == "negotiated":
                    expected.append(("module-a", 1))
                assert sorted(peers.completed) == sorted(expected), (scenario, peers.completed)
            finally:
                await asyncio.wait_for(server.stop(grace=None), 5)
            print(f"Python/gRPC E causal-work: {scenario}")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run this smoke with assertions enabled (without -O).")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("test_binary", type=Path, help="compiled router-transport library test binary")
    asyncio.run(main(parser.parse_args().test_binary.resolve(strict=True)))
