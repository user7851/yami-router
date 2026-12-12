# План реализации модуля: Connect transport

**Статус:** реализация начата, DoD не достигнут. Это рабочий план, а не изменение нормативного протокола или утверждение production readiness.

## Текущий прогресс (2026-12-12)

| Этап | Статус | Что сделано / что осталось |
|---|---|---|
| A. API и bounded resource model | В основном реализовано; gate не закрыт полностью | Добавлен `router-transport` с типизированными командами/событиями/ошибками и finite defaults: 4 MiB frame, 64 / 8 MiB outbound, 64 / 8 MiB inbound, 64 active invocations. Добавлены redacted gRPC status categories. Byte charge runtime updates включает payload/schema/data parts и diagnostics; остаются проверки точной модели protobuf-vs-domain memory, resource ownership и overflow semantics. |
| B. Outbound Connect path | Частично реализовано | Есть injected tonic client, первый handshake frame, `Invoke`/`Cancel`/`Shutdown`, Ready barrier и registration до enqueue/видимости frame writer-у. Enqueue повторно сверяет закрытие под общим lock; после close команда получает `QueueClosed`. Завершённый invocation больше не принимает Cancel. In-process проверены Ready barrier, register-before-send, duplicate IDs, Cancel frame, unknown/late Cancel и out-of-order correlation нескольких calls. Тестами проверены слишком большой outbound frame (без registration/enqueue), отмена producer-а, ожидающего byte budget, конкурентная отправка distinct invocation и peer failure после фактического получения кадров (terminal unknown). Добавлен конкурентный send-vs-join тест на 32 invocation с проверкой согласованности registration/enqueue result. Не доказаны saturation очереди по count, локальная ошибка writer до/во время фактической доставки и полная no-replay матрица. |
| C. Inbound path/runtime updates | Частично реализовано | Server frames проходят через `ConnectRuntime`; runtime updates ограничены очередью по count/bytes. При transport loss активные invocation terminalize-ятся как `unknown + transport_lost + possibly_started` до failure. In-process проверены status, malformed envelope, oversized frame, несколько invocation/out-of-order correlation, fatal/nonfatal ProtocolError и failure ordering. Late/unknown и полная delivery-preservation/backpressure матрицы не завершены. |
| D. Driver lifecycle/concurrency | Частично реализовано | Добавлена cancellation watch-координация: dropping session или `join` сигнализируют отмену; connect/handshake/read ожидают cancellation, явная отмена writer закрывает input. Handshake timeout настраиваемый (15 секунд по умолчанию). `join` закрывает receiver и отменяет driver; inbound byte-budget и event-queue waits теперь также наблюдают receiver closure/cancellation. Outbound command admission разделён на data и резервированный control lane: Cancel/Shutdown имеют отдельные frame/byte permits и не могут быть вытеснены data-квотой. Ограничение совокупно остаётся `outbound_frames` / `outbound_bytes`; для control-path резервируется один frame и 25% byte budget (при `outbound_frames < 2` config отвергается). Проверен Cancel при занятых data slots. send-vs-join проверен 32-call race test; ещё не покрыты saturation под нагрузкой, reader/writer fault races, обычная cancellation terminalization и отсутствие detached task/leak при внешнем runtime shutdown. |
| E. Проверки, тесты, документация | Частично выполнено | 26 профильных transport tests, включая receiver-close backpressure, `join` под inbound/outbound backpressure и send-vs-join гонкой, отдельный control capacity для Cancel при занятой data lane, oversized outbound frame admission, конкурентные duplicate/distinct Invoke и проверку, что сбой peer terminalize-ит все уже отправленные вызовы как unknown / transport_lost / possibly_started до failure event. Для текущего среза прошли `cargo test -p router-transport --locked --offline`, профильный Clippy с `-D warnings`, `cargo fmt --all -- --check` и `git diff --check`; полный workspace прогон после текущих изменений пропущен ради экономии времени (предыдущий workspace прогон был зелёным до них). Один внешний JSON Schema ES6 corpus test остаётся намеренно ignored при отсутствии corpus. Lifecycle/send-close races и полная delivery-preservation матрица остаются открыты. README отражает текущий ограниченный статус. |

