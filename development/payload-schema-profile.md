# Normative payload schema profile: `router-json-schema-1`

**Status:** нормативная часть `development/router-platform-specification.md` §3.1. Этот профиль задаёт operation payload schemas для первой версии. Он не является полной реализацией JSON Schema Draft 2020-12.

## Dialect and encoding

- Schema document is a UTF-8 JSON object, maximum 1 MiB per module descriptor and nesting depth 64.
- The declared dialect is Draft 2020-12, but only the keywords listed below are accepted. Any other keyword, including unknown extension keywords, rejects the descriptor before `Ready`.
- Every schema node MUST contain exactly one of `type` or `$ref`. A node with `type` accepts exactly one value from `object`, `array`, `string`, `integer`, `number`, `boolean`, `null`; a `$ref` node may contain no validation keywords other than `$ref`, `title`, and `description`. A union of types is not supported.
- Schema keywords are case-sensitive. Duplicate JSON object member names are invalid. No coercion, implicit defaults, property removal, or mutation occurs during validation.
- Schemas are immutable for a module generation and identified by `(schema_id, schema_profile, SHA-256(canonical schema bytes))`. Canonicalization for digest is RFC 8785 JSON Canonicalization Scheme (JCS); validators compare the canonical digest before use. Every JSON number is converted directly from its token to IEEE-754 binary64 using correctly rounded conversion before validation or canonicalization. Reject a number if conversion is non-finite, if a non-zero token underflows to zero, if the resulting binary64 value is mathematically integral and outside the safe integer range `[-(2^53-1), 2^53-1]`, or if the absolute value of the explicit exponent in its token exceeds 10,000. A token without an exponent has exponent zero; do not infer an exponent from the decimal point or digit count. Nonzero subnormal binary64 values are permitted. These are input/resource constraints, not an exact-decimal arithmetic guarantee. Decimal spellings that map to the same binary64 value have the same numeric meaning. Negative zero and positive zero are equal and canonicalize as zero.
- `$ref` supports only JSON Pointer fragments into the same schema document (`#` or `#/...`). External URI, anchors, network/file resolution, and reference cycles are rejected. Unreferenced `$defs` are allowed; only `$defs` and `$ref` are accepted reference-related keywords.

## Accepted keywords

| Keyword | Applies to | Meaning |
|---|---|---|
| `type` | all | Exactly one type from the accepted set; required at each schema node |
| `title`, `description` | all | Annotation only; no validation effect |
| `$defs`, `$ref` | all | Local definitions and JSON Pointer references as above |
| `enum`, `const` | all | JSON value equality; numeric values compare as IEEE-754 binary64, all other types use exact JSON value equality. If both appear, both constraints apply |
| `properties`, `required`, `additionalProperties` | object | Property schemas, required names, and explicit unknown-property policy |
| `minProperties`, `maxProperties` | object | Inclusive member-count bounds |
| `items`, `minItems`, `maxItems`, `uniqueItems` | array | One schema for every item; inclusive length bounds; uniqueness by JSON value equality, with numeric values compared as IEEE-754 binary64 |
| `minLength`, `maxLength` | string | Inclusive Unicode scalar-value count, not UTF-8 byte count |
| `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum` | number/integer | Inclusive/exclusive numeric bounds compared in IEEE-754 binary64 |

`additionalProperties` is REQUIRED for every `object` schema and must be either boolean or a schema object. `required` names must also exist in `properties`. `items` is REQUIRED for every `array` schema. Bounds must be non-negative integers where applicable and consistent (`min* <= max*`). Parse each JSON numeric token directly to IEEE-754 binary64 using correctly rounded conversion. The resulting finite binary64 value is the normative value for numeric type checks, bounds, `const`, `enum`, equality, and `uniqueItems`; do not retain or compare the original decimal token for numeric semantics. Integer type means the binary64 value is finite and mathematically integral; the safe-integer rule above still applies. `1`, `1.0`, and `1e0` therefore denote the same number. NaN and infinities are invalid JSON and rejected.

The following are explicitly unsupported: `pattern`, `format`, `default`, `examples`, `content*`, `oneOf`, `anyOf`, `allOf`, `not`, `if/then/else`, `dependencies`, tuple/prefix items, `contains`, unevaluated keywords, external references, and arbitrary vocabularies. Do not silently ignore unsupported keywords.

## Validation rules

1. Parse strict RFC 8259 JSON; reject duplicate member names and trailing non-whitespace bytes.
2. Validate schema syntax, reference resolution, cycles, keyword/type applicability, explicit object policy, and bounded complexity at handshake.
3. Validate each operation input before dispatch and each output/event payload before acceptance. A validation failure prevents that payload from reaching the target/consumer and maps to `invalid_input` for caller input or `protocol_error` for module output.
4. Apply configured byte/depth/node/work budgets from specification §11. Parsing, schema compilation, and payload validation each consume a deterministic work budget as specified there. Enforce a best-effort monotonic wall-clock deadline as an additional operational safeguard; the deadline is not a hard real-time guarantee or a cross-implementation conformance threshold. Budget/deadline exhaustion is `resource_exhausted`, distinct from schema invalidity.
5. No schema transform is performed. Payload bytes are preserved semantically; consumers receive the validated JSON value and negotiated schema identity/digest.
6. Conformance vectors define accepted/rejected cases and exact boundary behavior, including numeric conversion/equality and deterministic work-budget exhaustion. Rust router and two independent non-Rust validators MUST produce the same accept/reject/resource-exhaustion result for all vectors before production gate. Wall-clock timings are performance observations, not equality assertions.

## Evolution

A schema change produces a new digest. Compatibility is not inferred from digest changes: operation semantic version and configured compatibility policy determine whether a caller may dispatch. A breaking interpretation requires a new operation major version. In-flight invocations remain pinned to the descriptor/generation snapshot that admitted them.
