# План реализации: invocation lifecycle и bounded streaming

**Статус:** завершён для semantic lifecycle/bounded streaming scope; transport, scheduler и Linux/VM integration остаются вне этого плана.
**Источники истины:** `development/router-platform-specification.md` §§4.1–4.2, 11–12; wire types — `development/protocol/router_module.proto`; ранее подтверждённые решения — `development/router-contract-decisions.md`.

## Цель

Развить текущий минимальный `InvocationLifecycle` в отдельный чистый модуль `router-core`, который владеет детерминированными переходами invocation, монотонным deadline/budget, cancellation grace и ограниченным event stream buffer. Это semantic/runtime primitive, а не transport handler: модуль не создаёт async tasks, не читает системные часы самостоятельно, не отправляет gRPC кадры и не делает retry/replay.

Результат должен позволять будущему Connect handler сериализовать конкурирующие terminal/cancel/deadline решения под одним owner и передавать module events потребителю только в пределах настроенной памяти.

## Нормативные правила — не менять

- Стадии: `created → queued → dispatched → accepted? → running? → terminal`; accepted/started могут отсутствовать.
- До dispatch cancel/deadline завершается известным outcome с `execution=not_started`. После dispatch cancellation отправляется best-effort; без terminal по окончании grace исход становится `unknown` с корректной cause и `possibly_started`.
- Первый валидный terminal outcome immutable. Поздние terminal диагностируются, но не заменяют результат.
- Повторная отправка уже dispatched invocation запрещена; модуль сам не реализует retries.
- Потоковая sequence должна строго возрастать, но не обязана быть непрерывной (подтверждённое решение D-046 / текущая реализация). После terminal events игнорируются/диагностируются согласно зафиксированному контракту.
- Per-call stream buffer ограничен 4 MiB; transport flow control остаётся обязанностью transport layer. Overflow не должен превращаться в неограниченную буферизацию и должен быть явно отображаем в `resource_exhausted`.
- Cancellation grace по базовому профилю — 5 секунд. Deadline на wire advisory; локальное решение принимает монотонный remaining budget/deadline.

## Файловая область

Основная реализация: `crates/router-core/src/invocation.rs` (или выделить соседний `invocation_runtime.rs`, если модуль lifecycle станет существенно больше), публичные exports в `crates/router-core/src/lib.rs`, unit/regression tests рядом с модулем. После интеграции обновить этот план, `development/IMPLEMENTATION-PLAN.md` и `development/IMPLEMENTATION-HANDOFF.md`.

Не редактировать пользовательский `opencode.jsonc`. Не менять IDL и нормативную спецификацию. Transport/process manager остаются вне этого блока. Для protobuf frame accounting добавлен прямой `prost` dependency в `router-core` (тот же protobuf runtime, что используется generated bindings).

## Предлагаемая модель API

Все решения времени делать через явные значения `Instant` от вызывающей стороны, не читать `SystemTime` внутри domain state machine. Это даёт единый monotonic clock domain и управляемые deterministic tests.

1. `InvocationTiming`: опциональный local monotonic deadline либо конечный remaining budget, cancellation grace; конструктор отвергает некорректные/нулевые ограничения там, где это запрещено профилем. Wire absolute timestamp не использовать как monotonic clock.
2. Расширить state machine операциями `queue`, единственным `dispatch`, `accept`, `start`, `request_cancel(now, reason)`, `observe_deadline(now)`, `observe_cancel_grace(now)` и `finish(outcome)`; каждое действие возвращает explicit disposition (applied/no-op/late/expired/cancel-pending) либо типизированную ошибку.
3. До dispatch cancellation/deadline применяет `failed` или `cancelled` + `not_started` в точном соответствии с §4.1/§12. После dispatch фиксирует cancellation request и grace deadline, но не выдаёт `cancelled` без подтверждённого terminal. По истечении grace без terminal выдаёт `unknown` с cause соответствующей причины и `possibly_started`.
4. Терминальный арбитраж выполняется методами одного `&mut` owner: состояние и terminal обновляются одной синхронной операцией. Не добавлять `Arc<Mutex<_>>`/lock policy в доменную библиотеку; будущий actor/handler должен владеть сериализацией.
5. Ввести `BoundedEventBuffer<T>`/stream buffer с явным byte charge от caller (или сериализуемого immutable event representation), счётчиками count/bytes, лимитом 4 MiB на call, FIFO drain и отказом до добавления элемента, если превышен byte/count budget. Не полагаться на размер Rust heap объекта как точную wire accounting. Правила, по которым transport определяет charge (serialized frame bytes включая envelope либо согласованная conservative charge), зафиксировать API и tests до интеграции.
6. Event acceptance проверяет stage, output mode и строго возрастающую sequence до enqueue. Duplicate/out-of-order sequence — invocation-level protocol error/outcome; sequence gap разрешён. После terminal новые события не принимаются.
7. Buffer consumer может освобождать byte budget по мере dequeue. Cancel/terminal/close определяют явное поведение оставшихся buffered events; не удалять уже принятые события неявно. Вопрос о drain-vs-discard в transport shutdown фиксируется отдельной политикой и пока вне этого блока; локальный буфер должен предоставить явные `drain`/`clear` операции.

