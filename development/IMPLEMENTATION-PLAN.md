# План реализации Router/Core — MAIN

**Владелец:** основная сессия. Этот файл — план интеграции и общей очереди. Исходные side-планы: `development/IMPLEMENTATION-PLAN-JSON-SCHEMA.md` (Side A) и `development/IMPLEMENTATION-PLAN-STARTUP-CONFIG.md` (Side B). Новые узкие follow-up планы: `development/IMPLEMENTATION-PLAN-JSON-SCHEMA-LIMITS.md` (Side C) и `development/IMPLEMENTATION-PLAN-STARTUP-CONFIG-AUDIT.md` (Side D).

**Источники истины:** нормативный контракт — `development/router-platform-specification.md`; wire-контракт — `development/protocol/router_module.proto`; schema profile — `development/payload-schema-profile.md`. Поддерживающие документы не переопределяют нормативную спецификацию. Если планы расходятся со спецификацией, действует спецификация.

## Handoff для следующего чата

### Цель и правила

- Продолжать реализацию Router/Core по этому MAIN-плану. Нормативная истина — `development/router-platform-specification.md`; wire — `development/protocol/router_module.proto`; schema profile — `development/payload-schema-profile.md`. Supporting documents не переопределяют нормативную спецификацию; Python MVP не переносить.
- До завершения назначенного плана не коммитить/не пушить. Не менять пользовательский `opencode.jsonc`. Учитывать текущие незакоммиченные MAIN-изменения как пользовательскую/рабочую работу: не сбрасывать, не переписывать и не удалять.
- VM gates пока не выполнены. Side-агенты не меняют VM/Settings и не используют VM checkout; VM проверяет MAIN после интеграции.

### Текущее рабочее состояние

- MAIN содержит незакоммиченные локальные изменения M1/M2 и последующих блоков: workspace manifests/lockfile, README, `crates/router-core/**`, `crates/router-protocol/**`, development handoff/spec/decision docs, fixtures и планы. Пользовательский untracked `opencode.jsonc` виден отдельно — оставить нетронутым.
- Последние записанные локальные MAIN gates прошли для соответствующего состояния 11.12.2026: workspace fmt/test/Clippy и `git diff --check` (35 tests в позднем независимом блоке). Текущий план изменён после этих gates; повторить `git diff --check`, а workspace gates — перед интеграцией.
- M1/M2 реализованы локально; invocation lifecycle, version negotiation и узкий descriptor/handshake validation также добавлены в MAIN рабочее дерево. VM validation и commit не сделаны.
- Предыдущие ошибки ValidationError mapping и orphan Display arm устранены; последовавшие записанные gates прошли.

### Side worktrees и новые задачи

- Side A worktree: `C:\\Users\\user\\.local\\share\\opencode\\worktree\\dd8e7d\\router-json-schema`; clean на `42dbb48` (`Add isolated router JSON schema validator`). Реализация и собственный lockfile находятся в `parallel-work/router-json-schema/`; план содержит частично закрытые conformance/resource-accounting пункты и явно перечисляет блокеры полной готовности. Это handoff для review, не подтверждение production-readiness. Теперь есть зафиксированная база для отдельного Side C snapshot: `42dbb48`; исходный worktree не менять.
- Side B worktree: `C:\\Users\\user\\.local\\share\\opencode\\worktree\\dd8e7d\\startup-config`; clean на `2980497` (`Mark startup config plan complete`), включающем реализацию `15bdebc`. 14 acceptance tests и crate gates отражены в плане; schema/API остаются предварительным seam, вопросы MAIN перечислены в `development/STARTUP-CONFIG-SCHEMA-QUESTIONS.md`.
- Side D: отдельная ветка/worktree `C:\\Users\\user\\.local\\share\\opencode\\worktree\\dd8e7d\\startup-config-audit`, clean на `e89c48b` (`Audit startup config provenance and safe errors`), основана на Side B `15bdebc`. Изменения test-only плюс audit handoff; 18 integration tests и изолированные gates заявлены в отчёте. Это аудит, не schema sign-off и не production integration.
- Side C пока не запускался: отдельного C snapshot/worktree нет. Теперь Side A зафиксирована, поэтому MAIN может подготовить отдельный snapshot с baseline `42dbb48`; Side C ограничен tests/fixtures по `development/IMPLEMENTATION-PLAN-JSON-SCHEMA-LIMITS.md`, не production code.
- C/D должны оставаться отдельными worktree и не менять исходные A/B или MAIN. Не считать наличие планов/коммитов доказательством интеграции или полной conformance.

