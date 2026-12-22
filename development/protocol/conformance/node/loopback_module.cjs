"use strict";

const { createHash } = require("node:crypto");
const { join } = require("node:path");
const { parseArgs } = require("node:util");
const grpc = require("@grpc/grpc-js");
const { loadSync } = require("@grpc/proto-loader");

const idl = loadSync(join(__dirname, "..", "..", "router_module.proto"), {
  defaults: true,
  enums: String,
  keepCase: true,
  oneofs: true,
});
const { ModuleLink } = grpc.loadPackageDefinition(idl).router.module.v1;
const protocol = { major: 1, minor: 0 };
const moduleId = "module-a";
const lookupId = "lookup";
const lookupVersion = "1.0";
const profile = "router-json-schema-1";
const dialect = "https://json-schema.org/draft/2020-12/schema";
const itemsProfile = { id: "operation-items", major: 1, minor: 0, required: false };
const { values, positionals } = parseArgs({
  options: { "offer-items": { type: "boolean" }, "select-items": { type: "boolean" } },
  allowPositionals: true,
});
const [outputMode = "unary", scenario] = positionals;
if (!["unary", "events", "items"].includes(outputMode) || positionals.length > 2) {
  throw new Error(`unsupported fixture mode: ${outputMode}`);
}
const disconnectAfterDispatch = scenario === "disconnect-after-dispatch";
const sequenceError = disconnectAfterDispatch ? undefined : scenario;
const invalidSequences = { gap: 10, duplicate: 8, "out-of-order": 7 };
if (sequenceError !== undefined &&
    (outputMode === "unary" || !Object.hasOwn(invalidSequences, sequenceError))) {
  throw new Error(`unsupported sequence error: ${sequenceError}`);
}
const expectedQueries = outputMode === "events" || sequenceError ? ["alpha", "beta"] : ["hello"];

function schemaDocument(schemaId, schema) {
  // These schema literals are in canonical key order and use only ASCII,
  // booleans and no numbers. JSON.stringify is not a general JCS encoder.
  const bytes = Buffer.from(JSON.stringify({ $schema: dialect, ...schema }));
  return {
    utf8_json: bytes,
    schema_id: schemaId,
    schema_profile: profile,
    canonical_schema_digest: {
      algorithm: "sha-256",
      value: createHash("sha256").update(bytes).digest(),
    },
  };
}

const inputSchema = schemaDocument("lookup:input", {
  additionalProperties: false,
  properties: { query: { type: "string" } },
  required: ["query"],
  type: "object",
});
const outputSchema = schemaDocument("lookup:output", {
  additionalProperties: true,
  type: "object",
});
const itemSchema = schemaDocument("lookup:item", {
  additionalProperties: false,
  properties: { value: { type: "integer" } },
  required: ["value"],
  type: "object",
});
const descriptor = {
  module_id: moduleId,
  implementation_name: "node-loopback-module",
  implementation_version: "1",
  capabilities: [{ capability_id: lookupId, semantic_version: lookupVersion }],
  operations: [{
    operation_id: lookupId,
    semantic_version: lookupVersion,
    input_schema: inputSchema,
    output_schema: outputSchema,
    output_modes: [outputMode],
    ...(outputMode === "items" ? { item_schema: itemSchema } : {}),
    max_concurrency: expectedQueries.length,
  }],
  max_concurrency: expectedQueries.length,
};

function acceptsHandshake(frame) {
  if (frame.body !== "handshake") return false;
  const hello = frame.handshake;
  const range = hello.supported_protocol;
  const [offer] = hello.extensions;
  const validOffer = values["offer-items"] ?
    hello.extensions.length === 1 && offer.id === itemsProfile.id &&
      offer.major === itemsProfile.major && offer.minor === itemsProfile.minor && !offer.required :
    hello.extensions.length === 0;
  return frame.protocol?.major === protocol.major &&
    range?.major === protocol.major &&
    range.min_minor <= protocol.minor && protocol.minor <= range.max_minor &&
    frame.connection_generation?.value && frame.message_id?.value &&
    hello.configured_module_id === moduleId &&
    hello.router_instance_id?.value && hello.connection_nonce?.value &&
    validOffer;
}

function validInvocation(call) {
  const payload = call.input;
  const digest = inputSchema.canonical_schema_digest;
  return call.invocation_id?.value &&
    call.capability_id === lookupId && call.operation_id === lookupId &&
    call.operation_version === lookupVersion && call.output_mode === outputMode &&
    payload?.schema_id === inputSchema.schema_id && payload.schema_profile === profile &&
    payload.schema_digest?.algorithm === digest.algorithm &&
    digest.value.equals(payload.schema_digest.value);
}

// One line announces the listener; a second reports what crossed the wire.
// The runner closes stdin after closing the Router. No Python stubs are involved.
const observed = {
  connections: 0, handshake_received: false, invocations: 0, invocation_ids: {}, disconnected: false,
};
if (disconnectAfterDispatch) observed.side_effects = 0;
const utf8 = new TextDecoder("utf-8", { fatal: true });

