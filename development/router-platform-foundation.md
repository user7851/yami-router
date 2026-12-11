# Целевая основа платформы роутера и ядра

**Статус:** проект направления архитектуры, основанный на требовании построить надёжную базу для большой системы и нескольких лет развития. Это не утверждение всех конкретных механизмов и не план реализовать всё в первом релизе. Документ заменяет «минимальность v1» как критерий успеха: сначала определяются долгосрочные инварианты и возможности платформы, затем выбирается безопасная очередность реализации.

## 1. Цель

Построить Rust-ядро и асинхронный router как устойчивую платформу для независимо развиваемых внешних модулей на разных языках. Новые доменные модули и operations должны добавляться без правок ядра/роутера, когда используют уже определённые примитивы платформы. Новые общие примитивы вводятся через версионируемые расширения и conformance tests, а не ad hoc код под конкретный модуль.

Платформа должна позволять постепенно реализовать сложные продуктовые возможности: композицию операций, параллельную работу, долгие задачи, надёжные события, мультимодальные данные, несколько runtime и разные model adapters. Роутер при этом остаётся универсальным: не знает о UI, продуктовых сессиях, названиях прикладных модулей или конкретном сценарии пользователя.

Нельзя обещать, что любой будущий транспорт или новый фундаментальный смысл не потребует изменения Rust. Архитектурная цель — локализовать такие изменения, сохранять обратную/версионную совместимость и не переписывать пользовательские модули и базовую модель исполнения при добавлении возможностей.

## 2. Требования верхнего уровня

### Расширение

- Модуль — отдельный процесс, реализующий опубликованный межъязыковой контракт; конкретная операция описывается динамическим descriptor/schema и конфигурацией.
- Имена новых операций, новые доменные payloads и новые языки не требуют изменения Rust-кода, если они находятся в поддерживаемых версиях протокола, schema и transport profiles.
- Обязательны совместимость версий, negotiation поддерживаемых возможностей, неизвестные поля/расширения и независимый conformance kit/SDK.
- Контракт предусматривает именованные/versioned extension profiles, чтобы добавлять media, durable delivery или иные возможности без ломки базового контракта.

### Исполнение и композиция

- Общая модель должна покрывать unary request/response, потоковые события/частичные результаты, server-originated events и долгие операции с handle/lifecycle.
- Владелец workflow/domain logic — модуль: он определяет шаги, условия, выбор целей и смысл результатов. Router не становится универсальным workflow/DSL engine и не содержит предметных ветвей.
- Router предоставляет модулям общие execution primitives, необходимые для надёжной композиции: параллельный запуск разрешённых invocation, correlation/causal links, deadlines, cancellation, budgets, delivery/durability profiles, branch outcomes и typed aggregation inputs/results. Модуль-оркестратор решает, когда и как их использовать.
- Контракт должен позволять модулю выразить последовательную композицию, fan-out/join policies (all/any/quorum либо согласованный набор), частичные результаты и обработку ошибок ветвей без module-specific кода в Rust router. Универсальная декларативная workflow graph в router не является целевым требованием; отдельная workflow service может быть внешним модулем.
- Router проверяет authorization и ресурсы, выполняет запрошенные примитивы и фиксирует их outcomes, но не выводит предметные действия из имени capability, payload или product convention.
- Ни module-to-module routing, ни event delivery не запускают модель автоматически. Вызов model adapter, создание runtime и другие control actions — явные типизированные destinations.
- Независимые runtime, child runtime и долгие задачи получают ясные identity, budgets, cancellation, parent/child policy и правила поведения при разрыве инициатора.

### Надёжность и доставка

- Различать transport delivery, router acceptance, execution start, terminal outcome и внешнее side effect. Не обещать exactly-once без внешнего механизма, который действительно может его обеспечить.
- Спецификация должна предусматривать delivery profiles как минимум для best-effort/volatile и durable acknowledged delivery, с понятными ack points и поведением при restart.
- Долговечные очереди и журнал исполнения должны иметь явную политику хранения, дедупликации, backpressure, ограничений, очистки и восстановления. Durable acceptance означает сохранение по определённому failure model, а не абстрактную «надёжность».
- Для вызова после возможного dispatch, если terminal outcome недоступен, возвращается `unknown` с execution knowledge; retry/reconciliation задаются явно.
- Система должна допускать чистый отказ и отсутствие resume/replay в первой поставке, если это выбранный rollout, но это не должно навсегда исключать версионированное durable execution profile.

### Данные и media

- Payload schema — независимый от языка контракта механизм с детерминированной валидацией и проверкой совместимости.
- Data plane должен предусматривать не только небольшие inline payload, но и большие бинарные объекты/медиа: передачу по stream или ограниченным opaque handles, integrity, ownership, authorization, lifetime/lease, backpressure и cleanup.
- Live media/streaming (если входят в целевые сценарии) должны иметь явные semantics для chunk ordering, timestamps, partial consumption, cancellation и resource accounting; одного JSON поля с байтами недостаточно.
- Control plane и data plane могут быть разными, но их correlation, permission и lifecycle связываются нормативно.

### Конфигурация и эксплуатация

