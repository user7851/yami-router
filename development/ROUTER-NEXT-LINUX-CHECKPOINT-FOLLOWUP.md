# Router Next Linux wheel checkpoint follow-up

**Pinned source:** `036dbf9e5ed3483a6e2462e521361b15cfea6d60`
**Scope:** one installed wheel, import, and two focused tests; no broad suite.

## Feasibility and isolation

The VM was accessed via the documented `vmssh` workflow. Nix `2.35.6` is
available; no system configuration or profile was changed. A transient shell
provided pip, pytest, and maturin. Initial access to `channels.nixos.org` failed,
but cached registry metadata was used and required packages were obtained from
the Nix cache. The existing Cargo registry cache supported an offline locked
build.

The exact pinned source was transferred as a `git archive` and extracted under
`/tmp/router-next-linux-036dbf9` (the archive is the tree at the requested SHA).
No working-tree files were sent to the VM.

## Build and install

Commands run remotely:

```sh
cd /tmp/router-next-linux-036dbf9
nix shell nixpkgs#python314Packages.pip nixpkgs#python314Packages.pytest nixpkgs#maturin -c maturin build --release --locked --offline -j 1 --out wheels
/run/current-system/sw/bin/python3 -m venv --without-pip smoke-env
nix shell nixpkgs#python314Packages.pip nixpkgs#python314Packages.pytest nixpkgs#maturin -c pip --python smoke-env/bin/python install --no-index wheels/router_native-*.whl
nix shell nixpkgs#python314Packages.pip nixpkgs#python314Packages.pytest nixpkgs#maturin -c smoke-env/bin/python -I -c 'import router_native._router_native as native; print(native.__file__)'
```

Build succeeded with CPython 3.14.10 and maturin 1.15.0; the full Rust
dependency build completed offline with `--locked`. Wheel:

```text
wheels/router_native-0.1.0-cp314-cp314-manylinux_2_39_x86_64.whl
SHA-256: db678b0794c2731a1658ce8c6e694512fb239d36f4affd735d75a3f357afc230
```

Install succeeded (`router-native-0.1.0`). Isolated import succeeded and
resolved to:

```text
/tmp/router-next-linux-036dbf9/smoke-env/lib/python3.14/site-packages/router_native/_router_native.cpython-314-x86_64-linux-gnu.so
```

## Focused tests

First pytest invocation could not import the facade because the project source
directory was not on `PYTHONPATH`. A second command had an interpreter pytest
module mismatch. Neither is a test failure; the corrected command supplied the
installed wheel's site-packages path for facade lookup while running the Nix
pytest executable:

```sh
cd /tmp/router-next-linux-036dbf9
PYTHONPATH=smoke-env/lib/python3.14/site-packages nix shell nixpkgs#python314Packages.pip nixpkgs#python314Packages.pytest nixpkgs#maturin -c pytest -q python/tests/test_native_smoke.py::test_call_handle_async_iteration_stops_at_closed_update python/tests/test_native_smoke.py::test_routed_router_context_manager_closes_on_startup_failure
```

Output:

```text
..                                                                       [100%]
2 passed in 0.30s
```

This is narrow Linux installed-wheel coverage only, not full-suite or release
sign-off. All VM activity used `/tmp` and transient Nix environments; no system
configuration was changed.