function jsonPayload(data, schema = outputSchema) {
  return {
    utf8_json: Buffer.from(JSON.stringify(data)),
    schema_id: schema.schema_id,
    schema_profile: profile,
    schema_digest: schema.canonical_schema_digest,
  };
}

function connect(stream) {
  let generation;
  let failed = false;

  function reject(code, details) {
    failed = true;
    stream.emit("error", { code, details });
  }

  function send(body, payload, messageId = body) {
    stream.write({
      protocol,
      connection_generation: generation,
      message_id: { value: messageId },
      [body]: payload,
    });
  }

  if (++observed.connections !== 1) {
    reject(grpc.status.FAILED_PRECONDITION, "expected one Connect");
    return;
  }

  stream.on("end", () => {
    observed.disconnected = true;
    stream.end();
  });
  stream.on("cancelled", () => { observed.disconnected = true; });

  stream.on("data", frame => {
    if (failed) return;
    if (frame.body === "invocation") observed.invocations++;
    if (!generation) {
      if (!acceptsHandshake(frame)) {
        return reject(grpc.status.INVALID_ARGUMENT, "invalid Handshake");
      }
      generation = frame.connection_generation;
      observed.handshake_received = true;
      send("handshake_ack", {
        selected_protocol: protocol,
        generation_id: generation,
        descriptor,
        selected_extensions: values["select-items"] ? [itemsProfile] : [],
      });
      send("ready", { generation_id: generation });
      return;
    }

    if (frame.body !== "invocation" || observed.invocations > expectedQueries.length ||
        frame.protocol?.major !== protocol.major || frame.protocol?.minor !== protocol.minor ||
        frame.connection_generation?.value !== generation.value || !frame.message_id?.value ||
        !validInvocation(frame.invocation)) {
      return reject(grpc.status.INVALID_ARGUMENT, "unexpected Invocation frame");
    }

    const invocation = frame.invocation;
    let input;
    try {
      input = JSON.parse(utf8.decode(invocation.input.utf8_json));
    } catch {
      return reject(grpc.status.INVALID_ARGUMENT, "invalid UTF-8 JSON");
    }
    if (!input || !expectedQueries.includes(input.query) || Object.keys(input).length !== 1 ||
        Object.hasOwn(observed.invocation_ids, input.query) ||
        Object.values(observed.invocation_ids).includes(invocation.invocation_id.value)) {
      return reject(grpc.status.INVALID_ARGUMENT, "unexpected lookup input or invocation ID");
    }

    observed.invocation_ids[input.query] = invocation.invocation_id.value;
    if (disconnectAfterDispatch) {
      observed.side_effects++;
      // The peer has observed and applied the invocation exactly once. Close the
      // transport before a terminal; no retry/replay is requested by this peer.
      stream.end();
      return;
    }
    // In the two-call scenarios, neither call produces output until both have arrived.
    if (Object.keys(observed.invocation_ids).length !== expectedQueries.length) return;

    if (outputMode !== "unary") {
      const updates = expectedQueries.length === 1 ? [["hello", 7, 1], ["hello", 8, 2]] :
        [["alpha", 7, 1], ["beta", 20, 1], ["alpha", 8, 2]];
      if (sequenceError) {
        // Keep the frame ID distinct even when the sequence repeats.
        updates.push(["alpha", invalidSequences[sequenceError], 3]);
      }
      if (expectedQueries.length === 2) updates.push(["beta", 21, 2]);
      for (const [query, sequence, step] of updates) {
        const update = {
          invocation_id: { value: observed.invocation_ids[query] },
          sequence,
        };
        const frameId = `${outputMode}-${query}-${step === 3 ? "invalid" : sequence}`;
        if (outputMode === "items") {
          send("operation_item", {
            ...update, payload: jsonPayload({ value: query === "beta" ? step + 10 : step }, itemSchema),
          }, frameId);
        } else {
          send("operation_event", {
            ...update, event_kind: "progress", payload: jsonPayload({ query, step }),
          }, frameId);
        }
      }
    }

    for (const query of expectedQueries) {
      if (sequenceError && query === "alpha") continue; // The Router generates the failure locally.
      send("terminal", {
        invocation_id: { value: observed.invocation_ids[query] },
        outcome: {
          outcome: "SUCCEEDED",
          execution: "COMPLETED",
          result: jsonPayload({ ok: true, echo: { query } }),
        },
      }, `terminal-${query}`);
    }
  });
}

const server = new grpc.Server();
server.addService(ModuleLink.service, { connect });
server.bindAsync("127.0.0.1:0", grpc.ServerCredentials.createInsecure(), (error, port) => {
  if (error) {
    console.error(error);
    process.exitCode = 1;
    return;
  }
  console.log(JSON.stringify({ port }));
  process.stdin.on("end", () => {
    server.tryShutdown(() => console.log(JSON.stringify(observed)));
  });
  process.stdin.resume();
});
