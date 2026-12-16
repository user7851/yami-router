# Active release blocker modules

Use the current candidate as the code base. Keep all completed focused runs and historical failures. Use isolated scratch, preserve raw evidence, never commit to the candidate directly or push, and remove only task-owned Rust caches. For authorized Linux work, use `vmssh` exclusively. Each owner writes their report early and keeps their final reply short.

## Linux: router RSS attribution

Read the Linux state-sharing result and historical RSS / ResultPart analyses. Audit the actual bootstrap settings and server-emitted frame sizes from the completed A/B: both source SHAs expose `result_part_bytes`, so verify the report's claim that only the prototype accepts it and whether both arms really emitted the same server part size. Preserve original rows and identify any mismatch explicitly. Then locate the largest still-unexplained router allocation overlap in one targeted diagnostic, prioritizing existing records and exact-SHA code. If a controlled probe is needed, use the exclusive Linux slot via `vmssh`, keep stock limits and isolate instrumentation from the candidate. Do not duplicate the completed A/B. Report measured attribution and the smallest compatible fix in `development/RESULT-NEXT-LINUX-RSS-ATTRIBUTION.md`.

## Windows: publisher completion attribution

Read `RESULT-NEXT-STOCK-DELIVERY-DIAGNOSTIC.md` and the historical native-completion report. Use the exclusive Windows slot. Build a bounded diagnostic in your isolated worktree: prefer a targeted comparison on the official grpcio wheel that separates queue/resume scheduling from publication completion (the pre-existing process-decode experiment is a starting point). Keep stock topology, correctness and schedules; verify matched completed state work and distinguish direct evidence from inference. A duplicate stock run or a submit/ACK-only trace is insufficient. If you need to narrow scope, use one representative case and a falsifiable control. Report findings and diagnostic provenance in `development/RESULT-NEXT-WINDOWS-PUBLISH-ATTRIBUTION.md`.

## Live F: implement a deterministic test-only fixture

Use `RESULT-NEXT-LIVE-F-BARRIER-DESIGN.md`. In an isolated worktree implement the smallest test-only final-handoff hold that lets a real same-Connect publication proceed while the final result waits. Hold only the chosen final result; do not block the router loop, small frames, or the receive path. Do not change shipped protocol or stock gate, and reconcile any diagnostic control/release wording without introducing a wire change. Cover the positive case and timeout/abort, or explain any remaining limit. Verify the resulting fixture does not ship and report exact worktree/commit and commands in `development/RESULT-NEXT-LIVE-F-FIXTURE.md`. For now prepare and review code without builds or live runs while both OS slots are occupied; request a build slot when needed.
