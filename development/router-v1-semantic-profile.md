# Ранний проект ограниченного профиля v1 (не целевая архитектура)

**Статус:** сохранён как ранний вариант небольшой первой поставки, но не является целевым профилем системы. Пользователь уточнил, что требуется надёжная основа для большой системы на несколько лет развития, а не минимальная архитектура. Исключения из раздела 6 нельзя трактовать как долгосрочные запреты; цели платформы и обязательные архитектурные seams переосмысляются в `development/router-platform-foundation.md`. Никакой пункт не утверждён только из-за включения в этот проект.

Связанные подробности: `router-delivery-semantics.md`, `routing-rules.md`, `router-runtime-model.md`, `router-configuration.md`, `payload-schema-profile.md`, `protocol-conformance-plan.md`.

## 1. Включить в обязательное ядро v1

### Модули и соединения

- Local modules — Linux child processes; remote modules — заранее настроенный endpoint, к которому router подключается исходящим соединением по TLS + token.
- Identity, trust policy и endpoint задаются конфигурацией. Handshake descriptor объявляет фактические operations; доступно только пересечение descriptor и configured allow policy.
- Descriptor неизменяем в рамках connection generation. Reconnect — новое поколение; старые invocation не возобновляются.
- Общий прикладной error taxonomy отделён от transport status и диагностических деталей.

### Вызовы и события

- Общая invocation модель: typed input, уникальная runtime-scoped correlation, deadline/cancel, ноль или более упорядоченных событий и один terminal outcome.
- Router не повторяет старый invocation после dispatch, disconnect или restart. Потеря terminal после возможной отправки даёт `unknown_outcome`.
- Module-originated `route_request` может вызывать только destination, разрешённый ровно одним configured route; цель не задаётся как произвольный module ID в payload.
- Direct module route не вызывает model adapter. Model adapter и runtime creation доступны только как явные destinations.
- Source events получают `acknowledged acceptance` в ограниченную in-memory очередь. Ack не означает downstream completion; queue/dedup state не durable и может быть потерян при router crash.

### Runtime

- Router обслуживает несколько runtime конкурентно с раздельными identity, correlation, budgets и terminal outcomes.
- Child runtime создаётся явным module request. Принятие выдаёт один handle; child terminal outcome отдельный. Parent cancellation каскадирует; child failure сам по себе не завершает parent; detach и durable result delivery не поддерживаются.
- Startup/effective configuration immutable на время router process. Live reload/reconfiguration отсутствуют.

### Payload и routing

- Payload schemas объявляются descriptor-ом в согласованном ограниченном профиле; предварительный кандидат — dynamic JSON Schema subset. Router валидирует payload до dispatch, когда route policy требует typed validation.
- Маршруты v1: статические, однозначные, без скрытого приоритета; каждый trigger имеет не более одного destination.
- Arbitrary code, expression language, implicit transforms, fan-out/join и automatic fallback не входят в базовый профиль.
- Media: только ограниченный inline payload как обязательная возможность. Большие binary/media transfers не входят в обязательное ядро до утверждения data-plane contract; handle/reference можно добавить отдельным optional profile.

## 2. Предлагаемые точные правила маршрутов

1. Route key включает trusted source identity/role, trigger kind, capability/operation и runtime scope.
2. Сопоставление производится с нормализованными typed identifiers; string prefix/wildcard не подразумевается.
3. Startup validation отклоняет точные дубликаты и потенциально пересекающиеся правила, если невозможно доказать однозначность без оценки payload predicate.
4. Runtime match: ноль правил → `route_not_found`; одно → применить; более одного → `ambiguous_route` (защита от некорректной или изменившейся policy; nondeterministic first-match запрещён).
5. В v1 predicates над содержимым и payload transforms запрещены. Это снижает риск различий evaluator и отделяет routing authorization от validation.
6. Target задаётся стабильным configured module identity + operation, а не текущим process generation. В момент dispatch router разрешает Ready generation; если target не Ready — `unavailable/not_dispatched`. Уже dispatched вызов привязывается к generation и не мигрирует на новый.
7. Явный model destination адресует model request текущего runtime. Model action может вызвать только operation, которая была предоставлена этому turn и разрешена route policy.
8. Явный runtime destination использует отдельную child-create policy; input/overrides передаются только в разрешённых полях. Другие runtime не доступны как неявная цель.

## 3. Предлагаемые точные правила startup configuration v1

### Источники и precedence

Предлагаемый порядок от низшего приоритета к высшему:

1. встроенные defaults;
2. базовая конфигурация продукта/инсталляции;
3. пользовательские config files в явно указанном порядке;
4. явные CLI overrides;
5. environment только для ключей, которые configuration явно связала с конкретной env variable.

Никакой неявной загрузки всех переменных окружения как конфигурации. Повторные файлы и одинаковый ключ обрабатываются детерминированно по указанному порядку. Ошибки и effective-config summary указывают provenance, но redacted для секретов.

