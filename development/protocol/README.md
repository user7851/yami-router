# Router module protocol artifacts

Normative semantics: `../router-platform-specification.md`. The protobuf schema in this directory is the base wire mapping for that contract. It intentionally keeps capability payloads as JSON bytes with negotiated schema identity so new module operations do not require a Rust release.

## Files

- `router_module.proto` — service, control envelope, common identities, outcomes, descriptors and transfer messages.
- `conformance/` — место для machine-readable golden requests/traces и mock modules, которые добавляются и прогоняются по мере реализации.

## Compatibility rules

- Never reuse protobuf field numbers or enum numeric values; reserve removed values/names.
- New optional fields are additive. A semantic change is not made compatible merely by adding a field; it needs a capability major or extension profile version.
- Required extension not understood by peer => reject before Ready/use. Unknown optional extension may be ignored only when it has no required side effects.
- Payload `schema_id`, `schema_digest`, and `schema_profile` are required for operation payloads; raw JSON is UTF-8 RFC 8259 and validated against the negotiated profile.
- The service stream multiplexes calls by opaque IDs. A module must not treat a transport stream as a single invocation.
- gRPC status is transport/session-level only. Invocation failures use `TerminalOutcome`; protocol corruption may close the connection.

## Implementation validation

Проверяйте generated clients и gRPC поверх Linux UDS в Rust и двух выбранных нерустовых языках, remote TLS hostname verification, token metadata, multiplexing, flow control, cancellation и Linux child process cleanup вместе с соответствующими компонентами. Это тесты реализации, а не prerequisite для начала работы. Если выявлена невыполнимость требования, оформите versioned change; контракт нельзя менять молча.
