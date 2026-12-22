# Router Next child / branch Connect lifecycle contract — proposal

> **Status: PROPOSAL — pending normative approval.** This document is a design draft, not an implementation description, normative specification, or claim that the proposed wire behavior exists. Do not implement against it as an approved contract. The current blocker and observed seams are recorded in [the child subplan](ROUTER-NEXT-CHILD-SUBPLAN.md), [branch subplan](ROUTER-NEXT-BRANCH-SUBPLAN.md), and [runtime owner integration review](RUNTIME-OWNER-INTEGRATION.md).

## 1. Purpose and observed baseline

At functional SHA `1cacc10e1433739e3de3461223c3e6c4492ea4a3`, runtime child creation/cancellation and `all`/`any-success` branch primitives exist in `router-runtime`; they are not wired end-to-end to Connect. The current proto has module-to-router `CreateRuntime`, `RuntimeQuery`, `RuntimeCancel`, and `BranchGroupRequest`, router-to-module `RuntimeAccepted`, `RuntimeNotice`, and `BranchGroupResult`. It has no correlated create rejection, group-level acceptance/rejection, branch-level dispatch acknowledgement, or wire correlation from an accepted request to retained result/query authority. Runtime `BranchGroupHandle` also contains a local serial not represented on wire. `router-connector`'s inspected Connect service test seam is not a working adapter. These facts are not changed here.

