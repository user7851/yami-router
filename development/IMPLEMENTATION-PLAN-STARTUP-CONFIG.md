# ╨Я╨╗╨░╨╜ Side B тАФ startup configuration crate

**╨Ч╨░╨┤╨░╨╜╨╕╨╡ ╨┤╨╗╤П ╨╛╤В╨┤╨╡╨╗╤М╨╜╨╛╨╣ ╤Б╨╡╤Б╤Б╨╕╨╕/╨░╨│╨╡╨╜╤В╨░.** ╨а╨╡╨░╨╗╨╕╨╖╨╛╨▓╨░╤В╤М ╨▒╨╛╨╗╤М╤И╨╛╨╣ ╨╕╨╖╨╛╨╗╨╕╤А╨╛╨▓╨░╨╜╨╜╤Л╨╣ Rust-╨▒╨╗╨╛╨║ ╨┤╨╗╤П parse/merge/validation startup-╨║╨╛╨╜╤Д╨╕╨│╤Г╤А╨░╤Ж╨╕╨╕ Router/Core, ╤Б typed model ╨╕ comprehensive fixtures. ╨а╨░╨▒╨╛╤В╨░╤В╤М ╨┐╨╛ ╤Н╤В╨╛╨╝╤Г ╨┐╨╗╨░╨╜╤Г ╨╕ ╨┐╨╡╤А╨▓╨╕╤З╨╜╤Л╨╝ ╨┤╨╛╨║╤Г╨╝╨╡╨╜╤В╨░╨╝; ╨╜╨╡ ╨┐╨╛╨┤╨║╨╗╤О╤З╨░╤В╤М crate ╨║ ╨╛╤Б╨╜╨╛╨▓╨╜╨╛╨╣ workspace ╤Б╨░╨╝╨╛╤Б╤В╨╛╤П╤В╨╡╨╗╤М╨╜╨╛.

## ╨Ш╤Б╤В╨╛╤З╨╜╨╕╨║╨╕ ╨╕╤Б╤В╨╕╨╜╤Л

1. `development/router-platform-specification.md`, ╨┐╤А╨╡╨╢╨┤╨╡ ╨▓╤Б╨╡╨│╨╛ ┬з8.1 ╨╕ ╤Б╨▓╤П╨╖╨░╨╜╨╜╤Л╨╡ ╤В╤А╨╡╨▒╨╛╨▓╨░╨╜╨╕╤П ┬з11; lifecycle ╤Г╤З╨╕╤В╤Л╨▓╨░╤В╤М ╨╕╨╖ ┬з8.2/┬з8.3, ╨╜╨╛ live reload/process launch ╨╜╨╡ ╤А╨╡╨░╨╗╨╕╨╖╨╛╨▓╤Л╨▓╨░╤В╤М ╨▓ ╤Н╤В╨╛╨╝ ╨╖╨░╨┤╨░╨╜╨╕╨╕.
2. ╨Ф╨╗╤П ╨┤╨╡╤В╨░╨╗╨╡╨╣, ╨╜╨╡ ╨┐╤А╨╛╤В╨╕╨▓╨╛╤А╨╡╤З╨░╤Й╨╕╤Е ╤Б╨┐╨╡╤Ж╨╕╤Д╨╕╨║╨░╤Ж╨╕╨╕, ╨╝╨╛╨╢╨╜╨╛ ╨╕╨╖╤Г╤З╨╕╤В╤М `development/router-configuration.md`; ╤Н╤В╨╛ supporting rationale, ╨╜╨╡ ╤Б╨░╨╝╨╛╤Б╤В╨╛╤П╤В╨╡╨╗╤М╨╜╤Л╨╣ ╨╜╨╛╤А╨╝╨░╤В╨╕╨▓╨╜╤Л╨╣ ╨║╨╛╨╜╤В╤А╨░╨║╤В.
3. ╨Я╤А╨╕ ╨║╨╛╨╜╤Д╨╗╨╕╨║╤В╨╡ ╨┤╨╡╨╣╤Б╤В╨▓╤Г╨╡╤В ╤Б╨┐╨╡╤Ж╨╕╤Д╨╕╨║╨░╤Ж╨╕╤П; ╨╜╨╡╨╗╤М╨╖╤П ╨┐╨╡╤А╨╡╨╜╨╛╤Б╨╕╤В╤М ╨╕╤Б╤В╨╛╤А╨╕╤З╨╡╤Б╨║╨╕╨╡ open questions ╨║╨░╨║ ╨╜╨╛╨▓╤Л╨╡ ╤В╤А╨╡╨▒╨╛╨▓╨░╨╜╨╕╤П.
4. ╨Ъ╨╛╨╛╤А╨┤╨╕╨╜╨░╤Ж╨╕╤П/╨╛╨▒╤Й╨╕╨╡ ╨╖╨░╨┐╤А╨╡╤В╤Л тАФ `development/IMPLEMENTATION-PLAN.md`.

## ╨Э╨╡╨┐╤А╨╕╨║╨╛╤Б╨╜╨╛╨▓╨╡╨╜╨╜╤Л╨╡ ╨│╤А╨░╨╜╨╕╤Ж╤Л

