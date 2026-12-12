# Handoff: актуальное состояние Router/Core

**Обновлено:** 2026-12-12. Этот документ — рабочая передача следующей технической сессии, а не утверждение о production readiness. Реализованные типы и библиотеки пока не образуют работающий Router runtime. Нормативную семантику менять только отдельным согласованным versioned change.

## Цель

Реализовать Rust Router/Core по `development/router-platform-specification.md` как native library в Python package, работающую in-process; внешние модули работают отдельными процессами или configured remote endpoints по опубликованному контракту. Bundled сторонние runtime-библиотеки допустимы в границах D-049 и `development/github-code-reuse-policy.md`; зрелые библиотеки можно использовать, когда это ускоряет функциональный путь и не нарушает контракт или ownership. Отдельно запускаемый обязательный Router daemon/service не нужен.

## Источники истины

1. Нормативная архитектура и семантика: `development/router-platform-specification.md`.
2. Wire IDL: `development/protocol/router_module.proto`; protobuf compatibility: `development/protocol/README.md`.
3. Schema semantics: `development/payload-schema-profile.md`.
4. Решения и их статус: `development/router-contract-decisions.md`.
5. Правила изучения/переноса кода: `development/github-code-reuse-policy.md`.
6. Реализационный статус и ближайшая очередь: `development/IMPLEMENTATION-PLAN.md` и связанные schema/config планы.
7. Другие proposal/review документы — supporting rationale/history. При конфликте применять нормативную спецификацию. Старый Python MVP не переносить и совместимость с ним не обеспечивать.

## Подтверждённые границы

- Rust Router/Core поставляется как native library внутри Python package и вызывается in-process через async Python API; отдельный Router daemon/service не требуется. Host владеет instance lifecycle, сценарием, выбором модели/provider, model loop, prompt/context и обработкой ошибок.
- Router предоставляет асинхронные execution/reliability primitives; один host может вести несколько изолированных runtime. Модули — отдельные процессы на разных языках либо заранее настроенные remote endpoints.
- MCP — optional external module, адаптирующий MCP servers в обычные operations общего module contract; MCP-specific protocol/discovery/routing отсутствует в Router. Host logic/context components формируют каталог и prompt.
- Local module process profile: Linux. Router instance инициирует соединение к remote endpoint с TLS/operator token; registration/discovery не поддерживаются.
- При закрытии host/native instance volatile work прекращается без resume/replay; exactly-once side effects не обещаются.
- Sandbox не является требованием текущей доверенной среды; это не отменяет process lifecycle и resource limits.
- Обычные логи не содержат payload/secrets по умолчанию.
- Для первой поставки целимся в Linux. Сторонние runtime-библиотеки по возможности собираются в native/Python package; не добавлять обязательные загрузки во время работы или отдельный Router service. Сохранять notices, когда этого требует лицензия; формальные SBOM/provenance процессы и security SLA не являются обязательными gates для личного проекта.

## Текущее состояние реализации

Ранее описанный baseline устарел относительно текущей незакоммиченной работы. Перед продолжением сверять `git status`, `git log` и фактический workspace; не выводить состояние ветки/проверок из этого документа без повторной проверки. Пользовательский untracked `opencode.jsonc` не менять.

Workspace содержит semantic crates (`router-core`, `router-protocol`, `router-json-schema`, `router-config`) и незавершённый `router-transport` slice; наличие crate не означает production-ready runtime.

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
- Нет router-owned routing table/runtime/task/child manager, branch execution/join `all`/`any`, volatile event delivery, transfer data plane, native Python binding/packaging или observability runtime. Model Core/provider adapters/action authorization pipeline не входят в новую архитектуру и не должны реализовываться в Router.
- Нет двух независимых non-Rust modules, cross-language end-to-end conformance, Linux/VM gate интегрированного состояния или production sign-off.
- MCP module ещё не реализован и остаётся необязательным отдельным компонентом; его можно планировать после базового Router/Python integration. Он не добавляет MCP-зависимостей или MCP-ветвей в Router.

## Проверки известного baseline

Для текущего semantic lifecycle diff в Windows-сессии выполнены:

После финальной переработки consumer-facing cancel/deadline и invocation-local error outcomes в локальной Windows-сессии прошли `cargo fmt --all -- --check`, `cargo test --workspace --locked` (config 18, core 61, JSON Schema 20 passed / 1 ignored, protocol 3; doc-tests passed), `cargo clippy --workspace --all-targets --locked -- -D warnings` и `git diff --check`. Это не Linux/VM или end-to-end conformance gate. Ignored schema test требует `ROUTER_JSON_SCHEMA_ES6_CORPUS`.

## Ближайшая очередь

Приоритеты MAIN находятся в `development/IMPLEMENTATION-PLAN.md`. Новая архитектура меняет будущую интеграцию и packaging, но не требует переписывать уже реализованные semantic crates. Актуальные технические шаги:

