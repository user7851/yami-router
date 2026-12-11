# Матрица сценариев целевой платформы

**Статус:** проект анализа требований для архитектуры на несколько лет. Это не утверждение конкретных API и не обещание реализовать всё в первой поставке. Матрица проверяет, какие сквозные свойства нужны, чтобы новые продукты/модули не вынуждали переписывать фундамент.

Связанные документы: `router-platform-foundation.md`, `router-v1-scenario-review.md`, `router-delivery-semantics.md`, `router-runtime-model.md`, `routing-rules.md`, `model-core-boundary.md`.

## 1. Как читать матрицу

- **Базовый механизм** — общий примитив, за который отвечает платформа (identity, correlation, deadline, cancellation, backpressure, outcome, authorization).
- **Workflow policy** — предметный выбор, который может находиться во внешнем orchestrator module или декларативной инструкции.
- **Durability class** — volatile (потеря при оговорённом сбое допустима) или durable (ack только после определённой фиксации). Durable не означает exactly-once внешнего side effect.
- Каждый сценарий должен получить conformance fixture с задержками/сбоями и ожидаемыми side effects, не только happy path.

## 2. Сквозная матрица

| Сценарий | Пример | Обязательные свойства платформы | Что остаётся policy/use case | Что нужно зафиксировать тестами |
|---|---|---|---|---|
| Подключение нового модуля | Новый filesystem, browser, database или календарный модуль на другом языке | Configured identity; handshake/version negotiation; capability descriptor; schema; readiness; permissions; generation lifecycle; независимый SDK/mock | Какие операции включить, кому разрешить, команды/endpoints | Новый operation подключён descriptor/config без изменения Rust; несовместимая версия отклонена до serving |
| Модель вызывает action | Модель выбирает operation browser/search/filesystem | Явный action catalog на конкретный turn; schema validation; authorization; correlation с model turn; result handoff; bounded parallel calls; cancellation/deadline | Какие actions показывать модели и как обрабатывать результат в продукте | Подмена action/аргумента, неизвестная operation, параллельные calls и отказ одного из них |
| Прямой вызов модуля | Browser вызывает filesystem либо workflow-module вызывает API | Trusted initiator identity; configured route authorization; typed request/result; отсутствие implicit model call; causal trace | Можно ли вызывать конкретный target и что делать с его ошибкой | Запрещённая operation не dispatch-ится; route failure не вызывает модель |
| Параллельная композиция | Получить результаты от нескольких независимых источников | Child invocation identities; fan-out; branch deadline/budget; join state; partial results; cancel remaining branches; bounded concurrency | Join policy: all/any/quorum, выбор результата, бизнес-компенсация | Один быстрый успех + один timeout/error; duplicate branch result; cancel race; недоступный target |
| Последовательный workflow | Поиск → чтение документа → анализ → запись | Causal links, per-step outcome, structured workflow/task identity, cancellation propagation, observability | Порядок шагов, ветвления, retry policy, трансформации | Ошибка/отмена каждого шага и корректное отсутствие последующих side effects |
| Долгая операция | Импорт, индексирование, генерация большого артефакта | Task handle, accepted-vs-started-vs-terminal distinction, progress/events, query/cancel, ownership independent of transient connection, retention policy | Где хранится доменное состояние и как отображается пользователю | Disconnect caller, повтор submit с idempotency key, поздний result, task expiration |
| Внешние события | Webhook, filesystem watcher, queue consumer | Event identity/sequence, auth, backpressure, ack class, dedup policy, durable/volatile profiles, consumer result semantics | Источник истины и реакция на redelivery | Crash до/после ack и до/после downstream commit; повтор/изменённый payload; перегрузка |
| Периодическое/внешне инициируемое исполнение | Scheduler запускает периодический анализ | Root runtime entrypoint; caller identity; idempotency/correlation; admission control | График и продуктовая политика могут жить вне router | Два повторных trigger одновременно; выключение/перезапуск router; явный outcome |
| Большой файл/артефакт | Архив, видео, large document, generated file | Data plane: stream/reference; authorization scope; integrity; size/lease/cleanup; backpressure; cancellation; связь с invocation/task | Формат и хранение файла; retention domain | Частичный upload/download, истёкший handle, checksum mismatch, отмена и cleanup |
| Живой audio/video/telemetry | Поток аудио, транскрипция, sensor events | Chunk order/time; bounded buffering; flow control; partial consumption; codec/media capability negotiation; clock/source metadata | Codec conversion, UX, смысловые действия | Медленный consumer, drop policy, reorder, cancellation, reconnect; не терять маркировку partial data |
| Несколько параллельных runtime | Независимые запросы, дочерние исполнения | Isolation of IDs/state/budgets; fair admission/scheduling; module connection multiplexing; per-runtime cancellation; resource accounting | Tenant/user semantics вне router, если не переданы policy identity | Interleaving, noisy neighbor, один runtime завис, остальные завершаются |
| Изменение конфигурации без остановки | Обновление модуля/маршрута при serving traffic | Config generation; validate-before-publish; atomic switch; drain old generation; rollback; invocation pinned to generation; secret rotation | Окно rollout и допустимая совместимость со старой generation | Старый вызов завершает на старом module generation; новые идут на новую; rollback не меняет уже принятое исполнение |
| Отказ router/машины | Crash во время dispatch, durable event или job | Явный failure model; журнал/очередь для заявленного durable profile; lease/ownership; recovery fencing; unknown outcome; no duplicate claims | Допустимая RPO/RTO и класс потери | Crash injection в каждой точке протокола и проверка side-effect count/recovery state |
| Удалённый модуль недоступен/переподключается | TLS connection flaps | Authenticated outbound connection; generation fencing; readiness; bounded reconnect; circuit/admission behavior; no migration in-flight unless explicit | Deployment failover endpoints/policy | Старое поколение не принимает новые calls; reconnect не replay-ит старые без durable protocol |
| Ошибка provider/model | Rate limit, timeout, malformed stream | Нормализация категорий; capability negotiation; budget/usage; cancellation; provider-specific diagnostics as opaque data; explicit retry/fallback policy | Выбор модели/provider и качества результата | Ошибка до/после отправки, stream truncation, action calls перед ошибкой, budget accounting |
| Обновление protocol/schema | Новый SDK, module operation schema evolution | Version negotiation; additive/ breaking compatibility rules; schema compatibility; unknown extension behavior; deprecation window | Когда модуль отключает старые версии | Старый router/new module и new router/old module; breaking change fail-fast |
| Диагностика/аудит | Разбор потери данных или side effect | End-to-end causal IDs; state transitions; delivery/acceptance/execution distinctions; redaction; bounded logs; optional durable audit | Какие поля продукта аудировать и сроки хранения | Canary secrets и payload отсутствуют в стандартных логах; tracing сохраняет causal chain через fan-out/join |

