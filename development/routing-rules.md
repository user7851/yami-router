# Правила маршрутизации

**Статус:** историческое предложение; нормативный source — `router-platform-specification.md` §§2–3, 10 и D-048. Поддерживаемые Router routes адресуют module operations/runtime primitives; `model` destination, model adapters и model loop из этого документа не входят в Router contract. Не использовать противоречащие разделы как реализационные требования.

## 1. Цель и граница

Маршрут отвечает на три вопроса: кто вправе инициировать действие, какая operation вызывается и куда направляется результат. Wire-протокол описывает сообщения; конфигурация роутера описывает маршруты и policy. Сам факт подключения модуля не даёт ему право вызывать произвольную operation другого модуля.

Роутер поддерживает как минимум три явные цели маршрутизации:

- `module` — invocation к объявленной operation внешнего модуля;
- `model` — передача нейтрального запроса в выбранный model adapter;
- `runtime` — создание нового независимого runtime по правилам `router-runtime-model.md`.

Никакой входящий event/module request не попадает к модели или в новый runtime неявно.

## 2. Термины

- **Route rule:** конфигурационное правило, связывающее trigger/source, operation, optional predicates/transforms и destination.
- **Initiator:** доверенно установленный module instance/generation либо внешняя точка входа текущего runtime.
- **Trigger:** router input, module invocation, module-originated request, source event, model response либо runtime control request.
- **Destination:** конкретный module operation, model adapter action либо runtime creation action.
- **Correlation context:** runtime identity, request/invocation ID, parent relation, deadline и причинная связь.

Окончательный синтаксис правил и возможность преобразований payload остаются открытыми. Предложение: начать с явной таблицы типизированных route rules без произвольного исполняемого кода и без неявного fallback.

## 3. Прямой вызов module → module

Модуль отправляет ограниченный `route_request` с operation, payload, correlation и timeout/deadline. Он не задаёт произвольный target: запрос сопоставляется с настроенным route, который проверяет source identity/generation и разрешает конкретный destination operation.

Обработка:

1. Установить source identity из соединения/handshake, не из недоверенного поля payload.
2. Найти ровно одно применимое правило. Ноль совпадений — `route_not_found`/`permission_denied`; несколько неоднозначных правил — ошибка конфигурации, не nondeterministic выбор.
3. Проверить runtime active, route permission, target generation/capability/schema и deadline.
4. Провалидировать request payload по целевой схеме, применить явно указанные transforms (если разрешены и специфицированы).
5. Вызвать target operation как обычный invocation с отдельным ID и причинной ссылкой на исходный request.
6. Вернуть payload либо структурированную ошибку инициатору; не создавать model turn без отдельного route.

Если target недоступен до отправки, вернуть `unavailable`, outcome known-not-started. Если соединение теряется после потенциальной отправки, outcome может быть `unknown`; не повторять автоматически. Cancellation source request адресуется целевому invocation, если он уже создан.

## 4. Event и model routing

`source_event` — отдельный trigger, не равный request/response. Его rule может:

- направить событие в модуль;
- передать его в model adapter;
- отправить в другие разрешённые destinations;
- отклонить или принять без дальнейшего действия.

Model adapter вызывается только если выбранное правило явно указывает `model` destination. Правило определяет model input mapping и ожидаемый output/action, либо передаёт нейтральное представление в общий runtime model loop (точная граница — в `model-core-boundary.md`). Роутер не должен выводить «нужна модель» из названия capability или вида payload.

## 5. Fan-out, порядок и ошибки

Fan-out является явной настройкой правила. Не предполагается, что destinations исполняются последовательно или параллельно; конфигурация задаёт режим, join policy и поведение частичных отказов. До утверждения этих деталей безопасный проектный default — один destination на правило.

Для множества destination необходимо определить:

- конкурентное или последовательное выполнение;
- all/any/quorum join;
- сохранение частичных результатов;
- отмену оставшихся вызовов после terminal condition;
- лимит fan-out и дедлайн общего запроса.

