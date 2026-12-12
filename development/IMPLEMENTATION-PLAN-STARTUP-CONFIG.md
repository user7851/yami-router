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

1. Разобрать и закрыть вопросы из `development/STARTUP-CONFIG-SCHEMA-QUESTIONS.md` с опорой на нормативную спецификацию; документировать решения там, где они меняют контракт.
2. Согласовать production types/schema и связь с core descriptor/handshake, generation ID, credential-reference validation и admission order до side effects.
3. Учесть аудит в `development/IMPLEMENTATION-PLAN-STARTUP-CONFIG-AUDIT.md`: source provenance доступен не для каждой успешной модели/каждой mapped env variable; path inputs из default/env сейчас ограничены API; parse error path coarse-grained. Это API seam gaps, а не доказанные нарушения спецификации.
4. Добавить только тесты к утверждённому контракту; подключать filesystem/env/process adapters отдельными слоями с явными границами и тестами.
5. Включить module startup/readiness, generation publish/drain и remote trust только в рамках соответствующих спецификационных правил; текущий crate не реализует эти side effects.

## Не входит в текущий crate

Filesystem discovery/чтение, import process environment, shell parsing/launch, запуск или соединение с modules, TLS handshake/token delivery, secret resolution, live reload/generation publication, runtime work и полная config schema.

## Проверки

Изолированные Side B и Side D gates были заявлены пройденными в исходных handoff. Интегрированное workspace suite прошло перед `4f3dfc7`; отдельный VM/Linux gate интегрированного результата остаётся общим checkpoint в `development/IMPLEMENTATION-PLAN.md`.
