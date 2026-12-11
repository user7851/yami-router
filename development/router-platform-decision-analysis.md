# Анализ ключевых архитектурных развилок платформы

**Статус:** инженерный анализ для подготовки целевой спецификации. Это не утверждение решения. Вместе с `router-platform-foundation.md` и `router-platform-scenario-matrix.md` отвечает на вопрос, какие общие возможности должны принадлежать платформе, чтобы избежать повторной реализации reliability logic в каждом модуле.

## Краткий вывод

Разделить **инструменты исполнения** и **логику**:

- Rust router/runtime владеет универсальными механизмами: identity, correlation, invocation/task/event lifecycle, deadlines, cancellation, admission, resource accounting, delivery/durability guarantees, outcomes и observability.
- Внешние модули владеют всей предметной логикой: порядком шагов, выбором ветвей, retries на уровне сценария, обработкой partial results и смыслом результата. Orchestrator — обычный внешний модуль.
- Router не должен быть workflow DSL/engine и не должен интерпретировать product-specific graph; он предоставляет primitives, которыми module orchestrator строит нужный процесс.
- Не следует заставлять каждый модуль повторно реализовывать общие надёжные механизмы (dedup, durable task state, parent/child lifecycle, cancellation); они входят в инструментарий router.

Конкретные API можно добавлять поэтапно, но контракт должен заранее определить необходимые capabilities для composition, fan-out/join, long-running tasks, durable events и data transfer.

## 1. Владение workflow execution

| Вариант | Что реализует router | Что реализует внешний module | Сильные стороны | Риски |
|---|---|---|---|---|
| A. Router как только RPC dispatcher | Соединения и отдельные calls | Все retries, fan-out/join, state и recovery | Свобода логики и небольшой router | Модули повторяют reliability primitives; сквозные ограничения/отмена/наблюдаемость непоследовательны |
| B. Полный workflow engine в router | Предметно-нейтральный только на словах, фактически DSL, branching, graph scheduler, persistence policy | В основном domain operations | Общая композиция в одном месте | Router принимает на себя логику; большой публичный DSL и риск привязки продукта к router |
| C. Router как execution platform, modules как logic (предпочтительное направление) | Общие инструменты: calls, branches, joins primitives, task/event lifecycle, identity, auth, deadlines/cancel, budgets, durability and outcomes | Порядок, условия, выбор операций, retry policy и интерпретация результатов | Общие гарантии без domain workflow engine; policy остаётся межъязыковой и заменяемой | Нужно тщательно спроектировать API primitives, чтобы workflow module не стал вынужденным дубликатом router reliability |

**Предварительный вывод:** направление C подтверждено пользователем формулировкой «Роутер даёт инструменты, модули — логику». Это архитектурный принцип, не утверждение конкретных API. Детализировать primitives на сценариях: model tool loop, автономная последовательность без модели, parallel fan-out/join, restart долгой задачи и upgrade во время исполнения.

## 2. Смысл fan-out/join

Fan-out/join должен быть моделью исполнения, а не просто списком destination в конфиге.

Для `fan-out` runtime создаёт N ветвей с уникальными child invocation IDs, общим causal parent, общим/ветвевым deadline и budget. Каждая ветвь получает независимый outcome; повтор одного branch result не увеличивает число завершённых ветвей.

Для `join` нужно определить:

- `all`: ждать все ветви, включая terminal failure/cancel/unknown;
- `any`: завершить после первого допустимого результата и отменить оставшиеся;
- `quorum(k)`: завершить после k допустимых terminal success либо доказанной невозможности quorum;
- как правило, допустимый success — это только валидный success, а не любое завершение;
- кто и как формирует partial result, если часть ветвей провалилась;
- будет ли join сразу terminal при branch unknown или сможет ждать/reconcile;
- как side effects ветвей учитываются при отмене;
- можно ли повторять отдельную ветвь и какая idempotency key используется.

Join semantics должны быть версионируемыми. Неопределённое поведение вроде «вернуть то, что успело» не должно быть скрытым default.

**Совет для первой реализации:** начать с строго типизированных `all` и `any`, если обязательные сценарии их покрывают; `quorum`, conditional fan-out и compensations могут быть отдельными extensions. Это не означает запрет этих features в архитектуре.

