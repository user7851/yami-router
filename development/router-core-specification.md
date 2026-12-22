# Спецификация Router/Core: встраиваемый профиль

**Статус:** нормативная целевая спецификация для новой реализации. Разработчик реализации должен считать этот документ источником истины при конфликте с ранними proposal-документами. В нём зафиксирован базовый контракт и архитектурные seams; функции, явно помеченные как Profile 2+, не являются требованием первой поставки. Старый Python MVP не является источником совместимости.

Область этого контракта — `router_native` и [`ModuleLink`](protocol/router_module.proto). У отдельного Yami есть [собственная спецификация](router-platform-specification.md) и `RouterLink`; его CLI, протокол и результаты проверок не входят в данный профиль.

**Архитектурный принцип:** Router/Core предоставляет асинхронные примитивы маршрутизации и исполнения; вызывающий host задаёт сценарий и владеет product logic, включая выбор модели, prompt/context и обработку результатов/ошибок. Модули реализуют подключаемые возможности. Router не исполняет workflow DSL, не содержит предметных ветвей и не управляет model/provider loop.

**Поставка:** Rust Router/Core загружается как native library из Python package и работает внутри процесса host-программы; отдельный обязательный Router daemon/service отсутствует. Host создаёт/закрывает instance через async API. Сторонние runtime-библиотеки могут быть включены в поставляемые native/Python artifacts по D-049 и reuse policy; это не разрешает скрытый отдельный daemon.

**Объём:** Rust Router/Core library; Python — основной host API для асинхронной интеграции; внешние модули на разных языках запускаются как отдельные процессы либо подключаются как заранее настроенные remote endpoints; local module process profile — Linux, remote — исходящее подключение Router с TLS/token. UI, пользовательские сессии, domain workflows, prompt assembly и provider-specific model calls не входят в Router.

## 1. Термины и источники истины

- **Router instance:** одно in-process Rust Router/Core instance, созданное host-программой из native library и владеющее конфигурацией, module connections/generations, runtime manager и execution state. Instance живёт не дольше host process.
- **Module:** внешний процесс или заранее настроенный удалённый endpoint, реализующий общий протокол.
- **Module ID:** стабильная конфигурационная identity. **Generation ID:** конкретное принятое handshake-поколение. Все dispatch закрепляются за одной generation.
- **Runtime:** изолированное исполнение с собственными identity, effective config, deadline/budget и lifecycle. Router не трактует его как продуктовую сессию/субагента.
- **Invocation:** один вызов одной operation одной module generation.
- **Task:** долгоживущая логическая работа, имеющая handle и lifecycle отдельно от transport connection и отдельной invocation.
- **Event:** отдельное сообщение источника с собственной identity/sequence и delivery profile.
- **Transfer:** передача байтов/медиа вне обычного control payload, связанная с invocation/task/event.
- **Route:** конфигурационная авторизация и сопоставление typed source operation с явной destination. Route не содержит исполняемую предметную логику.
- **Caller/host:** программа, использующая Python API Router/Core; владеет product logic, model/provider loop, prompt/context assembly, выбором набора модулей и обработкой ошибок. Router не знает о host UI/session concepts.

Каждая identity несёт namespace/instance epoch, достаточный для исключения повторного использования после создания нового Router instance. ID opaque для потребителя; UUIDv7 или криптографически случайный 128-bit ID допустимы как реализационные кодировки. Causal references связывают runtime, invocation/request, task, event и transfer, но не подменяют их отдельные lifecycle.

## 2. Слои и ответственность

1. **Module contract:** handshake, descriptors, schemas, invocation, events, terminal outcome, cancellation, task/event/data operations и version negotiation.
2. **Bindings:** одна семантика поверх gRPC/HTTP2; local Linux использует Unix Domain Socket (UDS), remote — TLS/TCP к configured endpoint. Router инициирует оба подключения. Локальный child запускается роутером.
3. **Execution primitives:** identity/correlation, routing/authz, admission, deadlines, cancellation, bounded concurrency, task lifecycle, branch invocation/result collection, resource accounting и observability.
4. **Host orchestration:** caller-owned asynchronous logic selects models, assembles prompts/context, interprets model output and invokes Router primitives. Python is the primary host API; Router does not own the model/provider loop or provider adapters.
5. **Configuration:** validated immutable generations, module definitions, routes, resource/delivery policy и credential references. Вызывающая сторона выбирает и передаёт конфигурацию при создании instance.
6. **SDK/conformance:** Python package/native binding plus protobuf generated bindings and language-neutral module fixtures. SDK удобен, но не источник истины.