- ╨Ф╨╛ ╨╜╨░╤З╨░╨╗╨░ ╨▓╤Л╨┐╨╛╨╗╨╜╨╕╤В╤М `git status`; ╤А╨░╨▒╨╛╤В╨░╤В╤М ╤В╨╛╨╗╤М╨║╨╛ ╨▓ ╤Б╨╛╨▒╤Б╤В╨▓╨╡╨╜╨╜╨╛╨╝ worktree/╨▓╨╡╤В╨║╨╡, ╨╜╨╡ ╨▓ ╨╛╨▒╤Й╨╡╨╣ ╤А╨░╨▒╨╛╤З╨╡╨╣ ╨║╨╛╨┐╨╕╨╕.
- ╨а╨░╨╖╨╝╨╡╤Й╨░╤В╤М ╤А╨╡╨░╨╗╨╕╨╖╨░╤Ж╨╕╤О ╨╕ fixtures ╨▓╤А╨╡╨╝╨╡╨╜╨╜╨╛ ╨▓ `parallel-work/startup-config/`. ╨Э╨╡ ╨┐╨╡╤А╨╡╨╝╨╡╤Й╨░╤В╤М ╤Б╨░╨╝╨╛╤Б╤В╨╛╤П╤В╨╡╨╗╤М╨╜╨╛ ╨▓ `crates/` ╨╕ ╨╜╨╡ ╨┐╨╛╨┤╨║╨╗╤О╤З╨░╤В╤М ╨║ ╨║╨╛╤А╨╜╨╡╨▓╨╛╨╝╤Г workspace.
- **╨Э╨╡╨╗╤М╨╖╤П ╨╕╨╖╨╝╨╡╨╜╤П╤В╤М:** ╨║╨╛╤А╨╜╨╡╨▓╤Л╨╡ `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`; ╨╗╤О╨▒╤Л╨╡ `crates/**` (╨╛╤Б╨╛╨▒╨╡╨╜╨╜╨╛ `crates/router-core/**`); `development/IMPLEMENTATION-PLAN.md`; `development/IMPLEMENTATION-PLAN-JSON-SCHEMA.md`; `development/protocol/**`; ╤Д╨░╨╣╨╗╤Л/╨▓╨╡╤В╨║╤Г Side A; `opencode.jsonc`; `Settings/vm/**` ╨╕ VM configuration.
- ╨Э╨╡ ╨▓╤Л╨┐╨╛╨╗╨╜╤П╤В╤М `cfg switch`, ╨╜╨╡ ╨╝╨╡╨╜╤П╤В╤М ╨╕ ╨╜╨╡ ╨╕╤Б╨┐╨╛╨╗╤М╨╖╨╛╨▓╨░╤В╤М ╨╛╨▒╤Й╨╕╨╣ VM validation checkout. VM testing ╨▓╤Л╨┐╨╛╨╗╨╜╤П╨╡╤В ╤В╨╛╨╗╤М╨║╨╛ ╨╛╤Б╨╜╨╛╨▓╨╜╨░╤П ╤Б╨╡╤Б╤Б╨╕╤П ╨┐╨╛╤Б╨╗╨╡ ╨╕╨╜╤В╨╡╨│╤А╨░╤Ж╨╕╨╕.
- ╨Э╨╡ ╨╝╨╡╨╜╤П╤В╤М ╨╜╨╛╤А╨╝╨░╤В╨╕╨▓╨╜╤Л╨╡ ╨┤╨╛╨║╤Г╨╝╨╡╨╜╤В╤Л/semantics, ╨╜╨╡ ╨╝╨╡╨╜╤П╤В╤М/amend ╤З╤Г╨╢╨╕╨╡ ╨║╨╛╨╝╨╝╨╕╤В╤Л ╨╕ ╨╜╨╡ ╨┤╨╡╨╗╨░╤В╤М push/merge ╨▓ `main`.
- ╨Э╨╡ ╤А╨╡╨░╨╗╨╕╨╖╨╛╨▓╤Л╨▓╨░╤В╤М live config generation publishing, side effects ╨╖╨░╨┐╤Г╤Б╨║╨░ ╨┐╤А╨╛╤Ж╨╡╤Б╤Б╨╛╨▓/╨┐╨╛╨┤╨║╨╗╤О╤З╨╡╨╜╨╕╤П ╨╝╨╛╨┤╤Г╨╗╨╡╨╣, secret retrieval ╨╕╨╗╨╕ Router runtime. Scope тАФ ╤З╨╕╤Б╤В╤Л╨╣ deterministic startup parse/merge/validation ╤Б references, ╨╜╨╡ ╨╕╤Б╨┐╨╛╨╗╨╜╨╡╨╜╨╕╨╡ ╤Н╤В╨╕╤Е ╨╛╨┐╨╡╤А╨░╤Ж╨╕╨╣.
- ╨Э╨╡ ╤Б╨╛╤Е╤А╨░╨╜╤П╤В╤М credential values, tokens ╨╕╨╗╨╕ secrets ╨▓ ╨║╨╛╨╜╤Д╨╕╨│╤Г╤А╨░╤Ж╨╕╤П╤Е/╨╛╤И╨╕╨▒╨║╨░╤Е/logs. ╨Ф╨╛╨┐╤Г╤Б╤В╨╕╨╝╤Л ╤В╨╛╨╗╤М╨║╨╛ references ╨╜╨░ secret source.

## ╨Ш╨╖╨╛╨╗╤П╤Ж╨╕╤П Cargo

