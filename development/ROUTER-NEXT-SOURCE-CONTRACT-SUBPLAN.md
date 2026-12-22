# RouterLink Next source-event contract subplan

**Status:** decision-ready gap analysis; no implementation or contract approval is claimed.

## Finding

No source-event target-dispatch slice is currently both approved and unambiguous. The source-event contract proposal (`development/ROUTER-NEXT-SOURCE-CONTRACT-PROPOSAL.md`) labels itself a proposal requiring owner approval and explicitly says it does not amend normative semantics or IDL. Its recommendations cover new choices—notably a version/profile vehicle, source-owned authorization, pass-through mapping, execution scope, deadlines/cancellation and local terminal outcomes. Implementing any of those now would turn recommendations into semantics without approval.

The existing implementation supports bounded volatile acceptance, exact source admission and owner-local consumption/ordered outcomes. `SourceEvents::admit` enqueues before returning the existing acceptance ACK; `RouteOwner::take_ordered_source_events` exposes an owner reader tied to its registration/admission. These establish acceptance and consumption behavior, not target invocation.

## Why existing route authorization is not the missing contract

`crates/router-config/src/route_admission.rs` has `TrustedRouteSource` and `PinnedExecution::admit_route_request`. This is an explicit, tested authorization seam for a module-originated route request, but its documented source facts are derived from an authenticated incoming session and router-owned causal state. The method checks a source generation pinned in an execution, the configured route's source module/operation, destination pinning and input validation. It expressly does not resolve scope, verify liveness or schedule dispatch.

`crates/router-transport/src/route_dispatch.rs::RouteDispatcher` then requires a live `RouteScope` bound to a parent invocation. That scope is derived from the router's execution state and checked against the same authenticated stream. A source event has no such parent scope; its causal references are untrusted metadata. Fabricating a scope, treating event causal IDs as authority, or forwarding an event into the ordinary dispatcher would violate the existing boundary. Configured route fields `source_module` and `source_operation` are used by that parent-scoped route path and do not by themselves authorize a source-event-owned invocation.

The current source-event tests prove ingress validation, ACK point, bounded queue/dedup behavior and generation binding. Owner tests cover ordered source outcomes and isolation. None proves source-event-to-target dispatch, and no dispatch/conformance claim is made here.

## Decisions blocking implementation

1. **Contract/version and negotiation:** approve the proposed optional `source-route/1.0` profile or choose a protocol-minor/defer alternative. The current proposal says this profile does not already exist; silently implementing/falling back is not valid.
2. **Startup policy and authorization:** define the config representation and atomic validation for source module/operation → route → authorized target operation, including exact Ready admission/generation binding and replacement behavior. Existing route definitions do not specify this source-event execution policy.
3. **Payload mapping:** approve pass-through-only mapping and a precise compatibility/schema-validation rule, or choose another separately specified mapping contract. No source-event mapping or target-call input is presently defined.
4. **Owner dispatch and execution scope:** define an owner API that can invoke the pinned destination without a fabricated parent scope; specify generation pins, bounded capacity, registration/correlation and cleanup. Existing `RouteDispatcher` is not that API.
5. **Execution outcomes:** decide deadline budget, cancellation grace/capability behavior, target-loss/timeout knowledge, queue exhaustion, retirement of accepted-but-not-dispatched events and immutable terminal recording. These values/races are open in the proposal and cannot safely be guessed.
6. **Ordering and observability:** confirm fail-stop gap/reset/replacement semantics for configured routes, missing sequence treatment, and whether outcomes/correlation remain owner-local or need a wire/API contract. Existing ordered-source behavior alone does not settle the new configured-route execution contract.

## Safe next step

Obtain decisions from the configuration/startup, route/security, protocol, transport/runtime, event/delivery and public API owners identified in the proposal. Then implement the approved minimum as a separately scoped change with tests for authorization against exact admissions, forged causal metadata, pass-through validation, ACK independence, one-target invocation, ordering isolation, bounded capacity and terminal/cancellation races. Keep source routing opt-in and profile-gated. Until those decisions and evidence exist, preserve the current volatile acceptance/owner-reader behavior and do not claim dispatch or conformance.

## Change record

This subplan is a documentation-only gap analysis. No code, IDL, configuration, existing plan or subplan was modified. No tests were run because there is no implementation change.
