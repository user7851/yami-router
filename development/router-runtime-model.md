# Модель runtime роутера

**Статус:** supporting design, подчинённый `router-platform-specification.md` и D-048. Runtime semantics (изоляция, concurrency, correlation, cancellation, budgets) остаются релевантны; формулировки process-scoped и model-adapter selection следует читать как instance-scoped и host-owned соответственно. Отдельный Router daemon и Router-owned model loop не предполагаются. Открытые решения этого документа не переоткрывают подтверждённые решения.

## 1. Назначение и термины

**Router process** — один запущенный процесс Rust-роутера. **Runtime** — независимое исполнение, созданное router process по входному запросу и startup configuration. Несколько runtime могут исполняться одновременно в одном router process. **Child runtime** — runtime, созданный по явному запросу внешнего модуля во время другого runtime. «Субагент» — возможное прикладное употребление child runtime, не специальный тип роутера.

Runtime включает собственные:

- уникальную identity и generation;
- эффективную конфигурацию и выбранный model adapter/model, если этот runtime направляет работу к модели;
- вход, контекст исполнения и граф/состояние активных вызовов;
- пределы параллелизма, deadline/budget и lifecycle;
- терминальный outcome и поток событий.

Роутер не интерпретирует product-specific input и не определяет, почему создаётся runtime. Он проверяет допустимость запроса, создаёт изолированное исполнение и обеспечивает маршрутизацию/correlation.

## 2. Жизненный цикл

Предлагаемые состояния:

1. `accepted` — запрос принят, identity выделена, параметры проверяются.
2. `starting` — конфигурация разрешена, необходимые внутренние компоненты и внешние процессы подготавливаются.
3. `running` — runtime может принимать маршрутизируемые события и выдавать события/результат.
4. `cancelling` — получена отмена; новые работы не принимаются, активные операции отменяются согласно их контракту.
5. `completed` — получен успешный terminal result.
6. `failed` — исполнение завершилось ошибкой.
7. `cancelled` — отмена завершилась terminal outcome.
8. `timed_out` — истёк общий deadline/budget.

`completed`, `failed`, `cancelled`, `timed_out` — terminal. Ровно один terminal outcome фиксируется для runtime. События после terminal outcome не меняют его и отклоняются/игнорируются по общей диагностической политике.

Ошибка подготовки до создания runtime возвращается как отказ запроса; после выделения identity она может быть представлена terminal failure. Точный момент выделения ID и наружная наблюдаемость ошибки согласуются с wire-контрактом.

## 3. Идентичность и причинная связь

- `runtime_id` уникален как минимум в пределах router process lifetime; generation или случайный UUID допустимы только после выбора представления в wire-протоколе.
- Все invocation/request/event ID коррелируются в рамках runtime. Локальные ID разных runtime не должны пересекаться семантически.
- Child request несёт `parent_runtime_id` и идентификатор инициирующего invocation/module request. Роутер сам устанавливает эту связь из аутентифицированного контекста, а не доверяет произвольной parent identity в payload.
- Child создаётся в том же router process v1. Перезапуск router process завершает все runtime; автоматическое восстановление или replay не выполняется.
- Результат child адресуется инициатору по сохранённой причинной связи, даже если его события были направлены другим подписанным потребителям.

## 4. Создание child runtime

Создание — отдельная явная операция контракта, а не неявное следствие вызова модели, события или обычного module request. Модуль-инициатор передаёт `RuntimeStartRequest`: стартовый input (opaque typed payload), явные разрешённые overrides и execution budget, если он предусмотрен контрактом. Роутер проверяет:

1. generation и identity инициатора ещё действительны;
2. его policy разрешает создавать runtime и конкретные виды overrides;
3. конфигурация корректна и ссылки на model adapter/modules разрешаются;
4. не превышены общие/родительские лимиты;
5. parent ещё активен и deadline оставляет время на запуск.

Успешный ответ возвращает `runtime_id` и начальное состояние. Дальнейший результат доступен через коррелированные события и ровно один terminal outcome. Будет ли операция блокирующей до завершения child или асинхронной с handle/poll/subscribe — открыто; рекомендованный вариант: быстрый ответ с handle и асинхронная доставка terminal outcome инициатору.

Router не обязан автоматически выполнять model turn при создании child. Child исполняет переданный стартовый запрос согласно своей явной конфигурации и routing rules.

## 5. Конфигурация и наследование

Конфигурация child строится из базовой конфигурации запуска и ограниченного набора overrides. Рекомендуемое правило — deny-by-default для изменения критичных полей: module identities/commands/endpoints, credentials, trust policy и маршрутов нельзя заменять из произвольного child request. Разрешённый набор override-ов задаётся внешней конфигурацией router process; допустимые примеры-кандидаты: model selection из allowlist, стартовый input, ограничение времени/токенов и выбор заранее сконфигурированного профиля.

Child получает независимое состояние; mutable conversation/context и активные invocation parent не наследуются автоматически. Неизменяемые настройки могут наследоваться через ссылку на конфигурационный snapshot с локальными разрешёнными overrides. Секреты не копируются в события/ответы и не должны быть доступны модулю иначе, чем через явно заданный механизм.

Нужно решить: полный config snapshot или profile reference; точный allowlist override полей; возможность выбрать другой model adapter; правила передачи данных от parent кроме явного input.

## 6. Изоляция, бюджеты и параллельность

