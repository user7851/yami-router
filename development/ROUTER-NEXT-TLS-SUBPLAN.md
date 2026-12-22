# Router Next TLS / credential lifecycle subplan

**Baseline:** exact functional SHA `1cacc10e1433739e3de3461223c3e6c4492ea4a3`, isolated worktree. No primary-tree files were touched.

## E4 scope and findings

Inspected `crates/router-connector/src/lib.rs` and its connector unit tests. `connect_remote` resolves credentials for each new connection and returns an `AuthenticatedRemote` containing a metadata token snapshot. Its `client()` clones the channel; `authenticate()` reuses that snapshot. There is no credential refresh, explicit revocation hook, or generation/drain contract here. Adding one would require a normative lifecycle decision and cross-layer ownership changes, so no rotation behavior is invented in this slice.

The existing tests exercise positive trust (trusted local TLS and authenticated health request) and negative peer identity/trust, missing/invalid server authorization, provider failure, invalid token, and cancellation/timeout. A suspected deterministic-CA-PEM validation change was not made: `RemoteEndpoint::with_ca_pem` is an infallible builder and the current API does not specify whether malformed trust material should reject at build time or connection time. Changing that contract without evidence would be unsafe.

## Remaining security matrix gaps

- Credential replacement/revocation while an existing `AuthenticatedRemote` is live, including already-cloned clients and request metadata.
- Rotation during reconnect / in-flight call, generation overlap and old-generation drain.
- Explicit proof that provider resolution occurs once per new connection and that a failed refresh cannot silently retain an obsolete credential (no refresh contract currently exists).
- Revocation of a server certificate or CA after connection establishment; TLS generally authenticates the connection, not each RPC, and no policy is specified here.
- Cross-platform TLS behavior and system-root interaction; current local self-signed tests use a custom root.
- Full credential-canary coverage across diagnostics/logging and all failure paths at the supported package boundary.

These are open E4 items, not claims that existing behavior is insecure or that a particular rotation policy is required.

## Verification

No implementation/test change was safe under the current contract. Targeted existing connector positive/negative coverage: `cargo test -p router-connector` passed (10 unit tests, 0 failed; doc tests 0). This is a narrow unit suite, not a complete security matrix or release sign-off.
