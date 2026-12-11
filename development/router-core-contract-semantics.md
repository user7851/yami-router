# Семантика контракта модулей — рабочий проект

**Статус:** проект семантики, не нормативный wire-протокол. Не фиксирует JSON-RPC, JSON Schema, protobuf, transport или окончательные имена полей. Цель — определить, что именно должен означать общий межъязыковой контракт.

## 1. Основная модель

### Module instance

Запущенный внешний процесс в конкретном поколении. Имеет стабильный `module_id`, уникальный `instance_id/generation` и descriptor возможностей, принятый роутером при handshake. Смена поколения инвалидирует все незавершённые вызовы старого процесса.

### Capability

Семантическая функция, которую модуль предоставляет или принимает. Примеры: `input`, `output`, `context-provider`, `image-transform`, `browser-actions`, `token-estimator`. Название capability само по себе не задаёт особое поведение роутера; оно помогает discovery, выбору и проверке правил.

Capability должна описываться контрактной версией/схемой и содержать одну или несколько **operations**. Например, `image-transform` может иметь операции `inspect`, `edit`, `export`; каждая операция имеет входную и выходную схему и метаданные исполнения.

### Operation

Типизированная операция с идентификатором в пределах capability, входом, допустимым результатом/событиями, ограничениями, ошибками, потоковым режимом и семантикой side effect. Операции не должны определяться только как «tool»: источник ввода, output sink, context provider и token estimator используют ту же абстрактную форму вызова.

### Invocation

Один запуск операции с уникальным ID, указателем на module instance + capability + operation, типизированным входом, correlation context и execution policy: deadline, cancellation, priority/limits. Invocation имеет один исход: `succeeded`, `failed`, `cancelled`, `timed_out` либо `unknown` (например, процесс/канал потерян после возможного выполнения side effect).

### Event / progress

Ноль или более упорядоченных событий операции, за которыми следует ровно один terminal outcome. События имеют invocation ID и sequence/order token. Промежуточный progress не является результатом, если операция явно не объявляет stream output. Поздние события после terminal outcome отвергаются/игнорируются с диагностикой по единому правилу.

## 2. Заявление и discovery capabilities

### Предлагаемый гибрид

1. Конфигурация/каталог может объявить ожидаемый `module_id`, команду запуска, доверие/permissions и ожидаемые capabilities. Это даёт роутеру allowlist, политику и возможность проверить wiring до запуска.
2. Процесс при handshake сообщает фактический descriptor: версии capabilities/operations, схемы, ограничения и опциональные свойства.
3. Роутер валидирует фактическое объявление против политики. Только согласованное пересечение становится доступным для маршрутизации.
4. Descriptor фиксируется на поколение процесса. Его изменение требует нового handshake/поколения либо явно версионированного обновления; тихая смена operation schema запрещена.
5. Runtime discovery отвечает на вопрос «что реально предоставляет уже запущенный модуль?», но не расширяет незаметно доверенный allowlist и не меняет объявленные маршруты.

Это не означает, что capabilities обязаны вручную дублироваться в конфигурации целиком: политика может разрешать capability-группы/namespace. Точный каталог и форма permissions остаются отдельным проектированием.

### Вопрос к проверке

Нужно решить, обязательны ли manifest declarations для каждой operation или достаточно запускаемого модуля + descriptor handshake, ограниченного permission policy. Рекомендация: идентификатор, запуск и trust policy должны быть конфигурационными; подробные operation schemas могут быть динамическими из handshake, но их применение ограничено configured allow rules.

## 3. Схемы и типизированные данные

Контракт разделяет два уровня:

- **Control/envelope types:** module handshake, invocation, event, result, error, cancel, health, shutdown. Стабильная компактная семантика.
- **Capability payload types:** versioned schemas конкретных операций, описанные descriptor-ом. Роутер может валидировать opaque payload по согласованному schema system, не интерпретируя предметную структуру.

Payload schema должна поддерживать как минимум object/scalar/array, required/optional, ограничения значений, discriminated unions и extension fields с явной политикой. Значение неизвестного поля задаётся schema/version rules; нельзя автоматически предполагать, что все неизвестные поля безопасно игнорировать.