Runtime разделяют только общие инфраструктурные ресурсы; их прикладное состояние и correlation не смешиваются. Ошибка, cancellation или terminal outcome одного runtime не завершают соседние runtime, кроме общего отказа router process или явно настроенной общей политики.

Должны быть конфигурируемы и проверяемы до принятия работы:

- максимальное число одновременных runtime на router process;
- максимальная глубина цепочки parent → child;
- предел child на одного parent и общий fan-out;
- deadline и/или вычислительный budget runtime;
- concurrency вызовов и очередей на runtime;
- ограничение буферов событий/результатов и backpressure.

Это операционные пределы устойчивости, а не sandbox и не ограничения полномочий ОС.

Предлагаемый отказ превышения лимита: `resource_exhausted`/`limit_exceeded`, без частично созданного runtime. Вопрос, являются ли пределы обязательными глобальными defaults или все задаются конфигурацией, требует фиксации.

## 7. Отмена и завершение

- Отмена runtime устанавливает terminal cancellation intent один раз, прекращает принятие новых запросов и передаёт отмену активным invocation и child runtime.
- Child отменяется при отмене parent; detach/orphan runtime в v1 не предлагается, пока это явно не потребуется.
- Отмена child сама по себе не отменяет parent.
- Роутер ждёт ограниченный grace period кооперативного завершения; затем завершает принадлежащие ему локальные процессы по process lifecycle policy. Удалённая операция может иметь неизвестный outcome.
- Ошибка child не должна автоматически проваливать parent: parent получает child failure как обычный результат child operation и сам решает дальнейшее поведение. Исключение — явная политика каскадной отмены/ошибки, если будет утверждена.
- Штатное завершение router process перестаёт принимать новые runtime, отменяет/дренирует активные runtime по deadline и завершает локальные процессы. Падение router process — чистый отказ, никаких resume/replay.

Гонки cancel/result разрешаются единым правилом: первый валидный terminal transition, зафиксированный router, побеждает; поздний terminal frame не меняет исход. Для cancellation после dispatch отсутствие подтверждённого terminal к окончании grace period означает `unknown_outcome`, а не подтверждённую отмену; см. `development/router-delivery-semantics.md`.

## 8. События, результат и ожидание

Все события child несут runtime identity и causal parent reference. Минимальный семантический набор:

- `runtime_started`;
- ноль или более `runtime_event`/progress;
- ровно один terminal `runtime_result` либо `runtime_error`/`runtime_cancelled`/`runtime_timed_out`.

Транспортная доставка, потоковый порядок и backpressure наследуют общие правила module contract; отдельная гарантия durable delivery не предполагается. В v1 runtime state in-memory; после потери соединения/падения router никакая сессия runtime не восстанавливается.

Для v1 предлагается: child создаётся как асинхронный runtime и возвращает handle; terminal outcome доставляется исходному parent invocation/runtime, отдельные подписки других модулей и durable wait/join после завершения parent не входят в базовый профиль. Нужен ли промежуточный progress — открытый optional вопрос. Семантика принятия/потери результата уточняется в `development/router-delivery-semantics.md`.

## 9. Ошибки

Предварительные категории:

- `invalid_input` — malformed request или недопустимый schema;
- `permission_denied` — операция/override не разрешены инициатору;
- `resource_exhausted` — runtime/fan-out/concurrency limit;
- `unavailable` — router closing или parent уже завершён;
- `timeout`;
- `cancelled`;
- `configuration_error` — невозможно построить child config;
- `runtime_failed` — child execution failure;
- `unknown_outcome` — результат потерян до фиксации terminal state.

Категория и наличие runtime handle должны однозначно показать, создан ли runtime. Нельзя возвращать обычный отказ после фактического принятия, который заставит caller небезопасно повторить создание; для повторов потребуется idempotency key.

## 10. Conformance-сценарии

1. Несколько root runtime одновременно возвращают независимые результаты и correlation.
2. Разрешённый модуль создаёт child с аргументом и получает его terminal outcome.
3. Неавторизованный инициатор и запрещённый config override отклоняются до создания.
4. Child не наследует mutable state parent и не может менять command/endpoint/credentials при запрете policy.
5. Отмена parent каскадно отменяет child; отмена child не отменяет parent.
6. Child failure изолирован и наблюдаем parent; независимый runtime продолжает работу.
7. Runtime/fan-out/depth/concurrency limit даёт детерминированный отказ без утечки слотов.
8. Завершение router закрывает новые запросы и завершает in-flight по заданной политике; restart не восстанавливает их.
9. Одновременные cancel/result дают один неизменяемый terminal outcome.
10. Дублированный child-create request с тем же idempotency key не порождает два child, если такая гарантия выбрана.

## 11. Решения, требующие утверждения

1. Child API: быстрый handle + события или blocking request/response; можно ли ждать/join.
2. Config inheritance и точный allowlist overrides; выбор другого model/model adapter.
3. Семантика parent cancellation, ошибки child и detach. Предложение: cancel cascade, child error локален, detach отсутствует.
4. Child result delivery при временной недоступности инициатора; durable очередь не входит в v1 по умолчанию.
5. Нужны ли child progress events в первой версии.
6. Лимиты и их scope: router-wide, per-parent и per-runtime; поведение при достижении.
7. Idempotency/deduplication для повторной отправки create request.
8. Возможность создавать runtime не только модулем, но и внешним caller — предполагаемая возможность router entrypoint, детали вне module contract.