## Этапы выполнения

### A. Уточнить границы API по контракту

- [x] Сверены §§4.1/12: до dispatch deadline — `failed + deadline + not_started`, pre-dispatch cancel — `cancelled + cancelled + not_started`; после dispatch cancel/deadline только инициирует grace, expiry без terminal — `unknown + possibly_started` с cause исходного сигнала. Grace начинается при локальной обработке cancel/deadline.
- [x] Переполнение bounded stream buffer не принимает новый event, сохраняет принятый FIFO prefix и атомарно формирует invocation terminal `failed + resource_exhausted + possibly_started` в semantic runtime seam.
- [x] Дублированная/out-of-order sequence, неподходящий output mode, malformed event и невалидный output/event schema завершают только конкретную dispatched invocation с корректным `protocol_error` (payload validation resource budget → `resource_exhausted`); FIFO prefix сохраняется. Generation gate остаётся готовым. Невалидный envelope, malformed correlation ID и неподдержанные framing/state ошибки закрывают gate.
- [x] Существующие правила `Started` без `Accepted`, unknown ID, duplicate progress и late terminal сохранены. Deadline/cancel/grace seam в `ConnectRuntime` возвращает consumer-facing `InvocationUpdate`, включая сформированный terminal при grace expiry.

### B. Timing/cancellation state machine

- [x] Добавлены `InvocationTiming`, `CancellationReason`, typed action dispositions, deadline и grace state; wall clock не читается, тесты передают явный `Instant`.
- [x] Реализованы pre-dispatch cancellation/deadline и post-dispatch cancellation/deadline/grace expiry; используется checked monotonic time arithmetic.
- [x] Первый terminal остаётся immutable; повторный cancel не сдвигает grace deadline; deadline/cancel после terminal — no-op.
- [x] Добавлены deterministic tests на deadline boundary, grace boundary, known-not-started до dispatch и unknown/possibly-started после dispatch.
- [x] Расширена deterministic race матрица: terminal до deadline/grace, deadline при уже идущем cancellation (первый cancel reason и grace deadline сохраняются), повторная pre-dispatch cancel и checked overflow `Instant + Duration` без частичного изменения state.

### C. Bounded ordered event buffering

- [x] Добавлен FIFO `BoundedEventBuffer<T>` с отдельным byte charge, count/bytes counters, explicit drain (`pop`) и `clear`; default на invocation — 4 MiB / 10,000 событий.
- [x] Capacity и sequence проверяются до queue, accounting и lifecycle mutation; rejected enqueue leaves accepted queue/accounting/sequence unchanged. Sequence violation then applies explicit invocation protocol terminal as specified.
- [x] Sequence gap разрешён; duplicate/out-of-order завершает invocation protocol error, не меняя уже принятую FIFO очередь; dequeue освобождает bytes; post-terminal admission блокируется.
- [x] `ConnectRuntime` считает charge как protobuf encoded size полного server frame и выдаёт consumer-facing buffered event только после schema validation и успешного enqueue. Сырой event доступен через bounded FIFO pop.
- [x] Добавлены тесты exact byte ceiling / one-byte overflow, capacity release и runtime frame-to-buffer overflow с применением resource-exhausted terminal.
- [x] Интегрировать buffer policy с semantic scheduler seam: переполнение event enqueue атомарно завершает invocation как `failed + resource_exhausted + possibly_started`, сохраняет принятый FIFO prefix, generation остаётся готовой. В runtime добавлена настраиваемая per-call byte/count квота (default 4 MiB / 10,000). Глобальная fairness/quota не входит в scope.

