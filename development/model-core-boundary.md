# Граница ядра модели и роутера

**Статус:** историческое предложение, заменённое нормативным решением D-048 и `router-platform-specification.md` §§1–2, 10. Описанная ниже Rust Model Core/provider adapter архитектура не входит в текущую цель и не должна реализовываться. Документ сохранён только как rationale/history; его API, схемы и conformance gates неактуальны для реализации.

## 1. Компоненты

### Router

Роутер владеет внешними module connections/processes, их handshake/generation и lifecycle; валидирует и исполняет startup configuration и routes; обеспечивает runtime identity, correlation, deadlines, cancellation, limits и transport-independent delivery semantics. Он не реализует provider-specific model API и не преобразует provider wire format напрямую.

### Model core

Ядро модели — внутренняя часть Rust-приложения. Оно принимает нейтральный model request в рамках конкретного runtime, вызывает выбранный `ModelAdapter`, потребляет поток ответа и переводит его в нейтральные model events/terminal outcome. Ядро не является внешним module endpoint и не использует module process protocol для вызова адаптеров.

### Model adapter

Взаимозаменяемая внутренняя Rust-компонента, которая преобразует нейтральное представление в конкретный provider API и обратно. Адаптер сообщает capabilities (streaming, media, tool/function calling, ограничения контекста/форматов) и нормализует ошибки/usage. Adapter может использовать HTTP или иной API transport, но транспортная реализация не меняет module wire contract.

## 2. Направление вызовов

Основной путь model interaction:

```text
runtime input / routed event
    -> explicit route to model
    -> neutral ModelRequest
    -> selected ModelAdapter
    -> provider response/events
    -> normalized ModelEvent(s) + one terminal outcome
    -> runtime/router route rules
```

Прямой module-to-module request не проходит через model core, если отдельное правило явно не задаёт model destination. Model adapter не может самовольно вызывать произвольные module operations: любые tool/module actions, предложенные моделью, возвращаются в нейтральном виде как requests/actions и далее проверяются роутером по configured routes/permissions.

## 3. Нейтральная модель запроса/ответа

Точный schema зависит от wire/data model, но семантически нейтральный запрос включает:

- runtime-scoped request identity и correlation/deadline;
- typed content parts, не только string;
- выбранные model ID/adapter settings, разрешённые для runtime;
- ограниченный список поддерживаемых actions/tools, построенный из доступных route/capability;
- generation/turn context, если выбранный workflow его требует;
- output mode/streaming preference и budgets.

Ответ включает ноль или более упорядоченных событий (text/content delta, usage/progress, requested action) и ровно один terminal result/error/cancel/timeout/unknown outcome. Provider-specific fields сохраняются только как opaque extension с явной версией/владельцем; они не становятся обязательными общими семантическими полями без решения.

## 4. Tool/action handoff

Model API может вернуть запрос действия, но не выполняет действие сам. Предлагаемый цикл:

1. ядро принимает model action call и нормализует его name/arguments/correlation;
2. router сопоставляет его только с actions, предоставленными этому model turn, и configured route policy;
3. роутер валидирует аргументы, вызывает соответствующий module operation и коррелирует result;
4. нейтральный result возвращается model core как продолжение model interaction только если route явно указывает такой цикл;
5. прямые control routes возвращают инициатору ответ и не делают дополнительный model turn.

Должно быть определено, является ли action/tool call отдельным route type, или model output поступает в router как event, который matched rule переводит в module invocation. Семантика полномочий одинакова в обоих вариантах: модельный выбор не обходит allowlist и не меняет конфигурацию.

## 5. Runtime isolation

Каждый runtime имеет отдельный model interaction context: выбранный adapter/model, активные запросы, cancellation/deadline и correlation. Адаптер может быть общим stateless service, но mutable provider conversation/request state не разделяется между runtime, если это не задано explicit shared capability. Ошибка или отмена одного model request не прекращает независимые runtime.

Child runtime создаёт новый model context согласно child config; он не наследует live conversation state автоматически. Входной контент/контекст передаётся только явно в `RuntimeStartRequest`.

## 6. Adapter registration, selection, capabilities

Model adapters регистрируются как известные внутренние Rust implementations/build-time components, не динамически загружаемые внешние процессы. Startup config выбирает `adapter_id`, model ID и credential reference. Адаптер предоставляет descriptor доступностей; перед вызовом ядро/роутер проверяют, что запрошенный stream/media/action mode поддержан.

Неизвестный adapter/model, неполная credential config или несовместимый mode выявляются при startup/runtime validation. Provider credential не входит в нейтральный request event и не передаётся module process, если отдельный явно определённый secret passing mechanism не утверждён.

## 7. Ошибки и отмена

Общие ошибки нормализуются в категории, содержащие как минимум: invalid input, unsupported capability, permission denied, unavailable, resource exhausted, timeout, cancelled, provider error и unknown outcome. Адаптер сохраняет provider-specific code как diagnostic metadata, не как единственную переносимую семантику.

Отмена model request адресуется одному runtime-scoped request ID. Ядро прекращает ожидание и просит адаптер отменить provider request; успешная локальная отмена не означает, что удалённый provider остановил вычисление или не списал средства. Потеря соединения после отправки может давать unknown outcome. Автоматический retry не предполагается без явной policy, deadline и понимания побочных эффектов/стоимости.

## 8. Что не входит в эту границу

- Выбор продуктового поведения после model response (например, интерфейс, хранение диалогов или бизнес-процесс).
- Внешние модули внутри Rust процесса.
- Provider-specific semantics в module wire contract.
- Автоматический fallback на другую модель/provider без конфигурации.
- Shared mutable conversation/session store.
- Встроенное ограничение прав модели или sandbox.

## 9. Conformance и тестирование границы

1. Один нейтральный request проходит через минимум два adapter mock и даёт эквивалентные core-level events для одинакового scripted response.
2. Provider-specific error нормализуется, оригинальная безопасная диагностическая корреляция сохраняется.
3. Независимые runtime вызывают adapters параллельно, их correlation/cancellation не смешиваются.
4. Отмена одного request не прекращает другой request того же или соседнего runtime согласно concurrency policy.
5. Неподдерживаемая media/stream/action capability отклоняется явно до потери данных.
6. Model action, отсутствующий в разрешённом наборе, не вызывает module operation.
7. Прямой module route не вызывает adapter; явный model destination вызывает его.
8. Потеря provider connection после возможного выполнения не выдаётся за success.

## 10. Открытые решения

1. Точная нейтральная schema messages/parts и связь с общим module contract.
2. Model action/tool handoff: отдельный event type либо общий route trigger; правила parallel tool calls и sequencing.
3. Кто владеет model loop при нескольких последовательных tool calls: core execution engine или декларативные router instructions.
4. Context window accounting, token estimation, trimming/composition — вне минимальной границы или отдельные core services.
5. Provider fallback/ retry semantics и расходный budget.
6. Делится ли adapter instance между runtime или создаётся per-runtime handle; какие настройки immutable.
7. Какие model/provider capabilities обязательны для v1 (streaming, structured output, media, tool calls).