- ╨б╨╛╨╖╨┤╨░╤В╤М ╤Б╨░╨╝╨╛╤Б╤В╨╛╤П╤В╨╡╨╗╤М╨╜╤Л╨╣ crate/workspace ╨┐╨╛╨┤ `parallel-work/startup-config/` ╤Б ╤Б╨╛╨▒╤Б╤В╨▓╨╡╨╜╨╜╤Л╨╝ `Cargo.toml` ╨╕ `Cargo.lock`; ╨╜╨╡ ╤А╨╡╨┤╨░╨║╤В╨╕╤А╨╛╨▓╨░╤В╤М ╨║╨╛╤А╨╜╨╡╨▓╨╛╨╣ workspace/manifests.
- ╨Т╨╡╤А╤Б╨╕╨╛╨╜╨╕╤А╨╛╨▓╨░╤В╤М ╨╖╨░╨▓╨╕╤Б╨╕╨╝╨╛╤Б╤В╨╕ ╨▓ ╨╗╨╛╨║╨░╨╗╤М╨╜╨╛╨╝ lockfile, ╨╜╨╡ ╨╛╨▒╨╜╨╛╨▓╨╗╤П╤В╤М ╨▓╨╡╤Б╤М ecosystem ╨▒╨╡╨╖ ╨╜╨╡╨╛╨▒╤Е╨╛╨┤╨╕╨╝╨╛╤Б╤В╨╕.
- ╨з╨╕╤Б╤В╨░╤П ╨▒╨╕╨▒╨╗╨╕╨╛╤В╨╡╤З╨╜╨░╤П ╨╗╨╛╨│╨╕╨║╨░: input sources/env/CLI ╨┐╨╡╤А╨╡╨┤╨░╤О╤В╤Б╤П ╤П╨▓╨╜╨╛ ╨▓ API; ╨╜╨╡ ╤З╨╕╤В╨░╤В╤М process environment ╨╕╨╗╨╕ filesystem ╨╜╨╡╤П╨▓╨╜╨╛ ╨▓ unit-testable core. I/O adapters ╨╝╨╛╨│╤Г╤В ╨▒╤Л╤В╤М ╤В╨╛╨╜╨║╨╕╨╝╨╕ ╨╕ ╨╛╤В╨┤╨╡╨╗╤М╨╜╤Л╨╝╨╕.
- ╨Э╨╡ ╤Б╨╛╨╖╨┤╨░╨▓╨░╤В╤М ╨│╨╗╨╛╨▒╨░╨╗╤М╨╜╤Л╨╡ singletons ╨╕ ╨╜╨╡ ╨╖╨░╨▓╨╕╤Б╨╡╤В╤М ╨╛╤В ╨▒╤Г╨┤╤Г╤Й╨╡╨│╨╛ Router SDK.

## ╨Ю╨▒╤К╤С╨╝ ╤А╨╡╨░╨╗╨╕╨╖╨░╤Ж╨╕╨╕

### B1 тАФ Typed configuration model

- [x] ╨б╨▓╨╡╤А╨╕╨╗ exact fields/defaults/limits ╨╕ classes ╤Б `router-platform-specification.md` ┬з┬з8.1, 8.2/8.3 ╨╕ 11. ╨Т╨╖╤П╨╗ ╤В╨╛╨╗╤М╨║╨╛ ╨┐╨╛╨┤╤В╨▓╨╡╤А╨╢╨┤╤С╨╜╨╜╤Л╨╡ ╤Б╨╡╨╝╨░╨╜╤В╨╕╤З╨╡╤Б╨║╨╕╨╡ ╨┐╨╛╨╗╤П/╤З╨╕╤Б╨╗╨╛╨▓╤Л╨╡ defaults; ╨╜╨╡╨┐╨╛╨┤╤В╨▓╨╡╤А╨╢╨┤╤С╨╜╨╜╤Л╨╡ ╨┤╨╡╤В╨░╨╗╨╕ ╤Б╤Е╨╡╨╝╤Л ╨┐╨╡╤А╨╡╤З╨╕╤Б╨╗╨╕╨╗ ╨▓ `development/STARTUP-CONFIG-SCHEMA-QUESTIONS.md`. Supporting document ╨╕╤Б╨┐╨╛╨╗╤М╨╖╨╛╨▓╨░╨╜ ╤В╨╛╨╗╤М╨║╨╛ ╨║╨░╨║ rationale.
- [x] ╨Ю╨┐╤А╨╡╨┤╨╡╨╗╨╕╨╗ typed structures ╨┤╨╗╤П module definitions, explicit routes, model settings, ╨▓╤Б╨╡╤Е ╤З╨╕╤Б╨╗╨╛╨▓╤Л╤Е startup defaults ┬з11 ╨╕ credential references; ╨╗╨╕╤И╨╜╨╕╨╡/duplicate ╨┐╨╛╨╗╤П JSON ╨╛╤В╨▓╨╡╤А╨│╨░╤О╤В╤Б╤П. ╨Ю╤Б╤В╨░╨╗╤М╨╜╤Л╨╡ ╨╜╨╡╨╛╨┐╨╕╤Б╨░╨╜╨╜╤Л╨╡ schema details ╨╛╤Б╤В╨░╨▓╨╗╨╡╨╜╤Л ╨╛╨│╤А╨░╨╜╨╕╤З╨╡╨╜╨╜╤Л╨╝╨╕ ╨╕ ╨┐╨╡╤А╨╡╤З╨╕╤Б╨╗╨╡╨╜╤Л ╨┤╨╗╤П MAIN ╨▒╨╡╨╖ ╨▓╤Л╨┤╨░╤З╨╕ ╨╖╨░ ╨╜╨╛╤А╨╝╨░╤В╨╕╨▓╨╜╤Л╨╣ ╨║╨╛╨╜╤В╤А╨░╨║╤В.
- [x] ╨Я╤А╨╡╨┤╤Б╤В╨░╨▓╨╕╨╗ `SourceProvenance` ╤Б `SourceKind`, `name`, `owner_file` ╨╕ `base_directory`; provenance ╤Е╤А╨░╨╜╨╕╤В╤Б╤П ╨╜╨░ ╤Н╤Д╤Д╨╡╨║╤В╨╕╨▓╨╜╤Л╤Е module/route/model ╨╕ limits, ╨░ ╨╛╤И╨╕╨▒╨║╨╕ ╤Б╨╛╨┤╨╡╤А╨╢╨░╤В source + field path + category. ╨Ч╨╜╨░╤З╨╡╨╜╨╕╤П credential ╨╜╨╡ ╨▓╨║╨╗╤О╤З╨░╤О╤В╤Б╤П ╨▓ ╨┤╨╕╨░╨│╨╜╨╛╤Б╤В╨╕╤З╨╡╤Б╨║╨╕╨╡ ╤Б╨╛╨╛╨▒╤Й╨╡╨╜╨╕╤П.
- [x] ╨а╨░╨╖╨┤╨╡╨╗╨╕╨╗ ╨┤╨╡╤Б╨╡╤А╨╕╨░╨╗╨╕╨╖╤Г╨╡╨╝╤Л╨╣ `RawConfig`/`RawSource` ╨╛╤В `EffectiveConfig` ╨╕ ╨╛╨▒╤С╤А╨╜╤Г╤В╨╛╨│╨╛ `ValidatedSnapshot`; ╨┐╨╛╨╗╤П snapshot ╨┐╤А╨╕╨▓╨░╤В╨╜╤Л, ╨┤╨╛╤Б╤В╤Г╨┐ ╤В╨╛╨╗╤М╨║╨╛ ╤З╨╡╤А╨╡╨╖ read-only accessor-╤Л. `resolve_startup` ╨▓╨╛╨╖╨▓╤А╨░╤Й╨░╨╡╤В snapshot ╤В╨╛╨╗╤М╨║╨╛ ╨┐╨╛╤Б╨╗╨╡ ╨▓╨░╨╗╨╕╨┤╨░╤Ж╨╕╨╕.