### 2.1 Reuse of public GitHub code

Сторонние runtime-библиотеки разрешено включать в native/Python distribution по D-049 и `github-code-reuse-policy.md`; их использование не должно требовать отдельной установки/службы и не может менять контракт или ownership Router. Для личного Linux-проекта достаточно практично убедиться, что выбранная библиотека подходит для поставки и сохранить notices, когда этого требует её лицензия; формальные SBOM, provenance-регистры и сроки security-обновлений не являются release gates. Runtime-зависимости по возможности статически включаются в native binary/package; допустимые базовые системные библиотеки определяются фактической Linux-сборкой. Отдельно запускаемый обязательный daemon/service не допускается. Зрелые реализации можно изучать и повторно использовать, если это ускоряет функциональный путь и не нарушает контракт или границы ownership.

При повторном использовании сохранить обязательные лицензионные notices и адаптировать интерфейсы к проектному контракту/ownership. Проверки и тесты выбирать по изменяемому функциональному блоку; формальная provenance-карточка и исчерпывающий upstream audit не нужны для каждого случая. Не включать зависимость с неизвестными или явно несовместимыми условиями использования.

Инструменты, запускаемые только при разработке или сборке (например, protobuf code generators), не являются runtime-компонентами; их версии должны быть закреплены, воспроизводимы и не должны менять семантику. Generated bindings являются выходом генерации собственного IDL, а не заменой собственному контракту. Bundled runtime libraries допускаются в пределах D-049; отдельный обязательный daemon/service не допускается.

Host-программа решает: какие операции вызвать, в каком порядке, какие ветви выбрать, как интерпретировать частичный результат и что делать при ошибке. Router решает: допустим ли запрос, как вызвать целевую operation, как ограничить/коррелировать исполнение и как сообщить outcome. Ни один module-originated request/event не запускает модель или новый runtime неявно. Вызовы Router API асинхронны; несколько host-программ/задач и runtimes могут работать конкурентно в рамках доступных Router instances, без общего изменяемого контекста по умолчанию.

## 3. Базовый протокольный профиль

### 3.1 Выбор

- **Control/wire:** Protocol Buffers v3 service поверх gRPC/HTTP2.
- **Local binding:** Unix Domain Socket в Linux; socket path создаётся в приватном runtime directory с правами только для router service account. Router запускает child и ожидает socket readiness с deadline. Путь передаётся запущенному модулю через выделенную переменную окружения `ROUTER_MODULE_SOCKET`; Router задаёт её только для этого child process и не наследует это значение неявно от host environment. Остальное child environment формируется по явной configured policy. CLI socket-path аргумент не используется в base profile. stdout/stderr не являются protocol channel.
- **Remote binding:** router как client к заранее сконфигурированному DNS/IP endpoint по TLS 1.2+ (предпочтительно TLS 1.3, если поддерживается); обязательны hostname/certificate verification и operator token в authenticated metadata только после успешного TLS handshake. Inbound registration/discovery не поддерживается.
- **Payload schema:** JSON Schema Draft 2020-12 subset, profile ID `router-json-schema-1`; schemas доставляются в descriptor, ограничены размером/глубиной/числом узлов; `$ref` только локальные внутри descriptor. Числа используют IEEE-754 binary64 semantics согласованно с JCS digest; overflow, nonzero underflow, unsafe integer-valued values и exponent magnitude > 10,000 отклоняются. Network/file fetch, coercion и implicit defaults запрещены. Неподдерживаемые keywords запрещены при handshake. Схема должна явно задавать unknown/additional fields policy. См. нормативные числовые и equality rules в `payload-schema-profile.md`.
- **Media:** bounded inline content только для малых данных; большие объекты — через transfer RPC с потоком bounded chunks, sequence, length/digest, explicit finish/abort. Live media — отдельный negotiated profile, не обязательная часть базового unary profile.

Protobuf описывает стабильный control envelope и generic JSON payload bytes + schema identity/digest; domain-specific operations не требуют изменения Rust/protobuf. Codegen не обязателен для автора operation, но generated bindings/SDK для авторов внешних модулей рекомендуются. Router реализует собственный runtime; проверки совместимости выполняются с двумя независимыми non-Rust module implementations и не означают использование стороннего Rust SDK внутри ядра/router. До первой production поставки необходимо провести feasibility-проверку UDS/TLS и bindings; при невыполнимости — не менять семантику молча, а вынести альтернативу в отдельную версию спецификации и зафиксировать причину.