## 3. Архитектурные выводы из матрицы

### 3.1 Не делать модель «одна операция = один короткий request» единственной

Нужны общие типы для invocation, task и event. Даже если initial transport реализует только unary вызов, контракт должен различать:

- короткий вызов с одним terminal result;
- поток промежуточных событий и один terminal outcome;
- долгую задачу с handle, которую можно наблюдать/отменить позже;
- source event с отдельным ack point;
- transfer больших данных, связанный с causal invocation/task.

Иначе долгие задачи и streaming будут вынуждены имитироваться module-specific polling operations без общего lifecycle.

### 3.2 Не смешивать надёжность router с exactly-once side effects

Durable inbox/outbox может гарантировать, что router не забудет принятое сообщение в рамках failure model. Он не может один обеспечить ровно одно внешнее действие: target может совершить side effect и упасть до ack. Нужны idempotency keys/target dedup, transactional integration либо честный `unknown` + reconciliation. Спецификация должна назвать гарантию на каждой границе.

### 3.3 Fan-out/join — общий механизм исполнения, а не только синтаксис маршрутов

Fan-out требует выделения дочерних invocation, учёта общего deadline и бюджета, branch outcomes, join policy, отмены оставшихся ветвей, частичных результатов, retry ownership и durable state при восстановлении. Простое «список targets» недостаточно. Декларативный граф может быть execution plan, но router/runtime должны владеть общими гарантиями и state machine; domain-specific выбор ветвей может оставаться внешнему orchestrator.

### 3.4 Durable workflows и volatile routes должны сосуществовать

Не каждой telemetry event нужна запись на диск, а бизнес-событию может быть критично пережить crash. Следует иметь explicit durability class per route/task/source и заранее определённые ack semantics. Нельзя менять гарантию только конфигурационным флагом, если транспорт/target не поддерживает её.

### 3.5 Модули владеют workflow logic; router даёт primitives

Подтверждённый принцип — «router даёт инструменты, modules — логику». Внешний orchestrator является обычным модулем на любом поддерживаемом языке и задаёт последовательность/условия. Router предоставляет сквозные primitives (correlation, task handles/state, cancellation, deadlines, delivery/durability profiles, fan-out/join outcomes и observability), чтобы каждый orchestrator не переизобретал надёжность. Router не интерпретирует domain graph и не исполняет продуктовые условия.

### 3.6 Control plane и data plane разделить, но связать

Малые schema-bound messages могут быть control/request payload. Крупные binary/media передаются отдельным stream/handle с scoped authorization, content integrity, expiry и backpressure. Control result должен ясно показывать, когда transfer принят, завершён или истёк; media bytes не следует копировать в durable execution journal.