### B2 тАФ Deterministic source resolution ╨╕ merge

- [x] ╨а╨╡╨░╨╗╨╕╨╖╨╛╨▓╨░╨╗ precedence ╨▓ `resolve_startup`: built-in finite defaults тЖТ ╨┐╨╡╤А╨╡╨┤╨░╨╜╨╜╤Л╨╣ `Vec<RawSource>` ╨▓ ╨╕╤Б╤Е╨╛╨┤╨╜╨╛╨╝ ╨┐╨╛╤А╤П╨┤╨║╨╡ тЖТ ╤В╨╕╨┐╨╕╨╖╨╕╤А╨╛╨▓╨░╨╜╨╜╤Л╨╡ CLI changes/whole model/limits тЖТ ╤Б╨┐╨╕╤Б╨╛╨║ ╤П╨▓╨╜╤Л╤Е `EnvironmentMapping`. ╨в╨╡╤Б╤В╨╛╨╝ ╨┐╤А╨╛╨▓╨╡╤А╨╡╨╜ ╤Д╨░╨╣╨╗-╤Д╨░╨╣╨╗-CLI-env ╨┐╤А╨╕╨╛╤А╨╕╤В╨╡╤В.
- [x] ╨Я╨╛╤А╤П╨┤╨╛╨║ ╤Д╨░╨╣╨╗╨╛╨▓ ╨╖╨░╨┤╨░╤С╤В╤Б╤П ╤В╨╛╨╗╤М╨║╨╛ caller-╨╛╨╝; crate ╨╜╨╡ ╤Б╨║╨░╨╜╨╕╤А╤Г╨╡╤В ╤Д╨░╨╣╨╗╨╛╨▓╤Г╤О ╤Б╨╕╤Б╤В╨╡╨╝╤Г ╨╕ ╨╜╨╡ ╤Б╨╛╤А╤В╨╕╤А╤Г╨╡╤В sources. ╨Я╨╛╨▓╤В╨╛╤А╨╜╤Л╨╣ ╨┐╤А╨╛╨│╨╛╨╜ ╨╕╨┤╨╡╨╜╤В╨╕╤З╨╜╤Л╤Е inputs ╤Б╤А╨░╨▓╨╜╨╕╨▓╨░╨╡╤В╤Б╤П ╨┐╨╛ snapshot/error.
- [x] ╨а╨╡╨░╨╗╨╕╨╖╨╛╨▓╨░╨╗ caller-supplied whitelist `EnvironmentMapping` ╤Б ╨╛╤В╨┤╨╡╨╗╤М╨╜╤Л╨╝╨╕ `EnvironmentTarget::ModelId`/`ModelCredentialReference`; API ╨╜╨╡ ╤З╨╕╤В╨░╨╡╤В process environment, ╨╜╨╡╨┐╨╡╤А╨╡╨┤╨░╨╜╨╜╤Л╨╡ ╨╖╨╜╨░╤З╨╡╨╜╨╕╤П ╨╕╨│╨╜╨╛╤А╨╕╤А╤Г╤О╤В╤Б╤П.
- [x] ╨Ф╨╛╨▒╨░╨▓╨╕╨╗ `ModuleChange::{Add, Replace}` ╨╕ `RouteChange::{Add, Replace}`: Add ╨╜╨░ duplicate ID ╨▓╨╛╨╖╨▓╤А╨░╤Й╨░╨╡╤В `DuplicateId`; Replace ╤В╤А╨╡╨▒╤Г╨╡╤В ╤Б╤Г╤Й╨╡╤Б╤В╨▓╤Г╤О╤Й╨╡╨╡ ID ╨╕ ╨╖╨░╨╝╨╡╨╜╤П╨╡╤В ╨▓╤Б╤С ╨╛╨┐╤А╨╡╨┤╨╡╨╗╨╡╨╜╨╕╨╡.
- [x] Nested values ╨╜╨╡ merge-╤П╤В╤Б╤П: ╨┐╤А╨╛╨▓╨╡╤А╨║╨╛╨╣ ╤Г╤Б╤В╨░╨╜╨╛╨▓╨╗╨╡╨╜╨╛, ╤З╤В╨╛ Replace ╨╜╨╡ ╨╜╨░╤Б╨╗╨╡╨┤╤Г╨╡╤В capabilities ╨╕ ╨┤╤А╤Г╨│╨╕╨╡ nested fields ╨┐╤А╨╡╨╢╨╜╨╡╨│╨╛ module. ╨Ф╨╗╤П ╨╝╨╛╨┤╨╡╨╗╨╕ ╨╕ limits ╨┐╤А╨╕╨╝╨╡╨╜╤П╨╡╤В╤Б╤П whole-value replacement; ╨▒╨╡╨╖ ╤П╨▓╨╜╤Л╤Е field patch-╨╛╨▓.
- [x] CLI API тАФ typed `CliOverrides` ╨╕ change enum-╤Л, ╨▓╤Б╨╡ ╨╛╤И╨╕╨▒╨║╨╕ ╨╜╨╡╤Б╤Г╤В ╨┐╨╡╤А╨╡╨┤╨░╨╜╨╜╤Л╨╣ CLI provenance. ╨Х╤Б╤В╤М ╤В╨╛╨╗╤М╨║╨╛ program + argv; shell parsing/process launch ╨╛╤В╤Б╤Г╤В╤Б╤В╨▓╤Г╨╡╤В.
- [x] ╨Ф╨╡╤В╨╡╤А╨╝╨╕╨╜╨╕╨╖╨╝ ╨┐╤А╨╛╨▓╨╡╤А╨╡╨╜ ╨┐╨╛╨▓╤В╨╛╤А╨╜╤Л╨╝ ╤А╨░╨╖╤А╨╡╤И╨╡╨╜╨╕╨╡╨╝ ╨╕╨┤╨╡╨╜╤В╨╕╤З╨╜╤Л╤Е inputs ╨╕ ╤Б╤А╨░╨▓╨╜╨╡╨╜╨╕╨╡╨╝ ╤Б╤В╤А╤Г╨║╤В╤Г╤А╨╕╤А╨╛╨▓╨░╨╜╨╜╨╛╨╣ ╨╛╤И╨╕╨▒╨║╨╕ (category, owner source path, field path). Snapshot maps тАФ `BTreeMap`, ╨╜╨╡ ╨╖╨░╨▓╨╕╤Б╤П╤В ╨╛╤В ╨┐╨╛╤А╤П╨┤╨║╨░ JSON object keys.

