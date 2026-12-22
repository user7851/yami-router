# Main native packaging verification (E0/E4/E6)

## Scope and exact revisions

- Baseline: `a49681b` (local `main` at task start).
- Candidate: recorded in the commit containing this checklist; re-run all commands against that exact SHA before promoting it.
- Packaging-only: no runtime/data changes. The normal `pyproject.toml` backend remains setuptools and project/script remain `yami`/`yami`.
- The requested checklist did not exist at baseline. Historical handoff `e565c89^` instead documents a standalone maturin project named `router-native`; that file is not copied over because it would replace the main standalone package.

## Profiles

Default standalone profile (unchanged):

```powershell
python -m pip wheel --no-deps --no-build-isolation --wheel-dir $env:TEMP\yami-standalone .
```

Explicit native profile uses maturin directly against the existing crate manifest (does not alter setuptools metadata/backend):

```powershell
$env:CARGO_TARGET_DIR = "$env:TEMP\yami-native-target"
python -m maturin build --release --manifest-path crates/router-python/Cargo.toml --locked --offline -j 1 --out "$env:TEMP\yami-native-wheels"
```

For Linux use the same commands in a clean Linux checkout/VM, with `CARGO_BUILD_JOBS=1`; do not claim Linux validation from a Windows build. Keep wheel and Cargo target directories separate from the checkout. Install the resulting native wheel into a fresh venv, then run `python -I -c "import router_native; print(router_native.__file__)"` and a public API import (`from router_native import RouterInstance, EndpointConfig`). Verify module path ends in installed site-packages and the compiled extension is loadable. Install the standalone wheel separately and verify `yami --help`; neither profile is an upgrade path to the other.

## Evidence / gates

- [x] `cargo build --locked --offline -j 1 -p router-python` on Windows, baseline `a49681b`.
- [x] Maturin native wheel build on Windows, baseline `a49681b`; result was `yami-0.1.0-cp314-cp314-win_amd64.whl`.
- [ ] Native isolated install/import is blocked pending an explicit, non-conflicting distribution identity; do not install as though it were the standalone wheel.
- [ ] Build/install standalone wheel and verify `yami --help`. Attempted `python -m pip wheel --no-deps --no-build-isolation`: blocked because the local Python 3.14 installation cannot import `setuptools.build_meta` (Python `build` module was also absent).
- [ ] Linux same-SHA wheel/import gate via the documented VM process; no Linux execution is claimed here.
- [ ] Lifecycle/process smoke remains the Python package's existing smoke suite; packaging verification alone does not assert lifecycle behavior.

## Gaps and decision

The standalone project intentionally remains the default. Root `pyproject.toml` supplies setuptools metadata, not the historical router-native metadata; maturin inherits the `yami` project identity and emitted `yami-0.1.0-cp314-cp314-win_amd64.whl`. This creates an identity collision with the standalone wheel. Stop before install/publish until native profile metadata is separated (for example, an explicit isolated native packaging project); no additional release claims are made. `setuptools.build_meta` was unavailable in the local Python environment, blocking standalone wheel verification here.