### 3.2 Service surface (семантический набор RPC)

Binding предоставляет эквивалентные операции:

- `Connect` — двунаправленный control stream: handshake, heartbeat, invocation requests, operation events/terminal, source events/acks, cancellation, task notifications и protocol errors. Каждое сообщение имеет protocol version, connection generation, message/correlation identity и type-specific body.
- `Transfer` — двунаправленный gRPC stream для chunked data, с transfer ID, generation binding и metadata; transport chunks не считаются invocation events. Фактическое направление каждой transfer session задаётся `open.direction`; один transfer ID имеет один writer и одного authorized reader.
- `Health` — только диагностическая готовность; не запускает пользовательские operations.

Одна connection может мультиплексировать независимые вызовы; все frames несут IDs. Сервер обязан ограничивать frame size, active streams и queue bytes. Неизвестный обязательный message kind/profile — явный protocol failure; неизвестное optional extension с namespace/version может игнорироваться только если его semantics помечена optional.

Начальный protobuf message mapping и field numbers опубликованы в `development/protocol/router_module.proto`; этот IDL — wire-level companion к настоящей семантической спецификации. Перед production его необходимо скомпилировать pinned toolchain и дополнить golden fixtures; compatibility требует никогда не переиспользовать field numbers/enum values и резервировать удалённые значения. Изменять семантику можно только через versioned decision, а не неявно в процессе codegen.

### 3.3 Handshake и capability snapshot

1. Router передаёт protocol version range, configured module ID, router instance/connection nonce, разрешённые capability/operation policy и limits.
2. Module отвечает своей identity, поддерживаемыми версиями и полным descriptor: capabilities, operation IDs, schema profile/version/digest, output/event modes, idempotency declaration, concurrency и media capabilities.
3. Identity в ответе должна совпасть с configured identity; удалённая identity дополнительно связана с TLS endpoint/token policy. Несовпадение или отсутствие обязательной capability запрещает `Ready`.
4. Выбирается наивысшая взаимно поддерживаемая совместимая версия. Configured allowlist пересекается с descriptor; модуль не может расширить permissions handshake-ом. Неожиданные capability не маршрутизируются.
5. Принятый descriptor immutable на connection generation. Его изменение требует нового handshake/generation и drain старой generation.
6. Descriptor и схемы валидируются до serving; ограничиваются bytes, nesting depth, operations count и validator work.

## 4. Общая модель сообщений и исходов

### 4.1 Invocation

Invocation включает `invocation_id`, `runtime_id`, caller/causal reference, target module ID и generation binding, capability/operation ID + version, schema ID/digest, payload, absolute deadline (локально монотонный; на wire передаётся deadline/remaining budget), trace context и optional idempotency key. Caller не может передать доверенную identity — router выводит её из connection/runtime.

Состояния router: `created → queued → dispatched → accepted? → running? → terminal`. `accepted` и `running` могут быть диагностическими events; отсутствие их не доказывает, что target не исполнил запрос. На invocation устанавливается ровно один immutable terminal outcome:

- `succeeded` — валидный финальный результат;
- `failed` — известный отказ;
- `cancelled` — target/router подтвердил terminal cancellation; rollback не подразумевается;
- `unknown` — запрос мог быть доставлен/исполнен, но доказательного terminal нет.

Outcome отдельно содержит cause (`invalid_input`, `unsupported`, `permission_denied`, `route_not_found`, `unavailable`, `resource_exhausted`, `deadline`, `cancelled`, `module_error`, `provider_error`, `protocol_error`, `transport_lost`, `router_shutdown`, `internal_error`) и execution knowledge (`not_started`, `possibly_started`, `completed`, `not_applicable`). `completed` означает валидный target terminal response, не независимую проверку внешней транзакции.

До dispatch cancel/deadline даёт `not_started`. После dispatch router отправляет cancel best-effort; по истечении cancellation grace без terminal outcome результат — `unknown`, cause указывает cancel/deadline/transport. Первый валидный terminal transition, сериализованный router, побеждает; поздние результаты не переписывают состояние и учитываются только диагностически.

