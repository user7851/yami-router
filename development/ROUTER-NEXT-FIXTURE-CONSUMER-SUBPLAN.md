# Router Next fixture consumer subplan (E1/E6)

## Deliverable

`development/fixtures/consume_outcome_semantics.py` is an executable, dependency-free Python consumer for `outcome-semantics.json`. It requires exactly the six named semantic cases and checks each case's outcome, cause, execution, retry hint, and automatic-retry tuple. For C-06 it also checks the fixture's `semantic_case` marker and exact expected shape. An adapter can pipe a JSON object to stdin to compare observed values: dispatch count for the call ID, terminal count, replay-on-reconnect flag, outcome, and execution must match the fixture exactly. Extra or missing observation fields fail.

Run the focused tests and standalone consumer from the repository root:

```sh
python -m unittest discover -s development/fixtures -p 'test_*.py'
python development/fixtures/consume_outcome_semantics.py
```

## Exact scope / non-claims

This consumer validates fixture semantics and the shape/content of an observation provided by a caller. It does not perform any of the listed actions, issue requests, induce a disconnect, reconnect, measure dispatch counts, or read production Router state. A passing fixture-only run is not evidence of E1/E6 production behavior or C-06 transport conformance. Production reconnect behavior remains untested until an instrumented implementation adapter supplies real observations from an independently driven scenario.
