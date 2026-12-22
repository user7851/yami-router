# RouterLink replacement: implementation and migration plan

**Status for Yami Router 0.2.5: started, in progress.** The standalone cutover and Windows source checks are complete. Cross-platform acceptance and release packaging remain open.

Implement the [next RouterLink contract](protocol/routerlink-next.md) on the standalone router. The v1 documents and release tags remain references for the released implementation; the replacement does not need a v1 compatibility layer.

1. **Specify the new wire contract.** Settle the open details in the contract and define publication, subscription add/remove/replace, and state read/write/delete. Specify errors, per-edit results, request correlation, multipart completion and interruption, and the 8 MiB boundary. Revise the protocol IDL and regenerate client bindings once the wire shape is agreed.
2. **Build the in-memory JSON tree.** Implement exact and wildcard reads/deletes, exact writes, recursive merges, batch results, and consistent reads. Verify single-level wildcard expansion, preserved siblings, whole-array replacement, successful edits alongside invalid ones, protected `router.subscriptions`, state survival across module disconnects, and state reset at router restart.
3. **Implement multipart I/O.** Test results and individual values above the frame limit and payloads exactly at or over the limit after encoding. Check that an interrupted upload leaves the old value visible, a completed upload appears as one change, and a concurrent write does not alter the remainder of an active read. Allow small publications to progress while large transfers are active.
4. **Replace publication routing and subscription management.** Route publications using nested addresses, including `*`. Verify mutation by explicit subscription value, scope management to the owning module, and keep the read-only mirror synchronized. Test payload and replacement behavior against the final wire contract.
5. **Measure on Linux and Windows.** Verify the practical agent profile: a roughly 2 MiB full context, several large text notes, multipart reconstruction, snapshot hashes, abort/commit, and small-message progress. Record time to the first requested result, time until the client parses the last part, memory, and publication latency as diagnostics. Keep large histories, 8 MiB boundary checks, and sustained concurrent RWP/L as compatibility/stress evidence rather than universal hardware-independent release limits.
6. **Migrate clients and release.** Update the Python client and launcher integration where affected, smoke-test the module connection and end-to-end flows on both platforms, and migrate consumers together with the incompatible wire change. Publish a new module guide and wire reference with the new release. Review native and legacy protocol documents against their own implementations rather than treating them as the new RouterLink contract.

## Verification status

- [x] Integrate the v2 wire, state, routing and multipart I/O into the standalone router, and switch the Python client and launcher to v2.
- [x] Verify the 0.2.5 source checkpoint `18af9cc` on Windows: 54 Rust tests, 105 Python tests, 59 subtests, and all three Next smoke checks passed.
- [ ] Run the Linux build, tests, and Next smoke checks against the same source checkpoint used for Windows acceptance.
- [ ] Verify the practical transfer cases on both platforms at the provisional 64 KiB setting, including snapshot integrity, abort/commit, small-message delivery without loss or timeout, and bounded cleanup.
- [ ] Verify the release artifacts and run smoke checks against the installed wheel and packaged router on both platforms before publishing the release.

Practical readiness is defined in [the migration gate](IMPLEMENTATION-NEXT-MIGRATION-GATE.md). The paired latency and RSS results below are historical diagnostics from earlier revisions.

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
- Linux RSS and latency: the [ReadSpool run](RESULT-NEXT-LINUX-READ-SPOOL-BENCHMARK.md) missed both budgets. Disabling the router's glibc tcache put RSS growth below 256 MiB in the [initial control](RESULT-NEXT-LINUX-ALLOCATOR-REBUILD.md) and [reverse-order repeat](RESULT-NEXT-LINUX-ALLOCATOR-REPLICATION.md); state work differed and delivery p99 remained over budget. The [upload-quantum repeat](RESULT-NEXT-LINUX-UPLOAD-QUANTUM-REPLICATION.md) found p99 of 377 ms at 256 KiB versus 1,284 ms at 1 MiB with nearly equal validated state bytes; both missed their paired budgets of about 9 ms. The completed [StateWrite preparation control](RESULT-NEXT-LINUX-STATEWRITE-PREPARED-CONTROL.md) reduced RWP/L p99 from 570.76 to 396.19 ms, but increased router RSS from 504.7 to 622.6 MB and remained about 40.8× over the 9.712 ms gate. The prepared path is diagnostic-only and is not integrated.
- Windows latency: the [stock 1 MiB pair](RESULT-NEXT-WINDOWS-STOCK-1MIB-GATE.md) at `15a84c4` delivered all 3,000 publications, but shared RWP/L p99 was 834.03 ms against a paired 31.78 ms budget. RSS growth was 84.50 MiB. The [shared-Connect diagnostic](RESULT-NEXT-WINDOWS-PUBLICATION-BOUNDARIES.md) validated the identity join but captured no timeouts in its traced arm. Native CQ timing is still missing; the [compact-build decision](RESULT-NEXT-WINDOWS-CQ-COMPACT-BUILD.md) records transfer requirements for the diagnostic wheel.
- Live F: the [migration gate](IMPLEMENTATION-NEXT-MIGRATION-GATE.md) now allows delivery either before or after the final read part. Delivery without loss or timeout and snapshot integrity still need verification. The [historical Windows M/8 failure](RESULT-NEXT-LIVE-F-STOCK-REPRODUCTION.md) is preserved as evidence under the former order rule; it does not establish a failure or pass under the updated criterion.
- [Stock delivery diagnostic](RESULT-NEXT-STOCK-DELIVERY-DIAGNOSTIC.md): the existing runner can trace publication outcomes on Windows at 1 MiB. Its output cannot distinguish native gRPC completion from Python scheduling; the native probe has not produced runtime data. The procedure is prepared and has not been run.
- [Release verification procedure](PLAN-NEXT-RELEASE-VERIFICATION.md): use the practical default-specific cases and exact-SHA artifact checks for the remaining acceptance work. The [release evidence and CI preflight](RESULT-NEXT-RELEASE-EVIDENCE-PREFLIGHT.md) maps the checks and staging requirements.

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
