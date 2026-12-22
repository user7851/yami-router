# Live F barrier design

Status: offline design only. No build, benchmark, router launch, Linux access,
remote write, protocol edit, release-check edit, or historical-result rewrite
was performed.

## Finding

The existing gate premise is not enforceable with the current harness alone.
`check_next_transfer_gate.py` stops calling `receive()` after `ResultPart[0]`,
then sends a real `Publish` on that same Connect and waits for the other Peer
to observe the publication. That pause is only an application-consumption
barrier. gRPC/HTTP2 and the router can continue polling, and the router has a
single response handoff slot. In `Connection::run`, `out.reserve()` can win;
`next_outbound()` then selects the final result and `slot.send()` hands it to
the response stream before the client-side publication becomes ready. The
Windows M/8 causal trace proves this ordering for the diagnostic attempt:
final part selected/handoff at 2,512,845,100 / 2,512,858,700 ns, while Publish
was received at 2,548,795,700 ns. Therefore the current FAIL is a valid
observation under the gate assertion, but it cannot prove a server ordering
defect or a protocol violation.

The stock release check, assertion, workload, topology, limits, and all prior
FAILs remain unchanged. In particular, preserve Linux M/4 and M/8 FAILs and
Windows M/4, M/8, and L/8 FAILs; diagnostic/test-only outcomes must never be
reported as stock release passes.

## Smallest deterministic design

Use a test-scoped barrier in a diagnostic RouterLink build and matching
diagnostic client, without changing the stock wire contract or release path.
The barrier boundary is:

1. The read has produced and the client has observed non-final part 0.
2. The server has the read's next/final part ready, but **before** the
   `out.reserve()`/`next_outbound()` path is permitted to select or
   `slot.send()` that final part, it enters `F_FINAL_HANDOFF_HOLD`.
3. The client sends the real `Publish` command on the same authenticated
   Connect. The server must receive and correlate that command by Connect
   generation and request ID, route it normally, enqueue the matching
   `Delivery`, and emit the normal `PublishAck`.
4. A client-visible release condition is then sent/recorded on that same
   Connect only after the publication's normal acceptance condition is met.
   The held response path is released, and only then may final-part selection
   and handoff proceed.

The hold must be an explicit diagnostic synchronization point in the server's
response scheduler, not a delay, queue-size trick, slow-reader option, or
client `receive()` pause. It must be armed only for the designated F read
request, expire/fail closed on disconnect or timeout, and carry no payload or
credential data. The normal Publish processing and Delivery enqueue remain
unchanged; the barrier merely prevents the final result from crossing the
specified handoff boundary until the real same-Connect publication phase has
completed.

The cleanest diagnostic control-plane shape is an out-of-band test hook
between the harness and the diagnostic server process (for example a private
local control channel), while the publication itself remains the ordinary
RouterLink `Publish` on the live Connect. If the barrier signal must itself
travel over RouterLink, it requires an explicitly negotiated diagnostic
extension and must be rejected by stock peers; it must not be encoded as an
ordinary `Publish`, `Delivery`, or undocumented request ID convention.

## Deterministic controls and acceptance

Run only diagnostic cases, separately labeled from the stock gate:

- **Negative control:** arm the hold, send the same real Publish, but do not
  release the hold until a bounded timeout. The server must not hand off the
  final part; the test must fail as a barrier-timeout/controlled abort, with
  no claim about stock release behavior. A second negative control may release
  before Publish receipt; it must permit `last` before Delivery and thereby
  demonstrate that the assertion is sensitive to the release boundary.
- **Positive control:** arm immediately before final selection, send the real
  same-Connect Publish, require the expected correlated PublishAck and Delivery
  (sender, generation, payload, and request IDs), release, then require
  Delivery before final ResultPart on the same Connect. Verify contiguous part
  indexes, complete payload and hash B; use a fresh Peer to verify hash A.
- **Boundary control:** instrument monotonic server marks for final-part ready,
  barrier entered, Publish receipt, Delivery enqueue, release, final-part
  selection, response handoff, and client observations. Accept only the causal
  sequence, not cross-process absolute timestamp comparisons. A run with a
  missing mark, unexpected Connect generation, queued/skipped mismatch, or
  premature final handoff is invalid, not a pass.
- **Size/topology control:** use the existing representative failing M/8 case
  and one retained comparable control (Windows L/8 or the already retained
  control schedule), preserving the existing part sizes, profile, limits and
  topology. Do not rerun or replace the stock matrix in this design phase.

The diagnostic positive result would show that the assertion becomes
deterministic when the server-side handoff is actually held. It would not turn
the historical stock FAILs into passes, and it would not establish that stock
production currently supplies that guarantee.

## Contract-compatible production alternatives

1. **Strengthen the existing read/publication contract:** define a server
   guarantee that a publication accepted on the same Connect after part 0 is
   enqueued must precede the final result part. This requires a product and
   release-owner decision, explicit scheduler/queue semantics, bounded
   resource and timeout rules, and new conformance coverage. It may change
   latency and fairness for large reads. It is not implied by the current
   wire reference, which only preserves small-frame order and permits
   interleaving without preempting an in-progress write.
2. **Add a negotiated transfer barrier/control operation:** define a new
   versioned extension that reserves the final-result handoff and returns an
   explicit readiness/commit acknowledgment. Unknown or non-selecting peers
   must retain current behavior. This preserves old wire semantics for stock
   peers but expands the protocol and requires compatibility, capability,
   authentication, cancellation, deadline, and queue-budget decisions.
3. **Use an explicit two-phase read/result API:** return a server-issued
   continuation token after part 0 and require a second command to authorize
   the remaining result. This is the most explicit semantic contract but is a
   larger API/protocol change and affects clients, cancellation, timeout and
   snapshot lifetime.

Changing queue limits, default part size, timeout, selector preference, or
`--slow-reader-ms` is not a barrier design. Those changes do not establish
that the final part was held before the handoff and would invalidate the
current workload or gate interpretation.

## Compatibility and approvals

The recommended diagnostic hook has no production wire or protocol effect if
kept outside the stock listener and release artifact. A negotiated live-wire
barrier, strengthened ordering guarantee, or two-phase API is a protocol
semantic change: it requires product-owner approval, release-owner approval,
wire-reference/IDL updates, compatibility tests for peers that do and do not
select the extension, and an explicit decision on whether F's assertion is
upgraded from observed order to server-guaranteed order. No such approval is
assumed here. Any later Linux execution, if separately authorized, must use
`vmssh` only; after any eventual build, clean only task-owned Rust caches.

## Decision

Do not alter the stock release check or production code based on the current
FAILs. If a deterministic experiment is approved, implement only the
test-scoped server-side handoff hold and its causal marks, run the M/8 target
with one retained control, and report the result as diagnostic evidence. A
production alternative should be selected only after the required product and
release-owner approvals and a compatibility review.
