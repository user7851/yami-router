# RouterLink v2: release packaging and installed-client smoke

## Scope

Own local release artifact verification on Linux x86_64 and Windows x64. CI diagnosis and practical transfer acceptance are handled separately.

- [x] Initial review: `.github/workflows/release.yml` packages the Linux executable and notices in a tar.gz and the Windows executable and notices in a ZIP; it stages the three Next contract documents with the Linux job. `.github/publish_release.py` requires exactly those five payloads plus two checksum sidecars. The guide names the staged IDL/reference correctly and describes the v2 candidate. The workflow runs all three smokes on the build-tree executable, not an extracted staged executable; this leaves archive path/layout and extracted-binary behavior unchecked. Plan: minimal workflow change to extract each archive to a clean directory and run the same installed-wheel smokes there, retaining current direct build smoke only if useful. CI agent owns standalone workflows; no such workflows are in scope.
- [ ] On both platforms, reproduce the release build and staging procedure using a pinned checkout and scoped output directories. Transfer agent currently owns Windows and Linux VM build/test runs. Do not start heavy builds until orchestrator confirms candidate SHA and shared-resource schedule. Record exact SHA, tools/dependencies, binary/wheel/archive hashes, and installed module origin.
- [ ] Verify archive members, notices, executable permissions where applicable and SHA-256 sidecars; compare the staged IDL, wire reference and guide to the checkout. Stage the exact publisher manifest and run the offline publisher checks. Never call the network publisher.
- [ ] Extract the Linux tarball and the Windows ZIP, then run installed-wheel smoke tests against the extracted binaries from a clean directory, using both minimal and full first-turn configurations via the workflow smoke. Retain results, reuse other verified checks where possible and identify optional vs blocking gaps in the procedure.
- [ ] Record the checks and cleanup in this subplan. Commit in the isolated worktree, integrate into local `main`, confirm integration and remove the working branch. Remove only task-owned Rust caches and temporary environments after verification.

## Progress / decisions

- Branch `routerlink-next-packaging`, isolated worktree `C:\Users\user\.local\share\opencode\worktree\a087cd\routerlink-next-packaging`, based on `45a611a`. The original workspace has extensive unrelated dirty documents; only this copied subplan is present as a change in this worktree so far.
- Lean verification: cheap static workflow validation plus offline publisher unit tests and exact-manifest validation; then archive and extracted-binary tests against the coordinated exact-SHA Linux/Windows build outputs. Do not duplicate builds or consume shared build resources before coordination.
- Extracted-binary smoke is the only identified likely workflow gap; establish it with focused static/synthetic verification before modifying the release workflow. Never invoke `.github/publish_release.py` itself: it calls the network API.

Start with the packaging/workflow review and tooling preparation. No remote staging, CI dispatch, push, tag or publishing.

## Progress and verification

- Branch `routerlink-next-packaging`, isolated worktree based on `45a611a`.
- Offline publisher suite: `python -B -m unittest discover -s .github -p test_publish_release.py` ? 13 tests passed. Publisher executable was not invoked; no network call.
- PyYAML 6.0.2 was installed only in a disposable venv; workflow parsed successfully with three jobs. `git diff --check` passes. Native `bash` and actionlint unavailable here. PowerShell syntax check pending availability. Workflow retains wheel build/install from checkout and validates archive SHA/member list, extracted binary/notices identity, and runs all three smokes once from clean smoke directory. Windows uses `$PSNativeCommandUseErrorActionPreference = $true` and explicitly checks `$LASTEXITCODE` for Python calls.
- Actual packaged runtime tests on both platforms remain pending. No heavy builds run yet.

## Native candidate command sequence (pending)

Linux x86_64: `rustup toolchain install --no-self-update`; `cargo build --release --locked -p yami-router`; `cargo test --locked -p yami-router -p router-protocol`; `python -m pip wheel --no-deps --wheel-dir <wheel-dir> .`; install the produced wheel with `[tools]`; build/stage/extract as `.github/workflows/release.yml`; run the three smokes against extracted `yami-router`. Windows x64: set `RUSTFLAGS='-C target-feature=+crt-static'`; `cargo build --release --locked -p yami-router --target x86_64-pc-windows-msvc`; matching `cargo test`; build/install wheel and run extracted ZIP smokes. Record exact SHA, toolchain, dependencies, wheel/binary/archive hashes, module origin, members, notices and executable permission. Ubuntu-built Linux artifact is glibc-linked; do not assume NixOS compatibility. Test in an FHS/glibc-compatible environment or verify a separately built NixOS-native binary; record compatibility explicitly.
