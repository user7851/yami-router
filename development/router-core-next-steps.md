# Ближайший план: стабильные ядро и роутер

**Статус:** план проектирования синхронизирован с нормативной целевой спецификацией `development/router-platform-specification.md`. Новая реализация в другом чате должна следовать ей; supporting proposals являются историей/обоснованием и уступают спецификации при конфликте. Оставшиеся пункты ниже — implementation gates, не открытые архитектурные вопросы.

## Цель

Спроектировать основу будущей системы до реализации: Rust-ядро и роутер, внешние модули на любом языке, единый версионируемый контракт и универсальные примитивные правила. Старые модули и их контракты считаются прототипами и не задают требований совместимости.

## Архитектурные ограничения, подтверждённые пользователем

- Ядро и роутер реализуются на Rust.
- Все расширения подключаются как внешние процессы; внутрипроцессные плагины не рассматриваются.
- Модули могут быть написаны на любом языке, если реализуют общий внешний контракт.
- Текущие модули — тестовые прототипы; подгонять под них новый дизайн и сохранять их совместимость не нужно.
- Цель — надёжная, расширяемая основа большой системы на несколько лет развития; не сводить архитектурную цель к минимальному профилю. Реализация может идти этапами, но долгосрочные семантические возможности и пути расширения должны быть спроектированы заранее.
- Будущие интеграции могут передавать роутеру при запуске выбор model adapter/provider/model и конфигурацию модулей (включая команды/пути); роутер не реализует и не знает о web UI.
- Роутер должен поддерживать прямую маршрутизацию команд и результатов между модулями без запуска модели по умолчанию.
- Роутер асинхронный и должен одновременно обслуживать несколько независимых runtime; модуль может запросить запуск нового runtime с явными аргументами (primitive для построения субагентов, без специальной логики субагентов в роутере).
- Не подключаться к VM и не публиковать коммиты без отдельного указания.
- Существующие пользовательские изменения сохранять. Старый handoff Python-проекта архивирован в `archive/legacy-python-agent/session-handoff.md`; не переносить оттуда секреты в актуальные документы.

## Порядок работ и отметки выполнения

### Шаг 1. Границы системы и инварианты

- [x] Прочитать описание текущей реализации из `development/router-module-design-questions.md`.
- [x] Отделить факты/риски MVP от требований будущей системы в `development/router-core-existing-state-review.md`.
- [x] Зафиксировать подтверждённые ограничения: Rust для ядра/роутера, все модули внешние, любой язык при общем контракте, без требования совместимости со старым контрактом.
- [x] Сформировать проект границ ядра, роутера, внешнего процесса-модуля и модельного API-адаптера в `development/router-core-boundaries.md`.
- [x] Сформулировать рабочую трактовку отказоустойчивости, отмены и безопасных повторов в проекте границ.
- [x] Согласовать границу model API: адаптеры внутри ядра, отдельные взаимозаменяемые реализации.
- [x] Согласовать remote scope: удалённые модули нужны с первой версии, наряду с локальными.
- [x] Согласовать модель полномочий: root по умолчанию в среде модели, без sandbox/ограничения действий; защищать только доверие к удалённому control channel.
- [x] Согласовать поведение падения router: чистый отказ, без возобновления запросов первой версии.
- [x] Утвердить deployment scope: Linux для локальных процессов, remote known endpoint с исходящим подключением роутера, TLS + token.
- [x] Зафиксировать TLS/token trust, credential reference/rotation, secret-safe logging и границы полномочий в целевой спецификации.
- [x] Утвердить архитектурную границу: router даёт инструменты, modules — логику; подробный normative contract — `development/router-platform-specification.md`.

**Критерий шага:** целевые инварианты и engineering choices отделены от implementation gates; старое MVP не задаёт требований совместимости. Нормативный контракт находится в `router-platform-specification.md`.

### Шаг 2. Языконезависимый контракт модулей

