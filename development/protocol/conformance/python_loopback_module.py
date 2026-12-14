"""Minimal ModuleLink peer built from the IDL with grpcio, without the Rust SDK."""

import asyncio
import hashlib
import json

import grpc
import router_module_pb2 as wire
import router_module_pb2_grpc as rpc

MODULE_ID = "module-a"
OPERATION_ID = CAPABILITY_ID = "lookup"
OPERATION_VERSION = "1.0"
PROTOCOL = wire.ProtocolVersion(major=1, minor=0)
SCHEMA_PROFILE = "router-json-schema-1"
SCHEMA_DIALECT = "https://json-schema.org/draft/2020-12/schema"
INVALID_SEQUENCES = {"gap": 10, "duplicate": 8, "out-of-order": 7}
ITEMS_PROFILE = wire.ExtensionProfile(id="operation-items", major=1, minor=0)


def schema_document(schema_id, **keywords):
    # For these literals (ASCII keys/strings, booleans, no numbers), sorted compact
    # Python JSON equals the profile's canonical JSON. This is not a general JCS encoder.
    source = json.dumps(
        {"$schema": SCHEMA_DIALECT, "type": "object", **keywords},
        sort_keys=True,
        separators=(",", ":"),
    ).encode("utf-8")
    return wire.SchemaDocument(
        utf8_json=source,
        schema_id=schema_id,
        schema_profile=SCHEMA_PROFILE,
        canonical_schema_digest=wire.Digest(
            algorithm="sha-256", value=hashlib.sha256(source).digest()
        ),
    )


