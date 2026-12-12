# Handoff: актуальное состояние Router/Core

**Обновлено:** 2026-12-12. Этот документ — рабочая передача следующей технической сессии, а не утверждение о production readiness. Реализованные типы и библиотеки пока не образуют работающий Router runtime. Нормативную семантику менять только отдельным согласованным versioned change.

## Цель

Реализовать Rust Router/Core по `development/router-platform-specification.md`: собственное ядро и собственные runtime-компоненты; внешние модули работают отдельными процессами или configured remote endpoints по опубликованному контракту. Использовать зрелые проекты GitHub как источник кода для сокращения крупных объёмов реализации: изучать, проверять лицензию/provenance и переносить подходящие алгоритмы/блоки внутрь собственных компонентов. Не подключать чужие SDK, библиотеки, frameworks или программы как runtime-компоненты. Следовать `development/github-code-reuse-policy.md`.

## Источники истины

1. Нормативная архитектура и семантика: `development/router-platform-specification.md`.
2. Wire IDL: `development/protocol/router_module.proto`; protobuf compatibility: `development/protocol/README.md`.
3. Schema semantics: `development/payload-schema-profile.md`.
4. Решения и их статус: `development/router-contract-decisions.md`.
5. Правила изучения/переноса кода: `development/github-code-reuse-policy.md`.
6. Реализационный статус и ближайшая очередь: `development/IMPLEMENTATION-PLAN.md` и связанные schema/config планы.
7. Другие proposal/review документы — supporting rationale/history. При конфликте применять нормативную спецификацию. Старый Python MVP не переносить и совместимость с ним не обеспечивать.

## Подтверждённые границы

- Rust ядро и router; внешние modules — отдельные процессы на разных языках либо заранее настроенные remote endpoints.
- Local process profile: Linux. Remote module: router инициирует соединение к configured endpoint с TLS и operator token; registration/discovery не поддерживаются.
- Router предоставляет execution/reliability primitives; предметную логику и workflow orchestration реализуют modules. В router нет domain workflow DSL/engine.
- Прямые module routes не вызывают модель автоматически. Model adapters — собственные сменные Rust-компоненты; Model Core владеет model loop и action handoff.
- Base profile: clean failure при router crash, без resume/replay; volatile runtime/task/event state; no exactly-once claim.
- Sandbox не является требованием текущей доверенной среды; это не отменяет process lifecycle и resource limits.
- Обычные логи не содержат payload/secrets по умолчанию.
- Сторонний код разрешено исследовать и переносить только с проверкой лицензии/provenance, адаптацией к контракту и собственными тестами. Закреплённые build-time code generators допустимы отдельно; runtime dependency не подразумевается.

## Текущее состояние реализации

Последнее проверенное состояние репозитория — `main`, `HEAD 4f3dfc7` (`Add router core schema and config foundations`), на 11 коммитов впереди `origin/main`. Это фактический baseline для продолжения, но перед работой повторно проверить `git status` и историю. Пользовательский untracked `opencode.jsonc` не менять.

В workspace присутствуют четыре crates: `router-core`, `router-protocol`, `router-json-schema`, `router-config`.

### Уже реализовано

