# RouterLink Next E5 — migration inventory, compatibility boundary, and rollback

**Status:** evidence and planning only. This document does not implement a selector, assert parity, or claim any migration/release gate passes.

## Scope and evidence rules

This subplan addresses Stage 5 / Gate E5 of [`ROUTERLINK-NEXT-MIGRATION-PLAN.md`](ROUTERLINK-NEXT-MIGRATION-PLAN.md): classify archived legacy scenarios, define what must be compared in a dual-run rehearsal, and state safe rollback boundaries. The working tree is not a clean baseline and its migration plan is already locally present as untracked/user work; it is deliberately not edited. Existing code, configuration, status/ideas/VM docs, reports, diagnostics, and other subplans are likewise untouched.

Evidence is deliberately separated into three kinds:

1. **Legacy evidence** is historical documentation under `archive/legacy-python-agent/`, not a claim about current behavior or a compatibility promise.
2. **Target constraints** come from `development/router-platform-specification.md` and the current migration plan. These are intended semantics, not proof that the implementation conforms.
3. **Open decisions** need named accountable owners and tests on one pinned integration SHA. No owner assignment or test result is inferred here.

The archive README describes the old Python core/router, modules, configuration and tests as reference material, not an active target implementation. The old `router-module-design-questions.md` explicitly cautions that its descriptions are not target specification. The active root README likewise identifies the archived implementation as historical.

## Compatibility boundary

The target is Router/Core primitives: typed operation invocation, explicit routes, runtime and invocation lifecycle, bounded data/events, module generations and host-managed startup/shutdown. The specification explicitly leaves model/provider loops, model choice, prompt/context assembly, product sessions and application orchestration to the host. It also requires no implicit model call/fallback, exact generation pinning, and no silent replay after possible dispatch. Thus “migrate” means adapt a host workflow to these primitives; it does not mean emulate the old Python API, file formats, events, retry behavior, or agent semantics inside Router/Core.

Classification vocabulary follows migration-plan §3 Stage 5:

- **migrate** — a scenario has a plausible target primitive, but needs an explicit adapter and evidence; this label is not a claim of completion.
- **generic operation** — preserve application behavior in host/module code expressed through declared operations, not a special Router feature.
- **host** — retain outside Router/Core (or provide as an explicitly configured module); no native compatibility obligation.
- **unsupported** — no base-profile equivalent is evidenced; require a separately versioned extension/product decision or explicit exclusion.
- **remove** — obsolete legacy coupling should not cross the boundary; remove only after consumer/inventory confirmation.

## Legacy scenario/action inventory

Sources for rows below: `archive/legacy-python-agent/router-module-design-questions.md` (especially §§2–10), `architecture.md` (§§2–10), `ideas.md`, and `session-handoff.md`. “Action” classifies migration work, not existing implementation support.