**Итог:** ни один gate A–E нельзя считать полностью закрытым; это незавершённый integration slice, не production-ready transport. Есть начальное in-process gRPC покрытие, однако не реализовано и/или не доказано полное покрытие failure/backpressure, correlation и lifecycle race matrix. Текущий зелёный профильный тест не закрывает DoD.

## Цель

Связать существующие `router_core::ConnectAdmission` и `ConnectRuntime` с двунаправленным gRPC `ModuleLink.Connect` из собственного IDL. Получить ограниченный по памяти, тестируемый transport seam для уже установленного канала: передача router → module, приём module → router, корреляция ответов и доставка runtime updates потребителям.

Важное направление RPC: router — gRPC client, module — server. Следовательно, задача не в создании входящего router-side Connect server handler. Реальная настройка/установка защищённого канала и жизненный цикл module остаются отдельным слоем.

## Нормативные источники и ограничения

- Wire/API: `development/protocol/router_module.proto`, service `ModuleLink.Connect`.
- Семантика: `development/router-platform-specification.md`, в частности §§2–4, 8–9, 11–12 и 14.
- Реализация семантики: `crates/router-core/src/schema.rs`, `crates/router-core/src/runtime.rs`, `crates/router-core/src/invocation.rs`.
- Bindings: `crates/router-protocol`; generated Protobuf/gRPC bindings не являются источником семантики.
- Политика upstream reuse: `development/github-code-reuse-policy.md`.

Не менять IDL/нормативную семантику в рамках этого плана. Не обещать replay dispatched invocation; потеря соединения после возможной отправки не доказывает, что target не исполнил запрос. Не логировать payload или секреты.

## Границы этапа

### В scope

- Один владелец/driver на одну уже установленную `Connect`-сессию и module generation.
- Передача handshake и router-originated `ClientFrame` в stream; приём `ServerFrame` и обработка через admission/runtime семантику.
- Регистрация invocation до отправки, выдача outbound frames потребителю, корреляция module-originated `Accepted`, `Started`, `OperationEvent`, `Terminal`, а также изоляция неизвестных/дублированных invocation согласно спецификации.
- Ограниченные ingress/egress буферы и явное поведение при заполнении/закрытии каналов; никакого неограниченного накопления сообщений.
- Преобразование завершения/ошибки stream в connection-generation failure и call outcomes с правильной execution knowledge; отсутствие автоматического повторного dispatch.
- Deterministic tests через тестовый duplex gRPC transport/in-process service и независимые unit tests для очередей/корреляции.

### Вне scope

- Установка канала и connector policy: Linux UDS, child launch/readiness/process-tree cleanup, remote TLS/TCP, hostname verification, token/secret resolution и rotation.
- `Transfer` data plane, `Health`, listener, router-wide scheduler, route authorization и runtime/config publication gate.
- Live reload/reconnect/backoff, resume/replay, durable queues, гарантия exactly-once, новая policy при устойчивом потоке неизвестных IDs.
- Добавление новых wire message kinds или семантики для неподдерживаемых body families. Поддерживаемые тела должны соответствовать текущему IDL и утверждённому контракту; остальные не должны молча игнорироваться.

## Решения Gate A (локальные transport defaults)

Распределение конечных лимитов для этого bounded slice зафиксировано до реализации:

| Ресурс | Лимит transport | Владелец / поведение при заполнении |
|---|---:|---|
| gRPC control frame | 4 MiB encoded (нормативный §11) | До enqueue; больше лимита — `FrameTooLarge`, без отправки |
| Outbound очередь | 64 frames и 8 MiB суммарно | FIFO; общий предел сохраняется. Один frame и 25% byte budget зарезервированы под control (`Cancel`/`Shutdown`), data-path имеет оставшиеся slots/bytes; producers ждут свободного места с backpressure; закрытие — typed closed error |
| Inbound delivery | 64 updates и 8 MiB суммарно | FIFO, сериализованный runtime mutator; reader ждёт consumer, не drop-ит terminal/error |
| Активные invocation | 64/module (нормативный §11) | Проверка до регистрации; overflow — typed capacity error |
| Runtime consumer | один receiver на driver | Fan-in дополнительных подписчиков не поддерживается; медленный/закрытый consumer создаёт backpressure/останавливает session явно |
| Invocation event buffers | 10,000 событий и 4 MiB/call (нормативный §11) | Остаются владельцем `ConnectRuntime`; transport не копирует per-call очередь повторно |