### B3 тАФ Validation ╨┤╨╛ side effects

- [x] `parse_json` ╨▓╨░╨╗╨╕╨┤╨╕╤А╤Г╨╡╤В JSON typed model ╤Б `deny_unknown_fields`; duplicate JSON keys/IDs, invalid types, required route/module/model fields ╨╕ zero limits ╨┤╨░╤О╤В ╨║╨░╤В╨╡╨│╨╛╤А╨╕╨╖╨╕╤А╨╛╨▓╨░╨╜╨╜╤Л╨╡ ╨╛╤И╨╕╨▒╨║╨╕. ╨Я╤А╨╛╨▓╨╡╤А╨╡╨╜╤Л unknown/duplicate fields ╨╕ ╤В╨╕╨┐╤Л/limit fixture cases.
- [x] `validate_effective` ╨┐╤А╨╛╨▓╨╡╤А╤П╨╡╤В route source/target module references ╨╕ target capability allowlist; operation IDs ╤Б╨╛╤Е╤А╨░╨╜╨╡╨╜╤Л explicit, ╨╜╨╛ ╨┐╤А╨╛╨▓╨╡╤А╨║╨░ ╤Б╤Г╤Й╨╡╤Б╤В╨▓╨╛╨▓╨░╨╜╨╕╤П operations ╨┐╨╛ descriptor ╨╜╨╡ ╨╖╨░╤П╨▓╨╗╨╡╨╜╨░, ╤В╨░╨║ ╨║╨░╨║ startup schema ╤Н╤В╨╛╨│╨╛ ╨╜╨╡ ╨╛╨┐╤А╨╡╨┤╨╡╨╗╤П╨╡╤В. ╨Э╨╡╤В routing fallback/model fallback.
- [x] Route IDs ╨╛╨▒╤П╨╖╨░╤В╨╡╨╗╤М╨╜╤Л, ╤Г╨╜╨╕╨║╨░╨╗╤М╨╜╤Л ╨╕ duplicate ╨╖╨░╨╝╨╡╨╜╤П╨╡╤В╤Б╤П ╤В╨╛╨╗╤М╨║╨╛ `Replace`; ╨┐╨╛╨╗╨╜╨░╤П route identity/╤Б╤Б╤Л╨╗╨║╨╕ ╨┐╤А╨╛╨▓╨╡╤А╤П╤О╤В╤Б╤П ╨┤╨╛ snapshot.
- [x] ╨а╨╡╨░╨╗╨╕╨╖╨╛╨▓╨░╨╗ lexical relative-path resolution ╤З╨╡╤А╨╡╨╖ owner file parent ╨╕╨╗╨╕ explicit base. ╨Ф╨╗╤П CLI ╨▒╨╡╨╖ base ╤В╨╡╤Б╤В╨╛╨╝ ╨┐╨╛╨┤╤В╨▓╨╡╤А╨╢╨┤╨╡╨╜╨░ `AmbiguousPath`; CLI ╤Б ╨┐╨╡╤А╨╡╨┤╨░╨╜╨╜╤Л╨╝ base ╤А╨░╨╖╤А╨╡╤И╨░╨╡╤В╤Б╤П. ╨Э╨╡ ╨╕╤Б╨┐╨╛╨╗╤М╨╖╤Г╨╡╤В╤Б╤П cwd/file I/O.
- [x] Local connection ╨╕╨╝╨╡╨╡╤В ╨╛╤В╨┤╨╡╨╗╤М╨╜╤Л╨╡ `program` ╨╕ `Vec<String> argv`; ╤В╨╡╤Б╤В ╨┐╨╛╨┤╤В╨▓╨╡╤А╨╢╨┤╨░╨╡╤В, ╤З╤В╨╛ shell punctuation/╨┐╤А╨╛╨▒╨╡╨╗╤Л ╨▓ argv ╨╛╤Б╤В╨░╤О╤В╤Б╤П ╨╛╨▒╤Л╤З╨╜╤Л╨╝╨╕ ╨┤╨░╨╜╨╜╤Л╨╝╨╕.
- [x] Remote endpoint ╨╖╨░╨┤╨░╤С╤В╤Б╤П ╤П╨▓╨╜╨╛ ╨╕ ╨┐╤А╨╛╨▓╨╡╤А╤П╨╡╤В╤Б╤П ╨╜╨░ secure scheme + ╨▒╨░╨╖╨╛╨▓╤Л╨╡ ╨╛╤З╨╡╨▓╨╕╨┤╨╜╤Л╨╡ malformed ╤Д╨╛╤А╨╝╤Л; secret input ╨┐╤А╨╡╨┤╤Б╤В╨░╨▓╨╗╨╡╨╜ ╤В╨╛╨╗╤М╨║╨╛ `credential_ref`. Synthetic secret redaction ╨┐╤А╨╛╨▓╨╡╤А╨╡╨╜ ╨╜╨░ validation error. ╨д╨╛╤А╨╝╨░╤В endpoint ╤Г╤В╨╛╤З╨╜╨╕╤В╤М ╤Б MAIN.
- [x] `ValidatedSnapshot` ╤Б╨╛╨╖╨┤╨░╤С╤В╤Б╤П ╤В╨╛╨╗╤М╨║╨╛ ╨┐╨╛╤Б╨╗╨╡ ╨▓╤Б╨╡╤Е ╨▓╨░╨╗╨╕╨┤╨░╤Ж╨╕╨╣, side effects/I/O ╨╜╨╡ ╨▓╤Л╨╖╤Л╨▓╨░╤О╤В╤Б╤П; `ConfigError` ╤Б╨╛╨┤╨╡╤А╨╢╨╕╤В source/path/category ╨╕ ╨▒╨╡╨╖╨╛╨┐╨░╤Б╨╜╨╛╨╡ ╤Б╨╛╨╛╨▒╤Й╨╡╨╜╨╕╨╡.