- [x] Составить предварительную доменную модель: capability, operation, descriptor/discovery, invocation, stream/event, terminal outcome, error и cancellation — `development/router-core-contract-semantics.md`.
- [x] Составить перечень требований и сценариев wire-контракта в `development/router-core-protocol-design.md`.
- [x] Выделить JSON-RPC + схемы, собственный JSON envelope, IDL/RPC и MCP для сравнения без преждевременного выбора.
- [x] Составить сравнительный обзор contract/serialization и transport-кандидатов в `development/router-core-options-review.md`.
- [x] Уточнить scope remote/local и границу model API по ответу пользователя.
- [x] Сравнить статическое объявление, динамическое discovery и гибрид capabilities; подготовлена рекомендация с конфигурационной policy и runtime descriptor.
- [x] Детализировать typed multimodal parts, bounded inline/reference/stream варианты и consumer capability negotiation на семантическом уровне.
- [x] Предложить разделение версий envelope/capability/schema и обработку неизвестных полей/типов.
- [x] Зафиксировать черновую семантику конкурентных/потоковых invocation, cancellation races, terminal outcomes, delivery и idempotency.
- [x] Предложить минимальный server-initiated source_event/ack путь без произвольного обратного RPC.
- [x] Свести invocation/module request/event/task delivery, cancellation races и unknown outcomes в нормативный `router-platform-specification.md`; base volatile guarantee отделена от будущего durable profile.
- [x] Зафиксировать schema evolution, bounded inline/chunked transfer, remote credential/logging policy и finite-limit requirements в нормативной спецификации; durable profile остаётся явно deferred extension.
- [x] Зафиксировать hybrid discovery: configured identity/trust + descriptor handshake, allowlist intersection и immutable snapshot per generation.
- [x] Составить проект прямого module-to-module request/response (`development/routing-rules.md`); нормативную route semantics закрепить по `router-platform-specification.md` §4.3.
- [x] Зафиксировать границу: внешний компонент передаёт общие startup arguments/configuration; роутер не знает про UI и не предоставляет UI-specific live reconfiguration API.
- [x] Составить проект async runtime manager в `development/router-runtime-model.md`; normative API/lifecycle/limits закреплены в `router-platform-specification.md` §§6.2, 8, 11.
- [x] Сравнить wire/transport candidates в `development/protocol-stack-evaluation.md`; целевой выбор закреплён в `router-platform-specification.md` §3. Interoperability checks выполняются в ходе реализации.
- [x] Подготовить initial protobuf IDL `development/protocol/router_module.proto`, protocol README и точный `router-json-schema-1` keyword/validation profile. Компиляция IDL и межъязыковые fixtures проверяются в ходе реализации.
- [x] Составить проект conformance fixture matrix для success, streams, cancellation, routing, child runtimes, media и отказов — `development/protocol-conformance-plan.md`.
- [x] Подготовить нормативный bounded JSON Schema profile `development/payload-schema-profile.md`; numeric semantics закрепляют binary64/JCS equality, а deterministic work budgets и best-effort deadline определены в §11. Межвалидаторная сверка и resource-limit vectors выполняются в ходе реализации.
- [x] Подготовить общий проект delivery/cancellation semantics (`development/router-delivery-semantics.md`) для invocation, module requests, source events и child runtime create/result.
- [x] Сформирован проект минимального semantic profile v1 — `development/router-v1-semantic-profile.md`; после уточнения цели владельца он считается лишь ранним вариантом реализации, не целевым архитектурным профилем.
- [x] Подготовлен целевой проект долгосрочной платформы — `development/router-platform-foundation.md`.
- [x] Построена сценарная матрица большой платформы с analysis выводами по reliability, composition, data plane и возможным этапам — `development/router-platform-scenario-matrix.md`.
- [x] Проанализированы развилки workflow ownership, fan-out/join, durability, long tasks, data plane, schema и config generations — `development/router-platform-decision-analysis.md`.
- [x] Зафиксировать принцип ответственности: router предоставляет инструменты, modules реализуют предметную/workflow логику; router не превращать в domain workflow engine.
- [x] Свести целевую архитектуру, protocol/profile decisions, state semantics, boundaries, deferred extensions и conformance acceptance в нормативный документ `development/router-platform-specification.md`.
- [x] Закрепить базовые решения в нормативной спецификации (Protobuf/gRPC + UDS/TLS; bounded JSON Schema profile); validation tasks перечислены как работы этапа реализации.
- [ ] В ходе реализации закрепить `protoc`/gRPC toolchain, скомпилировать IDL и проверить generated bindings.
- [ ] Вместе с соответствующими компонентами выполнить межъязыковые UDS/TLS interoperability, `router-json-schema-1` golden vectors, Linux process-tree tests и fault-injection/conformance fixtures; это implementation validation, не блокер старта реализации.
- [ ] Подготовить два non-Rust reference/mock modules и пройти base-profile conformance в процессе разработки; при воспроизводимом несоответствии предлагать versioned contract change.
- [x] Зафиксировать отдельный handoff `development/IMPLEMENTATION-HANDOFF.md` для технической реализации Rust core/router по нормативной спецификации, без неявного изменения архитектурных гарантий.
- [x] Составить отдельную модель ошибок, outcome/cause/execution knowledge и retry hints — `development/router-error-model.md`.
- [x] Свести вопросы согласования v1 в `development/router-v1-review-checklist.md`; старые документы синхронизировать после выбора базового профиля, не выдавая проекты за утверждённые.

