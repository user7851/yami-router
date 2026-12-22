# RouterLink Next data/event-plane subplan

**Status:** in progress; this subplan records a narrow E3 slice, not E3 or release completion.

## Scope and boundaries

This subplan tracks the data/event-plane work called out by §3, Stage 3 / Gate E3 of `ROUTERLINK-NEXT-MIGRATION-PLAN.md`. It is limited to bounded inline data, transfer/data parts, volatile source-event acceptance, configured route processing, deduplication and ordering evidence. It does not modify the migration plan, IDL, configuration, diagnostic tree, reports, VM/status documents, or ideas document. It does not claim that a Rust-local primitive proves Python/public API or independent-peer conformance. Runtime invocation/timer/lifecycle work is explicitly out of scope.

## Current-tree findings

- `crates/router-transport/src/source_events.rs` validates module/operation authorization against the admitted generation, checks the payload digest and Event schema, and inserts accepted events into a count- and encoded-byte-bounded FIFO before emitting the accepted ACK point.
- Deduplication is per connection and retained for a bounded monotonic interval. A duplicate with the same operation and digest repeats acceptance; conflicting contents are rejected. Queue and dedup limits reject rather than evict unexpired state.
- `crates/router-transport/src/route_owner/volatile_source.rs` pins a single owner source to its exact attachment and generation; ordered route processing is local and fail-stop on a gap. Existing tests cover queue count/bytes, dedup bounds/expiry/conflict, schema/digest rejection, owner replacement, route gaps and negotiation.
- Transfer admission and result RPC exist as Rust transport seams, while the transport README identifies module-side grant consumption, public `OperationEvent.data` references, Python delivery and deployment interoperability as remaining integration work. Thus E3 remains open.
- Migration-plan Gate E3 requires bounded limits, explicit acceptance semantics, no partial transfer exposure, and applicable F/G conformance. Existing tests are not that end-to-end evidence.

## Decision and implemented slice

**Decision:** keep the accepted-event representation and wire/IDL semantics unchanged. Correct the local accounting invariant for dedup retention: `dedup_bytes` previously charged only variable ID/operation bytes plus a 32-byte digest, although retained entries also hold map/Arc/String bookkeeping. Add a conservative fixed 64-byte per-entry allowance, with saturating arithmetic. This makes the configured budget account for a fixed structural allowance as well as variable content, without changing event identity, ACK point, queue behavior, or dedup policy.

The 64-byte allowance is a conservative policy constant, not an allocator-exact heap measurement. It deliberately avoids promising byte-perfect RSS accounting. Oversized entries still fail admission before they are retained; existing retained entries remain valid and duplicate acceptance remains stable.

## Progress / evidence

- Implemented `DedupEntry::charge` change in `crates/router-transport/src/source_events.rs`.
- Extended `dedup_count_and_bytes_preserve_existing_acceptance` in `crates/router-transport/src/tests/source_event_tests.rs` to cover both exact allowance admission and one-byte-under rejection. Existing test also proves a retained duplicate is accepted and an additional ID is rejected when the quota is full.
- Validation: `cargo test -p router-transport source_event_tests` — **passed**, 7 passed / 0 failed / 111 filtered out. `cargo fmt --all -- --check` — **passed**. The focused boundary test was also run independently: `cargo test -p router-transport source_event_tests::dedup_count_and_bytes_preserve_existing_acceptance` — **passed**, 1 passed / 0 failed / 117 filtered out.
- No E3 gate claim: no F/G full conformance, no Python/public API evidence, no peer interoperability, and no module-side transfer integration were run here.

## Remaining scoped work / blockers

1. Prove bounded inline behavior across public host bindings and independent peers, including reject-before-delivery at exact configured limits.
2. Complete transfer lifecycle/integration evidence for readiness, scoped grant authorization, single writer/reader, finish digest/length, receipt, expiry and cleanup; establish peer ordering/readiness for grant availability.
3. Connect volatile acceptance to supported instance owners and configured routes across the intended bindings; preserve acceptance ACK as distinct from processing receipt.
4. Complete F/G conformance cases for dedup mismatch, overload, ordered gaps/window, reconnect no-replay and partial-transfer non-readability on applicable transports.
5. Revisit memory accounting against measured structures if the public contract intends a hard heap bound; this slice adds a conservative fixed allowance only.

## Commit and validation record

Commit: `58c48bf` (`Bound source event dedup retention accounting`). Branch at implementation: `integration/python-native-main`. The targeted checks above are the entire validation scope; no workspace-wide suite or interoperability claim is implied. The commit is restricted to this subplan and its cohesive implementation/test change; pre-existing user changes remain untouched.
