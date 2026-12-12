# Follow-up: regression tests для resource limits JSON Schema

**Статус на 2026-12-12:** исходная Side C задача в основном перекрыта реализацией и тестами, перенесёнными из Side A, и включена в `main` коммитом `4f3dfc7`. Отдельный Side C worktree/snapshot не создавался; дополнительных тестов в рамках Side C не добавляли. Полная limit/conformance матрица отложена и не блокирует следующую работу.

## Источники истины

1. `development/router-platform-specification.md` §3.1 и §11.
2. `development/payload-schema-profile.md`.
3. `development/IMPLEMENTATION-PLAN-JSON-SCHEMA.md`.
4. `development/IMPLEMENTATION-PLAN.md`.

## Что уже есть в main

- Публичные `Limits`, `ErrorClass`, `CompiledSchema::compile` и `CompiledSchema::validate` доступны в `crates/router-json-schema/src/lib.rs`.
- Golden vectors и Rust tests покрывают byte/depth/resource failures, schema node limits, parser/compile/validation/equality work boundaries, pairwise `uniqueItems`, generated keyword combinations и ref-target graph boundary shapes.
- В Side A были выполнены deterministic mutation robustness tests и ограниченная cargo-fuzz кампания; corpus и fuzz target перенесены в `crates/router-json-schema/fuzz/`.
- Workspace tests прошли перед коммитом интеграции; см. `development/IMPLEMENTATION-PLAN.md` и schema plan.

## Отложенные проверки (не блокеры ближайшей разработки)

- Полная систематическая матрица каждого лимита и фазового work accounting, включая все границы парных сравнений, глубокие/перекрывающиеся ref graph и сочетания keywords.
- Расширение независимой cross-language conformance на полный schema/resource corpus. Имеющиеся результаты частичные и не подтверждают универсальную совместимость.
- Длительные/повторные coverage-guided fuzz campaigns и аудит всех найденных corpus/artifacts.
- VM/Linux проверки интегрированного состояния — выполнить на общем checkpoint, не перед каждой локальной задачей.

## Правила будущего follow-up

- Проверить `git status`; не переписывать чужую работу и не менять `opencode.jsonc`.
- Использовать малые искусственные пределы и deterministic counters; не утверждать timings в conformance tests.
- Если тест выявит production defect, зафиксировать воспроизводимый case и завести/выполнить отдельное production исправление; не маскировать его ослаблением лимита или ожидания.
- Отмечать выполненным только то, что действительно было проверено; различать unit/regression, независимую conformance, fuzz campaign и VM gate.
