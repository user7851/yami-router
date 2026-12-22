# RouterLink Next outcome fixture harness subplan

## Scope and result

Added an executable fixture-level consumer for `development/fixtures/outcome-semantics.json`: `python development/fixtures/check_outcome_semantics.py`. The shared Draft 2020-12 schema at `development/fixtures/outcome-semantics.schema.json` is available to peer implementations. It checks shape/enums, unique case names, and the explicit C-06 no-replay expected observations.

## Harness boundary

This is validation of fixture data and semantic assertions only. It does not issue requests, disconnect/reconnect a transport, count real dispatches, or prove that any implementation retains an unknown outcome. Existing conformance tooling has protocol loopback smokes but no common deterministic outcome/disconnect harness seam, so claiming transport conformance here would be misleading. A future peer harness can load the shared schema and execute `actions` against an instrumented implementation, comparing observed counts and retained outcome to `expected`.

## Validation

Run `python development/fixtures/check_outcome_semantics.py` (requires the existing `jsonschema` dependency used by conformance tooling). C-06/E1/E6 transport conformance remains unproven.