### Typed content parts

Для диалогового/мультимодального содержимого определить контейнер частей, а не один `string`:

- `text`: UTF-8 текст;
- `image`: ссылка/байты + media type и опциональные атрибуты (размеры, детализация/crop — если согласовано);
- `audio`: ссылка/байты + media type, параметры кодека/частоты/каналов и временные метки, где применимо;
- `video`: упорядоченные image/frame части с временем или video resource reference;
- `binary/resource`: типизированный внешний объект для будущих типов, с MIME/кодировкой и политикой доступа.

Не кодировать произвольные большие объекты в бесконечно растущем inline JSON. Контракт должен отличать содержимое, переданное inline (для ограниченных малых данных), от handle/reference/stream. Ссылка не является публичным URL по умолчанию: ей нужны scope/permission, срок жизни, лимит чтения и владелец, который её выдаёт.

Система сохраняет различие между:

- **типом медиа** (например, изображение),
- **транспортом его передачи** (inline/stream/reference),
- **возможностью потребителя** (поддерживает ли конкретный API/operation этот media type и encoding).

Роутер не транскодирует данные сам по умолчанию; преобразование — явная capability/module и route step.

## 4. Errors, retry и side effects

Структурированная ошибка должна содержать стабильную machine category, safe message, optional diagnostic correlation ID, retry hint и указание, известен ли execution outcome. Stack trace/секретные детали не являются wire message для пользователя.

Категории для начальной модели:

- `invalid_input` — запрос не прошёл schema/валидацию;
- `unsupported` — capability, operation, media type или feature не поддерживается;
- `unavailable` — модуль не готов/выключен;
- `timeout` / `cancelled`;
- `resource_exhausted`;
- `permission_denied`;
- `temporary` / `permanent` для модульной ошибки;
- `protocol_error`;
- `unknown_outcome` — нельзя установить, произошло ли побочное действие.

`retryable` не равно «повтори немедленно»: планировщик учитывает operation semantics, deadline, retry budget и idempotency key. Read-only/idempotent metadata может разрешить повтор, но неизвестный outcome после side effect не повторяется автоматически.

Exactly-once для внешней операции не обещается. Возможны at-most-once попытка с неизвестным результатом или повторяемая idempotent операция с ключом дедупликации, если модуль это реализует.

## 5. Потоки, порядок и параллельность

Предлагаемая начальная семантика:

- Несколько invocation могут быть активны конкурентно в рамках объявленного лимита.
- События коррелируются по invocation ID и упорядочиваются только в пределах одного invocation.
- Глобальный порядок между независимыми invocation не гарантируется.
- Для каждой операции descriptor сообщает, поддерживает ли она только конечный результат, progress events или item stream.
- Stream завершается одним terminal outcome; transport disconnect до него — ошибка/unknown outcome, не implicit success.
- Backpressure — часть исполнения: модуль или роутер не должен неограниченно буферизовать события; определённый лимит/поведение при превышении обязательно.
- Bidirectional streaming не вводить, пока конкретные сценарии input/audio/video/live control не докажут необходимость; обычная invocation + event stream предпочтительнее как меньшая поверхность.

## 6. Versioning и изменения

Различать:

1. **Envelope protocol version** — framing/control semantics, handshake, invocation/event/terminal/cancel.
2. **Capability version** — смысл и schemas capability/operations.
3. **Payload schema version** — при необходимости может быть частью capability version, но не должна иметь независимые неявные правила.

Рекомендуемый принцип: любая breaking semantic change — новая major capability/protocol version. Добавление optional field/operation может быть совместимым только если старые стороны явно знают правило unknown fields/capabilities. Handshake явно сообщает поддерживаемый диапазон/набор версий; выбор версии детерминирован, несовместимость даёт явный отказ до вызовов.

Не обещать автоматическую совместимость arbitrary version. Контрактная conformance suite проверяет конкретный набор версий.

### Асинхронный multi-runtime и запуск дочернего runtime (предложение)