Ошибки остаются коррелированными с конкретным исходным запросом и destination. Сбой одного независимого маршрута не меняет результаты других runtime. Retry не следует только из transient error: учитываются side effects, unknown outcome, deadline и idempotency.

## 6. Payload mapping и transformations

Роутер может передавать payload без интерпретации либо применять заранее описанный mapping. Любое преобразование должно быть:

- явно включено в rule;
- версионируемо и валидируемо при загрузке конфигурации;
- детерминировано относительно input;
- ограничено ресурсами и не может выполнять произвольный код, если отдельное расширение этого не утвердит;
- проверяемо на соответствие input/output schemas.

Необходимость общего expression language и формат преобразований пока открыты. Не следует проектировать его до набора конкретных сценариев.

## 7. Конфигурация и изменение правил

Router process получает таблицу правил при запуске вместе с общей startup configuration. В первой версии предлагается immutable snapshot на время процесса: изменения делаются внешним компонентом/оператором и применяются следующим запуском. Это не требует от роутера UI-specific конфигурационного API. Runtime-scoped overrides допустимы только в рамках policy и не меняют общую таблицу.

Невалидная/неоднозначная конфигурация должна приводить к ошибке до обработки запросов. Изменение таблицы «на лету», транзакционное обновление и правила при reconnect — открытые решения, не необходимые для начального контракта.

## 8. Безопасность и полномочия

Авторизация здесь ограничивает только то, какие module identities могут использовать router control operations и declared routes. Она не sandbox-ит подключённый процесс и не урезает его системные права: подтверждённая среда предполагает полномочия root. Remote module identity опирается на настроенный endpoint и TLS + token trust. Payload, source metadata и module-provided claims не должны подменять доверенный initiator identity.

Create-runtime, выбор модели и config override — отдельные защищаемые operations. По умолчанию child не может менять module commands/endpoints, credentials, trust policy или route table.

## 9. Предлагаемые ошибки

- `route_not_found` — отсутствует применимое правило;
- `permission_denied` — initiator не разрешён;
- `ambiguous_route` / `configuration_error` — ошибочная или неоднозначная таблица;
- `invalid_input` — schema/mapping mismatch;
- `unavailable` — destination отсутствует или не Ready;
- `timeout` / `cancelled`;
- `resource_exhausted` — fan-out, queue или runtime limits;
- `unknown_outcome` — связь потеряна после потенциального исполнения.

Wire-имена категорий должны быть унифицированы с общим error model.

## 10. Conformance-сценарии

1. Разрешённый прямой module → module request успешно коррелируется, model adapter не вызывается.
2. Запрещённый source или destination отклоняется до side effect.
3. Неизвестный и неоднозначный route дают детерминированную ошибку.
4. Target unavailable до dispatch отличается от disconnect после dispatch (`unknown_outcome`).
5. Cancellation и deadline направлены на соответствующий invocation; соседние вызовы продолжаются.
6. Ошибка schema/transform не отправляет частичный invalid payload.
7. Явный model destination вызывает adapter; module destination не вызывает его.
8. Source event без model route не создаёт модельный запрос.
9. Config errors выявляются до runtime serving.
10. Fan-out (если включён) проверяет join/partial-failure/limit semantics после отдельного решения этих правил.

## 11. Открытые решения

1. Формат и приоритет route rules; разрешены ли predicates, и что при нескольких совпадениях.
2. Нужен ли payload mapping в v1 и какой ограниченный язык допустим.
3. Fan-out и join semantics первой версии.
4. Target selection: конкретный module ID/generation или стабильный service-like ID с правилами выбора поколения.
5. Module-originated request дедупликация и idempotency keys.
6. Общая error taxonomy и API model invocation boundary.
7. Immutable startup-only route table v1 (рекомендация) либо необходимость runtime updates.