- Конфигурация описывает модули, endpoints, capabilities, routes/policies, model adapters, limits, delivery/media profiles и credential references.
- Startup snapshot обязан оставаться валидным и воспроизводимым. Live changes могут быть отдельной возможностью, но architecture должна иметь модель generation/snapshot и атомарного применения, чтобы подключение новых модулей не означало остановку всей системы навсегда.
- Все очереди, streams, invocations, runtimes и media имеют ограниченные ресурсы и явный overload behavior.
- Наблюдаемость связывает process/module generation, runtime, invocation, route, event и data transfer correlation IDs, не раскрывая secrets и payload по умолчанию.
- Remote modules используют заранее заданные endpoints и исходящий router connection с TLS + token; credential lifecycle, rotation/revocation и trust policy специфицируются.
- Для Linux local processes специфицируются запуск, readiness, shutdown, process-tree cleanup и поведение при orphan descendants.

## 3. Архитектурные границы

### Rust core

Владение model adapters и нейтральной моделью model requests/responses/actions/usage. Loop ownership, action handoff, streaming и provider capability negotiation должны быть решены как часть платформенной архитектуры, а не оставлены неявной детали конкретной реализации.

### Rust router

Владение внешними process/connection generations, общим контрактом, authn/authz, routing, execution coordination, runtime lifecycle, delivery semantics, resource limits и нейтральной observability. Router не содержит domain-specific workflows, UI/session storage или module-specific branches.

### Внешние модули

Владение интеграцией с продуктами/средами и собственным доменным состоянием. Долгое состояние должно быть представлено через контрактные handles/operations, если роутер/модуль должны обращаться к нему между вызовами; нельзя предполагать случайную in-memory affinity.

### Внешние модули — владельцы логики

Внешние модули владеют прикладной логикой, включая порядок действий, условия, выбор между альтернативами, retry policy на уровне сценария и трактовку частичных результатов. Workflow/orchestrator module — обычный внешний модуль, а не специальная часть router.

Router предоставляет ему универсальные инструменты исполнения и надёжности: авторизованные вызовы, параллельные branches, correlation, deadline/cancel propagation, bounded/durable delivery profiles, task handles и terminal outcomes. Router не заставляет модули повторно реализовывать базовые механизмы, но и не принимает за них предметные решения.

## 4. Необходимые семантические возможности целевой платформы

Это целевые области спецификации, а не требование выпустить всё сразу:

1. Версионируемые descriptors, capability/schema negotiation и compatibility rules.
2. Unary и streaming invocation с terminal outcomes и partial results.
3. Module-originated requests и server-originated events без произвольного reverse RPC.
4. Типизированные routes и универсальные composition primitives (branch invocation, join results, cancellation/budgets); порядок и предметная логика принадлежат модулю-оркестратору, не router DSL.
5. Cancellation/deadline propagation, unknown outcome, idempotency/retry/reconciliation.
6. Volatile и durable event/task delivery profiles; restart/recovery semantics.
7. Несколько runtime, child creation, long-running task handles, explicit detach/orphan policy.
8. Bounded inline data, large object transfer и media stream lifecycle.
9. Immutable config generation и последующая безопасная reconfiguration model.
10. Resource accounting, per-tenant/runtime/module limits, backpressure and overload behavior.
11. Credential isolation, TLS policy, process lifecycle, diagnostics/audit and secret-safe logs.
12. Cross-language SDKs, reference mock implementations and machine-checkable conformance suite.

Если возможность не нужна для первой production-итерации, её можно отложить, но следует указать compatibility point: какие версии descriptor/protocol/config и какие primitives позволят добавить её без разрыва уже работающих модулей.

## 5. Как выбирать scope первой поставки

Первая production-итерация не обязана реализовать все целевые возможности. Отбор производится по сценариям и рискам, а не ради минимального списка:

- Обязательные текущие use cases должны быть сквозными и реально работоспособными.
- Для отложенных возможностей фиксируются архитектурные seams, version negotiation и migration path.
- Не включать в baseline semantics обещания, которые нельзя выполнить тестами (например, durable ack без crash-consistency design).
- Не исключать фундаментальные категории заранее только ради простоты (например, объявлять router навсегда one-to-one или inline-only).
- Для каждой возможности указывать: пользовательский сценарий, гарантию, failure model, ограничения ресурсов, backward compatibility и conformance cases.
- До production-кода заморозить normative contracts и протестировать независимую реализацию на другом языке; далее развивать контракт через совместимые версии/extensions.

## 6. Риски, которые нужно закрыть до утверждения архитектуры

- Долгие задачи, event processing и parent disconnect: кто хранит state, как сообщаются результат и отмена.
- Выбор исполнения workflows: declarative graph, external orchestrator module или их сочетание.
- Точки durable acknowledgement и crash-consistency model.
- Стабильность module identity vs process generation и routing во время reconnect/config generation transition.
- Schema/profile выбор и совместимость между producer/consumer при динамическом подключении modules.
- Large media data-plane, ownership/lease и permissions.
- Model loop ownership, action handoff и возможность разных provider capabilities.
- Hot configuration rollout, concurrent generations, draining и rollback.
- Формальные resource budgets и защита от overload.
- Какие гарантии обеспечивает router, а какие остаются responsibility target/external storage.

## 7. Практический вывод

Целевой ориентир — **универсальная платформа исполнения, где router предоставляет надёжные инструменты, а внешние модули реализуют логику**. Router не является предметным workflow engine; он должен дать межъязыковой contract для вызовов, событий, потоков, долгих задач, ресурсов, отмены и delivery guarantees. Простота Rust implementation важна, но не должна достигаться закрытием архитектурных дверей, необходимых продукту.
