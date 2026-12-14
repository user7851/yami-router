# router-config (`startup_config`)

This crate belongs to the [historical embedded profile](../../development/protocol/README.md), not the standalone Yami Router.

The workspace crate resolves startup configuration and admits Ready module generations using `router-core`. Callers pass ordered sources, typed CLI changes, provenance, and explicit environment mappings. The crate does not discover files, read the process environment, resolve secrets, or implement process and network I/O. The generic `start_serving` function delegates preflight, connection and cleanup to a caller-supplied adapter.

## Contract and deliberate limits

The precedence, duplicate-ID/full-replacement rule, no-deep-merge semantics, owner-relative paths, structured local `program`/`argv`, explicit remote endpoint, secret references, immutable validated startup snapshot, secret-safe errors, and finite defaults are taken from the historical specification at `0799007`.

The native management interface is the `router_native` Python package API. The native Router does not select a model or provider.

`ModuleChange::Replace` / `RouteChange::Replace` replace the whole value. `Add` errors on duplicate ID; `Replace` errors when no previous definition exists. Nested structures are never merged. Files are supplied in caller order. Environment values have no automatic import; mapping targets are typed and applied after CLI.

Relative local `program` and `working_directory` paths resolve against the owning file's parent or explicit source base directory. CLI/env/default paths without a base are rejected as ambiguous. Remote/model endpoints use explicit `https://`/`grpcs://` strings; this is a conservative implementation choice, not a published endpoint grammar.

## Use

`resolve_startup` builds and validates an immutable `ValidatedSnapshot` from typed sources. `EffectiveConfig` exposes read-only accessors. Errors carry category, provenance, field path, and safe message. No secret values are fetched or stored by the crate.

`admit_startup` checks the supplied Ready generations against the snapshot and publishes `ServingStartup`. `ServingStartup::admit_invocation` pins the route and its target generation; `router-transport` uses that pin to validate and dispatch the call. The native Python bindings use this integration for loopback, Linux process/UDS, and remote TLS with host-supplied credentials.

## Module-originated route admission

[`RouteRequest`](../../development/protocol/router_module.proto) selects a configured `route_id` and carries a typed JSON payload. The ID selects exactly one `RouteDefinition`; the rule supplies the destination module, capability and operation. A request cannot supply or override that destination. There is no implicit route or model fallback.

For a module request, use `PinnedExecution::admit_route_request`, not the router-originated `ServingStartup::admit_invocation` or the destination-only `pin_route`. The admission check takes a separate `TrustedRouteSource`, requires that its Ready generation match the source module's pin, and matches the source module and operation against the rule. It resolves the destination from the same pinned snapshot, checks its admitted capability and operation, and validates the input (including schema identity and digest) for that exact target generation. `AdmittedRouteRequest` holds both the pinned destination and the validated input. This is an in-process API; the config encoding and IDL are unchanged.

The [Connect dispatcher](../router-transport/README.md#module-originated-routes) uses the following inputs for admission:

- The authenticated incoming session's current Ready generation, bound to the router-configured module identity. A Ready descriptor in a snapshot identifies the expected generation; it does not prove that the request arrived on that session. Do not look up a purported sender using IDs supplied by the peer. A reconnect must establish a new generation; do not let a new session claim an existing pin by reusing its ID.
- An active, authorized runtime and causal owner resolved from router-owned state. Check that the session owns the originating invocation or is authorized for the referenced causal scope; resolve any parent task link in that same scope. Derive the actual originating operation from the authorized record, not from the route rule, peer payload or unverified wire `causal` fields. Missing or unauthorized context must fail closed. A route request does not create a runtime.
- The serving snapshot pinned to that scope and a fresh router-assigned target invocation ID for `pin_invocation`. Derive effective timing from the active scope and router policy; peer deadline/budget values may only narrow it.

The dispatcher checks liveness, limits, deadlines and the exact target generation at enqueue. It derives the causal link, deduplicates requests and returns a `RouteResponse` correlated to the peer request ID on the originating session. That ID is not evidence of identity or the target invocation ID.

## Tests

Run from the repository root:

```text
cargo fmt -p router-config -- --check
cargo test -p router-config -j 1 --locked
cargo clippy -p router-config --all-targets --locked -- -D warnings
```
