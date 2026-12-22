# RouterLink Next performance slice (non-gate)

**Status: narrow measurement only.** This is not a release benchmark, performance gate, or E6 completion. Migration §3.6 and `development/ROUTER-NEXT-E6-SUBPLAN.md` require fixed limits/topology/criteria on the same Windows/Linux SHA, retaining failures and covering default-specific slow-reader, scalar >8 MiB, and 100-interruption cleanup. No numeric acceptance criteria or pre-existing benchmark harness were found. This slice therefore measures one supported local operation and does not invent criteria or claim a pass.

## Identity and method

- Source SHA: `1cacc10e1433739e3de3461223c3e6c4492ea4a3` (detached isolated worktree; exact functional baseline).
- Added workload: `crates/router-json-schema/examples/schema_validate.rs`.
- Operation: validate one fixed 49-byte valid JSON object against one compiled object schema, reusing the compiled schema and default `Limits` for all operations. Compilation and 1,000 warm-up validations are excluded from timing; 100,000 validations are timed with `Instant`, outputs black-boxed.
- Reproduction (from repository root): `cargo run --release --locked --offline -p router-json-schema --example schema_validate`.
- Correctness check: `cargo test --locked --offline -p router-json-schema` — 20 passed, 0 failed, 1 ignored (external ES6 corpus unset); doc tests 0.

## Windows observation

- Platform: Windows 11 IoT Enterprise LTSC, build 26100, x86_64 host (CPU model was not returned by the local CIM query).
- Toolchain: `rustc 1.100.1 (20ddd0171 2026-11-25)`, `cargo 1.100.1 (3acc79c0c 2026-11-05)`.
- Raw command repeated three times after the initial release build: `cargo run --release --locked --offline -p router-json-schema --example schema_validate`.
- Raw stdout metrics (each: `iterations=100000 warmup=1000 payload_bytes=49`):
  1. `elapsed_ns=2088273100 ns_per_op=20882.73 ops_per_sec=47886.46`
  2. `elapsed_ns=1241415000 ns_per_op=12414.15 ops_per_sec=80553.24`
  3. `elapsed_ns=1963077400 ns_per_op=19630.77 ops_per_sec=50940.43`
- Observed spread is large; these are raw single-process elapsed-time samples, not a statistical estimate. Host load, thermal/power state, scheduler noise, CPU details, and independent replication were not controlled. No threshold or target comparison is implied.

## Linux availability / limitation

- Existing Linux VM instructions are in `development/LINUX-VM-TESTING.md`; they require an operator-supplied `ROUTER_VM_SSH_PASSWORD`. No password was available in this session.
- Raw availability probe: `ssh -o BatchMode=yes -o ConnectTimeout=5 user@192.168.223.194 "hostname; uname -sr"` — exit 1, `ssh: connect to host 192.168.223.194 port 22: Connection timed out`.
- Linux benchmark was not run. Do not infer cross-platform equivalence from the Windows result. A same-SHA Linux run remains outstanding.

## Scope and next evidence

The workload is deterministic and runnable but only represents schema validation with a small payload. It does not exercise the required slow-reader, >8 MiB scalar, interruption cleanup, transport topology, or full fixed-limits Windows/Linux matrix. Timing includes JSON parsing and validation per call, not schema compilation. Preserve the raw samples above as observations only; define methodology and acceptance criteria with the release/performance owner before any gate run.