### B4 тАФ Fixtures ╨╕ acceptance tests

- [x] ╨Ф╨╛╨▒╨░╨▓╨╕╨╗ machine-readable accepted/rejected JSON fixtures ╨▓ `parallel-work/startup-config/fixtures/{accepted,rejected}/` ╨╕ integration harness `tests/startup.rs`; JSON ╨┐╤А╤П╨╝╨╛ ╨┤╨╛╨║╤Г╨╝╨╡╨╜╤В╨╕╤А╨╛╨▓╨░╨╜ ╨║╨░╨║ ╨╗╨╛╨║╨░╨╗╤М╨╜╨░╤П ╤В╨╡╤Б╤В╨╛╨▓╨░╤П/parser encoding, ╨╜╨╡ ╨║╨░╨║ ╨╜╨╛╤А╨╝╨░╤В╨╕╨▓╨╜╤Л╨╣ ╤Д╨╛╤А╨╝╨░╤В Router.
- [x] 14 acceptance-╤В╨╡╤Б╤В╨╛╨▓ ╨┐╨╛╨║╤А╤Л╨▓╨░╤О╤В ┬з11 defaults, ╨┤╨▓╨░ ╤Д╨░╨╣╨╗╨░ ╨▓ caller order, CLI ╨╕ explicit env precedence, ╨╛╤В╤Б╤Г╤В╤Б╤В╨▓╨╕╨╡ ╨░╨▓╤В╨╛╨╝╨░╤В╨╕╤З╨╡╤Б╨║╨╛╨│╨╛ env import, duplicate module/route IDs, explicit whole-definition replace ╨▒╨╡╨╖ deep merge, unknown/duplicate fields, required route fields, broken references/capability checks, zero limits, relative paths ╨╛╤В owning file/explicit CLI base ╨╕ ambiguity ╨▒╨╡╨╖ base, structured `program`/`argv`, secure remote endpoint/credential reference ╨╕ ╨╛╤В╤Б╤Г╤В╤Б╤В╨▓╨╕╨╡ ╤Б╨╡╨║╤А╨╡╤В╨╜╨╛╨│╨╛ ╨╖╨╜╨░╤З╨╡╨╜╨╕╤П ╨▓ ╨┤╨╕╨░╨│╨╜╨╛╤Б╤В╨╕╨║╨╡. Fixtures ╤Б╨╛╨┤╨╡╤А╨╢╨░╤В ╨▓╨░╨╗╨╕╨┤╨╜╤Л╨╣ remote module ╨╕ rejected unknown-field/insecure-endpoint cases.
- [x] ╨Я╨╛╨▓╤В╨╛╤А╨╜╨╛╨╡ ╤А╨░╨╖╤А╨╡╤И╨╡╨╜╨╕╨╡ ╨╛╨┤╨╕╨╜╨░╨║╨╛╨▓╨╛╨│╨╛ ╨╜╨░╨▒╨╛╤А╨░ inputs ╤Б╤А╨░╨▓╨╜╨╕╨▓╨░╨╡╤В ╨┐╨╛╨╗╨╜╤Л╨╣ structured error ╨╕ ╨┐╤А╨╛╨▓╨╡╤А╤П╨╡╤В ╨╡╨│╨╛ owner file ╨╕ field path; snapshot maps ╨╕╤Б╨┐╨╛╨╗╤М╨╖╤Г╤О╤В ╨┤╨╡╤В╨╡╤А╨╝╨╕╨╜╨╕╤А╨╛╨▓╨░╨╜╨╜╨╛╨╡ ╤Г╨┐╨╛╤А╤П╨┤╨╛╤З╨╕╨▓╨░╨╜╨╕╨╡.
- [x] ╨Э╨╡ ╨╖╨░╨║╤А╨╡╨┐╨╗╤П╨╗ ╨╜╨╡╨┐╨╛╨┤╤В╨▓╨╡╤А╨╢╨┤╤С╨╜╨╜╤Г╤О ╨┐╨╛╨╗╨╜╤Г╤О ╤Б╤Е╨╡╨╝╤Г: README ╨╕ `development/STARTUP-CONFIG-SCHEMA-QUESTIONS.md` ╨┐╨╡╤А╨╡╤З╨╕╤Б╨╗╤П╤О╤В ╨║╨╛╨╜╨║╤А╨╡╤В╨╜╤Л╨╡ ╨┐╨╛╨╗╤П/╨│╤А╨░╨╝╨╝╨░╤В╨╕╨║╨╕, ╨║╨╛╤В╨╛╤А╤Л╨╡ ╨┤╨╛╨╗╨╢╨╡╨╜ ╤Б╨╛╨│╨╗╨░╤Б╨╛╨▓╨░╤В╤М MAIN; Rust API ╨╛╨│╤А╨░╨╜╨╕╤З╨╡╨╜ ╨╛╨┐╤Г╨▒╨╗╨╕╨║╨╛╨▓╨░╨╜╨╜╤Л╨╝╨╕ ╤Б╨╡╨╝╨░╨╜╤В╨╕╤З╨╡╤Б╨║╨╕╨╝╨╕ ╤В╤А╨╡╨▒╨╛╨▓╨░╨╜╨╕╤П╨╝╨╕.

