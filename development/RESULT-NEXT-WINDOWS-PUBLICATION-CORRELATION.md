# Windows publication identity join result

Date: 2026-12-16. Scope: one unscored Windows control, not a benchmark comparison. Candidate source was not changed, built, or pushed.

## Evidence

Raw evidence is preserved in `E:/yami-side-work/next-windows-publication-join-20261216/control-traced-exe/131-1048576-RWP-L-separate-r1/`:

- `publication-diagnostic.jsonl` SHA-256 `8ba519fbbe8316aa5d133862b344c032ac1f79f449daccb019031d0e850c2c33`
- `router.delivery-trace.jsonl` SHA-256 `2990305745e8f5fe59cec53d11c12e3564b5e092eed8053d7144c7b26ffa540d`
- preserved router executable: `E:/yami-side-work/windows-delivery-trace-exec-20261216/yami-router-trace-bounded.exe`
- preserved artifact provenance: `E:/yami-side-work/next-bench-evidence/windows-gate-d15d5e1/`

The trace-enabled executable was reused; no Rust build was needed. The temporary Python environment under `E:/yami-side-work/next-windows-publication-join-20261216/runtime/` was removed after the run.

## Control and join

The control used separate publisher and subscriber Connects, a 1 MiB RWP/L cell, and the existing 4,000-slot diagnostic window. The client diagnostic records the payload sequence, actual `Publish` request ID, publisher generation through the existing `Peer` runtime, and submission classification. The router diagnostic records the same request ID at `handler_entry` and `send_return`, with sender, recipient, and queued result. No wire schema or shipped contract was changed.

Observed classifications:

| Classification | Count |
|---|---:|
| client `submitted` with request ID | 3,125 |
| client `not_submitted` (`slot_limit`) | 875 |
| router-seen request IDs | 3,125 |
| router markers | 6,250 (two per seen request) |
| router `queued=true` markers | 6,250 |
| client ACK `ok` / delivery `ok` | 1,937 / 1,937 |
| client ACK `timeout` / delivery `timeout` | 1,188 / 1,188 |

The first joins are exact: `seq=0 → request_id=2`, `seq=1 → 3`, `seq=2 → 4`, and so on. Every submitted request ID had two router markers; no `not_submitted` sequence appeared in the router trace. Thus the control distinguishes not-sent from router-seen, and joins router-seen operations to recipient/send-return markers without relying on payload inference.

The request IDs are scoped to the Connect and the client records the publisher generation. A reconnect must therefore be represented as `(Connect instance, generation, request_id)` rather than request ID alone; this control had no reconnect, so that disambiguation rule is recorded but not stress-tested here.

## Limits and decision

The router trace has dispatch/send-return markers, not an independent recipient-side delivery callback. Client delivery remains the authoritative delivered/timeout observation, joined back through `seq → request_id`; genuinely absent records remain explicit. The diagnostic run returned `driver_failed` because the deliberately bounded workload produced timeouts, not because of router shutdown or trace loss; router exit and `router.stop` were clean.

This satisfies the small identity-join gate. No matched 1 MiB benchmark comparison was started, and no claim about tail causation is made. The next benchmark, if separately authorized, can use this identity key and must retain the explicit not-submitted and unknown classifications.