Корреляция module-originated `Accepted`, `Started` и `Terminal` ведётся по `(connection_generation, invocation_id)`. Router регистрирует invocation до отправки module-у. Неизвестный ID не создаёт invocation и не меняет чужое состояние: кадр отбрасывается и учитывается в диагностике; единичный такой кадр не закрывает соединение. Повторный `Accepted`/`Started` для известного вызова — безвредный no-op с диагностикой. `Started` допустим без предшествующего `Accepted`; пришедший позднее `Accepted` не меняет стадию. После terminal любые `Accepted`/`Started` игнорируются и диагностируются. Первый валидный `Terminal` остаётся неизменным: повтор с тем же исходом диагностируется как duplicate, другой исход — как conflicting late terminal; ни один из них не переписывает результат. Поведение при устойчивом потоке неизвестных ID определяется политикой защиты соединения отдельно; единичный кадр не является основанием для закрытия.

Router не повторяет уже dispatched invocation, включая reconnect. Retry разрешённой operation — новая invocation identity и explicit policy; стабильный idempotency key может связывать логические попытки. `retryable` — hint, не гарантия отсутствия side effect. Exactly-once внешних side effects не обещается.

### 4.2 Streams

Операция объявляет один из режимов: unary result, ordered events + terminal, item stream + terminal. Sequence строго возрастает в рамках stream; глобальный порядок между независимыми calls не гарантирован. Дубликат/пропуск/out-of-order sequence — protocol error для данной invocation (или connection, если framing/state integrity потеряна). После terminal events запрещены. Backpressure через transport flow control и per-call bounded queue; превышение лимита даёт явный resource outcome, не бесконечную буферизацию.

### 4.3 Module-originated request и routing

Модуль инициирует только `route_request` к настроенному route ID, не задаёт произвольный target. Router проверяет initiator generation, runtime active, route permission, целевой module/generation/schema и deadline; создаёт обычную target invocation с causal link; возвращает correlated payload/error. Runtime creation доступен только отдельной явно разрешённой operation. Нет match — явный `route_not_found`; неоднозначность запрещается при config validation. Router не имеет model destination и не выполняет implicit model fallback.

Route table для целевой спецификации — explicit, deterministic и без произвольного кода. Base profile поддерживает pass-through typed payload. Общая expression language/transforms не входят в contract; если нужны, задаются отдельным versioned extension или external module operation.

## 5. Composition primitives, без router workflow engine

Внешний module orchestrator строит sequence, branching, retries и interpretation. Router предоставляет primitives:

- запуск нескольких разрешённых invocation под одним causal parent;
- общий и branch deadline/budget, branch IDs, cancellation;
- независимые branch outcomes и typed collection результатов;
- базовые join policies `all` и `any`; `quorum(k)` добавляется только как именованное extension profile после conformance fixtures;
- per-runtime/per-module/global concurrency limits, fairness/admission policy и overload outcome.

Router не решает предметные условия и не исполняет граф из конфигурации. `all` завершается после terminal всех branches и возвращает outcome каждого branch. `any` завершается после первого валидного success и запрашивает отмену остальных; если все branches terminal без success — возвращает aggregate failure. Отмена незавершённых branches не отменяет уже совершённые side effects; неполученные после cancel результаты могут стать unknown. Branch IDs дедуплицируются в пределах invocation group; повтор branch result не увеличивает completed count. Частичные результаты представлены явно, не скрываются в одной ошибке.

В базовом профиле branch dispatch ограничен конечным списком targets, предоставленным внешним module request и одобренным route policy; динамический произвольный graph/loop не исполняется router. Глубина/число branches ограничены ресурсной политикой.

## 6. Events, tasks и durability

### 6.1 Source events

`source_event` содержит event ID, source module/generation/operation, optional monotonic sequence, event time, runtime/causal reference и typed payload. Router выбирает delivery profile per source route. Profiles имеют явные ack points:

- `volatile-accepted-1`: ack после validation и записи в bounded in-memory queue; downstream processing не подтверждается; Router instance/host crash может потерять принятые events. Дедупликация действует в пределах объявленного retention и generation. Это единственный обязательный profile первой поставки, согласующийся с clean-fail/no-resume v1.
- `durable-accepted-1` (future profile): ack только после durable journal commit, с указанными failure domains, ordering, retention, quota/full behavior, recovery/fencing и migration. Нельзя объявить этот profile без storage/crash-consistency implementation и fault-injection conformance.
- Processing acknowledgement — отдельное terminal receipt/application event, а не переопределение acceptance ack.

