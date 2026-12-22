# RouterLink Next E5 — bounded rollback rehearsal

**Status:** executable fixture-level contract check only. This is not a production selector, a dual-run, a public-API rollback test, or parity evidence. E5 remains open.

## Why this is bounded

At pinned source SHA `1cacc10e1433739e3de3461223c3e6c4492ea4a3`, the existing public/fixture semantics include `development/fixtures/outcome-semantics.json`, whose C-06 case specifies one dispatch, disconnect before terminal, reconnect on a new generation, and an `unknown / possibly_started` observation with no replay. Its existing `check_outcome_semantics.py` validates shape and expected literals, but does not execute actions or count side effects. The E5 migration inventory records no host selector contract and forbids claiming dual-run/rollback evidence absent implementation.

This rehearsal harness consumes that existing fixture and executes a small deterministic reference model of its stated actions. It uses independent in-memory counters for the old and new path labels, an explicit disconnect barrier (the target executes once before the barrier releases), and a fresh-generation reconnect that is observational only. It detects any second dispatch for the request ID and writes both machine-readable raw observations and a human-readable run log. The model is intentionally not connected to Router, legacy code, or a production selector.

## Run

From repository root, using only Python standard library:

```sh
python development/fixtures/run_rollback_rehearsal.py
```

Raw output is written under `development/fixtures/rollback-rehearsal-output/` (JSON observations and captured text log). `--output-dir PATH` selects another location. The command exits nonzero on fixture mismatch, duplicate side effect, or missing/extra selected-path dispatch. Output files are generated evidence and should not be committed.

## What the executable check demonstrates

- The fixture's C-06 sequence is interpreted with one accepted dispatch to the labeled Next test-side counter.
- The deterministic barrier establishes execution before simulated disconnect; after reconnect, observing the retained unknown outcome does not redispatch the ID.
- A new request after the harness's explicitly supplied rollback boundary is routed only to the explicitly named legacy test-side counter. This is a harness input, not a selector API or behavior in the product.
- Duplicate dispatches are detected by request ID and counter; raw output includes dispatch ledger, counters, barrier/reconnect events and fixture expectations.

The check demonstrates only that this model and fixture agree. It does not establish real host/API routing, terminal retrieval, selector reversal, credentials isolation, process cleanup, installed-wheel behavior, cross-path compatibility, or exactly-once external effects. No parity is claimed.

## Exact implementation blocker and next evidence

There is no documented public package-level selector binding a configured profile to legacy versus Next, and no active legacy path/legacy fixture contract on this SHA. The existing C-06 JSON vector has no executable public-API consumer; therefore a genuine rollback or dual-run harness cannot invoke both real paths without inventing behavior. Next step is for host/API owners to specify and implement that contract and provide isolated supported path fixtures. Then bind a deterministic side-effect target and disconnect barrier to the supported installed API on one pinned candidate, run new-request-after-rollback and no-replay cases, preserve raw output/artifact hashes, and keep unsupported cases separate. Until then E5 stays open.

## Change record

- Added `development/fixtures/run_rollback_rehearsal.py` and this subplan only.
- Run result and exact source SHA are recorded in the delivery/commit; fixture-model pass is not E5 gate evidence.
