# План реализации Router/Core — MAIN

**Обновлено:** 2026-12-12; после `4f3dfc7` реализованы schema/envelope admission и pure Connect runtime body/correlation dispatch slice (незакоммичено).

## Источники истины и правила

- Нормативный контракт: `development/router-platform-specification.md`; wire-контракт: `development/protocol/router_module.proto`; schema profile: `development/payload-schema-profile.md`. При расхождении действует спецификация.
- Старый Python MVP и supporting proposals не являются контрактом. Не вводить implicit fallback/coercion, не менять нормативные документы без отдельного согласованного решения.
- Пользовательский `opencode.jsonc` не изменять. Перед работой проверять `git status`; не сбрасывать и не переписывать посторонние изменения.
- Полные conformance-матрицы и fuzzing — отдельные follow-up, не блокируют обычное продолжение реализации. На существенных изменениях запускать короткие workspace gates; Linux/VM проверку выполнить ближе к общему checkpoint.
- Не создавать субагентов без прямого указания пользователя.

## Текущее состояние основной ветки

- Рабочая ветка: `main`; интеграционный коммит: `4f3dfc7` (`Add router core schema and config foundations`). На момент обновления ветка была `ahead 11` от `origin/main`.
- Коммит включает `router-protocol`, `router-config`, `router-json-schema`, core outcome/wire mapping, descriptor, handshake, version negotiation и минимальный invocation lifecycle, fixtures и планы. Side A crate теперь лежит в `crates/router-json-schema/`; startup config — в `crates/router-config/`.
- Зафиксированный локальный gate перед коммитом: `cargo fmt --all -- --check`, `cargo test --workspace --locked` (73 passed, 1 ignored), `cargo clippy --workspace --all-targets --locked -- -D warnings`, `git diff --check` — успешно.
- VM/Linux gate для интеграционного коммита не зафиксирован; выполнить перед общим checkpoint. Полная production/conformance готовность не заявляется.
- Незакоммиченный `opencode.jsonc` присутствует отдельно и не относится к коммиту; оставить нетронутым.

## Реализовано

- Workspace с core semantic types, typed IDs, terminal outcome validation и exhaustive domain/wire mapping.
- Protobuf bindings генерируются из собственного IDL через pinned build-time tooling (`crates/router-protocol`).
- В `router-core`: protocol version range negotiation; descriptor policy validation; identity/capability/extension checks; immutable accepted handshake snapshot и generation-bound Ready; базовая invocation lifecycle с единственным dispatch и неизменяемым первым terminal.
- В `router-json-schema`: strict JSON parsing, schema compile/validation для профиля `router-json-schema-1`, local JSON Pointer refs, JCS/SHA-256 identity, binary64 semantics, resource limits, fixtures, property/mutation tests и cargo-fuzz target/corpus.
- В `router-config`: чистый typed startup parse/merge/validation с precedence, provenance, path rules, secret-safe errors и immutable snapshot. Он не читает файлы/env и не запускает процессы.

## Приоритетная очередь

1. **Schema/generation admission и локальный runtime dispatch seam.** `router-core::ConnectAdmission` принимает protobuf `ServerFrame` Ack/Ready с проверкой protocol, frame message/generation IDs, state order и matching Ready; после Ready проверяет envelope заголовки runtime client/server frames. `ConnectRuntime` dispatch-ит ограниченный набор server bodies: correlation `Accepted`/`Started`/`OperationEvent`/`Terminal`, invocation lifecycle и строго возрастающую event sequence (без требования contiguous); output/event JSON проверяется по generation schema до выдачи update. Неизвестный invocation и дубликаты progress/terminal дают diagnostic update без смены state/закрытия generation. Ошибки body/state переводят pure gate в failed, `ProtocolError(fatal_connection)` закрывает generation. Не реализованы client egress processing, сетевой stream I/O, queues/sinks и process/transport lifecycle.
2. **Согласовать startup config production schema/API.** `crates/router-config` — рабочая библиотека/переходный seam, не утверждённый нормативный формат. Разобрать `development/STARTUP-CONFIG-SCHEMA-QUESTIONS.md`; не выдумывать поля и политики endpoint/TLS/process/model.
3. **Сопоставить конфигурационный snapshot с handshake/runtime.** Зафиксировать generation pinning, credential-reference validation boundary, Ready, replacement/drain и startup side-effect order по §§8–9 спецификации.
4. **Connect transport/process vertical slice:** обернуть pure admission/dispatch runtime в gRPC `Connect` stream handler с envelope validation, bounded ingress/egress sinks, client-side egress/correlation routing и протокольными error/close semantics. Затем Linux child + UDS readiness/cleanup в доступной Linux/VM среде, после этого remote TLS. Добавить deadlines/cancellation grace, bounded queues/backpressure и deterministic race tests; текущий dispatcher не реализует server originated route/event/runtime body families и не является transport pipeline.
5. **Перед общим checkpoint:** `cargo fmt --all -- --check`, `cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `git diff --check`; затем тот же набор на Linux/VM для итогового состояния. Расширенные conformance/fuzz кампании запускать как отдельную работу, не как условие каждой следующей задачи.

## Открытые ограничения и решения

- Schema profile поддерживает выбранную binary64 numeric semantics. `ConnectAdmission` проверяет handshake и frame envelopes; отдельный `ConnectRuntime` — pure body/correlation dispatch slice с проверкой invocation events/terminal. Он не выполняет I/O, не управляет sinks, backpressure, deadlines, cancellation grace или transport races; не поддержанные body families отклоняются. End-to-end гарантия не заявляется.
- По Side A зафиксированы официальная 100-million RFC 8785 number serialization проверка, ограниченные независимые validator cross-checks, property/mutation tests и 100-second cargo-fuzz run. Они не доказывают полную Draft/profile conformance или одинаковый work accounting. `serde_json` parse и JCS serializer непрерываемы; 100 ms — best-effort, не hard real-time guarantee.
- `router-config` не реализует filesystem/env adapters, process launch, secret retrieval, live reload, окончательную file schema или политику TLS. Подробности и gaps — в профильных планах и вопроснике.
- `router-core::ConnectAdmission` предоставляет pure initial Ack/Ready admission и runtime client/server envelope checks; `ConnectRuntime` добавляет ограниченную server-body dispatch/correlation обработку для invocation lifecycle/events/terminal. Полный gRPC stream handler, остальные body families, client egress processing, sinks, TLS verification/token delivery, process manager и serving pipeline отсутствуют.

## Плановые файлы

- `IMPLEMENTATION-PLAN-JSON-SCHEMA.md` — актуальный статус внедрённого schema crate и оставшиеся integration/conformance gaps.
- `IMPLEMENTATION-PLAN-JSON-SCHEMA-LIMITS.md` — статус бывшего Side C; базовые regression tests уже интегрированы, дополнительные полные матрицы отложены.
- `IMPLEMENTATION-PLAN-STARTUP-CONFIG.md` — интегрированный config crate, его границы и вопросы production schema/API.
- `IMPLEMENTATION-PLAN-STARTUP-CONFIG-AUDIT.md` — выполненный audit Side D и оставшиеся API/contract решения.
