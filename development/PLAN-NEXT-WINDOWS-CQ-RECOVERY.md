# Module: recover Windows native completion diagnostics

Base: `15a84c4575d875689d16c29ed36b3d418559350b`. Read `PLAN-NEXT-WINDOWS-CQ-BUILD.md`, `PLAN-NEXT-WINDOWS-CQ-PROBE.md`, and the untracked `RESULT-NEXT-WINDOWS-CQ-BUILD.md`. The last compile failed with MSVC C1083 (`Invalid argument`); find the exact failing invocation before retrying. Use the Windows slot exclusively; isolate any code changes and keep build scratch on E:.

- [x] Preserved the existing build transcript and SHA/provenance outside scratch before cleanup. Diagnosed the first actionable failure and exercised a small compiler repro/control; did not repeat the unchanged full wheel build. E: capacity was checked and the probe used bounded scratch.
- [x] The exact-version diagnostic wheel did not link. The tested short-path MSVC control succeeded, but no wheel was produced, so the serial idle control and worst-cell comparison could not be run. The official stock package, shipped dependencies, gates, and candidate source were left unchanged.
- [x] Wrote `RESULT-NEXT-WINDOWS-CQ-RECOVERY.md`, retained archived logs, and removed task-owned build caches. No Rust build, candidate code edit, commit, or remote write was performed.
