# Проверка профиля v1 на сценариях расширения

**Статус:** анализ раннего ограниченного профиля, не утверждение требований. Пользователь уточнил целевую планку — надёжная основа большой системы на несколько лет; поэтому выводы ниже служат диагностикой недостатков раннего профиля, а не рекомендацией ограничить целевую архитектуру. Долгосрочное направление вынесено в `router-platform-foundation.md`.

## Краткий вывод

Предложенный v1 может обеспечить сильную **операционную расширяемость**: новый процесс на новом языке подключается через общий lifecycle, объявляет capabilities, а его операции связываются с уже известными типами destinations правилами конфигурации. Это хороший путь для многих request/response модулей и простых событий.

Но формулировка «роутер не придётся переписывать» верна только при важном условии: новые сценарии укладываются в уже определённые примитивы данных и потоков. Одна лишь декларативная таблица routes не делает произвольную композицию универсальной. Текущий v1 сознательно ограничивает **композиционную расширяемость**: нет payload mapping, predicate, fan-out/join, больших media streams, live config и module-specific result handling. В таких случаях можно расширить сам модуль, но часть связок придётся реализовать внутри него либо расширять протокол/роутер.

Ключевой архитектурный рубеж: новый модуль/operation должен добавляться без изменения Rust, а новый *семантический primitive* (новый вид transport, stream interaction, durable queue, fan-out semantics и т. п.) может потребовать следующей версии общего контракта/роутера. Это нормальная граница расширяемости; обещать отсутствие изменений роутера вообще для любого будущего сценария невозможно.

## Сценарии

| Сценарий | Как работает на профиле | Что удаётся без изменения Rust | Ограничение / что может потребовать расширения |
|---|---|---|---|
| Новый калькулятор или конвертер | Новый local/remote module ID, descriptor с `evaluate/convert`, input/output schemas, explicit route | Новый процесс и operation через конфигурацию; router вызывает единый invocation API | Межоперационные преобразования сложных результатов не покрыты; потребуются согласованные schemas или mapping вне router |
| Файловый/БД/API модуль | Operation вроде `read/query/fetch`, типизированный request и result; target вызывается прямым маршрутом | Подключить новый модуль и разрешить конкретные calls | Большие результаты, cursor/pagination, transaction/session affinity нужно моделировать как operation protocol; произвольная память между вызовами не гарантируется |
| Browser / automation | Модуль сам инкапсулирует browser driver, предоставляет операции `navigate/click/screenshot` | Router не знает о браузере; capabilities и schema объявляет модуль | Долгоживущий browser context требует module-owned state/handles и правил изоляции; прикладной workflow не выражается текущей простой route table |
| Внешний источник событий (webhook, watcher, queue consumer) | `source_event` с ID/payload, ack после bounded queue acceptance, route на одну operation | Можно подключить новый источник и настроить доставку без router-specific event handler | Ack не равен обработке; после router crash accepted event теряется. Нужна durable queue или processing ack — расширение, не конфигурационная настройка |
| Периодический источник / scheduler | Модуль генерирует source events самостоятельно | Сам модуль и его расписание не требуют router semantics | Router не предоставляет общий scheduler; если расписание должно управляться/коррелироваться роутером, потребуется capability и control operations |
| Sensor / IoT / telemetry | Модуль преобразует устройства в типизированные события и отправляет их | Простые события можно route-ить одному target | Высокая частота/потоковая телеметрия упирается в event rate, queue limits, batching и drop policy; профиль пока не задаёт ingress streaming/batching semantics |
| Audio/video live stream | Модуль объявляет media capability и отправляет части | Маленький inline payload годится для bounded samples | Обязательного streaming data plane нет; длинные аудио/видео, синхронизация, backpressure и partial consumption не покрыты. Не следует считать этот сценарий поддержанным v1 |
| Большой файл или архив | Передача bounded inline возможна только для малых объектов | Небольшие документы могут быть обычным typed payload | Крупный бинарный transfer исключён из обязательного профиля; нужно согласовать opaque handle/stream, ownership, expiry, integrity и permissions |
| Очередь задач / long-running job | `submit` может вернуть job handle, отдельные `status/cancel/result` operations | Можно реализовать весь job state внутри внешнего модуля; router лишь вызывает операции | Общая корреляция одного job между несколькими calls, durable state и reconnect behavior не определены. Если это common router responsibility, нужен job primitive |
| Модуль, вызывающий другой модуль | `route_request` сопоставляется с configured route; ответ возвращается caller | Прямой вызов без модели работает, authorization централизована | Сложный сценарий A→B→C, fan-out, conditional routing, result merge не описан; можно спрятать orchestration в отдельном внешнем orchestrator module, но это меняет deployment/config pattern |
| Model tool/action → module | Model destination в core loop; action допускается только если был предложен turn и разрешён policy | Новая operation может стать tool/action через descriptor/config mapping | Надо зафиксировать, как arbitrary operation name попадает в tool set без ручного Rust кода и как mapping action→module route задаётся конфигом; текущий профиль это предполагает, но не специфицирует до конца |
| Module creates child runtime | Explicit create с input, allowlisted model/profile, budget; результат по handle | Новый общий runtime запускается без специального «subagent» кода в router | Child не добавляет модули/routes, не наследует mutable context, не detach-ится; длительная работа с отключившимся parent не гарантирована |
| Нестандартный язык/библиотека | Module реализует wire contract через SDK или напрямую | Rust не нужен на стороне модуля; новые языки не должны требовать router fork | Если нужен generated SDK/сложная transport binding, practical extensibility зависит от доступности библиотек и качества примеров/conformance kit |
| Новый формат данных/операция | Descriptor объявляет schema/operation | Если укладывается в поддерживаемые JSON-like types и стандартные media kinds — router остаётся generic | Новый control semantic, неизвестные media types, custom streaming interaction или schema dialect не поддерживаются автоматически; требуется version/profile negotiation и возможно обновление Rust |

