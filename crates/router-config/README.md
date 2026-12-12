# startup-config (isolated Side B crate)

A deterministic, pure startup configuration parser/merger/validator. It does not read process environment, discover files, start/connect modules, resolve secrets, perform network I/O, or integrate with Router Core. Callers pass ordered parsed sources, typed CLI changes, provenance, and only explicit environment mappings.

## Contract and deliberate limits

The precedence, duplicate-ID/full-replacement rule, no-deep-merge semantics, owner-relative paths, structured local `program`/`argv`, explicit remote endpoint, secret references, immutable validated startup snapshot, secret-safe errors, and finite defaults are taken from `development/router-platform-specification.md` §§8.1 and 11.

The normative document does **not** publish a file format or exact config schema. JSON is only this crate's fixture/parser encoding, not a normative Router format. The typed module/route/model shapes here are a deliberately small implementation seam, not a claim that the full Router schema is settled. In particular there is no invented route fallback, runtime startup request, process policy, TLS policy schema, model-provider capability model, secret-provider implementation, or live reload. `development/router-configuration.md` is supporting rationale only and does not settle those fields. MAIN must agree the production schema/API before integration.

`ModuleChange::Replace` / `RouteChange::Replace` replace the whole value. `Add` errors on duplicate ID; `Replace` errors when no previous definition exists. Nested structures are never merged. Files are supplied in caller order. Environment values have no automatic import; mapping targets are typed and applied after CLI.

Relative local `program` and `working_directory` paths resolve against the owning file's parent or explicit source base directory. CLI/env/default paths without a base are rejected as ambiguous. Remote/model endpoints use explicit `https://`/`grpcs://` strings; this is a conservative implementation choice, not a published endpoint grammar.

## Use

`parse_json` produces a source-specific `RawSource`; `resolve_startup` builds and validates an immutable `ValidatedSnapshot`. `EffectiveConfig` exposes read-only accessors. Errors carry category, provenance, field path, and safe message. No secret values are fetched or stored by the crate.

## Tests

Run in this isolated workspace with its lockfile:

```text
cargo fmt --manifest-path parallel-work/startup-config/Cargo.toml --all -- --check
cargo test --manifest-path parallel-work/startup-config/Cargo.toml --locked
cargo clippy --manifest-path parallel-work/startup-config/Cargo.toml --all-targets --locked -- -D warnings
```
