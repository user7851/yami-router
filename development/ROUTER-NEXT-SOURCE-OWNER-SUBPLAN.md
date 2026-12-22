# RouterLink Next E3 source-owner authorization subplan

**Baseline:** exact implementation SHA `1cacc10e1433739e3de3461223c3e6c4492ea4a3`.
**Status:** bounded source-owner authorization regression slice; no dispatch or normative changes.

## Scope

This slice verifies the existing `volatile-accepted-1` owner boundary only. It does not authorize target invocation, interpret causal metadata, alter event ACK semantics, change wire/configuration contracts, or add a source-route policy. The separate source-contract proposal remains an approval proposal, not an implementation mandate.

## Existing enforcement and evidence

`crates/router-transport/src/source_events.rs::SourceEvents::admit` validates the admitted generation's descriptor module against the configured source module, requires the operation in the explicit allowlist and the admitted generation's operation table, and checks the bound `SourceGate` admission both before validation and immediately before enqueue. The event payload/digest/schema checks and bounded queue/dedup admission follow. Thus a client-supplied event cannot name a different module or use an unconfigured operation to gain source admission.

`crates/router-transport/src/tests/route_owner_tests.rs::volatile_source_fifo_uses_exact_pin_and_bounds_delivery` already gives focused regression evidence: before startup admission an event is unavailable; an operation outside the source allowlist is `PermissionDenied`; invalid schema is rejected; successful and duplicate events retain the same event; same ID with changed payload is `ProtocolError`; the delivered event is pinned to the exact registration and admitted generation/configuration. The ordered-source test additionally checks exact registration and admission provenance and confirms source events do not dispatch to unrelated target request queues.

## Decision / bounded implementation

No source-owner code change is made: tightening authorization would require a new policy or alter an already explicit boundary. No synthetic `RouteScope` or causal-ID authorization is introduced. The existing regression test is the bounded evidence under the current contract; it proves ingress ownership and provenance, not downstream source routing. This subplan records that distinction to prevent overclaiming E3 completion.

## Validation

- `cargo test -p router-transport volatile_source_fifo_uses_exact_pin_and_bounds_delivery`
- `cargo test -p router-transport ordered_source_stops_only_the_affected_route_and_resets_on_replacement`
- `cargo fmt --all -- --check`

## Next owners

The configuration/startup owner must approve source-to-route mapping and generation binding; the route/security owner must define a source-specific authorized dispatch API independent of a parent scope; protocol/runtime/event owners must approve the open versioning, ordering, deadline, cancellation, and outcome choices in `ROUTER-NEXT-SOURCE-CONTRACT-PROPOSAL.md`. Until then, no source event is dispatched to a target by this slice.

## Commit record

Documentation-only bounded subplan. No source code or test changes; existing test coverage is cited rather than duplicated. Commit hash is recorded in the delivery response.