| Legacy scenario / action | Evidence in archive | Proposed boundary and classification | Unknowns / evidence required | Accountable owner (to assign) / next step |
| --- | --- | --- | --- | --- |
| CLI prompt, interactive input, JSON stdin and text/JSONL output — **host** | Legacy CLI normalizes input to `Request`, creates a Router, and formats events/output (`router-module-design-questions.md` §§1, 3; `architecture.md` §10). | CLI, input UX and output rendering remain host/product concerns. Host may call Router primitives; no CLI compatibility is implied. | Which caller workflows still consume the old commands or JSONL event shape? | Product/host owner: inventory deployed callers and record any adapter contract. |
| Model/provider selection, profile fallback, Chat Completions, API credentials, SSE — **host** | Old `OpenAICompatibleCore`, `fast/medium/hard` mapping and profile fallback are described in `architecture.md` §§2, 7 and `router-module-design-questions.md` §§2, 6. | Host/provider adapter owns model choice, credentials, streaming and fallback. Router must not infer a model invocation. | Whether any application depends on exact legacy fallback order, usage fields or stream event timing. | Host/model integration owner: document application-level behavior and test it outside Router. |
| Model loop and tool-call round trip — **generic operation** | Old Router passes tool specs to the model, executes `ToolCall`, appends results and repeats the model cycle (`architecture.md` §§2, 6; `router-module-design-questions.md` §6). | Host owns the loop. Each tool/action can be an ordinary declared module operation; no model loop or agent policy migrates into Core. | Mapping of legacy IDs, errors, multiple owners, and application retry decisions to operation requests/results. | Host orchestration + operation owners: define an adapter mapping; compare side-effect counts on safe fixtures. |
| Python `tools()/execute()` plugins and legacy entry points — **migrate** | Archive inventory describes Python modules, entry points, tool discovery, schemas and execution (`router-module-design-questions.md` §§2, 4). | Candidate adapters may expose each capability as explicit operation(s), with schema/version and lifecycle. No Python plugin ABI compatibility is established. | Which modules are live consumers; how Python code is hosted and authenticated; semantic version/schema mapping. | Module/runtime owner: enumerate modules, classify each operation, prototype one non-side-effecting adapter. |
| MCP stdio servers, namespaced tools and discovery — **migrate** | Old MCP adapter used stdio, initialize/list-tools, prefixed names and re-discovery before execution (§§2, 4). | MCP can remain an adapter/module integration where supported; do not equate the old discovery/retry rules with target descriptors or Ready admission. | Required MCP protocol versions, dynamic discovery expectations, process ownership, security/env policy and target operation mapping. | Integration owner: inventory servers and establish supported adapter profile plus conformance cases. |
| Filesystem and shell integrations — **migrate** | Archive catalog contains filesystem enabled and shell disabled by default; module config and stdio behavior are documented (§§2, 4). | Treat each as an external capability with explicit configuration, permissions and operation schemas. The Router is not a sandbox; host/operator owns trust and OS policy. | Actual consumers, allowed paths/commands, credentials/environment and whether shell is used at all. | Deployment/security + module owners: collect effective configurations without secrets; decide retain/replace/remove individually. |
| Built-in calculator — **generic operation** | A Python calculator is listed as disabled in the archived default catalog (§2). | Ordinary host/module operation if still useful; not a Router built-in or required compatibility feature. | Consumer and exact numeric/error contract are unknown. | Product/module owner: search consumers and either define operation contract or mark unused. |
| `answer → caller`, CLI `cli.answer`, block routes and fallback — **generic operation** | Legacy manifest routed `answer` to caller, with CLI handler and fallback; arbitrary event rules/transforms were not implemented (`architecture.md` §§2, 4; inventory §7). | Host/output module may receive a declared operation or typed result. No implicit destination or caller fallback in Router; target routes are explicit. | Any caller relies on fallback when handler is absent, route ordering, wildcard, or undelivered unmatched blocks. | Host/output owner: inventory route configs and define explicit target behavior; test missing target as a pre-dispatch rejection. |
| Legacy `Request`, `Block`, `ContextBlock`, `Event`, `ToolSpec`, `ToolCall` objects — **migrate** | Python-only, partially `Any`-typed contracts and no universal wire version/lifecycle are recorded (§5). | Build explicit typed adapters field by field; do not serialize arbitrary metadata as if it were target schema. | Required fields, event consumers, data sizes, identifiers and version negotiation for actual consumers. | API/binding owner: produce a field-level mapping and reject/drop policy before implementing a shim. |
| Status/tool/error/finished event stream and JSONL output — **migrate** | Legacy event kinds and CLI rendering documented in `architecture.md` §5 and inventory §7. | Map only semantically equivalent operation events/outcomes; presentation and JSONL remain host-owned. Error text is not a parity criterion. | Ordering, buffering, partial streaming and downstream parsing dependencies. | Host API owner: inventory event consumers; define structured comparison fields and lossy mappings explicitly. |
| `ContextBlock`, system prompt/context assembly and model memory — **host** | Legacy context blocks could persist or feed a later model call; broader context/session modules were not implemented (§§5, 9–10). | Host owns prompt/context and persistence policy. Router transports explicit payloads/operations only; it does not assemble model context. | Whether archived ideas were ever implemented by downstream consumers; privacy/retention requirements. | Product/host owner: identify consumers and define host-owned storage/retention. |
| Session IDs, JSONL history, checkpoints and resume of unfinished tool call — **unsupported** (as Router behavior) | Legacy Router wrote append-only session JSONL and could restore unfinished calls, potentially repeating side effects (`router-module-design-questions.md` §8). | Base target has volatile runtime/invocation lifecycle and no crash resume/replay. A host may separately provide durable session storage; never reinterpret a restored call as safe to replay. | Which callers require durable history, their dedup/idempotency mechanism, retention and reconciliation workflow. | Host persistence + operation owners: classify every resumable operation by idempotency and design host-level recovery; no Router replay. |
| Legacy `tool_retries`, module failure counter/disable and exception handling — **generic operation** | Extra retries apply to exceptions, with no idempotency/backoff guarantee; failure threshold disables module (§4). | Retry and circuit policy belong to host/adapter and must use known outcome/idempotency. Target `unknown` after possible dispatch is not an automatic retry; structured outcome semantics govern. | Mapping of exceptions to pre/post-dispatch knowledge and safe retry classes per operation. | Runtime + host owners: publish retry matrix and side-effect test fixtures before dual-run. |
| Profile/config layering, deep merge, `.env`, `mcp_overrides`, paths — **migrate** | Legacy loader precedence and permissive/partial validation are documented (§3). | Translate effective intent into typed target startup config, explicit source order and replace semantics. Do not preserve deep merge or env inheritance by assumption. | Real configurations, path base assumptions, unknown-field dependencies and secret references. | Config owner: gather sanitized configs, produce deterministic conversion rules and reject ambiguous inputs. |
| Module health, on-demand tool discovery, duplicate tool ownership — **unsupported** (unless separately mapped) | Legacy re-discovery, `list_modules/list_tools`, shared same-schema owners and partial health semantics are documented (§§4, 8). | Target descriptors/admission are generation-scoped; no equivalence to legacy dynamic visibility or multi-owner execution is established. Model-facing discovery is host policy. | Whether applications require live discovery, fan-out to duplicate owners or legacy disable warnings. | Capability/API owner: decide explicit operation/descriptor pattern or record unsupported use cases. |
| Asynchronous tasks, subagents, parallel tools/fan-in — **unsupported** (legacy behavior); **generic operation** if reimplemented | Archive explicitly says these are absent or future directions (§§2, 5, 6, 10). | Do not invent legacy compatibility for unimplemented scenarios. If needed, host can use target runtime/branch primitives after their own gates; that is new behavior, not migration parity. | Concrete product workflow and required partial-failure/join semantics. | Product + runtime owner: provide use cases and defer until target capability evidence exists. |
| Typed multimodal request/response and universal block delivery — **unsupported** where legacy lacks evidence | Archive says Request is text, arbitrary block content is not proof of multimodal support; end-to-end media was not implemented/confirmed (§§5–6). | No inferred compatibility. Target bounded inline/transfer may support explicit data operations; live media is a separately versioned profile. | Actual media consumers, formats, sizes and delivery/streaming requirements. | Data-plane + host owners: inventory payload use, then scope a versioned profile if required. |
| Legacy permission, environment inheritance, logging/redaction and sandbox assumptions — **remove** as implicit semantics | Archive reports inherited process environment, no sandbox and no general redaction (§9); this is descriptive, not a safety contract. | Do not carry unsafe defaults forward. Target credentials are host/operator supplied; Router authorization is not OS sandboxing; safe diagnostics are explicit. | Required environment keys, secret flows, operator boundaries and audit retention. | Security/deployment owner: document trust model and test canary leakage; explicitly approve process policy. |
| Legacy CLI/module aliases, special names and fallback branches — **remove** after consumer check | `answer`, `router.list_modules`, `router.list_tools`, `cli.answer` are special cases (§§2, 7). | Avoid special-case names in Router/Core. Compatibility aliases, if needed, belong in a bounded host adapter and must have an end date. | External scripts/configs using these names and ownership of their deprecation. | Host/API owner: search archived/deployed configs and propose alias sunset only after confirmation. |

