# Router Next Linux installed-wheel checkpoint

**Purpose:** record a narrow Linux wheel/import and focused-test attempt. This is not a broad test run or release sign-off.

## Revision and environment

- Pinned source revision: `036dbf9e5ed3483a6e2462e521361b15cfea6d60` (repository `HEAD` at check time; subject `Record Windows wheel smoke evidence`). This is the committed revision, not the unstaged worktree.
- Linux VM accessed using the documented `vmssh` workflow.
- VM status: Linux kernel `6.18.66`; root filesystem 52G total, 42G used, 8.1G available (84% used).
- Python: `/run/current-system/sw/bin/python3`, version `3.14.10`.
- Cargo: `1.102.0-nightly (17f7fa48a 2026-12-05)`.
- `git`: `2.56.1`.
- `maturin`: unavailable (`bash: line 1: maturin: command not found`).
- Python pip: unavailable (`python3 -m pip --version` -> `/run/current-system/sw/bin/python3: No module named pip`).
- `nix` is present. No VM files or system configuration were changed.

## Commands and outcome

Executed through `vmssh`:

```text
vmssh status
vmssh run -- df -h . /tmp
vmssh run -- python3 --version
vmssh run -- cargo --version
vmssh run -- maturin --version
vmssh run -- git --version
vmssh run -- python3 -m pip --version
vmssh run -- python3 -m pip show maturin pytest
vmssh run -- bash -lc 'command -v nix || true; command -v uv || true; command -v python3'
```

The documented narrow wheel recipe (`python/README.md`, “Reproduce the installed-wheel smoke”) was **not run**: the required maturin executable is missing, and the available Python has no pip with which to install the locally built wheel. No build, import, or Python tests were claimed or attempted. Wheel checksum: not applicable (no wheel produced).

## Next action / scope

Provision or select an approved Linux Python environment with CPython, pip, maturin, pytest, and the locked Cargo sources available; then transfer/check out this exact source revision in an isolated VM directory and run only the documented minimal wheel build/install/import plus the focused Python tests requested for the checkpoint. Capture the wheel SHA-256 and actual command output then. Do not treat this blocked attempt as Linux coverage. No broad suite was run.

The local worktree contained pre-existing modified and untracked files. This checkpoint is the only file intended for this commit; those changes were left untouched.