## Где именно настройки дают гибкость

Предлагаемые настройки позволяют менять без кода роутера:

1. Какие local processes и remote endpoints подключать, их команды/argv/cwd/env или credential references.
2. Какие module IDs и capabilities доверены/разрешены.
3. Какие destinations доступны и какой один route связывает конкретный source operation с target operation/model/runtime.
4. Выбор model adapter/model и ограниченных runtime profile overrides.
5. Таймауты, concurrency, очереди, размеры сообщений, runtime depth/count и другие operational limits.
6. Замену/добавление module definitions и route entries с явным merge policy при следующем запуске.

Это **deployment/routing flexibility**, не универсальная workflow-конфигурация. Не дают настраивать произвольную логику преобразования, branching по содержимому, fan-out/join, durable workflow, живое обновление config или новые data planes.

## Почему роутер обычно можно не переписывать

Новый модуль — отдельный процесс, а не новый Rust plugin. Если он:

- говорит на уже поддерживаемом transport;
- проходит общий handshake/version profile;
- описывает новые операции через поддерживаемую schema model;
- использует общие invocation/event/result/error/cancel semantics;
- принимает вход от одного разрешённого route и возвращает совместимый result;

то роутер трактует его как данные/descriptor + config, не как специальный тип. Новое название операции или новый язык не должны требовать новой ветки Rust.

Однако изменение нужно в core/router, если сценарий требует нового *общего смысла*: например, серверного reverse RPC, durable ack, two-way live stream, медиа handle, fan-out join, транзакционного результата, custom route evaluator или новой гарантии восстановления. Правильный путь — сначала проверить, можно ли выразить сценарий в существующих primitives; если нет, оформить versioned extension и conformance fixtures, а не добавлять ad hoc специальное поведение под один модуль.

## Плюсы профиля

- Маленькая и объяснимая базовая поверхность; ниже цена реализации на разных языках.
- Разделение роутера и прикладной логики: browser, database, device, model provider и т. п. остаются внешними модулями.
- Явные разрешённые маршруты уменьшают случайную связанность; direct route не вызывает модель молча.
- Непрозрачные operation payload позволяют добавлять доменные операции без новых Rust structs, если schema profile динамический.
- Изоляция отказов и unknown outcome честно отражают ограничения процессов/сетей; нет ложного exactly-once.
- Startup snapshot даёт воспроизводимую конфигурацию и упрощает conformance.

## Минусы и риски

