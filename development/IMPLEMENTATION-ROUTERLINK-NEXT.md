# RouterLink replacement: implementation and migration plan

Implement the [next RouterLink contract](protocol/routerlink-next.md) on the standalone router. The v1 documents and release tags remain references for the released implementation; the replacement does not need a v1 compatibility layer.

1. **Specify the new wire contract.** Settle the open details in the contract and define publication, subscription add/remove/replace, and state read/write/delete. Specify errors, per-edit results, request correlation, multipart completion and interruption, and the 8 MiB boundary. Revise the protocol IDL and regenerate client bindings once the wire shape is agreed.
2. **Build the in-memory JSON tree.** Implement exact and wildcard reads/deletes, exact writes, recursive merges, batch results, and consistent reads. Verify single-level wildcard expansion, preserved siblings, whole-array replacement, successful edits alongside invalid ones, protected `router.subscriptions`, state survival across module disconnects, and state reset at router restart.
3. **Implement multipart I/O.** Test results and individual values above the frame limit and payloads exactly at or over the limit after encoding. Check that an interrupted upload leaves the old value visible, a completed upload appears as one change, and a concurrent write does not alter the remainder of an active read. Allow small publications to progress while large transfers are active.
4. **Replace publication routing and subscription management.** Route publications using nested addresses, including `*`. Verify mutation by explicit subscription value, scope management to the owning module, and keep the read-only mirror synchronized. Test payload and replacement behavior against the final wire contract.
5. **Measure on Linux and Windows.** Measure time to the first requested result, time until the client parses the last part, peak router memory, and p99 latency for small publications under concurrent state reads and writes. Include a representative 100-message history with tool results and file reads. Use one second for full loading as a benchmark target, not a protocol guarantee. Choose the default part size from these results.
6. **Migrate clients and release.** Update the Python client and launcher integration where affected, smoke-test the module connection and end-to-end flows on both platforms, and migrate consumers together with the incompatible wire change. Publish a new module guide and wire reference with the new release. Review native and legacy protocol documents against their own implementations rather than treating them as the new RouterLink contract.

## Verification status

The coordinated cutover is integrated in the local candidate. The [migration gate audit](IMPLEMENTATION-NEXT-MIGRATION-GATE-AUDIT.md) records the remaining release checks: observed delivery latency exceeds the paired budget on both platforms, and Linux also exceeds the router RSS budget. The [Linux StateWrite fast-path comparison](IMPLEMENTATION-NEXT-BENCH-LINUX-STATEWRITE-FAST-PATH.md) reduced preparation and delivery latency in one shared run; that run still exceeded both budgets. Live transfer coverage and CI for an exact release revision remain open. The 64 KiB setting is provisional.

The first complete live transfer series passed [10 of 12 cases on Linux](IMPLEMENTATION-NEXT-LINUX-LIVE-F-CB07709.md) and [9 of 12 on Windows](IMPLEMENTATION-NEXT-TRANSFER-WINDOWS-5A1DBE0.md); both passed the full-frame boundary checks. In the [instrumented Windows L/8 repeat](IMPLEMENTATION-NEXT-WINDOWS-L8-TCP-CAUSAL-D173C8B.md), the final part had already entered the outbound slot before the router received the publish. The client still observed a failure under the current live ordering criterion. The [Linux cleanup diagnostic](IMPLEMENTATION-NEXT-LINUX-ENDURANCE-SMALL-QUEUE.md) verified occupied router-owned buffers and queues in three forced cycles; the 100-interruption check at the selected default remains open.

After the StateWrite fast path, stock runs on the same source revision (`e24fe72`) still missed the delivery budget in all four checked RWP/L cases per platform ([Windows](IMPLEMENTATION-NEXT-BENCH-RWP-WINDOWS-E24FE72.md), [Linux](IMPLEMENTATION-NEXT-BENCH-LINUX-STOCK-E24FE72.md)). The Windows 1 MiB separate run also timed out; every Linux RWP/L run exceeded the router RSS budget. The [offline StateRead Unicode shortcut](IMPLEMENTATION-NEXT-STATE-READ-UNICODE-PROOF-E4B5DF8.md) preserved validation behavior but was not adopted: it increased event-loop delay in the control and slowed fallback.

