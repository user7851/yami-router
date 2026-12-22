# RouterLink Next E1/E6 shared fixture subplan

**Scope:** Add a language-neutral semantic case for exact no-replay behavior after a dispatched invocation loses its connection. This is fixture work only; no source implementation or transport code is changed.

## Source requirement

`development/protocol-conformance-plan.md` C-06 requires channel loss after dispatch and before terminal to produce an unknown outcome with no automatic replay. `development/router-platform-specification.md` §8 prohibits replay on reconnect and §12 requires `unknown + possibly_started` after possible dispatch, with automatic retry forbidden. The base outcome fixture already represents those outcome axes; this case makes the reconnect/no-replay observable and countable.

## Fixture

Extended `development/fixtures/outcome-semantics.json` with `disconnect_after_dispatch_has_no_replay`, explicitly tied to C-06. Its deterministic sequence dispatches `call-1` once, disconnects before terminal, reconnects on a new generation, then queries the retained outcome. Expected observables are one dispatch for that ID, zero terminals, no replay on reconnect, and `unknown / possibly_started` (with transport-lost cause; a retry hint does not authorize automatic retry).

## Rationale

This closes a semantic fixture gap without prescribing transport frames, retry machinery, or invented status literals. The fields reuse the existing outcome vocabulary, while the action/count assertions let Rust, Python, and Node harnesses consume the common case and instrument side effects. A hint may indicate reconciliation is useful; the normative requirement remains no automatic resubmission.

## Exact validation

Focused schema/fixture validation: `python -c "import json; from pathlib import Path; p=Path('development/fixtures/outcome-semantics.json'); v=json.loads(p.read_text(encoding='utf-8')); assert len({x['name'] for x in v}) == len(v); c=next(x for x in v if x['name']=='disconnect_after_dispatch_has_no_replay'); assert c['semantic_case']=='C-06'; assert c['expected']=={'dispatch_count_for_call_id':1,'terminal_count':0,'replayed_on_reconnect':False,'outcome':'unknown','execution':'possibly_started'}; print('PASS: outcome fixture JSON and C-06 no-replay assertions')"`

The existing schema-vector runner does not consume this outcome fixture, so it is intentionally not presented as its harness. No broader test suite was run.

## Remaining blocker

There is no existing executable common harness that loads `development/fixtures/outcome-semantics.json` or drives its semantic action sequence. The current Python/Node loopback smokes cover unary/events and do not expose deterministic disconnect/reconnect barriers or dispatch counters; transport-specific Rust tests are not a peer-consumable fixture runner. A conformance harness must add a consumer that enforces the stated barriers/counts against the applicable API/peer before this fixture can be called executed conformance evidence. E1/E6 and C-06 remain open.
