# План интеграции и сопровождения startup configuration

**Статус:** Side B реализация перенесена в основной workspace (`crates/router-config/`) и включена в `4f3dfc7`. Это актуальный implementation/handoff ledger, а не утверждение, что file format или production API полностью согласованы.

## Источники истины

1. `development/router-platform-specification.md` §§8.1–8.3, §9 и §11.
2. `development/router-configuration.md` — supporting rationale, не самостоятельный нормативный контракт.
3. `development/STARTUP-CONFIG-SCHEMA-QUESTIONS.md` — нерешённые вопросы production schema/API.
4. `development/IMPLEMENTATION-PLAN.md` — интеграционная очередь.

## Текущая реализация в main

- Production workspace path: `crates/router-config/`; crate включён в root Cargo workspace.
- `src/lib.rs` реализует чистые typed parsing/resolution APIs, precedence built-in defaults → ordered sources → CLI → explicit mapped environment, provenance, explicit Add/Replace semantics без deep merge, route/module checks, owner-relative paths, secret-safe structured errors и immutable validated snapshot.
- `tests/startup.rs` содержит acceptance и audit regressions; `fixtures/` — локальные parser examples, не нормативный Router file format.
- Перед интеграционным коммитом workspace suite прошёл, включая 18 startup integration tests; общий результат — 73 passed, 1 ignored. Точный актуальный gate record — в MAIN plan.

## Критическая оговорка

Спецификация задаёт семантику precedence, path ownership, finite limits, references и validation-before-side-effects, но не публикует завершённый config file grammar/schema. Реализация — ограниченный typed seam. Не считать текущие JSON fixtures нормативным форматом и не придумывать route fallback, process policy, TLS policy schema, model-provider capability model, secret provider или live reload.

## Следующие шаги

Детальный активный work plan — `development/IMPLEMENTATION-PLAN-CONFIGURATION-STARTUP.md`; requirements/API/gap matrix — `development/CONFIGURATION-STARTUP-REQUIREMENTS-MATRIX.md`. Он разделяет работу над уже определённой семантикой config/generation/startup admission и решения, необходимые для утверждения production file format/API. До согласования открытых пунктов из `development/STARTUP-CONFIG-SCHEMA-QUESTIONS.md` не превращать текущие JSON fixtures или ограниченный typed seam в нормативный контракт.

В частности, provenance для успешных значений, path inputs из default/env, точность parse error paths, field schema и endpoint/process/TLS/secret-provider policy сначала оценивать как API design questions, а не как доказанные нарушения спецификации. Snapshot уже экспортирует read-only getters/provenance; typed descriptor policy и per-module `ConnectAdmission` factory добавлены. Post-handshake identity/capability/route-capability проверки есть; immutable `ServingStartup` связывает caller-supplied config-generation ID с snapshot и полным набором Ready module generations. Operation/schema compatibility требует descriptor metadata; `PinnedExecution` lifetime/value seam и generic adapter-based `start_serving` orchestration и route-specific invocation pinning/schema admission добавлены; runtime dispatch gate и реальные process/transport adapters остаются незавершёнными. fmt, профильные/workspace tests, Clippy и diff gates после последних изменений прошли (config 25, core 61, один ignored corpus test). Operation input/output schema presence валидируется до bundle publication; version/media compatibility не объявляется. Новые тесты подтверждают только уже утверждённые требования. Filesystem/env/process adapters, generation publication/reload, remote trust и secret resolution подключать отдельными слоями с явными границами; текущий crate сам эти side effects не выполняет.

## Не входит в текущий crate

Filesystem discovery/чтение, import process environment, shell parsing/launch, запуск или соединение с modules, TLS handshake/token delivery, secret resolution, live reload/generation publication, runtime work и полная config schema.

## Проверки

Изолированные Side B и Side D gates были заявлены пройденными в исходных handoff. Интегрированное workspace suite прошло перед `4f3dfc7`; отдельный VM/Linux gate интегрированного результата остаётся общим checkpoint в `development/IMPLEMENTATION-PLAN.md`.
