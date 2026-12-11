# Handoff: реализация Router/Core по спецификации

**Для нового технического чата.** Реализовать новый Rust Router/Core проект по `development/router-platform-specification.md`. Этот handoff не разрешает менять утверждённые семантики ради удобства реализации. Старый Python MVP не переносить и совместимость с ним не обеспечивать.

## Источник истины

1. Нормативный контракт: `development/router-platform-specification.md`.
2. Base wire mapping: `development/protocol/router_module.proto`.
3. Правило protobuf compatibility и feasibility gate: `development/protocol/README.md`.
4. Очередность/conformance gates: `development/router-core-next-steps.md`.
5. Статусы решений: `development/router-contract-decisions.md`.
6. Все остальные router proposal/review/scenario documents — supporting rationale/history. При конфликте применять нормативную спецификацию. Не поднимать повторно вопрос, уже закрытый в ней, без воспроизводимого feasibility failure и конкретного versioned change proposal.

## Подтверждённые продуктовые ограничения

- Rust ядро и router; внешние modules — отдельные процессы на любом языке.
- Local processes: Linux. Remote modules: configured endpoint, исходящее соединение Router, TLS + token, без registration/discovery.
- Model adapters — взаимозаменяемые внутренние Rust components.
- Router даёт инструменты, modules реализуют логику; router не содержит domain workflow DSL/engine.
- Прямые module routes не запускают модель автоматически.
- Model environment доверенная, root by default; sandbox/destructive-action restrictions не требуются.
- Router crash в base release — clean failure: no resume/replay.
- Исторический handoff прежнего Python-проекта находится в `archive/legacy-python-agent/session-handoff.md`; секреты удалены. Проверить git status до изменений, сохранить пользовательские файлы и `opencode.jsonc`, не коммитить/не подключаться к VM без отдельного поручения.

## Решённые target choices

- Protobuf v3 + gRPC/HTTP2; Linux UDS local; TLS/TCP remote.
- Dynamic JSON Schema Draft 2020-12 bounded subset `router-json-schema-1` для operation payloads.
- Hybrid capability model: configured identity/trust/allowlist + handshake descriptor; immutable per generation.
- Outcome/cause/execution-knowledge независимы; no automatic retry after possible dispatch; no exactly-once claim.
- Base event profile volatile accepted; durable profile, live media, live config reload and quorum join are future named/versioned profiles.
- Base join primitives `all` and `any`; no router-owned workflow graph.
- Standard logs exclude payload and secrets by default.
- Defaults and limits are in §11 of normative spec and can only be changed through explicit validated config.

## Проверки во время реализации

Архитектурная документация задаёт целевую систему и контракт; перечисленные ниже проверки — задачи реализации, а не предварительное условие для начала работы.

1. Установить/зафиксировать `protoc` и gRPC codegen toolchain, скомпилировать `router_module.proto`, проверить generated bindings и правила резервирования field/enum values.
2. В выбранных Rust и двух non-Rust SDK проверить interoperable UDS и remote TLS, hostname verification, token metadata, multiplexing, cancellation и flow control.
3. Проверить Linux child process tree termination, включая descendants/orphans и socket cleanup.
4. Сверить Rust-валидатор и два независимых валидатора `router-json-schema-1` по общим golden-векторам; согласованность accept/reject и границ — тестируемое требование.
5. Создать semantic fixture runner с детерминированным управлением race points; проверять side-effect counts и допустимые unknown outcomes.
6. Провести base-profile interoperability с non-Rust mock/reference modules.

Если проверка выявит несовместимость или невозможное требование, описать reproducer и предложить versioned change, сохраняя архитектурную семантику. Не менять контракт молча.

## Suggested implementation order after gates

1. Protobuf generated crate and semantic types/errors/ID validation.
2. Strict config parser/merge/validation and deterministic route authorization.
3. Module process manager + gRPC UDS/remote TLS channel + handshake/generation lifecycle.
4. Invocation correlation, streams, cancellation/deadline state machine and conformance harness.
5. Runtime/task manager, direct routes, child lifecycle and bounded branch/join primitives.
6. Model core/adapters and explicit action handoff.
7. Volatile source event profile, transfer data plane, observability and shutdown.
8. Re-run all cross-language conformance cases; only then production readiness.
9. Durable/live profiles are separate projects with their own failure model and tests; not part of base runtime completion.

## First task in the new technical chat

Read `development/router-platform-specification.md`, `development/protocol/router_module.proto`, and this handoff. Inspect the repository and current Git status without overwriting existing changes. Begin implementation from the documented architecture. Add the toolchain, interoperability, schema golden-vector, process lifecycle and fault-injection checks alongside the relevant implementation components; report failures and propose versioned contract changes only when evidence shows the documented semantics cannot be met.
