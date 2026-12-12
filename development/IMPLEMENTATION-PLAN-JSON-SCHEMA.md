# План Side A — валидатор `router-json-schema-1`

**Задание для отдельной сессии/агента.** Реализовать большой изолированный Rust-блок: строгий валидатор payload schemas для нормативного профиля `router-json-schema-1`, с golden fixtures и полноценными тестами. Работать по этому плану и первичным документам; не интегрировать результат в основную workspace самостоятельно.

## Источники истины

1. `development/router-platform-specification.md`, прежде всего §3.1 и связанные лимиты §11.
2. `development/payload-schema-profile.md` — детальная нормативная семантика профиля и допустимые keywords.
3. При конфликте действует спецификация; supporting proposals являются только обоснованием/историей.
4. Координация/общие запреты — `development/IMPLEMENTATION-PLAN.md`.

## Неприкосновенные границы

- До начала выполнить `git status`; работать только в собственном worktree/ветке, не в общей рабочей копии.
- Размещать реализацию и fixtures временно в `parallel-work/router-json-schema/`. Не перемещать самостоятельно в `crates/` и не подключать к корневому workspace.
- **Нельзя изменять:** корневые `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`; любые `crates/**` (особенно `crates/router-core/**`); `development/IMPLEMENTATION-PLAN.md`; `development/IMPLEMENTATION-PLAN-STARTUP-CONFIG.md`; `development/protocol/**`; файлы/ветку Side B; `opencode.jsonc`; `Settings/vm/**` и VM configuration.
- Не выполнять `cfg switch`, не менять и не использовать общий VM validation checkout. VM testing выполняет только основная сессия после интеграции.
- Не менять нормативные документы/semantics, не менять ранее созданные коммиты, не использовать `git commit --amend` и не выполнять push/merge в `main`.
- Не выполнять сетевые загрузки схем/`$ref`; не добавлять coercion, implicit defaults, mutation, silent keyword ignore, draft-wide behavior сверх профиля.
- Не логировать payload/секреты. Не добавлять API, не предусмотренные профилем, как будто они нормативны.

## Изоляция Cargo

- Создать самостоятельный crate/workspace под `parallel-work/router-json-schema/` с собственным `Cargo.toml` и `Cargo.lock`. Не зависеть от изменяемого корневого workspace и не редактировать его manifests.
- Допускается обычная `serde`/JSON ecosystem dependency только если семантика профиля сохраняется. Проверить crate-поведение для duplicate JSON object keys: если стандартный parser теряет дубликаты, реализовать strict parser/visitor или небольшой dedicated parsing layer, чтобы дубликаты отклонялись.
- Зафиксировать версии в локальном lockfile. Не запускать широкие обновления зависимостей без нужды.
- Публичные API должны позволять позднее интегрировать schema compilation/validation без необходимости оборачивать глобальные singletons; не предполагать, что side crate уже является готовым Router SDK.

## Объём реализации

### A1 — Строгий JSON и resource accounting

- [ ] Парсить UTF-8 RFC 8259 JSON; отвергать некорректный UTF-8, trailing non-whitespace bytes, duplicate object member names, невалидные числа, NaN/Infinity.
- [ ] Парсить каждый JSON number в IEEE-754 binary64 с корректным округлением; отклонять non-finite, ненулевое underflow в ноль, integer-valued значения вне safe integer range ±(2^53−1) и exponent magnitude > 10,000. Числовые литералы не сравнивать как исходные decimal tokens.
- [ ] Ввести explicit limits/options для schema bytes, payload bytes, nesting depth, schema nodes и deterministic work; использовать defaults из нормативной §11: 1 MiB schema, 8 MiB payload, depth 64, 100,000 schema nodes, 10,000,000 work units отдельно на schema parse+compile и cumulative payload parse+validation для каждого request. 100 ms — best-effort monotonic deadline, не hard limit и не conformance assertion.
- [ ] При исчерпании бюджета возвращать отдельный `resource_exhausted`, не смешивать с invalid schema/payload.

### A2 — Компиляция schema profile

