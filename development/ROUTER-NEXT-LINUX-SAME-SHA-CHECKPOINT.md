# Router Next Linux same-SHA wheel checkpoint

## Identity and scope

- **Source SHA:** `1cacc10e1433739e3de3461223c3e6c4492ea4a3`
- **Source transfer:** `git archive` of that exact SHA; archive SHA-256:
  `654202c7525bc0d16e28aa9fce998c5ad8649a96443721df64e4edc2652cb9b9`
- **Remote tree:** `/tmp/router-clean-1cacc10`
- **Platform/toolchain:** Linux VM, CPython 3.14.10, maturin 1.15.0, transient Nix packages; no VM system/profile changes.
- **Scope:** offline locked wheel build, isolated install/import, and the two focused
  Python files also tested on Windows (`test_native_smoke.py` and
  `test_startup_config.py`). This is not a broad release gate.

## Build, install and import

The `vmssh` archive transfer was verified remotely by matching the checksum above.
Commands run:

```sh
cd /tmp/router-clean-1cacc10
nix shell nixpkgs#python314Packages.pip nixpkgs#python314Packages.pytest nixpkgs#maturin -c maturin build --release --locked --offline -j 1 --out /tmp/router-clean-1cacc10/wheels
sha256sum wheels/*.whl
python3 -m venv --without-pip smoke-env
nix shell nixpkgs#python314Packages.pip -c pip --python smoke-env/bin/python install --no-index wheels/router_native-*.whl
nix shell nixpkgs#python314Packages.pip -c smoke-env/bin/python -I -c 'import router_native._router_native as native; print(native.__file__)'
```

Build succeeded and produced:

```text
router_native-0.1.0-cp314-cp314-manylinux_2_39_x86_64.whl
SHA-256: f97b95c49d424e991d74447504e394673d2846200f6ad1e3961ddbbe4e7609c4
```

Install succeeded; isolated import resolved to:

```text
/tmp/router-clean-1cacc10/smoke-env/lib/python3.14/site-packages/router_native/_router_native.cpython-314-x86_64-linux-gnu.so
```

## Focused tests

Command:

```sh
cd /tmp/router-clean-1cacc10
PYTHONPATH=smoke-env/lib/python3.14/site-packages nix shell nixpkgs#python314Packages.pytest -c pytest -q python/tests/test_native_smoke.py python/tests/test_startup_config.py
```

Result:

```text
22 passed, 1 skipped in 0.37s
```

The skip is the Windows-only local-process environment test. The first build
attempt exceeded `vmssh`'s 120-second command limit while compiling dependencies;
the retried command completed successfully after the Cargo cache was populated.
No product failure is inferred from that command timeout.

## Claim boundary

This Linux result and the Windows clean-candidate result in
`ROUTER-NEXT-CLEAN-CANDIDATE-CHECKPOINT.md` use the same source SHA and the same
two test files. They are focused same-SHA cross-platform wheel evidence only.
They do not establish the full Linux UDS/process lifecycle, TLS/security,
performance, C-06 reconnect/no-replay, or E0/E4/E6 release gates.