Роутер не должен быть одним глобальным последовательным loop. Он асинхронно обслуживает несколько независимых runtime одновременно. Runtime — экземпляр выполнения с собственным выбранным model adapter/configuration, контекстом запросов и lifecycle; область действия invocation, cancellation и terminal outcomes привязана к runtime, чтобы одинаковые локальные ID в разных runtime не конфликтовали.

Внешний модуль может запросить создание нового runtime, передав разрешённые параметры запуска (например, model selection, стартовый input и набор модулей/config overlay). Роутер валидирует запрос по общей policy и возвращает runtime handle, после чего родительский модуль/вызов может получать события и terminal result дочернего runtime. Это даёт строительный блок для субагентного сценария, но роутер не определяет, что такое «субагент» и как модель принимает решение его запускать.

Обязательные границы: child runtime — новая изолированная единица orchestration, а не переиспользование состояния parent; причинная связь parent invocation → child runtime → result должна сохраняться; отмена parent/child и завершение роутера имеют явную семантику; лимиты глубины/количества/ресурсов обязательны для устойчивости, не как sandbox; сбой child не должен повреждать другие runtime. Какие конкретно поля родитель может переопределять, наследование конфигурации, streaming результата и detach semantics остаются открытыми.

### Прямые вызовы между модулями (предложение)

Не всякое входящее от модуля сообщение должно быть входом модели. Ввести различие между:

- **module invocation** — router → module вызов capability/operation;
- **module-originated request** — module → router запрос на выполнение разрешённой operation у другого module instance;
- **source event** — асинхронное событие источника, не обязательно являющееся запросом на вызов operation.

Для module-originated request роутер проверяет identity/generation отправителя, разрешён ли ему этот route и целевой capability, валидирует payload и доставляет вызов получателю. Ответ или ошибка коррелируется обратно исходному модулю. По умолчанию это не создаёт модельный turn и не передаёт запрос model adapter; маршрут в модель должен быть отдельной явной целью/правилом. Нельзя позволять модулю выбирать произвольный target или обходить allowlist только потому, что он подключён.

Пример: внешний source module отправляет объявленную operation с typed payload, роутер по настроенному правилу направляет её destination module, получает результат и возвращает его источнику. Предметное значение операции (например, изменение состояния другого компонента) роутеру неизвестно. Для этого достаточно общего invocation/result контракта, но нужна отдельная инициирующая форма с correlation/authorization; не требуется произвольный обратный RPC доступа к внутренностям роутера.

**Открытый выбор для спецификации:** либо разрешить модулю инициировать только `route_request` к operation с настроенным route, либо выразить всё через подписки/команды источника и роутерское правило. Рекомендация — ограниченный `route_request` с явным configured route table, потому что он естественно покрывает синхронные команды UI и не смешивается с событийной доставкой. Нужно определить дедупликацию, обратный ответ, deadline/cancel propagation и поведение при недоступности target.

## 7. Что относится к роутеру, а не к модулю

- Выбор подходящих capabilities и составление графа вызовов по правилам.
- Проверка route policy и доступности перед каждым invocation.
- Ограничение количества, времени и fan-out вызовов.
- Корреляция invocation и событий, stream demultiplexing.
- Выбор API model adapter и проверка его media/tool capabilities.
- Проверка module-originated request и маршрутизация к разрешённым target operations без неявного запуска модели.
- Порядок/объём context composition и бюджетирования — позднее, если это будет отдельная архитектурная capability.

Порядок правил и возможность преобразования данных ещё предстоит специфицировать; не встраивать эту семантику в wire capability descriptor.

## 8. Предлагаемые уточнения семантики

### Capability declaration: варианты и рекомендация

| Модель | Преимущество | Недостаток |
|---|---|---|
| Полностью статический manifest/config | Политика и схема известны до запуска; просто аудитировать | Дублирование данных; новые capabilities требуют обновлять конфиг даже при независимом модуле |
| Только динамический descriptor при подключении | Модуль сам описывает точные версии и возможности; не нужно дублировать schemas | Роутер не знает ожидаемую поверхность до подключения; модуль может объявить неожиданные функции |
| Гибрид: configured identity/trust + runtime descriptor + configured policy | Нет ручного дублирования всей схемы; политика роутера контролирует, какие capability реально доступны | Нужна ясная политика сопоставления и ошибки при несовпадении |