The [StateRead part-buffer prototype](IMPLEMENTATION-NEXT-READ-RESULTPART-LINUX-131.md) stays outside the release candidate. A [matched-work diagnostic](IMPLEMENTATION-NEXT-READ-RESULTPART-FOLLOWUP-D21FCB4.md) confirmed a smaller encode buffer and earlier release of sent parts, but router RSS still exceeded the budget and the stock saturation run did not establish a benefit.

Revision `4639e17` drops a rejected prepared state after releasing the owner lock and before retrying the edit. A deterministic two-edit control verified the drop, snapshot isolation and successful retry; all 54 router library tests passed. This change targets revision conflicts; its effect on benchmark RSS has not been measured.

## Release recovery modules

- State sharing `5ad9cee`: verify [Windows formatting and tests](PLAN-NEXT-STATE-SHARING-WINDOWS.md) and [Linux paired stock evidence](PLAN-NEXT-STATE-SHARING-LINUX.md) before deciding whether to integrate the prototype.
- [Live F delivery order](PLAN-NEXT-LIVE-F-ORDER.md): investigate the ordering failures separately from stock RWP/L performance; retain the original failures and gate criteria.
- [Live F barrier design](RESULT-NEXT-LIVE-F-BARRIER-DESIGN.md): a diagnostic build could hold the final part at the server handoff while a real publication travels over the same Connect. The current client pause does not enforce a server-side hold. A passing diagnostic would demonstrate interleaving under a controlled hold; stock F remains open.
- The fixture was implemented in isolated worktree `E:/yami-side-work/next-live-f-fixture` at `a41aad991edb246abe8cfa37635ae07e6d8c654c`. Windows formatting and the 54 feature-enabled library tests passed; the [live diagnostic controls](PLAN-NEXT-LIVE-F-FIXTURE-VERIFY.md) are a separate follow-up.
- [Active blocker modules](PLAN-NEXT-ACTIVE-RELEASE-BLOCKERS.md): verify Linux frame-size provenance and attribute router RSS; isolate Windows publisher completion delays; build a test-only live F fixture.
- [Stock delivery diagnostic](RESULT-NEXT-STOCK-DELIVERY-DIAGNOSTIC.md): the existing runner can trace publication outcomes on Windows at 1 MiB. Its output cannot distinguish native gRPC completion from Python scheduling; the native probe has not produced runtime data. The procedure is prepared and has not been run.
- [Final verification and cutover](PLAN-NEXT-RELEASE-VERIFICATION.md): run both full matrices and default-specific cases, verify exact-SHA artifacts and CI, then confirm and fast-forward `main`.

## First implementation wave

- [Wire contract proposal](IMPLEMENTATION-NEXT-WIRE.md): settle message and transfer behavior before changing the IDL.
- [JSON tree core](IMPLEMENTATION-NEXT-STATE.md): implement the agreed, transport-independent state semantics.
- [Client migration and measurement plan](IMPLEMENTATION-NEXT-MIGRATION-GATE.md): identify active consumers and define the cross-platform gate.

## Integration work

- [Next IDL and generated bindings](IMPLEMENTATION-NEXT-IDL.md): versioned, additive schema for the agreed work in progress before service and client cutover.
- [State command codec](IMPLEMENTATION-NEXT-STATE-CODEC.md) and [upload assembly](IMPLEMENTATION-NEXT-TRANSFER-CORE.md): isolate document validation and staging before connecting the service.
- [Publication routing](IMPLEMENTATION-NEXT-ROUTING.md) and [base Python Peer](IMPLEMENTATION-NEXT-PYTHON-PEER.md): implement and verify the two ends of the new protocol.
- [Server Connect and cutover](IMPLEMENTATION-NEXT-CONNECT.md): integrate state, transfer, routing and delivery before switching the shipped service.
- [Launcher and first-turn boundary](IMPLEMENTATION-NEXT-LAUNCHER.md): decide how to migrate the behaviors needed by the shipped consumers.
- [Active client capabilities](IMPLEMENTATION-NEXT-RUNTIME-COMPAT.md): design the migration of calls, session lifecycle and role rules.
- [Coordinated cutover](IMPLEMENTATION-NEXT-CUTOVER.md): switch the production server and its consumers together, then verify the packaged result.
- [Benchmark corpus](IMPLEMENTATION-NEXT-BENCH-CORPUS.md) and [measurement summaries](IMPLEMENTATION-NEXT-BENCH-METRICS.md): transport-independent tooling for the cross-platform gate.