## 3. Volatile vs durable delivery

Доставка должна объявлять не один абстрактный флаг `reliable`, а конкретный профиль:

| Профиль-кандидат | Ack означает | После process crash | После host/disk failure | Предполагаемая роль |
|---|---|---|---|---|
| Volatile accepted | Принято в ограниченную память router | Потеря может быть допустима и явно отражена | Потеря допустима | Telemetry, transient UI progress |
| Process-durable | Зафиксировано в local journal с определённой fsync policy | Восстанавливается после process restart | Не обязательно переживает host/disk loss | Локальные фоновые tasks, если одного диска достаточно |
| Replicated durable | Зафиксировано в storage, выдерживающем заявленный набор отказов | Восстанавливается | Переживает только явно перечисленные replica/storage failure domains | Критичные event/task workflows |

Для каждого профиля нужно указать: ack point, RPO/RTO, ordering, dedup retention, backpressure, quota/full behavior, cleanup/retention, encryption/secret handling, upgrade/migration и поведение при неопределённом external side effect.

**Принципиальный предел:** запись dispatch intent перед отправкой не исключает окно «target выполнил side effect, но router не записал terminal». Нужен target idempotency/dedup contract, transaction coordinator для конкретной интеграции или `unknown` с reconciliation. Не называть такую схему exactly-once.

**Рекомендация:** специфицировать delivery profile negotiation и ack points сейчас; storage backend выбрать после failure-model и эксплуатационных требований. Нельзя обещать replicated durability, пока не выбраны владение storage, replica protocol и recovery/fencing.

## 4. Долгие задачи, runtime и ownership

Короткая invocation identity не заменяет durable task identity. Для долгой работы требуются как минимум разные concepts:

- `invocation_id` — конкретный dispatch к одной operation;
- `task_id`/handle — долгоживущая логическая работа и её state;
- `runtime_id` — scope исполнения/контекста;
- `event_id` — сообщение/изменение состояния в delivery stream.

Нужно решить:

1. Task принадлежит parent runtime, caller principal, module или отдельному owner lease?
2. Разрыв временного control connection оставляет task работающим? На какой срок?
3. Что означает detach: только независимое завершение или также смену owner/result subscriber?
4. Как результат получают повторно: retained terminal query, event subscription, mailbox или callback?
5. Когда task state/handle истекает и как контролируется утечка orphan tasks?
6. Как отмена взаимодействует с in-flight branches и внешними побочными эффектами?
7. Переживает ли task router restart, а если да — какие module/adapter generations должны быть восстановимы?

**Рекомендация:** не связывать существование долгой задачи с открытой network connection. Connection — delivery path, не ownership. Durable task profile должен иметь стабильный handle, явный owner/authorization scope и способ получить terminal outcome после reconnect. Для volatile task такое поведение может быть ограничено, но отличие должно быть заявлено.

## 5. Declarative graph и версия исполнения

Если execution plan задаёт несколько шагов, определение graph должно иметь immutable version/hash. Каждый запущенный execution ссылается на точную версию, иначе live config update может изменить смысл уже идущего workflow.

Нужно разделить:

- **definition:** steps, edges, schemas, permitted destinations, join/error policy;
- **execution state:** branch statuses, outputs/handles, deadlines, cancellation, retries;
- **module generation:** фактический process/remote connection, capability descriptor;
- **config generation:** routes, policy, limits, model/profile.

При запуске платформа должна либо pin-ить все поколения до terminal, либо иметь явное правило безопасной миграции. Рекомендация для первой durable модели — pin-ить execution definition и destination policy; module process generation может быть заменена только там, где protocol semantics допускает это, без silent replay активного вызова.

Произвольный код/выражения в config не обязательны для расширяемости. Можно начать с небольшой типизированной нотации, поддержать versioned step kinds и отправлять сложные решения внешнему orchestrator.

## 6. Data plane

| Подход | Преимущества | Риски/ограничения |
|---|---|---|
| Inline bytes в control payload | Простота для небольших значений и fixtures | Копии, память, большие frame, неудобный streaming/backpressure; опасно для image/video/archive |
| Отдельный stream на transport session | Естественный backpressure и partial transfer | Требует multiplexing, reconnect behavior, flow control, media metadata; разные transports должны совпасть по semantics |
| Opaque transfer handle | Может переживать отдельные calls и remote transfers; payload не загромождает control plane | Нужен store/transfer service, lease/expiry, permissions, cleanup, integrity, availability и риск утечки handle |