## ╨Я╤А╨╛╨▓╨╡╤А╨║╨╕, ╨║╨╛╨╝╨╝╨╕╤В, ╨┐╨╡╤А╨╡╨┤╨░╤З╨░

- [x] `cargo fmt --manifest-path parallel-work/startup-config/Cargo.toml --all -- --check` тАФ ╤Г╤Б╨┐╨╡╤И╨╜╨╛ ╨┐╨╛╤Б╨╗╨╡ ╤Д╨╛╤А╨╝╨░╤В╨╕╤А╨╛╨▓╨░╨╜╨╕╤П.
- [x] `cargo test --manifest-path parallel-work/startup-config/Cargo.toml --locked` тАФ ╤Г╤Б╨┐╨╡╤И╨╜╨╛: 14 integration tests passed; unit/doc tests ╤В╨░╨║╨╢╨╡ ╨▒╨╡╨╖ ╨╛╤И╨╕╨▒╨╛╨║.
- [x] `cargo clippy --manifest-path parallel-work/startup-config/Cargo.toml --all-targets --locked -- -D warnings` тАФ ╤Г╤Б╨┐╨╡╤И╨╜╨╛.
- [x] `git diff --check` ╨┐╤А╨╛╤И╤С╨╗. ╨Я╤А╨╛╨▓╨╡╤А╨╡╨╜╤Л ╨╜╨╛╨▓╤Л╨╡ ╤Д╨░╨╣╨╗╤Л: crate ╨╕ fixtures ╨╜╨░╤Е╨╛╨┤╤П╤В╤Б╤П ╤В╨╛╨╗╤М╨║╨╛ ╨▓ `parallel-work/startup-config/`; ╨┤╨╛╨┐╨╛╨╗╨╜╨╕╤В╨╡╨╗╤М╨╜╤Л╨╡ ╨╕╨╖╨╝╨╡╨╜╨╡╨╜╨╕╤П ╨╛╨│╤А╨░╨╜╨╕╤З╨╡╨╜╤Л ╤Н╤В╨╕╨╝ ╨┐╨╗╨░╨╜╨╛╨╝ ╨╕ `development/STARTUP-CONFIG-SCHEMA-QUESTIONS.md`. ╨Ш╨╖╨╝╨╡╨╜╤С╨╜╨╜╤Л╨╡ ╨╜╨╛╤А╨╝╨░╤В╨╕╨▓╨╜╤Л╨╡/supporting ╨┤╨╛╨║╤Г╨╝╨╡╨╜╤В╤Л ╨▓╨╛╨╖╨▓╤А╨░╤Й╨╡╨╜╤Л ╨▒╨╡╨╖ ╨╕╨╖╨╝╨╡╨╜╨╡╨╜╨╕╨╣; crate-local `.gitignore` ╨╕╤Б╨║╨╗╤О╤З╨░╨╡╤В `target/`. ╨б╨╡╨║╤А╨╡╤В╤Л ╨╜╨╡ ╤Б╨╛╤Е╤А╨░╨╜╨╡╨╜╤Л (synthetic secret ╨╡╤Б╤В╤М ╤В╨╛╨╗╤М╨║╨╛ ╨▓ ╤В╨╡╤Б╤В╨╛╨▓╨╛╨╝ input ╨┤╨╗╤П ╨┐╤А╨╛╨▓╨╡╤А╨║╨╕ redaction).
- [x] ╨б╨╛╨╖╨┤╨░╨╜ ╨╛╤В╨┤╨╡╨╗╤М╨╜╤Л╨╣ ╨║╨╛╨╝╨╝╨╕╤В ╨▓ ╤Б╨╛╨▒╤Б╤В╨▓╨╡╨╜╨╜╨╛╨╣ ╨▓╨╡╤В╨║╨╡ `side-b/startup-config`: `15bdebc` (`Implement isolated startup config crate`). ╨Э╨╡ ╤Б╨╗╨╕╨▓╨░╨╗╤Б╤П ╨▓ main ╨╕ ╨╜╨╡ ╨┐╤Г╤И╨╕╨╗╤Б╤П.
- [x] ╨Я╨╛╨┤╨│╨╛╤В╨╛╨▓╨╗╨╡╨╜╨░ ╨┐╨╡╤А╨╡╨┤╨░╤З╨░ ╨╛╤Б╨╜╨╛╨▓╨╜╨╛╨╣ ╤Б╨╡╤Б╤Б╨╕╨╕: ╨░╤А╤Е╨╕╤В╨╡╨║╤В╤Г╤А╨░ тАФ ╤З╨╕╤Б╤В╤Л╨╣ `parse_json` тЖТ raw sources тЖТ `resolve_startup` тЖТ immutable `ValidatedSnapshot`; ╤Д╨░╨╣╨╗╤Л crate ╨┐╨╡╤А╨╡╤З╨╕╤Б╨╗╨╡╨╜╤Л ╨▓ `parallel-work/startup-config/`, ╨┐╤А╨╡╨┤╨┐╨╛╨╗╨╛╨╢╨╡╨╜╨╕╤П ╨╕ ╨╜╨╡╨╖╨░╨║╤А╤Л╤В╤Л╨╡ schema/API ╨▓╨╛╨┐╤А╨╛╤Б╤Л тАФ ╨▓ `development/STARTUP-CONFIG-SCHEMA-QUESTIONS.md`. ╨Ш╨╖╨╛╨╗╤П╤Ж╨╕╨╛╨╜╨╜╤Л╨╡ Cargo gates ╨┐╤А╨╛╤И╨╗╨╕; workspace/VM gates ╨╜╨╡ ╨╖╨░╨┐╤Г╤Б╨║╨░╨╗╨╕╤Б╤М ╨╕ ╨╖╨┤╨╡╤Б╤М ╨╜╨╡ ╨╖╨░╤П╨▓╨╗╤П╤О╤В╤Б╤П.
- [x] ╨У╨╛╤В╨╛╨▓╨╛ ╨║ ╤А╨░╤Б╤Б╨╝╨╛╤В╤А╨╡╨╜╨╕╤О ╨┤╨╗╤П ╨╕╨╜╤В╨╡╨│╤А╨░╤Ж╨╕╨╕ ╨┐╨╛╤Б╨╗╨╡ ╤Б╨╛╨│╨╗╨░╤Б╨╛╨▓╨░╨╜╨╕╤П schema/API MAIN; ╨╜╨╕╨║╨░╨║╨╛╨│╨╛ ╤Г╤В╨▓╨╡╤А╨╢╨┤╨╡╨╜╨╕╤П ╨╛ ╨┐╤А╨╛╤Е╨╛╨╢╨┤╨╡╨╜╨╕╨╕ ╨╛╨▒╤Й╨╡╨│╨╛ workspace ╨╕╨╗╨╕ VM gates ╨╜╨╡╤В.