**Предварительная рекомендация:** гибрид. Конфигурация задаёт module identity, локальный запуск или remote endpoint, доверие к подключению и разрешённые capability/operation (точно или по namespace). Модуль объявляет полный versioned descriptor на handshake. Роутер валидирует descriptor и строит immutable capability snapshot для данного connection generation. Неожиданные/неразрешённые capabilities не становятся вызываемыми; обязательное ожидаемое capability, отсутствующее в descriptor, даёт ошибку готовности. Любое обновление descriptor требует нового generation/handshake.

### Server-initiated events и двунаправленность

Для input/event-source модулей (например, внешний ввод, watcher или stream источник) модель только «router отправляет invocation, module возвращает output» недостаточна: модуль должен уметь предложить событие без предварительного вызова. Это не требует произвольного RPC от модуля к роутеру. Предлагается ограниченный набор сообщений в обратном направлении:

- module → router: `source_event` с module generation, source capability/operation, event ID/sequence, typed payload и временными метками;
- router → module: `event_ack` или `event_rejected` с причиной/корреляцией, если источнику нужен явный контроль доставки;
- отдельный control invocation роутера для управления source (start/stop/configure), если capability этого требует.

Connection transport должен поддерживать source-originated события как отдельный тип взаимодействия, не как произвольный reverse RPC. Для них требуется versioned delivery profile с явным ack point; возможны volatile и durable acceptance с разными failure guarantees. Ack не следует приравнивать к downstream completion или exactly-once side effect. Предыдущая рекомендация для bounded in-memory queue была только ранним профилем; долгосрочный анализ delivery/failure semantics находится в `router-platform-decision-analysis.md` и `router-platform-scenario-matrix.md`.

### Invocation delivery, cancellation races и outcome

Предлагается разделить состояния вызова, чтобы не выдавать гарантии, невозможные при разрыве соединения:

1. `created` — роутер ещё не отправил запрос;
2. `sent` — сообщение записано в канал, но при disconnect неизвестно, прочитал ли его модуль;
3. `accepted` — модуль подтвердил принятие; побочный эффект всё ещё мог не начаться или уже начаться;
4. `running` — модуль сообщил начало/промежуточный progress, но это не подтверждает конкретный side effect;
5. один terminal outcome.

Правила:
- До отправки отмена локальная, модулю не отправляется.
- После отправки router шлёт cancel по invocation ID. Cancel означает просьбу прекратить работу, не rollback.
- Гонка cancel/result разрешается одним terminal outcome, выбранным по первому валидному terminal сообщению, которое роутер принял; если router уже зафиксировал cancelled/timeout, поздний result не меняет outcome.
- Если канал пропал после `sent` и до terminal, outcome — `unknown`, если протокол не подтверждает, что запрос не был принят.
- При reconnect не повторять старое invocation. Retry — новое invocation ID; для идемпотентной операции дополнительно передаётся стабильный idempotency key.
- Термин «at-most-once» относится к попытке отправки/повтору роутера, а не гарантирует, что удалённая система выполнила side effect ноль или один раз.

### Media parts и транспорт данных

Content part описывает логический тип и encoding независимо от места хранения. Предлагаемая форма для каждой части:

- media kind / MIME type и при необходимости codec/profile;
- способ представления: bounded inline bytes/text, stream attachment или opaque resource handle;
- length (если известна), integrity digest (если нужен), expiry/lease для handle;
- capability/operation negotiation: принимаемые media kinds, encodings, inline limits и stream modes;
- временные метки/порядок для audio/video сегментов.

Сравнение data-plane подходов:

