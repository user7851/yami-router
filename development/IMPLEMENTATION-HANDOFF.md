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
- **Pure server runtime dispatch seam** (`crates/router-core/src/runtime.rs`): `ConnectRuntime` соединяет admission с body dispatch; correlation по invocation ID для Accepted/Started/OperationEvent/Terminal; lifecycle stages, strictly increasing (not necessarily contiguous) event sequence, output/event schema validation before enqueue, late-terminal/unknown invocation diagnostics and fatal envelope/protocol close. Per-call FIFO is bounded (default 4 MiB / 10,000 frames, configurable in runtime); charge is protobuf encoded size of full server frame; consumer drains via bounded pop. Sequence/output-mode/malformed-event/output-event-payload/capacity/invalid-terminal-semantics errors remain invocation-scoped; where call-level protocol/payload validation fails, a correlated terminal outcome is returned rather than silently dropping the stream. Stream overflow atomically fixes `failed + resource_exhausted + possibly_started` and preserves the accepted FIFO prefix. This is not stream I/O/e2e handler: client frames are not dispatched; route/event/runtime body families, transport sinks/backpressure and process lifecycle are absent.
- **Invocation lifecycle timing** (`crates/router-core/src/invocation.rs`): `InvocationTiming` принимает caller-owned monotonic `Instant`; cancel/deadline до dispatch дают known not-started, после dispatch запускает default 5s grace, expiry без terminal создаёт `unknown + possibly_started`; terminal immutable. Протестированы deadline/cancel races, exact boundary и overflow arithmetic. Это чистая state primitive, не timer/async scheduler и не полноценный concurrent race pipeline.
- **`crates/router-json-schema`**: собственный crate для строгого JSON parse, compile/validation профиля `router-json-schema-1`, local JSON Pointer refs, JCS/SHA-256 identity, binary64 semantics, resource limits и тестов/fuzz harness.
- **`crates/router-config`**: чистый typed startup parse/merge/validation с precedence, provenance, explicit Add/Replace без deep merge, path rules, secret-safe errors и immutable validated snapshot. Crate не выполняет I/O и side effects.

### Не реализовано — важно не переоценить готовность

- Нет исполняемого Router runtime, listener/client transport pipeline, gRPC/HTTP2 control stream, Linux UDS или remote TLS channel.
- Нет module process manager: запуск, readiness, stdout/stderr handling, process-tree shutdown, reconnect и generation drain.
- Handshake/descriptor — pure semantic validation, не сетевой handshake и не полная Ready admission pipeline; TLS, hostname verification, token delivery, credential resolution и revocation не реализованы.
- JSON Schema подключён в `router-core` на semantic API уровне: admission controller проверяет заголовки protobuf Ack/Ready frames, выполняет schema/descriptor/protocol admission и принимает Ready только с тем же generation. После Ready pure validators сверяют runtime envelopes; `ConnectRuntime` диспетчеризует ограниченные correlated server invocation lifecycle/event/terminal frames и валидирует JSON output/event до enqueue. Invocation-local sequence/event/schema failures дают корректный terminal, не закрывая gate; malformed envelope/correlation и connection state ошибки закрывают gate. Это всё ещё не сетевой stream handler, framing/I/O, bounded sink/backpressure или полная обработка всех body families.
- `router-config` не имеет утверждённой production file grammar/schema; не читает файлы/env, не разрешает credentials, не запускает процессы и не публикует config generations.
- Invocation lifecycle semantic primitive реализует deterministic monotonic deadline/cancellation-grace transition, first-terminal immutability и per-invocation bounded event FIFO; `ConnectRuntime` выдаёт lifecycle/terminal updates на cancel/deadline/grace, отображает stream overflow в `failed + resource_exhausted + possibly_started`, а call-level protocol/schema validation failures — в `failed + protocol_error/resource_exhausted + possibly_started`. Нет async timer/scheduler, реальной transport cancellation/flow control, cross-call fairness/global quotas или concurrent transport owner; это не end-to-end pipeline.
- Нет router-owned routing table/runtime/task/child manager, branch execution/join `all`/`any`, volatile event delivery, transfer data plane, model core/provider adapters, action authorization pipeline или observability runtime.
- Нет двух независимых non-Rust modules, cross-language end-to-end conformance, Linux/VM gate интегрированного состояния или production sign-off.
- MCP client/adapter ещё не реализован. Если MCP входит в целевой scope, реализовать собственный MCP integration по протоколу; GitHub-реализации можно использовать как источники кода по reuse policy, а не подключать SDK как router runtime.

