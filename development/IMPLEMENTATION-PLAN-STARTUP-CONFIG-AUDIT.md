# Handoff: аудит startup-config provenance и безопасных ошибок (Side D)

**Статус:** Side D test-only audit завершён в отдельном worktree и результат перенесён/включён в `main` коммитом `4f3dfc7`. Это аудит ограниченного API Side B, не нормативное schema sign-off и не доказательство полной startup-config compliance.

## Проверки и результат

- Audit regressions находятся в `crates/router-config/tests/startup.rs` вместе с основными integration tests.
- Зафиксировано 18 startup integration tests; в интегрированном workspace gate перед `4f3dfc7` прошло 73 теста суммарно (1 ignored).
- Исходный Side D handoff заявляет `cargo fmt`, Clippy с `-D warnings` и `git diff --check` успешными. Основной integrated workspace suite прошёл перед коммитом.
- Производственный код Side B audit не менял; `4f3dfc7` включает исходную реализацию плюс tests и handoff files.

## Проверенные свойства

- Provenance для проверяемых source/error cases, owner-relative paths для файлов и явная CLI base.
- Secret sentinel не раскрывается через проверенные Display/Debug ошибки.
- Структурированные category/source/field-path diagnostics и детерминизм повторного resolution.
- Поведение Add/Replace и precedence протестировано базовым Side B suite.

## Ограничения, требующие решения/API design

- Публичный API не предоставляет provenance для каждого успешного значения model или каждой отдельной mapped env variable.
- Ошибки parsing имеют coarse-grained root path; вложенный точный parse path не гарантирован.
- Default/env path cases ограничены текущим API: built-in defaults сейчас не содержат path, а соответствующие источники не могут передавать полный набор path inputs.
- Аудит подтверждает наблюдаемое поведение существующих cases, но не закрывает полную нормативную schema/format compliance.
- Отсутствие API seam не следует автоматически трактовать как production defect; определить требование при согласовании config schema/API.

## Дальнейшее использование

При проектировании approved production config API сверяться с `development/IMPLEMENTATION-PLAN-STARTUP-CONFIG.md` и `development/STARTUP-CONFIG-SCHEMA-QUESTIONS.md`. Не повторять Side D audit без конкретного нового требования или изменённого поведения. Не переносить старые ограничения worktree/ветки и не трактовать результаты изолированных side gates как VM/Linux validation.