Byte charges — protobuf `encoded_len()` для frame и ограниченный безопасный вес для runtime update; при невозможности корректно оценить update используется frame charge, который передаётся рядом с результатом обработки. Данные не логируются. Один driver future владеет `ConnectRuntime` и изменяет его последовательно; `Arc<Mutex<...>>` не нужен. Любая доставка в consumer ограничена и ожидаема. Send failure после начала записи классифицируется как possibly-dispatched и никогда не запускает replay. EOF и gRPC status — отдельные safe transport failures; protocol/runtime error не содержит payload. Единственный handshake frame допускается до Ready; invocation/cancel/shutdown до Ready отклоняются.

## Архитектурный seam

Добавлять transport integration отдельным модулем/crate (рабочее имя — `router-transport`), не расширять `router-config` и не помещать сетевой I/O внутрь `router-core`.

Предлагаемое разделение ответственности:

1. **Connection driver:** владеет одной bidirectional RPC, её generation и двумя направлениями потока; управляет завершением/cancellation задач без detached background work.
2. **Outbound admission/queue:** получает уже проверенные router-команды/кадры, ограничивает bytes и count до enqueue и передаёт их writer-у. Регистрация invocation в runtime должна завершиться до того, как frame станет видим transport writer-у.
3. **Inbound processor:** проверяет каждый полученный frame через `ConnectRuntime`; выдаёт типизированные runtime updates потребителю и не обходит schema/generation admission.
4. **Per-invocation delivery:** сохраняет существующую per-call FIFO/count/byte bounded семантику; transport очередь также ограничена. Не дублировать данные в нескольких неограниченных буферах.
5. **Failure mapping:** EOF, gRPC status, malformed frame и queue overflow различать. После возможной отправки активные calls без валидного terminal завершаются как `unknown + possibly_started` по правилам спецификации; корректный terminal остаётся неизменяемым. Один call-level semantic error не должен без контрактного основания закрывать всю connection.

На этапе проектирования проверить ownership `ConnectRuntime`: один сериализованный mutator/driver должен владеть его изменением либо выбранная схема синхронизации должна быть описана и протестирована. Не вводить `Arc<Mutex<...>>` автоматически без подтверждённой необходимости.

## Этапы работ

### A. Уточнить API и bounded resource model

- Инвентаризировать generated client stream API, существующие runtime update/error types, config limits и IDL body families.
- Определить публичные transport команды, входные события, stream handle и lifecycle/error API без утечки tonic-specific типов в core.
- Зафиксировать отдельные конечные лимиты ingress/egress: frame bytes, queued frames/bytes, active invocation count и fan-in потребителей. Использовать утверждённые базовые ограничения спецификации; если точное распределение лимитов между уровнями не следует из контракта, сделать локальное решение явным в этом плане/реализации, не менять wire semantics.
- Определить, как backpressure распространяется к producers и что происходит при закрытом/медленном consumer. Не дропать event/terminal молча.
- Зафиксировать gRPC status → safe transport failure mapping и правила redaction.

**Gate A:** интерфейс и resource/failure таблица описаны до реализации; неопределённые контрактные вопросы не подменены предположениями.

### B. Outbound Connect path и invocation correlation

- Открывать generated `ModuleLink.Connect` только по переданному готовому channel/client seam; пока без connector, TLS/UDS или process manager.
- Передавать первый handshake как protocol требует; не допускать обычных runtime commands до успешного `Ready`.
- Реализовать команду отправки invocation/cancel/shutdown и поддерживаемых router-originated messages, которые нужны этому bounded slice.
- Сначала зарегистрировать invocation в `ConnectRuntime`, затем разрешить writer-у отправить кадр; duplicate IDs и not-ready должны давать typed error без отправки.
- Учитывать protobuf frame encoded size и limits до enqueue; закрытая очередь/stream возвращает ошибку вызывающему слою.
- Не выполнять retry/replay при ошибке send или reconnect; сохранить факт, могла ли отправка начаться.

**Gate B:** tests доказывают ready barrier, register-before-send, duplicate rejection, bounded queue behavior и no-replay.