**Критерий готовности документации:** архитектурные semantics и target choices закреплены в `development/router-platform-specification.md`. Компиляция IDL, golden vectors, mocks и conformance проверки — задачи реализации, а не условие её начала.

### Шаг 3. Модель внешнего процесса и транспорта

- [x] Составить lifecycle и модель ошибок внешнего процесса в проекте `development/router-core-module-process-proposal.md`.
- [x] Описать дедлайны/cancel, лимиты/backpressure, завершение процесса, конфигурацию/секреты и conformance-сценарии.
- [x] Сравнить transport options для local + remote scope; нормативный победитель (gRPC/HTTP2 over UDS/TLS) выбран в `router-platform-specification.md` с feasibility gate.
- [x] Зафиксировать Linux local process target, known remote endpoint без регистрации/discovery и TLS + token как базовый remote trust.
- [x] Утвердить требование поддержки локальных и удалённых модулей с первой версии.
- [x] Утвердить полномочия root в доверенной среде модели и отсутствие sandbox/ограничения действий; удалённый канал при этом должен быть аутентифицирован и защищён.
- [x] Утвердить чистый отказ роутера без восстановления запросов первой версии.
- [x] Выбрать целевые transport bindings: gRPC/HTTP2 service по Linux UDS для local и TLS/TCP для remote; launch/readiness semantics закреплены в нормативной спецификации, transport tests выполняются при реализации.
- [x] Зафиксировать proposal общей startup configuration в `development/router-configuration.md`; нормативные precedence/replace/path semantics определены в `router-platform-specification.md` §8.1.
- [x] Зафиксировать remote known endpoint, Linux local target и базу TLS + token.
- [x] Описать TLS/token credential rotation/revocation policy и Linux process-tree shutdown contract; конкретную системную primitive подтвердить process-tree conformance gate.
- [x] Свести нормативную process lifecycle/transport semantics в `development/router-platform-specification.md`; отдельный process model остаётся supporting implementation note, не blocker архитектуры.

**Критерий документации:** process lifecycle и отказные semantics закреплены в `router-platform-specification.md` §§3, 8, 12; alternative binding оформляется versioned decision с сохранением семантики.

## Supporting design documents