Duplicate event ID + одинаковый digest в пределах retention возвращает предыдущее acceptance; payload mismatch — protocol error. Source может передавать sequence; если route требует ordered delivery, gap останавливает/буферизует в пределах configured window и затем выдаёт явный gap outcome, не silently reorders. При перегрузке до acceptance event отклоняется `resource_exhausted`; sender повторяет тот же ID по retry policy.

### 6.2 Tasks и runtimes

Runtime и Task имеют отдельные stable handles; connection не является ownership. `CreateRuntime` быстро возвращает `accepted + runtime_id/task_handle` или reject до создания. Child стартует после acceptance; startup failure — terminal outcome по handle, не отказ create, способный вызвать небезопасное повторение. Повтор create с тем же idempotency key в dedup window возвращает тот же handle, не создавая второго runtime.

В v1 runtime/tasks volatile и instance-scoped: при завершении host process или аварии native Router instance все runtime прекращаются, resume/replay отсутствует. При временном disconnect initiator runtime продолжает работу до собственных deadline/parent policy; terminal outcome удерживается в ограниченном in-memory retention window и доступен после authenticated reconnect/query пока owner/authorization scope действует. Истечение retention явно даёт `result_expired`; не запускать работу заново. Detach допустим только при явном owner transfer policy; базовый profile не позволяет orphan/detach. Parent cancel инициирует cascade cancel; child failure не завершает parent автоматически.