### C. Inbound Connect path и runtime updates

- Читать `ServerFrame` последовательно и направлять handshake/Ready/runtime frames в admission/runtime без обходных путей.
- Сохранять correlation по `(connection_generation, invocation_id)`; неизвестные и повторные progress/terminal обрабатывать согласно §4.1 спецификации.
- Публиковать heartbeat/shutdown/protocol diagnostics и invocation updates в bounded consumer path; payload не включать в diagnostics.
- Разделять invocation-local protocol/schema errors и connection-fatal envelope/state errors на основании существующих core types и нормативного контракта.
- На EOF/status failure завершать активные calls без terminal outcome корректной категорией `transport_lost`/`unknown + possibly_started`; не заменять уже принятый terminal.

**Gate C:** scripted server покрывает handshake, события в нескольких invocation, out-of-order между независимыми calls, late/unknown frames, fatal/nonfatal error, EOF и consumer backpressure.

### D. Driver lifecycle и concurrency

- Реализовать координацию reader/writer и shutdown так, чтобы завершение одной стороны отменяло/закрывало другую, ошибки не терялись, а join завершал все задачи.
- Добавить bounded control path для cancel/shutdown, чтобы насыщение event data не блокировало обязательное управление; приоритет control traffic не должен менять порядок сообщений, для которого контракт требует порядок.
- Разделить stream transport status и semantic `TerminalOutcome`; не выдавать transport status за module terminal.
- Не добавлять таймеры/reconnect/process cleanup в этот слой без отдельного design gate.

**Gate D:** тесты гонок send-vs-close, reader failure, writer failure, concurrent invocation, shutdown, no detached task/leak; Rust tasks/locks не удерживаются через медленный downstream без явно ограниченного ожидания.

### E. Проверки и локальная документация

- Unit tests: bounded queues exact capacity/overflow, frame byte charge, enqueue cancellation, duplicate registration, terminal preservation, failure mapping и redaction.
- In-process gRPC integration tests: handshake/Ready, bidirectional traffic, несколько вызовов, sequence/event forwarding, cancellation frame, peer close, oversized frame и status errors.
- Проверить wire compatibility: без изменения собственного IDL — generated bindings compile и существующие descriptor/wire golden tests проходят.
- Финальные gates: `cargo fmt --all -- --check`, профильные transport/core/protocol tests и `cargo test --workspace --locked --offline`, `cargo clippy --workspace --all-targets --locked --offline -- -D warnings`, `git diff --check`.
- Отдельно указывать, что Linux/VM UDS/TLS/process и cross-language conformance ещё не проверены; они не доказываются in-process tests.

**Gate E / DoD:** весь локальный набор проходит, resource bounds и failure mapping задокументированы, нет неограниченных очередей/автореплея, а runtime status описан без заявления production readiness.

## Основные риски и вопросы для решения

- **Где брать установленный gRPC channel:** здесь только injected channel/client seam; выбор connector и security policy остаётся отдельной задачей.
- **Размеры очередей:** согласовать finite defaults и владельца каждого лимита, не считать gRPC flow control заменой application-level bounds.
- **Потребитель runtime updates:** API должен предотвращать потерю terminal/error при заполнении очереди; проверить backpressure end-to-end по данному slice.
- **Поддерживаемые body families:** `ConnectRuntime` сегодня покрывает лишь часть server bodies. Расширение каждой семьи делать по её существующей нормативной семантике и отдельным tests; неизвестный required body не игнорировать.
- **Зависимости:** tonic уже используется bindings crate; переиспользовать существующую библиотеку/feature set, если подходит. Не добавлять отдельный runtime framework без функциональной необходимости.

## Явные follow-ups после этого модуля

1. Router-owned config/route admission и serving dispatch gate, связанный с `ServingStartup` и generation pins.
2. Реальный connector + Linux UDS/local child readiness/process cleanup.
3. Remote TLS/TCP с обязательной hostname/certificate verification и operator-controlled token/secret integration.
4. `Transfer` и `Health` transport, другие не реализованные message families, cross-call fairness/global quotas.
5. Linux/VM fault injection, два независимых non-Rust module clients и полная interoperability/conformance проверка.