1. **Connect/runtime semantic slice.** Pure controller проверяет initial Ack/Ready, schema/generation admission, runtime client/server envelopes; `ConnectRuntime` dispatch-ит correlated server `Accepted`/`Started`/`OperationEvent`/`Terminal`, invocation lifecycle и ordered event sequence с schema validation JSON output/event. Unsupported body family возвращает explicit error; invalid runtime body/state закрывает gate. Следом: Connect stream I/O, client egress/correlation routing, bounded queues/sinks, остальной body dispatch и Linux process/UDS; end-to-end не заявлять до transport/runtime integration.
2. **Configuration/startup admission module.** Активный план: `development/IMPLEMENTATION-PLAN-CONFIGURATION-STARTUP.md`; матрица требований/API/gaps: `development/CONFIGURATION-STARTUP-REQUIREMENTS-MATRIX.md`. Завершены audit, read-only snapshot getters и первый typed descriptor/admission seam: snapshot строит per-module `DescriptorPolicy`/`ConnectAdmission`, а post-handshake validation проверяет identity/allowlist/route target capability. `ServingStartup` bundle добавлен и на финальном diff пройдены `router-core` (61) и `router-config` (20) профильные tests, workspace tests (все прошли, один ignored JSON-schema corpus test), fmt, Clippy `-D warnings` и diff check. `ServingStartup` теперь создаётся из snapshot + caller-supplied отдельного config-generation ID + точного набора Ready module generations после проверки identity/capability/route capability. Добавлен `PinnedExecution` lifetime/value seam поверх published bundle: он фиксирует invocation, config ID, snapshot и module generation Arcs. Generic `start_serving` с injected adapter и fake coverage реализован: preflight → sequential module admission → Ready fleet publication; partial failure вызывает cleanup. После текущего расширения route pin/schema admission прошли `router-config` (25), `router-core` (61), workspace tests (один существующий ignored JSON-schema corpus test), fmt, Clippy `-D warnings` и diff check; Linux/VM gate не запускался. `ServingStartup::admit_invocation` создаёт route-specific `PinnedRouteExecution` только для configured route с admitted target capability и input/output schemas; pin удерживает точные config/snapshot/module generation. Следующий шаг — подключить этот admission к router-owned dispatch gate, которого в текущем workspace ещё нет; process/transport lifecycle остаётся вне pure config crate. Presence operation input/output schemas проверяется у admitted generation, но operation version/media compatibility требует утверждённых contract fields и не выводится молча. Production file format, endpoint/process/TLS policy и secret provider остаются decision gates; не фиксировать их реализацией без согласования.
3. **Connect/runtime integration.** Завершить активный transport slice, затем связать config route admission с фактическим dispatch gate. По необходимости добавить Linux process/UDS, shutdown и remote TLS; не строить инфраструктуру заранее, если текущему рабочему сценарию она не нужна. Повторно использовать подходящие библиотеки по краткой reuse policy.
4. **Полная invocation pipeline.** Чистые timing/cancellation grace, consumer-visible lifecycle updates, per-call bounded FIFO и overflow/protocol validation → invocation terminal реализованы локально; остаются cross-call fair scheduling/global quotas, transport cancellation/flow control и подключение к Connect stream handler. No replay после possible dispatch остаётся обязательным.
5. **Runtime и routing.** Startup side effects после полной config validation; explicit route authorization, runtime/task/child handles, quotas, branch primitives `all`/`any`, failure/cancel/expiry semantics.
6. **Data plane и observability.** Volatile event acceptance, bounded transfer/digest/expiry/backpressure, secret-safe diagnostics/observability. Не реализовывать Model Core/provider adapters: model/provider loop и prompt/context принадлежат host logic.
7. **Python/native binding и packaging.** Спроектировать Rust library boundary, Python async API, event/status delivery, cancellation/shutdown, instance isolation/resource ownership, panic boundary и bundled dependency policy; затем добавить package build matrix и host integration tests.
8. **Рабочий Linux checkpoint.** Собрать и пройти основной пользовательский сценарий через Python host → in-process native Router → module; добавить package/build и интеграционные проверки, нужные для этой поставки. Расширенную interoperability/fault matrix делать по мере появления соответствующих потребностей, не задерживая базовый рабочий продукт.

Расширенные исчерпывающие schema matrices и длительные fuzz/conformance кампании отмечены как отдельные follow-up в профильных планах; не смешивать их статус с текущим runtime gap и не объявлять полную conformance без evidence.

## Проверка и рабочие ограничения для следующей сессии

1. Начать с `git status -sb`, `git log -1 --oneline` и сверки фактического дерева; сохранять все текущие изменения. Не менять пользовательский `opencode.jsonc`.
2. Не менять пользовательский `opencode.jsonc`.
3. Не менять протокольную семантику молча. При воспроизводимом противоречии зафиксировать нужное изменение.
4. Запускать релевантные проверки для изменённого блока; не запускать тяжёлые кампании без конкретной причины.

## Первое действие следующей сессии

Сначала сверить `git status -sb`, последний commit и текущий diff, затем продолжить активный bounded Connect transport slice по `development/IMPLEMENTATION-PLAN-CONNECT-TRANSPORT.md`. Не считать этот slice завершённым: проверить оставшиеся DoD пункты в его таблице и выбранный следующий шаг по текущему коду. Не менять пользовательский `opencode.jsonc`. После transport/config reconciliation планировать Linux UDS/process и remote TLS, затем Python/native binding/package work; не реализовывать Model Core/provider adapters в Router и не заявлять production readiness без Linux/VM и interoperability gates.
