# Windows F L/8 MiB: direct TCP causal trace

The first instrumented attempt reproduced `last < Delivery`. On that Connect, **the final part was selected and the send into the outbound slot returned before the router received `Publish`; the handoff to tonic occurred after the same-Connect `Delivery` was enqueued.** The selector only got another turn after the slot drained. This locates the ordering boundary in this attempt. The uninstrumented historical FAIL had no server timestamps and is not assigned a cause by this result. No second attempt was needed.

## Observed order

Snapshot generation **7**, read request **2**, publish request **3**. Times are server monotonic milliseconds relative to the `publish_receipt` mark; raw nanoseconds are in the trace. The 20 recorded events all fit in the buffer, including events for a separate pre-snapshot read on generation 2.

| Server event | Relative ms | State |
| --- | ---: | --- |
| Select part 4 with `last=true` | −13.1381 | Lookahead empty; `prefer_result=false` |
| Begin send into the outbound slot | −13.1367 | Read 2 |
| Slot send returns | −13.1360 | Read 2 |
| Receive decoded `Publish` | 0 | Publish 3 |
| Begin own-`Delivery` enqueue | +0.2184 | Recipient is the same session |
| Own-`Delivery` enqueue succeeds | +0.2194 | Publish 3 |
| `Responses` takes `last` on the way to tonic | +533.4144 | Read 2 |
| Select own `Delivery` | +533.4342 | Lookahead is own `Delivery`; `prefer_result=false` |

In this attempt the result had won the outbound slot before decoded publication receipt. The roughly 533 ms from own enqueue to handoff did not give the small frame a way around the occupied slot. The trace shows no eligible own `Delivery` skipped at final-part selection. It does not localize the cause of the time between slot send and handoff within tonic, HTTP/2, or runtime scheduling.

The client observed the first result part, wrote `Publish`, waited for the observer's commit marker, then read `p1 → p2 → p3 → p4:last`. At that point it recorded **stock order FAIL**. The diagnostic drain then received the exact same-generation `Delivery` and `PublishAck(queued=2, skipped=0)`. Upload abort still kept A and upload commit installed B. After the FAIL, the held snapshot matched B (`4354238db77eec98ef3b8fb2efab2020259ed5f199d9860812d2ab81d930cf0f`) and a fresh read matched A (`b6f2faaf87fb60b7425b877b568d79c33b447bbdd54978a3394de36a1f3083d9`). Diagnostic exit 0 denotes a complete trace and drain, not an F pass.

## Scope and method

The original [Windows live F L/8 on `5a1dbe0`](IMPLEMENTATION-NEXT-WINDOWS-L8-ORDER.md) remains **FAIL**. The [deterministic control](IMPLEMENTATION-NEXT-WINDOWS-L8-DETERMINISTIC-0C05234.md) demonstrated that a result already in the outbound slot cannot be overtaken. This separate live control asks which boundary is crossed first on the real Windows loopback TCP transport in an instrumented run.

The diagnostic release-mode executable is built from the exact `d173c8b36fbf116afd087b038e5868fdd7c9887d` archive with scratch-only hooks enabled by `YAMI_L8_CAUSAL=1`. The run uses the original Windows F wheel, verified published L corpus, explicit 8,388,608-byte part target, stock bootstrap/supervisor and a direct TCP connection. There is no proxy, injected server pause or change to the queue or `select!` scheduling policy. The client preserves the upload abort/commit flow and the observer commit barrier. At `last` it records the stock order verdict; on FAIL it then attempts a bounded diagnostic drain for its own `Delivery` and `PublishAck`, verifies held B, and reads fresh A. The additional reads cannot change the stored verdict.

On the server all timestamps use elapsed nanoseconds from one `std::time::Instant` origin. The bounded in-memory trace records decoded `Publish` at `Connection::receive`, the interval bracketing successful own-`Delivery` enqueue, and the actual lookahead and turn preference at outbound selection. It records `last` selection, the interval bracketing slot send, and removal from the slot on the way to tonic. `last_handoff` is marked immediately after the successful `poll_recv`, before returning the frame. `last_slot_send_return` can follow that mark on another thread. The client clock is separate; the two traces are joined by generation and request IDs (read 2, publish 3; own `Delivery` carries wire ID 0 and the matching sender generation). There is no hot-path I/O; the router writes trace metadata on orderly shutdown. The diagnostic build and timestamping can still change the timing of the race.

## Provenance and reproduction

[Evidence](E:/yami-side-work/next-bench-evidence/windows-l8-tcp-d173c8b/) contains the external instrumentation and client wrapper, build and run launchers, raw client JSONL and server stderr, router lifecycle journal, validated summary, `build-provenance.json`, `cleanup.txt` and `SHA256SUMS`. From a checkout with the archived commit:

```powershell
$evidence = 'E:/yami-side-work/next-bench-evidence/windows-l8-tcp-d173c8b'
& "$evidence/Build-Probe.ps1" -Repository (Get-Location).Path
& "$evidence/Invoke-Cases.ps1"
```

Run the commands with a fresh copy of the evidence directory to avoid overwriting the captured results; keep it beside `windows-f-5a1dbe0` for access to the verified wheel. `Invoke-Cases.ps1` starts a second instance only if the first valid trace has PASS order and removes the scratch on exit. The archive, build target, corpus, venv and run state occupied one Windows scratch tree; it was removed after checking for scratch-owned processes. The lifecycle log confirms `module.stop` and `router.stop`.

Windows `10.0.26100.0`, `x86_64-pc-windows-msvc`, Rust/Cargo `1.100.1`, release profile with `-C target-feature=+crt-static`; CPython `3.14.7`, grpcio `1.81.1`, protobuf `6.33.5`. Selected SHA-256 values:

| Artifact | SHA-256 |
| --- | --- |
| Exact source archive | `0794a72f888f1f4fc27f424959224fa9fc29f3ae0b2935053b213c3b75229381` |
| Diagnostic EXE | `ee12a306dd2843525b228b7034e5d4302cb6aeb33ad0b03dce6316747c6eced6` |
| Original Windows F wheel | `88a9975c9a6b72a1ce2a09ae3d9f1c92dd1e04198373fa3d221547f2710eed4f` |
| Published corpus manifest | `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615` |
| Historical L/8 FAIL stderr, checked untouched | `c06bcd1b0fd4cf46d12a824bdf1e266a078bc23271a8fd64e6815114df494612` |