This inventory is not yet “complete” for E5: it is a source-derived first pass, not a consumer inventory. The archive states that user data, secrets and user settings were not included; absence of a consumer in this repository therefore proves nothing about deployed use.

## Dual-run design constraints (not a test result)

The migration plan asks for same host scenarios on both paths only where semantic comparison is valid. A future rehearsal must:

1. Pin one integration SHA, artifacts, configuration and module generations. Record selector configuration explicitly; no import/IDL-presence autodetection and no implicit fallback.
2. Compare only a declared common scenario set. Record normalized operation identity, correlation, terminal outcome/knowledge, side-effect count and bounded-resource observations. Do not compare error strings or claim parity for unsupported/host-only behavior.
3. Prevent dual execution of non-idempotent work. “Dual-run” may mean shadow/read-only or separately isolated fixtures; it must not send the same side-effecting request to both paths unless the test target is designed to safely count/contain both effects. Define this per scenario before running.
4. Keep ownership isolated: distinct router instances/config snapshots, module connections/generations, credentials and data stores unless a case explicitly tests a shared boundary. No cross-path credential reuse is implied.
5. Include pre-dispatch rejection, confirmed terminal, cancellation, disconnect after possible dispatch, shutdown and partial startup. For each, record evidence and unresolved ambiguity; a local unit test is not end-to-end dual-run evidence.