class LoopbackModule(rpc.ModuleLinkServicer):
    def __init__(
        self, output_mode="unary", sequence_error=None, *, offer_items=False, select_items=False,
    ):
        self.output_mode = output_mode
        self.sequence_error = sequence_error
        self.offer_items = offer_items
        self.select_items = select_items
        self.expected_queries = {"alpha", "beta"} if output_mode == "events" or sequence_error else {"hello"}
        self.connections = 0
        self.handshake_received = False
        self.invocations = 0
        self.invocation_ids = {}
        self.disconnected = asyncio.Event()
        self.input_schema = schema_document(
            "lookup:input",
            properties={"query": {"type": "string"}},
            required=["query"],
            additionalProperties=False,
        )
        self.output_schema = schema_document("lookup:output", additionalProperties=True)
        self.item_schema = schema_document(
            "lookup:item", properties={"value": {"type": "integer"}},
            required=["value"], additionalProperties=False,
        )

    def output_payload(self, data, schema=None):
        schema = self.output_schema if schema is None else schema
        return wire.JsonPayload(
            utf8_json=json.dumps(data).encode("utf-8"),
            schema_id=schema.schema_id,
            schema_profile=SCHEMA_PROFILE,
            schema_digest=schema.canonical_schema_digest,
        )

    async def Connect(self, requests, context):
        self.connections += 1
        if self.connections != 1:
            await context.abort(grpc.StatusCode.FAILED_PRECONDITION, "expected one Connect")
        try:
            first = await anext(requests, None)
            if not self.valid_handshake(first):
                await context.abort(grpc.StatusCode.INVALID_ARGUMENT, "invalid Handshake")
            if list(first.handshake.extensions) != ([ITEMS_PROFILE] if self.offer_items else []):
                await context.abort(grpc.StatusCode.INVALID_ARGUMENT, "unexpected extension offer")
            self.handshake_received = True
            generation = first.connection_generation

            def frame(message_id, **body):
                return wire.ServerFrame(
                    protocol=PROTOCOL,
                    connection_generation=generation,
                    message_id=wire.Id(value=message_id),
                    **body,
                )

            operation = wire.OperationDescriptor(
                operation_id=OPERATION_ID,
                semantic_version=OPERATION_VERSION,
                input_schema=self.input_schema,
                output_schema=self.output_schema,
                output_modes=[self.output_mode],
                max_concurrency=len(self.expected_queries),
            )
            if self.output_mode == "items":
                operation.item_schema.CopyFrom(self.item_schema)
            yield frame(
                "ack",
                handshake_ack=wire.HandshakeAck(
                    selected_protocol=PROTOCOL,
                    generation_id=generation,
                    selected_extensions=[ITEMS_PROFILE] if self.select_items else [],
                    descriptor=wire.CapabilityDescriptor(
                        module_id=MODULE_ID,
                        implementation_name="python-loopback-module",
                        implementation_version="1",
                        capabilities=[
                            wire.Capability(
                                capability_id=CAPABILITY_ID,
                                semantic_version=OPERATION_VERSION,
                            )
                        ],
                        operations=[operation],
                        max_concurrency=len(self.expected_queries),
                    ),
                ),
            )
            yield frame("ready", ready=wire.Ready(generation_id=generation))

            # Keep reading until the router closes so the runner can verify the wire count.
            async for request in requests:
                if request.WhichOneof("body") != "invocation":
                    await context.abort(grpc.StatusCode.INVALID_ARGUMENT, "expected Invocation")
                self.invocations += 1
                if (
                    request.protocol != PROTOCOL
                    or request.connection_generation != generation
                    or not request.message_id.value
                    or self.invocations > len(self.expected_queries)
                ):
                    await context.abort(grpc.StatusCode.INVALID_ARGUMENT, "unexpected client frame")

                invocation = request.invocation
                payload = invocation.input
                if (
                    not invocation.invocation_id.value
                    or invocation.capability_id != CAPABILITY_ID
                    or invocation.operation_id != OPERATION_ID
                    or invocation.operation_version != OPERATION_VERSION
                    or invocation.output_mode != self.output_mode
                    or payload.schema_id != self.input_schema.schema_id
                    or payload.schema_profile != SCHEMA_PROFILE
                    or payload.schema_digest != self.input_schema.canonical_schema_digest
                ):
                    await context.abort(grpc.StatusCode.INVALID_ARGUMENT, "invalid invocation metadata")
                try:
                    data = json.loads(payload.utf8_json.decode("utf-8"))
                except (UnicodeDecodeError, json.JSONDecodeError):
                    await context.abort(grpc.StatusCode.INVALID_ARGUMENT, "invalid UTF-8 JSON")
                if (
                    not isinstance(data, dict)
                    or data.keys() != {"query"}
                    or not isinstance(data["query"], str)
                    or data["query"] not in self.expected_queries
                    or data["query"] in self.invocation_ids
                    or invocation.invocation_id.value in self.invocation_ids.values()
                ):
                    await context.abort(grpc.StatusCode.INVALID_ARGUMENT, "unexpected lookup input")

                self.invocation_ids[data["query"]] = invocation.invocation_id.value
                # Barrier: neither call produces output until both have arrived.
                if self.invocation_ids.keys() != self.expected_queries:
                    continue

                if self.output_mode == "events":
                    events = [("alpha", 7, 1), ("beta", 20, 1), ("alpha", 8, 2)]
                    if self.sequence_error:
                        # Keep the frame ID distinct even when the event sequence repeats.
                        events.append(("alpha", INVALID_SEQUENCES[self.sequence_error], 3))
                    events.append(("beta", 21, 2))
                    for query, sequence, step in events:
                        yield frame(
                            f"event-{query}-invalid" if step == 3 else f"event-{query}-{sequence}",
                            operation_event=wire.OperationEvent(
                                invocation_id=wire.Id(value=self.invocation_ids[query]),
                                sequence=sequence,
                                event_kind="progress",
                                payload=self.output_payload({"query": query, "step": step}),
                            ),
                        )

                if self.output_mode == "items":
                    items = [("hello", 7, 1), ("hello", 8, 2)]
                    if self.sequence_error:
                        # Keep the frame ID distinct even when the item sequence repeats.
                        items = [
                            ("alpha", 7, 1), ("beta", 20, 11), ("alpha", 8, 2),
                            ("alpha", INVALID_SEQUENCES[self.sequence_error], 3), ("beta", 21, 12),
                        ]
                    for query, sequence, value in items:
                        yield frame(
                            f"item-{query}-invalid" if value == 3 else f"item-{query}-{sequence}",
                            operation_item=wire.OperationItem(
                                invocation_id=wire.Id(value=self.invocation_ids[query]),
                                sequence=sequence,
                                payload=self.output_payload({"value": value}, self.item_schema),
                            ),
                        )

                for query in sorted(self.invocation_ids):
                    if self.sequence_error and query == "alpha":
                        continue  # The Router must generate the failure locally.
                    yield frame(
                        f"terminal-{query}",
                        terminal=wire.Terminal(
                            invocation_id=wire.Id(value=self.invocation_ids[query]),
                            outcome=wire.TerminalOutcome(
                                outcome=wire.SUCCEEDED,
                                execution=wire.COMPLETED,
                                result=self.output_payload({"ok": True, "echo": {"query": query}}),
                            ),
                        ),
                    )
        finally:
            self.disconnected.set()

    @staticmethod
    def valid_handshake(frame):
        if frame is None or frame.WhichOneof("body") != "handshake":
            return False
        handshake = frame.handshake
        offered = handshake.supported_protocol
        return (
            frame.protocol.major == offered.major == PROTOCOL.major
            and offered.min_minor <= PROTOCOL.minor <= offered.max_minor
            and bool(frame.connection_generation.value)
            and bool(frame.message_id.value)
            and handshake.configured_module_id == MODULE_ID
            and bool(handshake.router_instance_id.value)
            and bool(handshake.connection_nonce.value)
            and not any(extension.required for extension in handshake.extensions)
        )