- [x] `development/routing-rules.md` — supporting proposal примитивов маршрутизации; нормативная семантика находится в `router-platform-specification.md` §4.3.
- [x] `development/router-configuration.md` — supporting proposal startup configuration; нормативные precedence и merge semantics находятся в `router-platform-specification.md` §8.1.
- [x] `development/router-runtime-model.md` — supporting proposal runtime lifecycle; нормативные semantics находятся в `router-platform-specification.md` §§6.2, 8, 11.
- [x] `development/model-core-boundary.md` — supporting proposal границы model core; нормативные ownership/action handoff semantics находятся в `router-platform-specification.md` §10.
- [ ] В ходе реализации выпустить machine-readable semantic/wire fixtures, два non-Rust reference/mock modules и пройти contract/fault-injection conformance; acceptance cases нормативно определены в спецификации.
- [x] Составить рабочий реестр решений `development/router-contract-decisions.md` и системную модель исполнения `development/router-execution-model.md`; реестр отделяет подтверждённое от предложений и открытых пунктов.

## Рабочие правила

- Реализацию вести по нормативной спецификации. Архитектурные решения не менять молча; toolchain/interoperability/conformance checks выполнять вместе с компонентами, а не использовать как искусственный блокер начала реализации.
- После утверждения спецификации реализовать новый проект по ней как отдельный фундамент; перенос/переписывание прикладных модулей не смешивать с реализацией ядра/роутера и планировать отдельно.
- Не объявлять предположение решением; для нормативного документа выборы помечены как целевой contract, а environment-dependent значения — implementation gate/defaults. Не поднимать повторно закрытые architecture decisions без конкретного feasibility evidence.
- Изучать существующий код только как справочный материал, а не как источник обязательной совместимости.
- Перед каждой правкой проверять Git-статус; не затрагивать существующие незакоммиченные файлы без необходимости.
- После завершения этапа обновлять отметки в этом плане и фиксировать утверждённые решения в профильном документе.
- Не включать секреты, пароли, токены и ключи в документацию.

## Журнал

- Опросник найден и изучен. Он документирует фактический Python MVP, прямо не являясь целевой спецификацией. Создан разбор `development/router-core-existing-state-review.md`.
- Проект границ подготовлен в `development/router-core-boundaries.md`; он обозначен как предложение, содержит границы компонентов, трактовку надёжности и открытые решения.
- Предварительные wire-варианты и требования вынесены в `development/router-core-protocol-design.md`; варианты перечислены без преждевременного выбора.
- Сравнение wire/serialization и локальных transport-кандидатов с критериями вынесено в `development/router-core-options-review.md`; все рекомендации помечены как неутверждённые.
- Процессная модель и transport-кандидаты вынесены в `development/router-core-module-process-proposal.md`; после ответа пользователя proposal обновлён для обязательной поддержки local + remote с первой версии, root-полномочий без sandbox и чистого отказа роутера без восстановления.
- Семантическая модель контракта (capability/operation/invocation/stream/error/media/versioning), включая варианты discovery, server-initiated events, cancellation races и delivery outcomes, расширена в `development/router-core-contract-semantics.md`; предложения не объявлены нормативной спецификацией.
- Созданы проекты startup configuration (`router-configuration.md`), declarative routing (`routing-rules.md`) и async multi-runtime lifecycle (`router-runtime-model.md`). Во всех документах отделено подтверждённое от предложений и открытых решений; это материалы для завершения спецификации, не нормативный контракт.
- Model API adapters подтверждены как внутренние заменяемые модули Rust-ядра; remote модули нужны в v1; полномочия root и чистый отказ подтверждены пользователем.
- Подтверждены Linux local processes, router-originated connection к configured remote endpoint без discovery, TLS + token. Credential/logging policy, `router-json-schema-1`, base data plane и delivery/cancellation semantics закреплены в `router-platform-specification.md`; durable/live-media extensions отложены.
- Опросник и старый код используются только как справка/источник тестовых сценариев. В ходе работы был создан временный Rust-каркас до завершения проектирования; после уточнения процесса он удалён, чтобы не становился случайным архитектурным основанием. До отдельного согласования спецификации реализация не ведётся.