- **`crates/router-protocol`**: generated Protobuf/gRPC bindings из собственного IDL через закреплённые build-time `prost`/`tonic` codegen инструменты; descriptor/wire regression tests. Это bindings и compile-time generation, не законченный transport runtime.
- **`crates/router-core`**: opaque/typed IDs и causal context; outcome/cause/execution semantics и domain↔wire mapping; protocol version range negotiation; descriptor identity/capability/extension checks; immutable validated handshake snapshot и generation-bound Ready check; минимальная invocation lifecycle с одним dispatch и неизменяемым первым terminal.
- **Schema/generation admission seam** (`crates/router-core/src/schema.rs`): generation-scoped immutable `GenerationSchemas`; protobuf descriptor and `HandshakeAck` conversion; `ConnectAdmission` принимает initial Ack/Ready server frames, проверяя заголовки, protocol, connection generation, state order и matching Ready. После Ready runtime client/server envelope validators запрещают повторный handshake и проверяют protocol/message/generation IDs; malformed envelopes закрывают gate. `dispatch_validated`/`validate_then_accept` защищают semantic callbacks.
- **Pure server runtime dispatch seam** (`crates/router-core/src/runtime.rs`): `ConnectRuntime` соединяет admission с body dispatch; correlation по invocation ID для Accepted/Started/OperationEvent/Terminal; lifecycle stages, строго возрастающая (без требования contiguous) event sequence, output/event payload schema validation до выдачи update, диагностики late terminal и unknown invocation, fatal protocol error close. По решению пользователя неизвестные invocation ID отбрасываются с диагностикой без закрытия generation; повторы Accepted/Started не меняют lifecycle; первый валидный terminal immutable, поздние terminal только диагностируются. Это не stream I/O и не e2e handler: client frames не dispatch-ятся; route/event/runtime body families, bounded queues, sinks/backpressure, deadlines/cancel, gRPC Connect handler и process lifecycle отсутствуют.
- **`crates/router-json-schema`**: собственный crate для строгого JSON parse, compile/validation профиля `router-json-schema-1`, local JSON Pointer refs, JCS/SHA-256 identity, binary64 semantics, resource limits и тестов/fuzz harness.
- **`crates/router-config`**: чистый typed startup parse/merge/validation с precedence, provenance, explicit Add/Replace без deep merge, path rules, secret-safe errors и immutable validated snapshot. Crate не выполняет I/O и side effects.

### Не реализовано — важно не переоценить готовность

- Нет исполняемого Router runtime, listener/client transport pipeline, gRPC/HTTP2 control stream, Linux UDS или remote TLS channel.
- Нет module process manager: запуск, readiness, stdout/stderr handling, process-tree shutdown, reconnect и generation drain.
- Handshake/descriptor — pure semantic validation, не сетевой handshake и не полная Ready admission pipeline; TLS, hostname verification, token delivery, credential resolution и revocation не реализованы.
- JSON Schema подключён в `router-core` на semantic API уровне: admission controller проверяет заголовки protobuf Ack/Ready frames, выполняет schema/descriptor/protocol admission и принимает Ready только с тем же generation. После Ready pure validators сверяют runtime envelopes; `ConnectRuntime` диспетчеризует ограниченные correlated server invocation lifecycle/event/terminal frames и валидирует JSON output/event до consumer-facing update. Некорректный body/state закрывает gate. Это всё ещё не сетевой stream handler, framing/I/O, bounded sink/backpressure или полная обработка всех body families.
- `router-config` не имеет утверждённой production file grammar/schema; не читает файлы/env, не разрешает credentials, не запускает процессы и не публикует config generations.
- Invocation lifecycle — минимальный локальный тип: нет deadlines, cancellation grace, concurrent race linearization, multiplexed stream ordering, bounded queues, transport cancellation и retry orchestration.
- Нет router-owned routing table/runtime/task/child manager, branch execution/join `all`/`any`, volatile event delivery, transfer data plane, model core/provider adapters, action authorization pipeline или observability runtime.
- Нет двух независимых non-Rust modules, cross-language end-to-end conformance, Linux/VM gate интегрированного состояния или production sign-off.
- MCP client/adapter ещё не реализован. Если MCP входит в целевой scope, реализовать собственный MCP integration по протоколу; GitHub-реализации можно использовать как источники кода по reuse policy, а не подключать SDK как router runtime.

## Проверки известного baseline

В текущей Windows-сессии после текущих runtime-dispatch изменений выполнены:

- `cargo test -p router-core --locked` — 52 passed. Полные workspace gates повторить для текущего diff ниже.
- `cargo fmt --all -- --check` — успешно.
- `cargo clippy --workspace --all-targets --locked -- -D warnings` — успешно.
- `git diff --check` — успешно; Git может выводить предупреждения о LF→CRLF.