Реализованный Rust-профиль [`causal-work-status/1.0`](protocol/conformance/README.md#causal-work-and-child-status-e-slice) пока ограничен исходным аутентифицированным Connect: lookup и cancel после reconnect не предоставляются без устойчивой аутентифицированной идентичности владельца.

Child config строится из pinned config generation и явно разрешённых overrides. Запрос не может изменять module commands/endpoints, credentials, trust, routes или global policy. Model/provider selection принадлежит host и при необходимости передаётся дочерней host-логике по её собственным правилам, а не Router config policy. Mutable parent context не наследуется — только явный typed input.

### 6.3 Durable extensions

Durable journal — не обещание абстрактной очереди. Любой будущий durable profile обязан нормативно указывать: commit/ack point; process/host/disk/replica failure domains; RPO/RTO; fsync/replication boundary; dedup and retention; ordering; quotas/full behavior; recovery leases/fencing; unknown side effects and reconciliation; schema/config migration. External side effect remains at-least/at-most/unknown unless target participates in idempotency/transaction. Durable recovery does not imply exactly-once.

## 7. Data plane

Control payload несёт typed `DataPart`: kind, media type/encoding, size if known, inline value or `transfer_id`, digest, owner/scope and expiry as applicable. Inline limits настраиваются отдельно для control frame и operation; превышение отвергается до крупной allocation.

Для transfer: create/open под authorization scope; chunks с monotonically increasing sequence и bounded size; receiver enforces total bytes/quota and backpressure; finish проверяет declared length/digest и публикует immutable complete object; abort/timeout/disconnect оставляет transfer incomplete и недоступным как валидный input; cleanup удаляет incomplete/expired data по TTL. Transfer handle — opaque ID, не самостоятельный bearer credential; каждое чтение/запись авторизуется по runtime/caller/target scope. Никакие host filesystem paths или unrestricted URLs не выдаются модулю автоматически.

Базовый профиль поддерживает bounded inline и file/blob transfer. Live audio/video — optional versioned media profile: codec negotiation, timestamp/sequence, clock/source metadata, chunk order, partial consumption/drop policy, bounded jitter buffer, cancel and slow-consumer behavior. Router не транскодирует содержимое; это явная module operation.

## 8. Configuration, generations и lifecycle

### 8.1 Startup configuration

Запуск, конфигурация и остановка Router управляются Python-хостом через API пакета с нативной библиотекой, работающей в процессе хоста. Хост выбирает источники и передаёт типизированные настройки; Router не открывает источники самостоятельно. UI и product session отсутствуют.

Если хост передаёт несколько наборов типизированных настроек для композиции, он задаёт их порядок явно. Module/route IDs уникальны; duplicate требует явного `replace`, definition заменяется целиком. Хост разрешает относительные пути или задаёт явную базовую директорию. Локальная команда и `argv` передаются отдельно; remote endpoint задаётся явно. Credential values передаются отдельно от настроек и не входят в effective config, документацию или descriptor.

Создание Router instance проверяет типизированные настройки и ссылки до side effects насколько возможно; затем запускает/подключает modules, завершает handshake и только после Ready принимает runtime work. Ошибки указывают поле и, при наличии, источник без секретов.

### 8.2 Config generation lifecycle

`candidate → validated → published → serving → draining → retired`. Startup immutable snapshot обязателен. Live reconfiguration — versioned control-plane capability: candidate полностью валидируется до atomic publish; новый work видит одну полную generation; активное runtime pinned к config/workflow definition hash. Module generation может замениться после drain; уже dispatched invocation никогда silently replay-ится на новой generation. Rollback публикует новую generation из предыдущего snapshot, не переписывает факты. Для каждого config field class указывается restart-only/live/drain-required.

Первая production итерация может оставить startup-only reload, но должна сохранять generation IDs и pinned execution references, чтобы расширение не меняло semantics.

### 8.3 Module process lifecycle (owned by Router instance)

`configured → starting/connecting → handshaking → ready → serving → draining → stopping → stopped`; ошибки дают `failed` generation. Local process запускается без sandbox/root restriction (доверенная среда); stdout/stderr отделены от protocol; environment наследуется по настроенной policy и не очищается скрыто. Ready только после handshake/descriptor validation. Failure старой generation завершает активные calls как known-not-started только если точно не dispatched, иначе unknown. Reconnect — новое generation, bounded backoff, no replay.

Shutdown: stop admission, send graceful shutdown/cancel, wait configured grace, terminate process group/tree, verify exit; orphan descendant behavior tested on Linux. Remote module принадлежит внешнему supervisor; router closes connection and does not claim remote process stopped. Crash router чисто завершает локальные work; recovery/resume/replay в v1 запрещены.

## 9. Remote trust, credentials, logs и audit

- TLS hostname/certificate verification mandatory; insecure mode запрещён в production profile. Token передаётся только в TLS metadata и не включается в descriptor, errors, traces или logs.
- Credential reference разрешается из operator-controlled secret source. Rotation: новые connections используют новую credential; старые drain ограниченное время; revocation немедленно запрещает новые handshakes/requests согласно policy. Не логировать credential value/reference contents.
- Router authorization ограничивает module IDs/operations/routes/control requests, но не sandbox-ит процессы. В подтверждённой доверенной среде host, native Router и модули работают с полномочиями host process; sandbox не подразумевается.
- Обычные логи по умолчанию содержат IDs, generation, state transitions, byte/count metrics и safe error category; не содержат полные payload, credentials, tokens, private keys или stack trace наружу. Full payload audit запрещён implicit; может включаться только explicit operator policy с redaction, access control и retention.
- Correlation IDs должны связывать module generation → runtime → route → invocation/task/event/transfer без содержания пользовательских данных.

## 10. Host orchestration и Router API

Router/Core не содержит model core, model adapters, model/provider loop или сборщика системного prompt/context. Эти обязанности принадлежат вызывающей программе либо её отдельным модулям. Host может использовать Python и любой выбранный provider/model; его async logic отправляет typed requests через Router API и сама решает, как передавать model response, tool requests и ошибки между шагами.

Router API предоставляет асинхронные primitives для создания/завершения runtime, вызова объявленных module operations, получения events/terminal outcomes, отмены и наблюдения статусов. Он маршрутизирует только явно адресованные requests и не выводит необходимость model call из payload/capability. Provider-specific model action names не входят в Router contract: host преобразует собственные model tool calls в обычные operation invocations.

Одна host-программа может обслуживать много независимых runtime concurrently; несколько host-программ могут использовать собственные Router instances/configurations. Correlation и lifecycle изолируются по instance/runtime. Падение host/native router instance прекращает его volatile work; автоматический replay не подразумевается. Конкретный ABI, Python async API, event subscription, shutdown и multi-instance resource sharing должны быть описаны в Python/native binding design до реализации.


Внешние caller/module могут запускать root runtime через typed entrypoint; продуктовая история/context не хранится ядром автоматически. Model context между runtime не разделяется.

## 11. Limits и overload

Каждый ресурс имеет явный configured maximum и отказ до переполнения: frame/message bytes, schema/payload bytes/depth/nodes/deterministic validation work, active calls/module/runtime/router, event queue bytes/count, branches/fan-out, child depth/count, task retention/count, transfer bytes/quota/chunk size, stream buffers, log rate, handshake/shutdown time. Безлимитное значение запрещено. Базовые defaults (оператор может только явно изменить вверх/вниз в validated config; профили имеют конечные значения):

| Ресурс | Базовый default |
|---|---:|
| Control message/frame | 4 MiB |
| Inline binary part | 256 KiB; inline JSON payload 1 MiB |
| Schema descriptor | 1 MiB total, nesting depth 64, максимум 1024 operations/module |
| Schema validation | schema 1 MiB, payload 8 MiB, schema/payload nesting depth 64, schema nodes 100,000, deterministic work budget 10,000,000 units separately for schema parse+compile and cumulative payload parse+validation per request; best-effort monotonic wall-clock deadline 100 ms separately for schema compilation and each request validation, not a hard real-time/conformance guarantee |

Schema work units are deterministic: charge each UTF-8 input byte once during strict parse; one unit for each JSON value/node created or visited; one unit for each object member or array element traversed; and one unit for each UTF-8 byte traversed during reference resolution, canonicalization, or value comparison. Numeric conversion charges the token's UTF-8 byte length once. The `uniqueItems` algorithm MUST compare each unordered pair of array elements; each pair comparison charges its normal structural traversal and byte costs, making both behavior and budget consumption deterministic across implementations. Phase budgets are cumulative and checked before further work; exceeding one fails with `resource_exhausted`. Schema parse+compilation and each request's payload parse+validation have separate work budgets. A compiled immutable schema is reused for requests; schema compilation occurs at descriptor/generation admission and has its own 100 ms best-effort monotonic deadline. Each request validation has a separate 100 ms best-effort monotonic deadline covering payload parse and validation. Check the deadline at bounded work checkpoints; one primitive may overshoot it, so this is not a hard real-time guarantee or cross-platform conformance test. Deadline exhaustion maps to `resource_exhausted`; timing is a performance safeguard only.
| Active invocation | 64/module, 512/router |
| Active root runtime | 128/router; child depth 8; child count 32/parent |
| Branch fan-out group | 32 branches; 128 active branches/runtime |
| Event queue | 10,000 events and 64 MiB/router, whichever first |
| Stream buffer | 4 MiB/call; transport flow control enabled |
| Transfer chunk | 1 MiB; total 2 GiB/transfer, 10 GiB/router concurrent storage quota |
| Task/event/dedup retention | active task until terminal; terminal task result 1 hour; volatile event dedup 24 hours within process lifetime; invocation dedup until terminal + 10 minutes |
| Transfer lease | 1 hour after finish unless consumer extends within policy; incomplete transfer 10 minutes |
| Handshake / graceful shutdown | 15 seconds / 30 seconds; cancellation grace 5 seconds |

These defaults are resource-safety values, not throughput guarantees; deployments may tune them and conformance tests assert configured values, not universal capacity. In-memory retention is still lost on router crash. Overload returns `resource_exhausted` with retry hint where meaningful. Fair scheduling prevents one runtime indefinitely starving others. Limits do not sandbox OS privileges.

## 12. Error, retry и shutdown semantics

Outcome, cause и execution knowledge — независимые оси, как определено в §4. Ошибка до dispatch: `failed + not_started`. Потеря после possible dispatch: `unknown + possibly_started`. Target terminal error: `failed + completed/target-declared knowledge`. Retry hint не является guarantee. Автоматический retry после unknown запрещён. Router instance shutdown прекращает admission, пытается отменить/drain до deadline, затем завершает local process tree; remote side effects остаются потенциально неизвестными. Router crash в первой поставке не возобновляет никаких runtime, invocation, task или event.

## 13. Versioning и compatibility

Четыре независимые version axes:

1. protocol envelope major/minor;
2. capability/operation semantic version;
3. payload schema profile + schema digest/version;
4. optional extension profile ID/version (delivery, media, durable task, live config).

Major semantic changes требуют новой major/profile version; additive optional fields/operations совместимы лишь при documented unknown-field behavior. Required unknown feature/capability — reject before Ready/use. Нельзя молча понижать security/permission/durability profile. Descriptor snapshot pin-ится generation. Deprecation требует объявленного периода совместимости и conformance fixtures. Никакая compatibility policy не позволяет автоматически трактовать unknown payload как валидный.

## 14. Conformance и Definition of Done

Для заявления о полной готовности base profile обязательны semantic проверки по наборам ниже. Это целевой финальный набор, а не требование писать полный тестовый harness до появления соответствующей функциональности: во время ранней реализации достаточно быстрых compile/smoke checks и точечных регрессий по найденным проблемам. Полные conformance, race и fault-injection сценарии отложить до стабилизации системы, кроме конкретных рисков, требующих ранней проверки.

1. Handshake, identity, version negotiation, descriptor immutability and denied capability.
2. Unary, stream ordering, multiplexing, schema reject-before-side-effect, duplicate IDs and single terminal.
3. Cancel/deadline before/after dispatch, race linearization, late terminal and unknown outcome/no replay.
4. Direct route, authorization, and no implicit model call; host-owned model/action orchestration remains outside Router.
5. Parallel branches: `all`/`any`, partial failure, cancel remainder, duplicate branch result, budget/limit.
6. Concurrent root/child runtime, parent cascade, child error isolation, duplicate create, disconnect/reconnect result retrieval and expiry.
7. Volatile event ack point, duplicate/digest mismatch, full queue, ordering gap; crash after ack demonstrates permitted loss. Durable profile must not be enabled until its own crash matrix passes.
8. Transfer partial/disconnect/length/digest/expiry/auth/backpressure; oversized inline reject.
9. Config deterministic precedence/replace/invalid-before-serving, generation pinning/drain/rollback semantics.
10. Process exit, malformed framing, UDS permissions, graceful/process-tree shutdown, remote TLS hostname/token/revocation.
11. Synthetic secrets absent from diagnostics; payload absent by default; logs preserve causal chain.
12. Two independent non-Rust module implementations pass required base profile without Rust SDK; Rust implementation passes same golden fixtures.

Race harnesses use deterministic gates, not sleeps. Fault injection targets every acceptance/dispatch/terminal/ack/transfer/config-publish boundary. Tests assert side-effect counts and allowed uncertainty, not only returned errors.

The architecture and base-profile semantics are specified here; implementation must preserve them. Protobuf compilation, finite deployment tuning, Linux process lifecycle validation, remote/inter-language interoperability, schema golden vectors and fault-injection fixtures are implementation validation work, not prerequisites for starting implementation. During early functional development, prefer compilation and a small smoke check for the current path; broad conformance, race/fault and cross-language suites may wait until the system shape stabilizes, unless a concrete defect or safety-critical uncertainty calls for an earlier targeted check. Before claiming full base-profile readiness, complete the relevant conformance work or clearly state what remains unverified. If validation shows a normative requirement cannot be met, propose an explicit versioned change rather than silently weakening the contract.

## 15. Delivery and implementation phases

- **Base profile:** synchronous and streaming invocations, explicit routes, runtime concurrency, module lifecycle, root/child handles with volatile state, bounded event acceptance, bounded inline + transfer, host-owned asynchronous orchestration through Python/native Router API, errors/cancel, Linux UDS + remote TLS, startup config, observability and conformance.
- **Extension: durable delivery/tasks:** only after storage ownership/failure domain, journal transactions, fencing and crash matrix are specified; no change to base ack meaning.
- **Extension: live media:** only with codec/chunk/clock/partial semantics and slow-consumer fixtures.
- **Extension: live config generations:** atomic publish/drain/rollback; base startup snapshot remains valid.
- **Extension: quorum or richer composition:** versioned primitive profile, still no router-owned domain graph.

Phase ordering can change based on use cases, but no implementation may silently advertise an extension profile whose guarantees it does not meet. This specification authorizes implementation of the base profile; it does not claim future durability/recovery features are implemented.

## 16. Superseded documents

`router-platform-foundation.md`, `router-platform-scenario-matrix.md`, `router-platform-decision-analysis.md`, `router-core-contract-semantics.md`, `router-delivery-semantics.md`, `router-runtime-model.md`, `routing-rules.md`, `router-configuration.md`, `model-core-boundary.md`, `router-error-model.md`, `router-core-module-process-proposal.md`, `payload-schema-profile.md` and `protocol-stack-evaluation.md` remain rationale/design history and detailed supporting material. `model-core-boundary.md`, `routing-rules.md`, and `router-execution-model.md` contain superseded Router-owned model/process concepts; `router-configuration.md` and `router-runtime-model.md` are supporting proposals only where consistent with host-owned model orchestration and in-process instance lifetime. If any statement conflicts with this specification, this document wins. Do not copy their historical open questions into implementation tasks without checking this specification.

Historical design documents can be found at `0799007` or in the earlier native lineage. Active work is tracked in the [migration plan](ROUTERLINK-NEXT-MIGRATION-PLAN.md) and its [base-profile verification plan](protocol-conformance-plan.md).