### D. Интеграция semantic seam

- [x] Существующий `ConnectRuntime` получил registration с timing, lifecycle observer/cancel/grace seam и bounded event pop/count/bytes API; async/network I/O не добавлялись.
- [x] Invocation-local sequence, malformed event, output-mode, schema/payload semantic and stream-capacity errors resolve to correlated call terminal (protocol/resource outcome); malformed envelope/correlation framing and invalid connection-level state remain gate-fatal.
- [x] Проверена пригодность синхронного owner API для будущего bidi-stream handler без async runtime dependency.
- [x] Отделена некорректная terminal semantics известной invocation (call-level `InvalidTerminalSemantics`) от malformed envelope/correlation framing. Добавлен regression test, подтверждающий, что invalid terminal не закрывает generation и не фиксирует terminal state.
- [x] Зафиксировано и покрыто тестом: отсутствующий/некорректный invocation correlation ID — `InvalidInvocationId` и generation gate closes (body correlation integrity failure). Невалидная terminal semantic value при уже корректной invocation ID остаётся call-level и не закрывает generation.

### E. Validation и handoff

- [x] `cargo fmt --all -- --check`
- [x] `cargo test -p router-core --locked` — 54 passed.
- [x] `cargo test --workspace --locked` — config 18, core 54, JSON Schema 20 passed / 1 ignored (требуется `ROUTER_JSON_SCHEMA_ES6_CORPUS`), protocol 3; doc-tests passed.
- [x] `cargo clippy --workspace --all-targets --locked -- -D warnings`
- [x] После финальных lifecycle update и call-level error mapping повторены `cargo fmt --all -- --check`, `cargo test --workspace --locked` (config 18, core 61, JSON Schema 20 passed / 1 ignored, protocol 3; doc-tests passed), Clippy workspace all-targets `-D warnings` и `git diff --check`.
- [x] Проверено, что пользовательский untracked `opencode.jsonc` не затронут и не staged.
- [x] Обновлены статусы/ограничения в плане и handoff; transport/e2e/Linux/VM/production readiness не заявляются.

## Acceptance criteria

- Все state/timing решения детерминированы входным `Instant`; нет скрытого чтения wall clock и sleep в тестах.
- До dispatch отмена/deadline — known not-started; после dispatch запрос отмены не ложно объявляет terminal cancellation; истечение grace без terminal — immutable unknown/possibly-started.
- Ровно один dispatch и один применённый terminal; поздние исходы не переписывают результат.
- FIFO buffer никогда не превышает настроенный per-call byte/count limit; отказ не мутирует queue, sequence или accounting; dequeue освобождает ресурс.
- Sequence строго возрастает, но gap допустим; события после terminal не выдаются потребителю.
- Schema validation выполняется перед принятием JSON event; отдельная invocation ошибка не должна необоснованно уничтожать generation.
- Workspace gates проходят; оставшиеся ограничения и transport integration описаны явно.

## Явно вне scope

- gRPC `Connect` implementation, network I/O, framing, channel/stream flow control.
- Cross-invocation fairness/scheduler, global queue quota и admission лимиты активных calls.
- Client egress correlation/routing и server-originated `RouteRequest`, events, runtime/task/branch body families.
- Linux child process/UDS, remote TLS, credentials, reconnect, shutdown/process tree.
- Runtime/task manager, route authorization, retries, durable state, replay, model loop.
- Нормативные изменения. Если обнаружится необходимость изменить контракт, остановить реализацию этого поведения и подготовить отдельное versioned proposal.

## Текущее состояние

- Semantic lifecycle/bounded streaming slice завершён и прошёл локальные workspace gates; изменения в рабочем дереве, пока не закоммичены.
- Baseline: `13c2307` (`Add schema admission and connect runtime dispatch`), `main` синхронизирован с `origin/main` на момент начала работ.
- Оставшийся scope: настоящий async transport cancellation/backpressure, cross-invocation fairness/global quotas и Connect stream/process integration — за пределами этого semantic lifecycle блока. Linux/VM integration gate остаётся обязательным для последующей transport готовности.
- Пользовательский untracked `opencode.jsonc` оставлен без изменений.