Owners to assign: release/integration coordinator for pinned SHA and artifacts; host/API owner for selector and scenario harness; module owners for side-effect instrumentation; security/deployment owner for credential and ownership isolation; runtime owner for outcome/no-replay evidence. These are role suggestions, not assignments.

## Rollback and unknown-outcome semantics

The migration plan §5 and target specification §§8, 12 require a strict boundary:

- If failure is known before dispatch, the host may report not-started and choose a fallback path under an explicit policy.
- Once dispatch may have occurred, absence of a terminal result is `unknown` / `possibly_started`, not proof of failure. Do not resubmit to legacy or Next automatically. Reconcile with the target/module or application-level idempotency record.
- A confirmed terminal remains an immutable fact; switching profile does not rewrite it. Cancellation requests are not rollback of external side effects.
- Stop admission on the path being rolled back, resolve or classify its active work, and only then direct *new* work to the previous verified host/profile. Old pinned work does not migrate to a new generation.
- A release rollback changes host/profile version, not the execution history. Legacy fallback is not an excuse to replay dispatched work.
- Keep both paths and their credentials/ownership separate. A selector’s availability is not a gate pass, and no selector implementation is proposed by this document.

Minimum future rehearsal evidence: a controlled operation increments a durable test-side counter exactly once per accepted request; barriers force the ambiguous post-dispatch disconnect; assertions prove no fallback dispatch/replay, classify unresolved work as unknown, and show subsequent new requests route only to the selected profile. Add partial-startup cleanup, selector reversal and credential-isolation cases. These tests must run against the supported installed host API and exact release candidate; no such run is claimed here.

## Unknowns and next steps

| Priority | Unknown / blocker | Next step | Owner to assign |
| --- | --- | --- | --- |
| Blocking | Actual legacy consumers/configurations are not present in the archive; migration table cannot be certified complete. | Collect sanitized deployment configs and caller/module inventory; classify each consumer against the table and add rows as needed. | Product/release coordinator + host owners |
| Blocking | No documented package-level selector or host contract binds a configured profile to legacy vs Next; lifecycle subplan explicitly declines to add one without a legacy contract. | Decide selector owner, scope, default, validation and supported rollback window; document opt-in and failure behavior before implementation. | Host/API + release owners |
| Blocking | No dual-run parity or rollback rehearsal evidence in current cited sources. | Build isolated deterministic fixture suite and side-effect counter; run on one pinned SHA after applicable E2–E4 dependencies. | Integration/test owner + module owners |
| Blocking | Legacy retry/session recovery can repeat side effects, unlike target no-replay/unknown semantics. | For each operation, state idempotency and reconciliation owner; disable any conversion that would replay unknown work. | Host orchestration + operation owners |
| High | No verified mapping for old config precedence, environment behavior, profiles and secrets to typed startup config. | Write a conversion specification and negative cases using sanitized representative configs. | Configuration/security owners |
| High | Target operations, schemas and versions for retained Python/MCP modules are not inventoried. | Map every retained module/tool to explicit capability/operation/schema and Ready-generation policy. | Module integration owner |
| High | Legacy UI/event/session consumers may rely on event ordering, JSONL fields or fallback behavior. | Inventory parsers and classify field-by-field lossy translations; keep presentation host-owned. | Host/API owner |
| High | Release SHA, supported platforms, artifacts and applicable gates are not established by this slice. | E0 baseline and later E5 rehearsal must use a single pinned candidate and preserve raw evidence. | Release/integration coordinator |

**Gate posture:** E5 remains open. The inventory is provisional; there is no selector, dual-run result, rollback test, side-effect non-duplication evidence, complete consumer list, or release sign-off in this subplan. E0–E7 remain governed by the migration plan; no gate is claimed to pass.

## Evidence references

- `development/ROUTERLINK-NEXT-MIGRATION-PLAN.md` §§1–6, especially Stage 5, rollback policy, and DoD.
- `development/router-platform-specification.md` §§8, 10, 12–14: generation pinning, host ownership, no replay, compatibility and conformance boundary.
- `development/ROUTER-NEXT-LIFECYCLE-SUBPLAN.md` E5 assessment: no package-level selector or dual-run/rollback evidence; no selector added in that slice.
- `archive/legacy-python-agent/README.md`, `architecture.md`, `router-module-design-questions.md`, `ideas.md`, and `session-handoff.md`: historical MVP inventory only.

## Change and commit record

- Added only this new subplan; no code, migration plan, status/ideas/VM docs, reports, config, diagnostics, or existing subplans changed by this work.
- No tests run (documentation-only scope).
- Commit: pending.