### Merge semantics

- Скалярные значения заменяются целиком значением источника с более высоким приоритетом.
- Module definitions — keyed map по стабильному ID. Новый ID добавляется; существующий ID требует явного `replace`; неявный глубокий merge definition запрещён.
- Routes — keyed entries с явным `add`, `replace` или `remove` по стабильному route ID; duplicate ID без действия — ошибка.
- Списки, имеющие семантику порядка (например, config files), упорядочены явно. Списки permissions/capabilities интерпретируются как наборы, а не переопределяются случайным append.
- После merge результат нормализуется, валидируется целиком и становится immutable snapshot; запуска модулей до успешной validation нет.

Это проектная рекомендация. Формат файла и точный синтаксис merge actions зависят от выбранного config representation.

## 4. Предлагаемая child config policy v1

Child строится из того же immutable router snapshot плюс allowlisted per-child values:

- обязательны: typed start input, parent runtime/invocation correlation и deadline, не превышающий разрешённый максимум;
- опционально: model/profile selection только из configured allowlist, если model destination разрешён;
- опционально: уменьшающий resource/time budget; child не может увеличить global/parent budget;
- запрещены: новые/изменённые module definitions, endpoints/commands, credentials, trust policy, route table и logging policy;
- mutable conversation/context parent не наследуются; нужные данные передаются в typed start input явно.

Успешное create acceptance атомарно выделяет identity и capacity slot. Если до acceptance ошибка/лимит — child не создан и слот не удерживается. После acceptance ошибка старта приходит через child terminal outcome, не превращается в отказ create.

## 5. Предлагаемые ограничения v1 и что они означают

Операционные лимиты обязательны как configurable guardrails для стабильности сервиса, но конкретные числа определяются deployment/config profile и проверяются до принятия работы. Минимально существуют лимиты: message/frame bytes, descriptor/schema bytes, queued bytes/events, active invocation per module/runtime/router, concurrent runtime, child depth/count, media inline bytes, handshake/drain/cancel deadlines.

При исчерпании лимита router возвращает `resource_exhausted`/`limit_exceeded` без частичного side effect, если работа ещё не dispatch-нута. После dispatch нельзя маскировать неизвестный outcome как отказ до выполнения.

Здесь не фиксируются default численные значения: они зависят от runtime deployments и должны быть заданы в отдельном resource profile до conformance freeze.

## 6. Отложить за пределы обязательного профиля

- bidirectional live media streams и обязательные audio/video codecs;
- внешний blob store, временные media URLs/handles и transfer lease lifecycle;
- multi-destination fan-out, quorum/any joins и partial-result aggregation;
- route predicate/expression language и payload transformation;
- durable source-event queue, durable child result mailbox, resume/replay;
- live configuration reload и динамическое изменение route table;
- detached/orphan child runtime;
- automatic provider failover и retry после unknown outcome;
- end-to-end source-event processing acknowledgements.

Optional extension не должен менять базовую семантику для реализаций, не заявляющих этот profile.

## 7. Минимальный нормативный набор обязательных conformance

Обязательный v1 profile должен пройти как минимум:

1. configured identity + descriptor handshake; неизвестная/запрещённая operation не становится доступна;
2. одно валидное invocation, schema reject до target side effect, один terminal result;
3. два параллельных вызова с перемешанными событиями и изолированной корреляцией;
4. cancel/deadline до dispatch и после dispatch, включая unknown outcome и late terminal;
5. direct route разрешён/запрещён/no-match; подтверждение нулевого model call для прямого пути;
6. source-event accepted/rejected/full queue, duplicate ID и crash-loss после ack;
7. два независимых runtime, child create acceptance/result/failure, parent cancel cascade;
8. duplicate IDs не вызывают повторный dispatch; reconnect создаёт новое поколение;
9. invalid/ambiguous startup configuration останавливает запуск до serving;
10. remote hostname/certificate/token rejection и отсутствие credential canaries в логах;
11. resource limits, backpressure и отсутствие неограниченного buffering;
12. router crash/restart без resume/replay;
13. один независимый не-Rust mock проходит обязательный semantic profile.

## 8. Открытые решения перед принятием профиля

1. Явно подтвердить минимизацию v1: без fan-out/transforms/durable queues/live reload.
2. Подтвердить acknowledged source acceptance несмотря на возможность потери после ack при crash.
3. Подтвердить, что payload schema обязателен для каждой route-bound operation и выбрать JSON Schema profile vs IDL.
4. Подтвердить module target selection по стабильному module ID и текущему Ready generation.
5. Подтвердить startup precedence/merge semantics и CLI/env policy.
6. Утвердить численные resource defaults или требование задавать их оператором.
7. Утвердить точные child start override allowlist и initiator disconnect behavior.
8. Утвердить, что media transfers, кроме bounded inline, не обязательны до отдельной спецификации data plane.