- Статические one-to-one routes подходят для связей, но не для составного workflow. Без mapping даже простая смена структуры поля между producer/consumer может требовать adapter module.
- Запрет predicates, transforms и fan-out может вынудить писать дополнительные «glue modules» или переносить orchestration наружу. Это сохраняет универсальность router, но усложняет deployment и latency.
- Bounded inline-only baseline исключает ряд мультимодальных и крупнофайловых задач; media support нельзя заявлять шире фактической границы.
- Ack источника не durable: после ack процесс может упасть и событие потеряется. Это может быть неприемлемо для очередей/бизнес-событий.
- Child runtime не detach-ится и не гарантирует доставку результата при потере parent; годится для ограниченной иерархической работы, но не для автономных задач.
- Immutable config требует рестарта для подключения/перенастройки; простой и предсказуемый v1 ценой доступности.
- Не выбраны schema и transport, поэтому пока нельзя подтвердить реальную межъязыковую простоту. Сложный SDK может сделать «любой язык» формальным, но не практическим.
- В документе требования к schema/operation descriptor местами сформулированы как будто router validation обязательна, а в других местах — только «когда policy требует». Нужно выбрать единое правило.

## Рекомендации до принятия профиля

1. Не принимать слово «минимальный» как доказательство достаточности. Для каждого ожидаемого продукта/модуля составить таблицу: operation, payload size/type, request/stream mode, routing pattern, durability expectation, state lifetime.
2. Явно объявить v1 `request/response + bounded source events`, а не универсальной поддержкой live streams/workflows/media.
3. Оставить прикладные workflow в модулях/orchestrator modules, но только если пользователь готов владеть такими glue modules и их deployment.
4. Если же роутер должен сам соединять произвольные модульные графы, минимальный v1 профайл слишком узок: надо определить безопасный declarative mapping и fan-out/join до freeze.
5. Для любой операции, разрешённой маршрутом, schema должна быть обязательной и проверяться роутером до dispatch; schema не должна давать право маршрута. Иначе декларация типов не помогает обеспечить межмодульную совместимость.
6. Добавить conformance test «новый модуль/operation добавлен только конфигурацией и descriptor, Rust router не изменён» и cross-language implementation profile.
7. Отдельно решить, какие сценарии требуют durability: event ack acceptance, child result, task handles. Нельзя спрятать durability потребность в слове «асинхронно».

## Рекомендация по payload schema

Для этой архитектуры лучше начинать с **ограниченного dynamic JSON Schema профиля для operation payloads**, при этом control protocol может оставаться Protobuf/IDL-контрактом, если будет выбран такой wire stack.

Почему это подходит: модульные capabilities ожидаются независимо добавляемыми; их payload schemas должны прибывать вместе с descriptor, а добавление новой операции не должно требовать редактирования общего IDL, релиза Rust router или синхронного codegen для всех модулей. JSON Schema даёт динамическое описание, а router может отклонить несовместимый payload до side effect.

Цена: JSON Schema не обеспечивает одинаковую типобезопасность компиляции; общий validator profile неизбежен, и «поддержка JSON Schema» без зафиксированного dialect/keyword set даст разное поведение библиотек. Поэтому нужен узкий versioned subset, локальные refs, запрет внешней подгрузки, единые limits, обязательные conformance fixtures и генераторы typed SDK как удобный, но необязательный слой. Не рекомендую opaque JSON без schema для маршрутизируемых operations: он ослабляет проверку совместимости и переносит все ошибки на target. Если же набор capabilities будет закрытым и всегда выпускаться вместе с router, тогда Protobuf/IDL payload schemas могут быть лучше по compile-time safety и generated types.

## Итоговая оценка

Профиль выглядит разумным как **минимальное control/routing ядро** и хорошей точкой расширения для модулей с обычными typed request/response и простыми source events. Он недостаточен как универсальный движок workflow, событийной шины с гарантированной доставкой или мультимодального streaming runtime.

Подтверждённый архитектурный принцип: router предоставляет универсальные инструменты, а внешние модули реализуют логику. Поэтому композиция может использовать общие fan-out/join/task primitives, но порядок и предметные условия не должны превращаться в router-owned workflow DSL. Этот принцип уточнён в `router-platform-foundation.md`.