### Следующие действия

1. Side C: при необходимости создать отдельный snapshot Side A с точным baseline `42dbb48`, затем передать ограниченную задачу и проверить handoff/gates; исходный Side A не менять. Side C ещё не начинался.
2. Side D завершил read-only audit на отдельном snapshot; дальнейший шаг — учитывать его gaps при согласовании Side B API/schema, не повторять audit и не менять исходные worktree.
3. Завершить нормативный аудит Side A: остаются указанные в его плане RFC/JCS cross-check, независимая conformance, budget/depth/ref/keyword gaps и hard-deadline ограничение. Для Side B сначала согласовать неподтверждённую production schema/API; Side D уже выполнил аудит, отдельный повторный запуск не нужен.
4. Не переносить Side A/B crate целиком как готовый продукт. Определить подходящие production paths/API и нормативные решения, затем адаптировать только проверенные исходные блоки; проверить provenance/license и не вводить side libraries как runtime dependencies. Удалять временные `parallel-work` paths только по согласованному интеграционному решению.
5. Повторить workspace gates, сделать интеграционный commit только когда назначенный план завершён и пользовательский запрет снят/срок соблюдён, затем проверить этот результат на VM: fmt, test --workspace --locked, clippy -- -D warnings. Сейчас commit/push запрещены.
6. После M1–M3 двигаться к descriptor/handshake, transport/process manager, invocation/routing/state machine, runtime/tasks, events/transfers/model/observability, cross-language conformance; см. очередь ниже.

## Координация четырёх side-планов

