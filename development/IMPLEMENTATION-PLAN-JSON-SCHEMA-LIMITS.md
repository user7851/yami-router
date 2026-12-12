# План Side C — resource-limit regression tests для JSON Schema

**Задание для отдельного агента.** Узкая follow-up задача к Side A: добавить тестовое покрытие исчерпания ресурсов для уже существующего `router-json-schema` crate. Это не продолжение реализации валидатора и не интеграция. Базовое состояние — изолированный Side A crate в `parallel-work/router-json-schema/` (на момент MAIN-проверки crate untracked, worktree HEAD `ca98113`; side-агент должен сначала сверить фактическое состояние и не предполагать, что оно не изменилось).

## Источники истины

1. `development/payload-schema-profile.md`: строгий парсинг, bounded schema/payload validation, категория `resource_exhausted`.
2. `development/router-platform-specification.md` §3.1 и §11: byte/depth/node/deterministic-work limits и различие resource exhaustion от invalid input; wall-clock deadline best-effort, не измеряется conformance tests.
3. `development/IMPLEMENTATION-PLAN-JSON-SCHEMA.md`: основной scope и границы Side A.
4. `development/IMPLEMENTATION-PLAN.md`: общая координация. Нормативная спецификация выше любых планов.

## Границы и координация

- До начала проверить `git status` и подтвердить, что Side A implementation заморожена на время этой задачи. Не запускать одновременно с агентом, который редактирует Side A crate.
- Работать только в отдельном worktree/ветке Side C, подготовленной владельцем MAIN с копией/базой проверенного Side A snapshot. Не менять исходный Side A worktree.
- Разрешённые пути: только `parallel-work/router-json-schema/src/tests.rs`, новые тестовые файлы под `parallel-work/router-json-schema/tests/` и новые regression fixtures в отдельном `parallel-work/router-json-schema/fixtures/resource-limits/`. Если этих путей нет в snapshot — создать только необходимые тестовые пути.
- **Запрещено менять:** `src/lib.rs`, Cargo manifests/lockfile, любые `crates/**`, корневые workspace/toolchain файлы, protobuf/IDL, нормативные спецификации, MAIN и другие side-планы, Side B files, `opencode.jsonc`, VM/Settings и чужие commits. Не менять production code в рамках этой тестовой задачи.
- Не менять semantics, thresholds или defaults ради прохождения тестов. Если тест выявит, что реализация не возвращает нужный класс ошибки, зафиксировать провал и точный воспроизводимый case в handoff; исправление кода — отдельное согласованное задание.
- Нет сетевой загрузки схем/ссылок, VM проверок, интеграции в корневой workspace, push/merge или amend чужих commits.

## Задачи

1. Просмотреть текущие публичные `Limits`, `ErrorClass`, `CompiledSchema::compile` и `CompiledSchema::validate`; понять, какие границы реально настраиваемы без правки реализации.
2. Добавить детерминированные tests на минимально применимые случаи:
   - превышение schema bytes и payload bytes;
   - schema и payload nesting depth;
   - schema node limit (default 100,000, с малыми configurable values в tests);
   - deterministic work budget для schema parse+compile и payload parse+validation (включая рекурсивную проверку и все pair comparisons `uniqueItems`, если API позволяет это выразить).
3. Для каждого случая проверить точный класс `ResourceExhausted`, а не `Syntax`, `InvalidSchema` или `InvalidPayload`; не привязывать тесты к нестабильным английским сообщениям. Work exhaustion проверять deterministic counters, включая pair comparisons в `uniqueItems`; wall-clock assertions в conformance tests запрещены.
4. Сверить граничные значения: ровно на лимите проходит, превышение на один байт/узел/уровень/операцию отклоняется, если это следует из реализованного контракта и возможно проверить через публичный API.
5. Использовать малые искусственные пределы в тестах, не создавать большие файлы/нагрузку и не делать timing assertions.
6. В конце оставить краткий handoff с найденными не тестируемыми через текущий API limit cases и причинами. Не заявлять, что все §11 лимиты реализованы, если проверялись только доступные knobs.

## Подготовительная проверка API (2026-12-11)

- Проверен статус рабочих копий до изменений: MAIN имеет посторонние пользовательские изменения и не содержит `parallel-work/router-json-schema/`; исходный Side A worktree `C:/Users/user/.local/share/opencode/worktree/dd8e7d/router-json-schema` на `ca98113` имеет незакоммиченные/неотслеживаемые изменения в Side A crate. В частности, `parallel-work/router-json-schema/src/lib.rs` изменён после HEAD; Side A нельзя считать замороженным.
- Отдельного snapshot/worktree Side C с проверенной копией Side A пока нет. Поэтому test source, fixtures и cargo-команды не запускались/не менялись, чтобы не пересекаться с активной работой Side A и не нарушать границы пп. 14–17.
- По предварительно прочитанному публичному API Side A: `Limits` позволяет задавать `schema_bytes`, `payload_bytes`, `schema_depth`, `payload_depth`, `schema_nodes` и `validation_work`; compile/validate принимают `&Limits`, а ошибка содержит `ErrorClass`, сравнимый с `ResourceExhausted`. `operations` также публичен, но в просмотренной реализации нигде не применяется, так что его исчерпание не может быть проверено публичным API без изменения production source.
- Видимые реализации лимитов: байтовые/глубинные ограничения идут через `parse_json`; schema-node limit — через `compile_node`; validation work списывается на узлах, а также на размере object/array. Ветка `uniqueItems` отдельный work не списывает, поэтому отдельное исчерпание именно внутри уникальности текущим публичным наблюдением/счётчиком не обеспечено. Это предварительные выводы по незамороженному snapshot, их нужно перепроверить на Side C snapshot.
- Никакие требования/тесты не отмечены выполненными: остаются обязательными отдельный snapshot, точные boundary tests, проверки формата/тестов/Clippy/diff и финальный handoff.

## Проверки и передача

В изолированном crate выполнить:

```text
cargo fmt --manifest-path parallel-work/router-json-schema/Cargo.toml --all -- --check
cargo test --manifest-path parallel-work/router-json-schema/Cargo.toml --locked
cargo clippy --manifest-path parallel-work/router-json-schema/Cargo.toml --all-targets --locked -- -D warnings
git diff --check
```

Передать владельцу MAIN: базовый revision/snapshot, список изменённых test-only файлов, число тестов и результаты команд, точное описание каждого лимита, который невозможно покрыть без source change, и commit hash в собственной ветке. Не интегрировать crate и не создавать commits в MAIN.

**Критерий готовности:** узкие regression tests детерминированно проверяют `ResourceExhausted` на поддерживаемых limit knobs; production source/manifests и нормативная семантика не изменены. Это не является подтверждением полной conformance/production readiness Side A.