## Проверки известного baseline

Для текущего semantic lifecycle diff в Windows-сессии выполнены:

После финальной переработки consumer-facing cancel/deadline и invocation-local error outcomes в локальной Windows-сессии прошли `cargo fmt --all -- --check`, `cargo test --workspace --locked` (config 18, core 61, JSON Schema 20 passed / 1 ignored, protocol 3; doc-tests passed), `cargo clippy --workspace --all-targets --locked -- -D warnings` и `git diff --check`. Это не Linux/VM или end-to-end conformance gate. Ignored schema test требует `ROUTER_JSON_SCHEMA_ES6_CORPUS`.

## Ближайшая очередь

Приоритеты MAIN находятся в `development/IMPLEMENTATION-PLAN.md`; актуальные технические шаги:

1. **Connect/runtime semantic slice.** Pure controller проверяет initial Ack/Ready, schema/generation admission, runtime client/server envelopes; `ConnectRuntime` dispatch-ит correlated server `Accepted`/`Started`/`OperationEvent`/`Terminal`, invocation lifecycle и ordered event sequence с schema validation JSON output/event. Unsupported body family возвращает explicit error; invalid runtime body/state закрывает gate. Следом: Connect stream I/O, client egress/correlation routing, bounded queues/sinks, остальной body dispatch и Linux process/UDS; end-to-end не заявлять до transport/runtime integration.
2. **Configuration/startup admission module.** Активный план: `development/IMPLEMENTATION-PLAN-CONFIGURATION-STARTUP.md`; матрица требований/API/gaps: `development/CONFIGURATION-STARTUP-REQUIREMENTS-MATRIX.md`. Завершены audit, read-only snapshot getters и первый typed descriptor/admission seam: snapshot строит per-module `DescriptorPolicy`/`ConnectAdmission`, а post-handshake validation проверяет identity/allowlist/route target capability. `ServingStartup` bundle добавлен и на финальном diff пройдены `router-core` (61) и `router-config` (20) профильные tests, workspace tests (все прошли, один ignored JSON-schema corpus test), fmt, Clippy `-D warnings` и diff check. `ServingStartup` теперь создаётся из snapshot + caller-supplied отдельного config-generation ID + точного набора Ready module generations после проверки identity/capability/route capability. Добавлен `PinnedExecution` lifetime/value seam поверх published bundle: он фиксирует invocation, config ID, snapshot и module generation Arcs. Generic `start_serving` с injected adapter и fake coverage реализован: preflight → sequential module admission → Ready fleet publication; partial failure вызывает cleanup. После текущего расширения route pin/schema admission прошли `router-config` (25), `router-core` (61), workspace tests (один существующий ignored JSON-schema corpus test), fmt, Clippy `-D warnings` и diff check; Linux/VM gate не запускался. `ServingStartup::admit_invocation` создаёт route-specific `PinnedRouteExecution` только для configured route с admitted target capability и input/output schemas; pin удерживает точные config/snapshot/module generation. Следующий шаг — подключить этот admission к router-owned dispatch gate, которого в текущем workspace ещё нет; process/transport lifecycle остаётся вне pure config crate. Presence operation input/output schemas проверяется у admitted generation, но operation version/media compatibility требует утверждённых contract fields и не выводится молча. Production file format, endpoint/process/TLS policy и secret provider остаются decision gates; не фиксировать их реализацией без согласования.
3. **Собственный transport/process vertical slice.** Сначала Linux child + UDS + readiness/handshake + process cleanup; затем remote TLS/TCP с hostname/certificate verification и token policy. До реализации определить seams и bounded backpressure. Использование/перенос upstream-кода — только с provenance/license review и локальными тестами по reuse policy.
4. **Полная invocation pipeline.** Чистые timing/cancellation grace, consumer-visible lifecycle updates, per-call bounded FIFO и overflow/protocol validation → invocation terminal реализованы локально; остаются cross-call fair scheduling/global quotas, transport cancellation/flow control и подключение к Connect stream handler. No replay после possible dispatch остаётся обязательным.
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

Начать следующий крупный модуль по `development/IMPLEMENTATION-PLAN-CONFIGURATION-STARTUP.md`: сначала сверить нормативные требования и существующий `router-config`, затем реализовывать только согласованные pure config/generation/startup admission seams. Не выбирать молча file format, endpoint/process/TLS policy или secret provider. Connect transport и Linux/VM process vertical slice остаются последующими отдельными блоками; не заявлять их готовность.