- [ ] Требовать JSON object; dialect и набор keywords ровно как `payload-schema-profile.md`.
- [ ] У каждого schema node ровно один из `type` или `$ref`; разрешённые одиночные types: object, array, string, integer, number, boolean, null.
- [ ] Только listed keywords; отклонять неизвестные, unsupported и неправильно применённые по типу keywords.
- [ ] Проверять `additionalProperties` как обязательный для object boolean/schema; обязательный `items` для array; `required` ⊆ `properties`; корректность и согласованность bounds.
- [ ] Реализовать только local JSON Pointer fragments `#` и `#/...`; корректное escaping/unescaping pointer tokens; отклонять external URI, anchors, file/network refs, unresolved pointer и cycles.
- [ ] Разрешать unreferenced `$defs`, но проверять структуру/лимиты согласно профилю.
- [ ] Обеспечить immutable compiled schema и привязку к schema id/profile/digest.
- [ ] Для digest применять RFC 8785 JCS и SHA-256 по canonical schema bytes. Сверить наличие подходящего решения; не подменять JCS обычной сериализацией без тестов.

### A3 — Payload validation

- [ ] Проверять exact type, enum/const совместно, object property/required/additionalProperties, array items/length/uniqueItems, string length как Unicode scalar values.
- [ ] Numeric bounds, integer type, `const`/`enum`, equality и `uniqueItems` использовать normative binary64 value; отрицательный и положительный ноль равны; эквивалентные decimal spellings с одним binary64 значением сравниваются одинаково.
- [ ] `uniqueItems` выполнять по JSON value equality, включая binary64 numeric equality; deterministic work charging включает все сравнения пар.
- [ ] Никаких coercion, defaults, property stripping, mutation/normalization входного payload.
- [ ] Результат проверки должен сохранять исходную семантику payload и schema identity; errors должны иметь безопасные структурированные пути/codes и не обязаны включать значения payload.

### A4 — Shared fixtures и tests

- [ ] Создать machine-readable accept/reject golden vectors внутри side crate (например, `fixtures/`), пригодные позднее для Rust и независимых non-Rust validators.
- [ ] Покрыть все keywords и boundaries: exact type, missing/extra properties, required, bounds, array item mismatch, Unicode scalar counts, binary64 numeric boundaries/equality, enum+const, JSON-value uniqueness, nested refs/escaped pointers, cycles, unknown/unsupported keyword, wrong keyword applicability, duplicate names, trailing data, depth/size/node/work exhaustion.
- [ ] Для каждого reject vector указать категорию: syntax, invalid schema, invalid payload либо resource exhausted. Не привязывать фикстуры к нестабильным английским текстам ошибок.
- [ ] В Rust тестах прогонять полный каталог vectors и assert accept/reject class.
- [ ] Добавить golden vectors для корректного binary64 rounding, equivalent spellings (`1`, `1.0`, `1e0`), negative zero, безопасной integer границы, overflow, nonzero underflow, exponent limit и детерминированного work exhaustion (включая uniqueItems); performance timing tests не являются conformance assertions.
- [ ] Добавить metamorphic/property tests, где они помогают обнаружить расхождения canonical equality/ordering/binary64 handling, не заменяя нормативные golden vectors.

## Проверки, коммит, передача

- [ ] `cargo fmt --manifest-path parallel-work/router-json-schema/Cargo.toml --all -- --check`.
- [ ] `cargo test --manifest-path parallel-work/router-json-schema/Cargo.toml --locked`.
- [ ] `cargo clippy --manifest-path parallel-work/router-json-schema/Cargo.toml --all-targets --locked -- -D warnings`.
- [ ] `git diff --check`; review всех новых файлов, отсутствия путей за пределы разрешённого каталога и секретов.
- [ ] Создать один/несколько тематических коммитов в собственной ветке, не сливать в main.
- [ ] Передать основной сессии commit hash, краткую карту API/архитектуры, перечень файлов, результаты команд, ограничения/известные gaps, зависимости и конкретные предположения по §11, которые нужно проверить до интеграции.
- [ ] В конце сообщить готовность к интеграции; не утверждать, что прошёл workspace или VM gates.

**Критерий готовности Side A:** профиль реализован целиком в пределах спецификации; vectors проходят; invalid inputs и budget exhaustion различаются; crate изолирован и воспроизводимо тестируется по собственному lockfile. Интеграцию в общий workspace, исправление конфликтов и VM conformance выполняет MAIN.