### 3.7 Core-owned model loop не заменяет general workflow runtime

Model tool loop отвечает за итеративный запрос модели и handoff actions. Он не должен стать единственным способом последовательной/параллельной композиции. Прямые и event-driven flows должны работать без model adapter; явные model nodes/actions могут включаться в общий execution graph без provider-specific логики в router.

## 4. Целевые архитектурные слои (предварительно)

1. **Module protocol:** identity, descriptor, schema, invocation/task/event, error, cancellation, version/profile negotiation.
2. **Transport bindings:** local Linux process IPC и authenticated remote connection; сохраняют одинаковые семантические states.
3. **Execution runtime:** correlation, admission, routing, branch/task lifecycle state, deadlines, cancellation, resource budgets and task handles. Router tracks primitive execution state; workflow step ordering/conditions belong to external modules.
4. **Reliability services:** volatile queues и durable inbox/outbox/journal profiles с явно выбранным storage backend/failure model.
5. **Data plane:** bounded inline, stream/large object transfer, media metadata, leases and cleanup.
6. **Model core:** neutral model requests/events/actions/usage, adapters, model loop integration and capability negotiation.
7. **Configuration/control plane:** immutable generations, validate/publish/drain/rollback, credentials and policy.
8. **SDK/conformance/observability:** language kits, reference fixtures, fault injection, diagnostics and audit integration.

Слои — аналитическая модель, не требование к числу процессов/crates. Можно реализовать их в одном Rust process с чёткими внутренними интерфейсами.

## 5. Предлагаемые этапы без закрытия архитектурных дверей

### Этап A — спецификация и falsification tests

- Зафиксировать сценарии, failure model, гарантии и недопустимые side effects.
- Сравнить wire/schema/transport на независимых языках и реальных потоковых/длинных payload fixtures.
- Проверить durable journal design и fan-out/join state machine на crash-injection simulator до выбора storage technology.
- Определить compatibility/versioning и обязательный extension negotiation.

### Этап B — надёжный synchronous foundation

- Полный module lifecycle, auth, schema validation, deadlines/cancel, unknown outcomes, concurrency/resource accounting, typed routes.
- Model adapters/core handoff и независимые runtime.
- Базовые observability и cross-language conformance.
- Любые ограничения этой поставки формулировать как неподдерживаемые features, не как навсегда закреплённый one-to-one/inline-only contract.

### Этап C — streaming, composition и large data

- Потоковые invocation/events и data plane для больших объектов.
- Fan-out/join с partial failures, cancellation, budget and result policy.
- Прямые model-independent workflows плюс явное включение model nodes.

### Этап D — durable execution и live evolution

- Durable source inbox/outbox, task/result journal, recovery/fencing, idempotency and reconciliation.
- Config generations с atomic rollout/drain/rollback.
- Проверенные backup/retention/migration/operational runbooks.

Порядок B/C/D требует пересмотра после сценариев и feasibility. Эта разбивка — предложение, не пользовательское решение. Durable profile нельзя сдвигать позже, если первые реальные сценарии уже требуют crash recovery.

## 6. Открытые архитектурные решения с наибольшим влиянием

1. Кто владеет workflow state machine: router execution runtime, внешний orchestrator или совместная модель с общими lifecycle services?
2. Какие durable guarantees нужны первым production workflows (RPO/RTO, crash scope, acceptance/processing ack)?
3. Задачи/child runtime: переживают ли disconnect caller; могут ли detach; где сохраняются результаты и кто их забирает?
4. Обязательные composition primitives и join semantics; допустимы ли declarative expressions/transforms и как ограничивать их.
5. Как model loop интегрируется с общей execution graph без special case и без неявного model call.
6. Какой data plane нужен для blobs и live media, включая удалённые модули.
7. Какие config changes применяются live и как generations безопасно сосуществуют.
8. Как определяется tenant/security principal, если система позже станет многопользовательской, при сохранении отсутствия UI knowledge в router.
9. Какой failure domain покрывает durable journal: process crash, host crash, disk failure, replicated storage outage.
10. Каковы обязательные языки SDK и conformance tiers.

## 7. Definition of architecture-ready

Целевая архитектура готова к нормативному контракту, когда:

- все сценарии раздела 2 имеют owner и тестируемые outcomes;
- неизвестные исходы, retry, duplicate delivery и cancellation races однозначны;
- durable guarantees названы относительно failure model и доказуемы тестом;
- stream/media semantics описаны для slow consumers и partial transfer;
- config/module generations и rolling upgrade не меняют semantics активной операции;
- compatibility strategy не требует синхронного обновления всех модулей;
- минимум одна независимая non-Rust реализация проходит conformance/fault fixtures;
- отложенные features имеют documented extension seams и migration path.