**Рекомендация:** определить нейтральную `DataRef/Transfer` abstraction и lifecycle независимо от конкретного backend. Поддержать inline как оптимизацию малых payload; для больших объектов выбрать stream, handle или оба по сценариям. Handle обязан быть scoped и не служить bearer credential сам по себе без явного безопасного design.

Live audio/video требует отдельного media stream profile с chunk metadata, timestamps/sequence, codec/content type, loss/partial semantics и backpressure; не смешивать это с transfer одного готового файла.

## 7. Config rollout и live changes

Immutable startup config — хороший safety baseline, но рост модулей/политик требует обновлений без полной остановки. Следует заранее определить config generation lifecycle:

`candidate -> validated -> published -> serving -> draining -> retired`

Публикация атомарна: новая работа видит целый snapshot, а не частично обновлённую route table. Уже начатый execution сохраняет pinned config/plan identity. Старые generation закрываются после drain или deadline; rollback создаёт новую generation из предыдущего snapshot, не переписывает факты прошлых execution.

Не каждое поле можно обновлять live: credentials/endpoint, trust roots, module command, schema, route permission и model policy имеют разные compatibility/risk. Для каждого класса задаются restart-only/live/drain-required policy.

## 8. Payload schema: рекомендация с условиями

Для открытого набора независимо поставляемых модулей предпочтителен dynamic schema descriptor, чтобы новая domain operation не требовала общего IDL release и синхронного codegen всех участников. На текущих кандидатах это склоняет выбор к ограниченному JSON Schema profile для payload, при статически специфицированном control envelope (например Protobuf, если feasibility подтвердится).

Но есть важный нюанс: схемы должны проверять не только форму JSON, но и evolution/compatibility между producer и consumer. Нужны:

- versioned schema identity/digest;
- строгий dialect/keyword set, лимиты сложности и запрет network references;
- правила required/additional properties/defaults/unknown fields;
- совместимость input/output при route binding;
- deterministic validation fixtures на Rust и минимум двух целевых module languages;
- code generators/typed bindings как удобный слой, не источник истины.

Если выбранный schema profile окажется слишком ограниченным для rich typed/media payloads, надо сравнить IDL/registry альтернативу и не пытаться упаковать все типы в неструктурированный JSON.

## 9. Последствия для спецификации и реализации

До начала production implementation нужно закрыть следующие cross-cutting state machines:

1. Operation invocation: dispatch, accept/start, cancel/deadline, terminal/unknown.
2. Event delivery: volatile/durable acceptance, redelivery, dedup, sequence/ordering.
3. Task/runtime: create, ownership, detach, query/progress/cancel, terminal retention.
4. Composition: branch creation, joins, partial outcomes, retries and compensation boundary.
5. Data transfer: create/open/write/read/finish/abort/expire and auth/lifecycle.
6. Config generation: validate, atomic publish, drain, rollback and active execution pinning.
7. Module generation: handshake, readiness, drain, reconnect, fencing and stale invocation handling.
8. Model interaction: adapter capabilities, action handoff, loop state, provider failures and budgets.

Для каждой state machine нужны mermaid/state transition diagrams и fault-injection conformance fixtures. Нельзя выбирать protobuf/gRPC, JSON Schema или storage только по удобству happy-path примера.

## 10. Что можно рекомендовать уже сейчас

Не утверждая финальных API, сильные архитектурные рекомендации таковы:

- не отождествлять runtime, invocation, task, event и data transfer identities;
- не делать live connection единственным хранилищем/владельцем работы;
- явно версионировать definitions, schema, module/config generations и extension profiles;
- проектировать branch/task lifecycle и durability вместе, а не добавлять durable queue последним слоем;
- держать policy/workflow предметным и заменяемым, а generic outcome/correlation/resource semantics — общими;
- гарантировать отсутствие implicit model invocation;
- привязать каждое обещание надёжности к failure domain и conformance test;
- сохранять escape hatch для нового extension profile без неявного принятия неизвестной семантики.