The platform specification already requires instance-scoped volatile runtime/task handles, accepted create distinct from child startup, parent-cancel cascade, isolated child failure, authenticated reconnect/query within retention, no replay after reconnect, and branch outcomes/cancellation under `all` and `any`. This draft proposes explicit wire details to close gaps while retaining those constraints. References: [platform §§4, 5, 6.2, 13](router-platform-specification.md#4-common-message-and-outcome-model), [IDL](protocol/router_module.proto), [runtime README](../crates/router-runtime/README.md).

## 2. Proposed version axes and applicability

Propose two independently negotiated optional extension profiles, each **major 1, minor 0**:

* `child-runtime-connect/1.0`
* `branch-group-connect/1.0`

Their semantic versions are independent of the envelope protocol version, operation semantic version, and payload schema profile. A peer that does not select a required profile must reject use before accepting the corresponding request; no silent downgrade or inferred support. The precise handshake policy and profile naming remain subject to approval under [§13](router-platform-specification.md#13-versioning-and-compatibility).

Every frame remains inside the existing Connect envelope and is scoped to its authenticated `connection_generation` and selected protocol/profile. IDs below are opaque, instance-epoch-scoped IDs; payloads are not identities or credentials. All request IDs are unique within their authenticated principal and instance, and all state transitions for one request are serialized by Router. A generation change never authorizes replay or transfers active work. The profile must say whether the connection generation is only the transport binding or also part of each request key; proposal: request key is `(router_instance_id, authenticated_owner, request_id)`, while every frame must still match its live connection generation.

## 3. Common fields, ownership, correlation

Proposed common logical fields (names are semantic; concrete protobuf numbering/types require a separately reviewed IDL change):

| Field | Required use / authority |
|---|---|
| `request_id` | Stable caller-chosen ID for one create/group submission and its correlated acceptance or pre-acceptance rejection. A retry uses the same ID and identical canonical request. |
| `runtime_id` / `task_id` | Router-assigned child runtime and task handles; returned only on accepted create. Never caller-selected as authority. |
| `group_id` / `branch_id` | Caller/module-supplied opaque IDs unique in their parent scope; group identity is paired with the Router-retained owner/runtime scope, not globally authoritative. |
| `parent_runtime_id`, `parent_task_id`, `parent_invocation_id` | Causal references. Router derives/validates the real parent and initiator from authenticated connection + active parent execution; peer-provided values are claims to check, never authority. |
| `owner` / initiator | Router-derived authenticated principal bound to exact Ready admission. Reconnect authentication must re-establish the same authorized owner/scope; matching module ID alone is insufficient. |
| `config_generation` / `module_generation` | Router-pinned execution/config and target generation provenance. Targets are fixed at admission; replacement generation is never a fallback. |
| `sequence` | Monotonically increasing notice sequence per task, and result revision is not permitted. First notice sequence baseline must be specified consistently; gaps/duplicates are protocol diagnostics and must not overwrite terminal state. |
| `deadline` | Effective deadline is bounded by parent/runtime and policy, computed on Router's monotonic clock. Wire timestamps/budgets are advisory inputs only and cannot extend it. |
| `idempotency_key` | Optional, scoped by owner + parent + request kind; same key with changed request digest is a conflict, not a second execution. It is distinct from `request_id`. |
| `request_digest` | Recommended canonical digest over immutable request fields/payload identity for duplicate-mismatch detection; algorithm and canonicalization must be approved. |

Router owns authorization/admission, identity assignment, generation pinning, deadlines, lifecycle state, quotas, terminal arbitration and bounded in-memory retention. The requesting module/host owns its request ID and interpretation of accepted result/outcome. A module can request work only through the negotiated profile and allowed route/entrypoint; it cannot select arbitrary module endpoints, credentials, routes, or trust settings. Model/provider choice remains host logic, never an instruction to Router (see `CreateRuntime.model_selection` caveat in [§6.2](router-platform-specification.md#62-tasks-and-runtimes)).

## 4. Child runtime lifecycle proposal

### 4.1 Request / acceptance

Proposed request: `CreateRuntime { request_id, parent_causal, typed_input, allowed_profile_id?, explicit_overrides?, max_runtime_ms?, max_parallelism?, idempotency_key? }`. The Router verifies exact Ready origin, profile permission, live parent, schema, allowed overrides, deadline and capacity before reserving. Parent identity/owner are resolved from trusted execution state, not copied from the payload. Mutable parent context is not inherited; only the explicit typed input is passed. Do not allow changes to endpoint/command, credentials, trust, route table or global policy.

Before any child exists, return exactly one `RuntimeCreateRejected { request_id, cause, execution=NOT_STARTED, diagnostic_id?, retry_hint? }` (or equivalent correlated response). No child/task handle is fabricated. Rejection means admission did not create a child. Causes include the established categories where applicable (`invalid_input`, `permission_denied`, `resource_exhausted`, `deadline`, `route_not_found`, `unsupported`, `protocol_error`); the approved enum mapping must be explicit.

Successful admission returns exactly one logical `RuntimeAccepted { request_id, runtime_id, task_id }`. This confirms reservation/handle allocation only, **not** child startup or successful execution. Same request retry with identical identity/digest during the idempotency retention window returns the same handles and does not create a second runtime. Same key/request ID with changed content is a protocol conflict. A create that races parent cancellation/terminal state has one serialized winner: if rejected, no executor starts; if accepted first, it is a child covered by the parent cancellation policy.

### 4.2 Notices, terminal and cancellation

Propose task notices keyed by `(owner, task_id)` and carrying `runtime_id`, `sequence`, state, optional progress payload, and **at most one** terminal `TerminalOutcome`. States are informational (`accepted`, `starting`, `running`, `cancelling`, terminal); they do not replace the task handle. Child startup failure after acceptance is a terminal `failed` outcome on that handle, not a retroactive create rejection. Child failure does not automatically fail parent or unrelated runtime. Exactly one immutable terminal wins; duplicate identical terminal is harmless/diagnostic, conflicting or late terminal cannot rewrite it.

Parent cancellation is a Router-owned cascade intent to all accepted nonterminal descendants; child cancellation does not cancel its parent. A cancellation request/notice is not proof the target stopped. A terminal `cancelled` is valid only after Router/child confirms terminal cancellation; if cancellation grace expires without a terminal, report `unknown` with `possibly_started` (or the platform-approved equivalent), not successful cancellation. Child side effects are not rolled back. Parent terminal and child terminal races are serialized; already accepted children receive cascade cancellation. Shutdown follows platform lifecycle policy.

### 4.3 Query, reconnect, retention

Propose `RuntimeQuery { request_id, task_id }` and a correlated `RuntimeQueryResult { request_id, task_id, runtime_id, current_state, next_sequence?, terminal? }`; request IDs distinguish concurrent queries. Query is authorized against the original owner scope and exact instance. It may return current state or retained terminal, `not_found` for unknown/unauthorized according to a non-leaking policy, or explicit `result_expired`; approval must settle whether unauthorized and unknown are intentionally indistinguishable. Query never starts or replays work.

Temporary Connect loss does not itself cancel an accepted child: child continues under its existing deadline/parent policy. Terminal and bounded state remain volatile and queryable after authenticated reconnect by the same authorized owner within configured retention. Reconnect establishes a new connection generation; it does not replay create, invocation, branch dispatch, cancellation, notices, or side effects. Client may issue a fresh query using the retained handle; notice resubscription/replay is not promised unless separately approved. After retention, return explicit expiry and never recreate work. Router instance crash/restart ends volatile work; no resume/replay. Disconnect-before-acceptance is ambiguous to the requester: query by request ID/dedup key may resolve it only while the same live instance retains the record; absent evidence of acceptance, caller must not assume not-started or automatically resubmit under a new ID.

## 5. Branch group lifecycle proposal

### 5.1 Admission and dispatch

Propose group submit `BranchGroupRequest { group_id, parent_causal, join_policy, branches[], max_parallelism, deadline, idempotency_key? }`; each branch has `{ branch_id, route_id, typed_payload, branch_deadline? }`. Router authenticates the origin, resolves actual parent scope, validates the full finite branch set (unique IDs, route/target authorization, schema, generation, deadlines, configured fan-out/active limits) before group reservation or first send. Reject the whole group before side effects with correlated `BranchGroupRejected { group_id, cause, execution=NOT_STARTED }`; no partial admission. Whether the current runtime API's `max_parallelism`/deadline behavior maps exactly must be verified, not assumed.

After atomic admission, send `BranchGroupAccepted { group_id, accepted_branch_ids[] }` (or one stable acceptance record) before any branch dispatch. Each branch must map internally to an exact runtime `BranchRef` plus a newly allocated target invocation ID and pinned target module/config generation. Proposed optional per-branch `BranchDispatchNotice { group_id, branch_id, target_invocation_id, target_generation }` is diagnostic/correlation only, not proof of target acceptance. Each valid terminal from the exact generation and invocation updates only that branch once. Pre-send failure is `failed/not_started`; possible send with no validated terminal eventually becomes `unknown/possibly_started`. No dispatch is replayed on reconnect or target replacement.

### 5.2 Join, result, cancellation

`all`: group join is satisfied only after every branch is terminal; include every branch outcome. `any_success`: first valid successful branch decides join and Router requests cancellation of remaining nonterminal branches; if all branches terminal without success, report exhausted/unsatisfied. Cancellation intent is best-effort and unresolved branches can end `unknown`; a join decision does not erase per-branch uncertainty. Child/branch failures are outcomes, not automatic parent failure. Partial means at least one branch has no known terminal outcome at the group result boundary; it is not a synonym for failure.

Propose exactly one terminal `BranchGroupResult { group_id, request_id?, outcomes[branch_id, outcome], join_satisfied, partial, group_outcome?, group_cause? }`. The existing `BranchGroupResult` has no request ID or group-level failure cause; add only through approved new fields/profile and reserve field numbers. Result must carry all branch IDs in admission order, including branches with unknown/pending outcome represented explicitly; no omitted branch may be interpreted as success. Duplicate same result is idempotent; conflicting/late result does not overwrite. A terminal result is retained only within bounded volatile retention. Branch result ACK versus sender delivery confirmation needs an explicit choice: proposal says transport send is not a delivery ACK and reconnect uses query, not replay.

Parent cancellation cascades to group branches; explicit group cancellation (if exposed) addresses the exact `(owner, runtime_id, group_id)` and cannot cancel other groups. Cancellation and any-success race is serialized: whichever valid terminal/join transition first commits determines the immutable join decision; later outcomes can be recorded only if the agreed contract permits a later final result update. Preferred proposal: do not emit a terminal group result until all branches terminal or cancellation grace/deadline has made remaining branches `unknown`, then emit one final snapshot. This is an approval point because current runtime `BranchJoin::AnySucceeded` can be decided while cancellation intents remain outstanding.

## 6. Terminal semantics and transport failure summary

Use the platform's independent axes `outcome` (`succeeded`, `failed`, `cancelled`, `unknown`), `cause`, and `execution` (`not_started`, `possibly_started`, `completed`, `not_applicable`). `completed` means a valid target terminal was observed, not proof of an external transaction. Exactly one terminal transition per child task and per branch; group terminal is separate from branch terminals. Pre-admission rejection is not a task/branch terminal because no execution handle was admitted. After possible dispatch, loss/timeout without terminal is unknown, never a fabricated failure or success. `retry_hint` is advice only; there is no automatic replay after dispatch or reconnect.

| Point of loss | Proposed observable meaning |
|---|---|
| Before admission/dispatch is conclusively prevented | Correlated rejection; no handle/side effect. |
| After create accepted, before startup result | Queryable handle; eventual startup terminal or unknown under deadline/shutdown policy. |
| After branch dispatch may have reached target | Branch remains possibly started; terminal absence becomes unknown, no replacement dispatch. |
| Initiator disconnect, Router instance alive | Work continues per parent/deadline; new authenticated connection may query retained state. |
| Router instance crash/restart | Volatile work ends; no resume/replay or durable result claim. |
| Retention elapsed | Explicit `result_expired`; no implicit rerun. |

## 7. Conformance cases required before claiming support

These are proposed tests, not existing evidence. Run at wire/service, runtime/transport integration, and public host-handle boundaries as applicable.

1. Negotiate each extension independently; reject required-unsupported/malformed versions before request acceptance; verify unknown optional-field behavior and reserved-number discipline.
2. Authorized create: exact owner/parent causal resolution, typed input/schema and allowed profile; acceptance returns unique runtime/task IDs before start; startup failure then appears once as terminal.
3. Reject unauthorized origin, forged parent IDs, terminal/missing parent, invalid schema, prohibited override, expired deadline and capacity before allocating a child; assert no executor/side effect and correlated request rejection without fabricated task.
4. Duplicate create same request/key + same digest returns same handles; changed payload/profile under same key conflicts; concurrent duplicate and create-vs-parent-terminal races create at most one child.
5. Parent cancel cascades only its descendants; child cancel does not cancel parent; child failure is isolated. Race cancel/deadline/terminal and verify one immutable terminal and correct `execution` knowledge.
6. Disconnect after accepted create, continue child, authenticated reconnect/query running and terminal state, reject wrong owner, report expiry after retention, and prove no replay after new connection generation or instance restart.
7. Branch atomic validation: bad final branch prevents all dispatch; duplicate branch IDs, unknown route, wrong generation, schema failure and over-limit fan-out reject before side effects. Verify actual runtime targets are pinned and correlations include target invocation + generation.
8. `all`: success/failure/unknown per branch and complete ordered outcomes. `any_success`: first valid success requests cancellation of remainder; all-fail exhausted; race success vs deadline/cancel; late/duplicate/conflicting terminal and cancellation-grace expiry cannot corrupt join or duplicate outcomes.
9. Branch group duplicate/mismatched retries, group-level pre-send rejection, no-branch/limit boundary, bounded retention/query and reconnect. Assert accepted/dispatched work is never replayed and unknown branches are not silently omitted.
10. Malformed, stale-generation, unknown-ID and cross-owner frames cannot create state or mutate another request; diagnostics are bounded and omit payload/secrets.

## 8. Approval decisions still required

This proposal intentionally does not settle: concrete protobuf messages/field numbers and exact profile negotiation; request ID versus idempotency scope and digest canonicalization; authenticated owner continuity across reconnect; query error privacy; notice replay/subscription behavior; branch acceptance versus per-branch send reporting; any-success result timing while cancellations drain; branch group retention/expiry and unknown branch representation; exact result ACK semantics; mapping of causes to current proto enums; and public Python API shape. Resolve these in a normative, versioned decision and conformance fixtures before changing production adapter/IDL. Until then, current behavior is only what the cited implementation/docs state, and Connect child/branch integration remains blocked.

## 9. Reference validation

Relative links in this draft target these repository paths: `development/ROUTER-NEXT-CHILD-SUBPLAN.md`, `development/ROUTER-NEXT-BRANCH-SUBPLAN.md`, `development/RUNTIME-OWNER-INTEGRATION.md`, `development/router-platform-specification.md`, `development/protocol/router_module.proto`, and `crates/router-runtime/README.md`. The section anchors referenced above are checked against the cited document headings; link existence should be rechecked when moving/renaming source documents.