**╨Ъ╤А╨╕╤В╨╡╤А╨╕╨╣ ╨│╨╛╤В╨╛╨▓╨╜╨╛╤Б╤В╨╕ Side B:** ╨┤╨╡╤В╨╡╤А╨╝╨╕╨╜╨╕╤А╨╛╨▓╨░╨╜╨╜╤Л╨╣ typed startup snapshot ╨╕╨╗╨╕ ╤Б╤В╤А╤Г╨║╤В╤Г╤А╨╕╤А╨╛╨▓╨░╨╜╨╜╨░╤П ╨╛╤И╨╕╨▒╨║╨░ ╤Д╨╛╤А╨╝╨╕╤А╤Г╤О╤В╤Б╤П ╤В╨╛╨╗╤М╨║╨╛ ╨╕╨╖ ╤П╨▓╨╜╨╛ ╨┐╨╡╤А╨╡╨┤╨░╨╜╨╜╤Л╤Е ╨╕╤Б╤В╨╛╤З╨╜╨╕╨║╨╛╨▓; precedence/replace/path semantics ╨┐╨╛╨║╤А╤Л╤В╤Л fixtures; ╤Б╨╡╨║╤А╨╡╤В╤Л ╨╜╨╡ ╤Б╨╛╤Е╤А╨░╨╜╤П╤О╤В╤Б╤П; crate ╨╕╨╖╨╛╨╗╨╕╤А╨╛╨▓╨░╨╜ ╨╕ ╨▓╨╛╤Б╨┐╤А╨╛╨╕╨╖╨▓╨╛╨┤╨╕╨╝╨╛ ╤В╨╡╤Б╤В╨╕╤А╤Г╨╡╤В╤Б╤П ╨┐╨╛ ╤Б╨╛╨▒╤Б╤В╨▓╨╡╨╜╨╜╨╛╨╝╤Г lockfile. ╨Ш╨╜╤В╨╡╨│╤А╨░╤Ж╨╕╤О ╨▓ ╨╛╨▒╤Й╨╕╨╣ workspace, ╤Б╨╛╨│╨╗╨░╤Б╨╛╨▓╨░╨╜╨╕╨╡ ╨╛╨▒╤Й╨╡╨│╨╛ API ╨╕ VM conformance ╨▓╤Л╨┐╨╛╨╗╨╜╤П╨╡╤В MAIN.