Это локальные Windows проверки, не Linux/VM или end-to-end conformance gate. Ignored schema test требует отдельно заданный `ROUTER_JSON_SCHEMA_ES6_CORPUS`.

## Ближайшая очередь

Приоритеты MAIN находятся в `development/IMPLEMENTATION-PLAN.md`; актуальные технические шаги:

1. **Connect/runtime semantic slice.** Pure controller проверяет initial Ack/Ready, schema/generation admission, runtime client/server envelopes; `ConnectRuntime` dispatch-ит correlated server `Accepted`/`Started`/`OperationEvent`/`Terminal`, invocation lifecycle и ordered event sequence с schema validation JSON output/event. Unsupported body family возвращает explicit error; invalid runtime body/state закрывает gate. Следом: Connect stream I/O, client egress/correlation routing, bounded queues/sinks, остальной body dispatch и Linux process/UDS; end-to-end не заявлять до transport/runtime integration.
2. **Config production schema/API.** Разобрать `development/STARTUP-CONFIG-SCHEMA-QUESTIONS.md`; согласовать только поля/семантику, подтверждённые нормативной спецификацией. Определить связь validated snapshot с module descriptors, generation IDs, credential-reference checks и порядком admission до side effects.
3. **Собственный transport/process vertical slice.** Сначала Linux child + UDS + readiness/handshake + process cleanup; затем remote TLS/TCP с hostname/certificate verification и token policy. До реализации определить seams и bounded backpressure. Использование/перенос upstream-кода — только с provenance/license review и локальными тестами по reuse policy.
4. **Полная invocation pipeline.** Deadline/budget propagation, cancellation grace, stream ordering, bounded queues, deterministic concurrent race tests, immutable terminal transition и no replay after possible dispatch; подключить к transport.
5. **Runtime и routing.** Startup side effects после полной config validation; explicit route authorization, runtime/task/child handles, quotas, branch primitives `all`/`any`, failure/cancel/expiry semantics.
6. **Данные и модель.** Volatile event acceptance, bounded transfer/digest/expiry/backpressure; собственный Model Core и adapter seams с explicit per-turn action allowlist; secret-safe diagnostics/observability.
7. **Production/interoperability checkpoint.** Два независимых non-Rust module clients, language-neutral golden fixtures, UDS/TLS/process-tree/fault-injection checks и общий fmt/test/Clippy gate. Linux/VM validation остаётся обязательной перед заявлением готовности.

Расширенные исчерпывающие schema matrices и длительные fuzz/conformance кампании отмечены как отдельные follow-up в профильных планах; не смешивать их статус с текущим runtime gap и не объявлять полную conformance без evidence.

## Проверка и рабочие ограничения для следующей сессии

1. Начать с `git status -sb`, `git log -1 --oneline` и сверки фактического дерева; сохранять все текущие изменения. Не менять пользовательский `opencode.jsonc`.
2. Не коммитить/не пушить, не менять VM/Settings и не использовать чужие worktrees без отдельного поручения пользователя.
3. Перед переносом кода GitHub оформить карточку `development/code-provenance/` по `development/github-code-reuse-policy.md`: immutable upstream revision, точные файлы/символы, лицензия/notices, адаптация, исключённые части, собственные тесты и сопровождение.
4. Не менять протокольную семантику молча. При воспроизводимом противоречии подготовить конкретный versioned change proposal.
5. На каждом законченном блоке запускать подходящие минимальные тесты; перед интеграционным/Linux checkpoint повторить workspace fmt/test/Clippy и `git diff --check`.

## Первое действие следующей сессии

Продолжить Connect transport vertical slice: реализовать gRPC `Connect` stream handler, который прогоняет frames через admission/runtime semantics, добавляет client egress/correlation routing и bounded ingress/egress queues/sinks. Затем — Linux child + UDS readiness/cleanup в доступной Linux/VM среде. Текущий tree содержит pure server invocation dispatch, но не network I/O, все body families, sink/backpressure или process lifecycle; Linux/VM gate обязателен перед общим checkpoint. Не менять нормативную семантику и не подключать сторонний runtime crate.