- **MAIN (этот план):** protobuf codegen/wire crate, semantic outcome mapping/fixtures и последующая интеграция проверенных side crates. Основная сессия отвечает за общую архитектуру, интеграцию и проверки интегрированного результата на ВМ.
- **Side A:** исходный валидатор `router-json-schema-1` по `IMPLEMENTATION-PLAN-JSON-SCHEMA.md`.
- **Side B:** исходный typed startup configuration по `IMPLEMENTATION-PLAN-STARTUP-CONFIG.md`.
- **Side C:** узкие test-only regression cases для resource limits Side A по `IMPLEMENTATION-PLAN-JSON-SCHEMA-LIMITS.md`.
- **Side D:** узкий аудит provenance/paths/secret-safe errors Side B и при необходимости только test/fixture доп. по `IMPLEMENTATION-PLAN-STARTUP-CONFIG-AUDIT.md`.
- Все стороны работают в **разных worktree/ветках**, не в общей рабочей копии. C получает отдельный snapshot Side A, D — отдельный snapshot Side B. C и D не редактируют исходные worktree A/B; одновременно с редактором соответствующего crate они не запускаются. Временные crate пути — `parallel-work/router-json-schema/` и `parallel-work/startup-config/`, не production-пути.
- C/D не являются продолжением реализации или интеграцией: Side C меняет только тесты/fixtures; Side D — только тесты/fixtures и аудит. Найденный production defect фиксируется в handoff отдельным предложением, но не чинится в этих заданиях.
- Чтобы избежать конфликтов workspace/lockfile, side-планы **не редактируют** корневые `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `crates/router-core/**`, protobuf/IDL, этот MAIN-файл и файлы друг друга. A/B могут менять только свой crate/side-план; C — только тесты/fixtures Side A; D — только тесты/fixtures Side B и свой audit handoff (если необходим). Каждый side crate сохраняет собственную Cargo workspace/lockfile.
- Запуск C/D разрешён только в отдельных worktree на зафиксированных snapshot соответствующих crate; MAIN сначала определяет и записывает base revision. Параллельное редактирование одного side crate запрещено; исходные A/B worktree остаются нетронутыми.
- Side-агенты не меняют VM/`Settings`, не запускают `cfg switch` и не используют общий VM validation checkout. Сначала передают отдельный коммит и краткий отчёт; основная сессия переносит/интегрирует результат, согласует зависимости и workspace, затем проверяет интегрированное состояние локально и на ВМ.
- Если изолированное выполнение требует менять перечисленные общие файлы или менять semantics спецификации, остановиться и описать блокер, не обходить границы самостоятельно.
- Все участники сначала смотрят `git status`; не трогают постороннюю пользовательскую работу и `opencode.jsonc`. Не переписывают/не amend-ят чужие коммиты. Любой конфликт решается владельцем MAIN при интеграции.

## Общие правила выполнения

1. Сверяться прежде всего с нормативными документами, не переносить старую Python-реализацию и не вводить совместимость с ней.
2. До разработки проверить область файлов, существующие изменения и toolchain. Не добавлять чужие библиотеки/SDK/framework как runtime dependencies. Чтобы сократить большие объёмы реализации, исследовать подходящие GitHub repositories и переносить ценные алгоритмы или крупные coherent code blocks внутрь собственного компонента; выполнить license/provenance/security review, адаптацию к спецификации и собственные conformance tests согласно `development/github-code-reuse-policy.md`. Закреплённые build-time code generators допустимы только как инструменты воспроизводимой генерации из собственных исходников проекта.
3. Не добавлять скрытые fallback, coercion, implicit defaults, сетевые загрузки или неописанные изменения поведения.
4. Каждый самостоятельный блок должен иметь содержательные unit/integration/golden tests, ошибки на некорректный ввод и понятные diagnostics без секретов.
5. В изолированном side crate: `cargo fmt --manifest-path <crate>/Cargo.toml --all -- --check` (или эквивалент для его workspace), `cargo test --manifest-path <crate>/Cargo.toml --locked`, `cargo clippy --manifest-path <crate>/Cargo.toml --all-targets --locked -- -D warnings`, `git diff --check`.
6. Side-агент оставляет отдельный коммит в своей ветке, не сливает его в `main` сам и сообщает commit hash, список файлов, команды/результаты, ограничения и точные шаги интеграции. Не объявляет интеграцию или VM-проверку выполненной.
7. После интеграции MAIN обновляет чек-лист, локально запускает workspace gates, создаёт интеграционный/основной коммит и проверяет именно его на ВМ: `cargo fmt --all -- --check`, `cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`.
8. VM address не считается постоянным. Не передавать/не сохранять пароль, токены или иные credentials в планах, коде, логах и коммитах.

## Уже выполнено

- [x] Создан Rust workspace и crate `router-core`; реализован валидируемый `OpaqueId`. Коммит `7bae6d7`.
- [x] Добавлены semantic types `OutcomeKind`, `CauseCategory`, `ExecutionKnowledge`, `TerminalOutcome`. Коммит `722b5dd`.
- [x] Добавлены typed protocol IDs и `CausalContext`. Коммит `93c3350`.
- [x] `TerminalOutcome` валидируется и при serde-десериализации. Коммит `ca98113`.
- [x] Коммит `ca98113` прошёл на ВМ: format check, 12 тестов и Clippy.

## MAIN — мои ближайшие блоки

### M1 — Protobuf codegen и отдельный wire crate

- [x] Сверил весь `development/protocol/router_module.proto`, правила `development/protocol/README.md` и спецификацию §3.2/§3.3: service и сообщения включены в bindings; номера полей и reserved ranges остаются источником IDL.
- [x] Зафиксировал codegen в `crates/router-protocol/build.rs`: `prost-build` + `tonic-prost-build`/`prost`/`tonic` версии 0.14 из `Cargo.lock`; `protoc-bin-vendored` 3.3.0 выбирает бинарник для host target. Сборка не полагается на установленный системный `protoc` и не скачивает generator во время обычного build.
- [x] Создал `crates/router-protocol`, включил его в workspace отдельно от `router-core` и сгенерировал весь `router.module.v1` через `tonic::include_proto!`; генерация происходит из нормативного `.proto` при build, output вручную не редактируется.
- [x] Добавил test, который компилирует service/messages/enums и round-trip-ит `ClientFrame`; добавил descriptor test для `ClientFrame` reserved tag 19 и field 18, `ServerFrame` reserved tags 25–29 и field 24, а также enum `UNKNOWN=4`.
- [x] Локальные gates пройдены: `cargo fmt --all -- --check`, `cargo test --workspace --locked` (14 тестов суммарно) и `cargo clippy --workspace --all-targets --locked -- -D warnings`; `git diff --check` чистый.
- [ ] Повторить gates в VM validation checkout; после успешной проверки отметить M1 завершённым. Локально повторно пройдены 11.12.2026 после M2: `cargo fmt --all`, `cargo test --workspace --locked` (19 тестов), `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo fmt --all -- --check`, `git diff --check`.

**Промежуточный статус:** текущий IDL воспроизводимо генерируется и компилируется локально; VM gate ещё не выполнен. Commit пока не создан по текущему заданию пользователя не коммитить до завершения назначенного плана.

### M2 — Полная семантическая валидация и wire mapping

- [x] Сопоставил все wire причины из `.proto` со domain enum: `ambiguous_route` и `configuration_error` добавлены; дополнительные domain causes (`cancelled`, `router_failure`, `result_expired`, `event_gap`) сохранены как отдельные значения и не подменяют wire values.
- [x] Добавил исчерпывающий domain↔wire mapping для outcome/execution/cause. Неизвестные и `*_UNSPECIFIED` enum значения возвращают диагностируемые `WireMappingError`, без default coercion.
- [x] Единая валидация `TerminalOutcome`: успех только без cause и с `completed`; unknown только с cause и `possibly_started`; failed/cancelled требуют cause. Остальные combinations сохраняют нормативное `execution_knowledge`, поскольку target terminal failure может сообщать `not_started`, `possibly_started`, `completed` либо `not_applicable` там, где это применимо; `completed` — валидный target terminal response, не гарантия внешнего commit.
- [x] Добавлен проверяемый mapping terminal wire/domain, включая `JsonPayload result`; optional `safe_message`, diagnostic ID, target namespace/code хранятся как optional; пустые proto3 строки отображаются в `None`, opaque target fields сохраняются.
- [x] Добавлены общие JSON fixtures и Rust tests: deadline pre-dispatch, transport loss after possible dispatch, terminal module error, confirmed cancellation, unknown с retry hint без автоматического retry; также tests на round-trip opaque diagnostics и неизвестные wire enum codes.
- [x] Контракт не менялся. Поздний terminal/immutable first transition остаётся state-machine обязанностью M5 и покрывается будущими invocation fixtures, не реализован здесь.
- [x] Локальные gates прошли: `cargo fmt --all -- --check`, `cargo test --workspace --locked` (19 тестов суммарно), `cargo clippy --workspace --all-targets --locked -- -D warnings`, `git diff --check`.
- [ ] Повторить gates в VM validation checkout после завершения интеграции.

**Промежуточный статус:** enum mapping, payload/diagnostic field mapping, outcome validation и fixtures реализованы локально. Late terminal/immutable first transition остаётся invocation state-machine обязанностью следующего этапа; M2 локально закончен, VM gates ожидают интегрированного результата.

### M3 — Интегрировать side crates

- [x] Handoff собраны из изолированных side worktree; проверены границы файлов, планы, тестовые отчёты и ограничения. Side A clean на `42dbb48` (16 Rust tests; fmt, Clippy и diff-check заявлены pass); он же содержит отдельный план и открытые conformance/resource gaps ниже. Side B clean на `2980497` поверх реализации `15bdebc` (14 acceptance tests; crate fmt/Clippy заявлены pass). Side D clean на `e89c48b` (test-only audit, 18 integration tests; fmt/Clippy/diff-check заявлены pass), baseline Side B `15bdebc`. Эти локальные результаты не равны root workspace/VM validation. Для переноса любого upstream-кода проверить карточку по `development/github-code-reuse-policy.md`; side crates — материал review/adaptation, не одобрение runtime dependencies.
- [ ] Нормативный аудит Side A до интеграции остаётся открытым: см. Side A plan, включая RFC 8785/JCS cross-implementation corpus, независимую non-Rust conformance, budget/depth/ref/keyword coverage и непрерываемые serde/JCS участки, не гарантирующие hard 100 ms. Несмотря на существенное расширение тестов, production-readiness не подтверждена.
- [x] Side D read-only audit Side B по §8.1/§11 завершён в отдельном worktree `e89c48b`, baseline `15bdebc`: 4 regression tests только в `tests/startup.rs`, 18 integration tests всего; fmt/Clippy/diff-check заявлены pass. Проверены provenance, owner-relative paths, secret-safe Display/Debug, structured errors и детерминизм. Зафиксированы API gaps: нет per-variable env provenance/публичного successful model provenance, default/env path cases недоступны, parse path coarse-grained. Production defect не заявлен. Не является полной schema compliance; формат/API конфигурации не утверждены, `STARTUP-CONFIG-SCHEMA-QUESTIONS.md` требует решения MAIN.
- [ ] MAIN локальные workspace gates в последней записанной серии прошли для соответствующего состояния: fmt check, workspace tests (35 суммарно), Clippy `-D warnings`, `git diff --check`; см. временный план/журнал. После добавления Side A/B/D handoff информации в этот план gates ещё не повторялись. Это не VM validation и не подтверждает интеграцию side crates.
- [x] Изолированные Side B gates (14 acceptance tests) и Side D gates (18 integration tests) заявлены успешными в их handoff-планах; MAIN прочитал результаты, но не повторял эти команды в текущей проверке.
- [x] Сверено актуальное состояние: Side A clean/frozen на `42dbb48`, Side B clean на `2980497`, Side D clean на `e89c48b`. Side C отдельный snapshot/worktree не создан и задача не начата. VM gates/Settings и commit/push не выполнялись.
- [ ] Изучить Side A/B и, где уместно, соответствующий GitHub upstream; перенести и адаптировать выбранные исходные блоки в собственные production paths (`crates/router-json-schema`, `crates/router-config` либо уточнённые по фактической архитектуре). Зафиксировать provenance/license до переноса.
- [ ] Реализовать необходимые подсистемы как собственный код без подключения чужих runtime crates; разрешены только отдельно закреплённые build-time инструменты/codegen согласно политике.
- [ ] Устранить дубли типов/ошибок и обеспечить единый формат диагностики и собственные conformance tests, не ломая нормативное поведение.
- [ ] Запустить весь workspace локально, проверить итоговый diff и только после успеха создать интеграционный коммит; этот интегрированный commit проверить на ВМ.
- [ ] После интеграции отметить в side-планах фактический production path, integration commit и результаты gates. Изолированные промежуточные каталоги не оставлять в workspace.

**Критерий завершения:** согласованные и нормативно проверенные части Side A/B интегрированы в production paths; M1–M3 workspace gates и VM gates выполнены, планы/handoff обновлены. Сейчас не выполнено: side crates остаются изолированными; полная schema/API conformance не подтверждена.

## Временный независимый план на время Side A/C

Пока `IMPLEMENTATION-PLAN-JSON-SCHEMA.md` и `IMPLEMENTATION-PLAN-JSON-SCHEMA-LIMITS.md` остаются активными, параллельная работа ограничена независимыми блоками MAIN и не должна редактировать их исходники, side worktree или пользовательский `opencode.jsonc`.

1. [x] Реализовать узкий invocation lifecycle из спецификации §4.1: created → queued → dispatched → accepted/running → terminal; ровно один dispatch-переход; известный `failed/cancelled + not_started` допускается до dispatch.
2. [x] Линеаризовать первый terminal в lifecycle object: валидный первый outcome сохраняется неизменно, поздний terminal обозначается `Late` и не перезаписывает результат; повторная dispatch/недопустимые stage transitions отклоняются.
3. [x] Покрыть progression, duplicate dispatch, pre-dispatch terminal и late terminal тестами; прогнать локальные workspace format/test/Clippy gates и проверить diff.
4. [x] Следующий независимый блок: реализовать pure protocol version range negotiation по §3.3/§13 — отвергать malformed range, major mismatch и disjoint minor ranges; выбрать наивысший общий minor. Это не включает descriptor policy/Ready и transport.
5. [x] Реализовать узкий descriptor/handshake validation contract: configured identity match, allowlist intersection, обязательные capability и extension version checks, диапазон selected protocol, immutable validated snapshot и Ready только для закреплённого generation ID. Не включены TLS endpoint/token validation и полноценный connection state machine.
6. [x] Сохранить границу scope: transport/process manager не начинать; invocation считать только минимальной локальной моделью, не полной §4.1 (deadlines, cancel grace, stream ordering, bounded queues и deterministic race harness остаются следующими отдельными этапами).

## Следующая очередь после M1–M3

1. **Descriptor/handshake/generation:** protocol/version/schema/capability values, version negotiation, configured identity/allowlist match, immutable descriptor; Ready только после полной проверки.
2. **Transport/process manager:** local gRPC/HTTP2 over Linux UDS vertical slice, lifecycle/readiness/shutdown/process cleanup; затем remote TLS/TCP с обязательной hostname/certificate verification. Fault-injection и bounded backpressure.
3. **Invocation/routing/cancellation:** state machine, explicit deterministic route ID + authorization, monotonic deadlines/budget, stream sequence, bounded queues, immutable first valid terminal, no retry after possible dispatch.
4. **Runtime/tasks/branches/child runtime:** isolation, quotas, lifecycle/handles, all/any, cancellation/expiry и failure semantics.
5. **Events/transfers/model/observability:** volatile event acceptance, bounded transfer/digest/expiry, explicit authorized model action handoff, secret-safe logging.
6. **Cross-language conformance:** два независимых non-Rust клиента/валидатора, shared fixtures, UDS/TLS/process-tree/fault-injection gates. Не заявлять production readiness до прохождения acceptance gates.

## Прогресс и handoff

- 2026-12-11: начальный Rust core, ID и outcomes завершены; последний ранее проверенный VM commit `ca98113`.
- 2026-12-12 status: Side A frozen/clean at `42dbb48`; Side B clean at `2980497` (implementation `15bdebc`); Side D audit clean at `e89c48b` on Side B baseline `15bdebc`; Side C has not started and has no separate snapshot. These are isolated handoffs, not integration. See M3 for outstanding work.
- 2026-12-11: M1 реализован локально (`crates/router-protocol`, workspace manifests/lockfile); локальные gates прошли, VM validation и commit ожидают завершения всего назначенного плана.
- 2026-12-11: M2 mapping/validation, JSON payload bridge и общие fixtures реализованы локально; workspace gates проходят. Поздние terminal races относятся к invocation state-machine этапу; Side integration не считается выполненной до M3.
- 2026-12-11: повторные локальные gates MAIN пройдены после очистки validation error mapping. Side A проверен в изоляции: 4 теста + fmt/Clippy проходят, но нет handoff commit/report, а conformance/resource coverage из его плана не подтверждена; не интегрирован. Side B имеет commit `15bdebc`, 14 acceptance tests + fmt/Clippy проходят; README описывает предварительный API/schema seam, поэтому дальнейшая интеграция остаётся на MAIN.
- 2026-12-11 (исторический статус): MAIN повторил workspace gates (19 tests) и Side B gates; тогда Side D не запускался из-за отсутствия freeze. Актуальный статус Side D — handoff `e89c48b` см. M3 и запись 2026-12-12 ниже.
- 2026-12-11: По запросу не затрагивать активные Side A/C выбрана независимая проверка protobuf descriptor в `crates/router-protocol/src/lib.rs`: добавлен regression test для field numbers control envelope/terminal/payload и numeric values Outcome/Execution enums, сверенных с IDL и README. После исправления предположения о oneof fields локальные gates MAIN прошли (20 tests, fmt, Clippy, `git diff --check`). Side crates/VM/Settings не менялись; commit не создан.
- 2026-12-11: Временный независимый план MAIN начал узкую lifecycle-модель invocation в `crates/router-core/src/invocation.rs`, без редактирования Side A/C worktree/source. Реализованы допустимые стадии, одиночный dispatch, `not_started` known terminal до dispatch и неизменяемый первый валидный terminal (поздний возвращает `Late`). Добавлены 3 теста; локально проходят fmt check, workspace tests (23 суммарно), Clippy и `git diff --check`. Это локальная минимальная основа, не полная §4.1: deadlines/cancel grace, stream ordering, bounded queues и deterministic concurrent race harness остаются вне этого блока.
- 2026-12-11: Следующим изолированным MAIN-блоком добавлены `ProtocolVersion`/`ProtocolVersionRange` и pure negotiation в `crates/router-core/src/version.rs`: malformed ranges, несовпадающие major и непересекающиеся minor отклоняются; в общей паре выбирается наивысший minor. Добавлены 3 unit tests; локальные gates прошли (26 тестов суммарно, fmt check, Clippy, `git diff --check`). Изменения не реализуют handshake/descriptor validation/Ready и не трогают Side A/C worktree.
- 2026-12-11: Временный план завершён в заявленных границах: добавлены `crates/router-core/src/descriptor.rs` и `handshake.rs` для identity match, capability allowlist intersection, обязательных capability, supported/required extension version validation, selected protocol bounds, immutable accepted snapshot и проверки Ready generation ID. Добавлены 6 тестов; локальные gates прошли (35 тестов суммарно, fmt check, Clippy, `git diff --check`). Первый test build выявил только пропущенный импорт `BTreeSet`, исправлено до успешного прогона. Это чистая policy/state validation, не transport, TLS/token checks, production handshake или complete invocation machine. Side A/C, settings, VM и commit/push не затрагивались.
- VM gates не запускались: ещё нет интегрированного результата и соответствующего commit. Side worktrees и пользовательский `opencode.jsonc` не изменялись; коммитов/пушей в MAIN не выполнялось.
- Пользовательское ограничение: ничего не коммитить и не пушить до завершения порученного плана.
