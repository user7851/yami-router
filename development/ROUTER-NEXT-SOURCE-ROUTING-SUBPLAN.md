# RouterLink Next E3 source-event routing subplan

**Status:** bounded Rust-local integration slice; configured target dispatch remains blocked on an owner API/authorization seam.

## Scope and concrete seam

This slice concerns only the downstream path from accepted `volatile-accepted-1` events. It does not change transfer handling, the Python root/instance API, IDL, configuration, diagnostics, or any existing plan/status/ideas/VM/report/subplan document.

The source ingress seam is `crates/router-transport/src/source_events.rs::SourceEvents::admit`: after identity, schema, digest and limits validate, the event is `try_send`-enqueued before the accepted ACK is produced. The instance-scoped consumer seam is `RouteOwner::take_ordered_source_events` in `crates/router-transport/src/route_owner.rs`, implemented by `route_owner/volatile_source.rs`. It returns a single FIFO reader bound to the exact registration and pinned admission. Ordered source outcomes identify configured routes and fail-stop a route on a gap; acceptance ACK remains independent of consumer read or route processing.

The missing execution seam is `RouteDispatcher::dispatch` / `execute` in `route_dispatch.rs`. It requires a live `RouteScope` created by a parent invocation and resolves route authorization from that scope. A source event's causal reference is untrusted metadata and does not create a live parent scope; synthesizing one or falling back to an ordinary operation would violate current authorization semantics. No source-event-to-route input mapping or route-owned target dispatch API currently exists.

## Decisions

1. Keep accepted representation, wire ACK, queue bounds and dedup behavior unchanged. `accepted` means bounded in-memory enqueue only, not route dispatch or processing.
2. Consume through the existing owner reader; do not duplicate events into diagnostics, route updates or another unbounded queue.
3. Use the pinned `EffectiveRoute` selection already attached to ordered outcomes. `event_gap` is a local processing outcome, not an ACK rewrite. A gap stops only that route for this admission; neighboring routes remain independent.
4. Do not dispatch downstream using a fabricated parent scope. A production dispatch integration needs an explicit configured source-route authorization/input-mapping policy and an owner-owned target-call mechanism with bounded concurrency and terminal outcome handling.
5. Transfer and Python/root work remain separate owners and are not modified here.

## Progress and evidence

- Inspected source admission, `RouteOwner`/`VolatileSource` lifecycle, ordered route outcomes and `RouteDispatcher::execute` authorization requirements.
- Existing focused owner coverage in `crates/router-transport/src/tests/route_owner_tests.rs::ordered_source_stops_only_the_affected_route_and_resets_on_replacement` proves exact provenance, route selection, explicit missing/repeated sequence gap, isolation between routes, no replacement replay, and absence of implicit target dispatch. `ordered_source_requires_negotiation` covers the opt-in prerequisite.
- No implementation change was safe in this slice without introducing a new trusted route-dispatch contract or changing startup/config ownership. Existing owner test is the smallest useful evidence of the current bounded consumer seam; it does not prove actual downstream invocation.

## Exact validation

- `cargo test -p router-transport ordered_source_stops_only_the_affected_route_and_resets_on_replacement`
- `cargo test -p router-transport ordered_source_requires_negotiation`
- `cargo fmt --all -- --check`

## Blocker and next owner-bound work

**Blocker:** configured route execution for a source event has no authorized parent scope or source-specific dispatcher API. `SourceEvent.causal` cannot safely be promoted into one. To complete this integration, the configuration/startup owner must define source-module/operation → route mapping, payload mapping and target authorization against the pinned snapshot/admission. The transport/route owner must then implement a bounded invocation path that does not require a fabricated root, defines deadline/cancel and terminal outcomes, and stops dispatch on an ordered gap without changing the already-issued ACK. The Python/root owner must separately decide whether and how this is exposed through supported host APIs; it is intentionally untouched here.

Do not claim E3 completion, end-to-end processing acknowledgement, durable delivery, replay, or Python/public API conformance from the local FIFO tests.

## Commit record

Implementation/tests in this slice: none; this file records the inspected seam, scope decision and blocker. No commit hash is recorded because no files were changed or committed.