| Подход | Хорошо подходит | Основной риск |
|---|---|---|
| Inline в control message с жёстким лимитом | Небольшой текст и миниатюрные бинарные данные | Копирование/раздувание; нельзя применять к крупным payload |
| Multiplexed binary stream в том же connection | Потоковые аудио/видео и крупные объекты | Сложные framing, flow control, cancel и demultiplexing |
| Отдельный stream/channel на transfer | Изоляция больших данных от control plane | Управление каналами и их lifecycle |
| Временный opaque handle/blob endpoint | Передача control messages без копирования media; transport-independent | Нужен владелец blob, ACL/token, expiry/cleanup; remote module не должен получить unrestricted filesystem path |

**Предварительная рекомендация:** control plane обязан поддерживать inline bounded parts и непрозрачный transfer handle; окончательно выбрать multiplexed stream или отдельный data endpoint после выбора transport и конкретных audio/video сценариев. Не вводить обязательный глобальный blob store в ядро до доказанной необходимости.

### Versioning rules (proposal)

- Envelope protocol version задаёт control lifecycle и правила совместимости framing/messages.
- Capability semantic version задаёт operation names, meaning, payload schemas и stream behavior.
- Descriptor включает обе версии и объявляет совместимые варианты.
- Breaking change semantics/schema — новая major capability version; изменение envelope terminal/cancel/framing — новая major protocol version.
- Additive operation/optional field может считаться совместимой только при зафиксированном правиле unknown field/capability. Схема должна задавать ignore/reject behavior; default для неизвестного operation/media kind — reject явно.
- При handshake выбирается одна поддерживаемая версия детерминированно. Если общего варианта нет — connection не Ready.
- Переговоры не могут снижать доверие/permissions или молча добавлять capability в allowlist.

## 9. Подтверждённые решения, влияющие на семантику

- API-адаптеры модели — внутри Rust-ядра, отдельные взаимозаменяемые реализации, выбираемые конфигурацией.
- Первоначально требуются и локальные, и удалённые внешние процессы.
- Процессы работают с полномочиями root в доверенной среде модели; контракт не обещает sandbox.
- Падение роутера не приводит к автоматическому восстановлению/возобновлению его запросов в первой версии.
- Local process modules первой версии запускаются на Linux; remote modules подключаются роутером к заранее заданному endpoint без автоматической регистрации/discovery.
- Базовый remote trust: TLS + операторский token; точная credential policy уточняется.

## 10. Открытые решения

- Для `source_event` определить versioned volatile/durable delivery profiles, ack points, ordering, deduplication and recovery guarantees; ранняя рекомендация in-memory acceptance не является целевым ограничением. См. `development/router-platform-decision-analysis.md`.
- Утвердить async multi-runtime semantics из `development/router-runtime-model.md` и общие delivery/cancellation semantics из `development/router-delivery-semantics.md`.
- Зафиксировать модель module-originated `route_request`: configured route table, авторизация источника/target, response correlation, deadline/cancel propagation и запрет неявного model turn.
- Выбор и профиль схем payload: предварительно рекомендован ограниченный dynamic JSON Schema поверх control envelope; см. `development/payload-schema-profile.md`.
- Медиа data plane, inline limits, право выдачи/чтения references.
- Точные guarantees invocation (delivery, cancellation races, duplicate ID, process restart generation).
- Описывать ли side-effect/idempotency metadata декларативно или задавать поведение только в route policy.
- Дополнительные платформы для local process transport после Linux-only первой версии.
- Credential lifecycle для подтверждённого TLS + token: выпуск, безопасная передача и конфигурирование ротации/отзыва.
- Logging policy для пользовательских payload.
- Политика журналирования payload: пользователь подтверждает отсутствие ограничений действий, но требования аудита/конфиденциальности логов не уточнены.

## 11. Предлагаемые критерии завершения semantic design

- Для разных capabilities не нужны разные request/result envelopes.
- Любой вызов и событие однозначно коррелируются и завершаются.
- Невозможны тихое расширение allowlist и скрытая смена schemas.
- Для media type и передачного представления есть отдельные проверки возможностей.
- У ошибки известен класс и execution outcome; retry не выводится только из наличия ошибки.
- Спецификация и conformance fixtures реализуемы на Rust и хотя бы двух независимых языках без использования Rust SDK.
