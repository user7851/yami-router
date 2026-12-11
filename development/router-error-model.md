# Модель ошибок и терминальных исходов

**Статус:** проект семантики для согласования. Связан с `router-delivery-semantics.md`; не задаёт wire-кодирование. Цель — не смешивать класс ошибки, состояние исполнения и знание о побочном эффекте.

## 1. Три независимые оси результата

Каждый invocation/request/runtime terminal outcome должен различать:

1. **Outcome kind** — чем завершилась операция с точки зрения вызывающей стороны.
2. **Cause category** — почему она завершилась или почему router не может подтвердить исход.
3. **Execution knowledge** — что известно о dispatch/выполнении target.

Эти оси нельзя свести к одному `error_code`. Например, `timeout` после dispatch может иметь `outcome=unknown`, `cause=deadline`, `execution_knowledge=possibly_started`; deadline до dispatch — `outcome=failed`, `cause=deadline`, `execution_knowledge=not_started`.

### Outcome kind (предложенный закрытый базовый набор)

- `succeeded` — принят ровно один валидный конечный success result.
- `failed` — известный отказ/ошибка без успешного результата.
- `cancelled` — сторона завершила invocation как отменённый по terminal protocol; не означает rollback.
- `unknown` — target мог выполнить запрос, но router не получил доказательный terminal result.

`timed_out`, `unavailable`, `permission_denied`, `invalid_input` и `resource_exhausted` лучше считать cause categories, а не взаимоисключающими outcome kinds. До dispatch такие ошибки обычно дают `failed` + `not_started`; после dispatch timeout может дать `unknown`.

### Cause category (кандидатный общий набор)

- `invalid_input` — envelope или payload schema невалидны.
- `unsupported` — operation, protocol/profile feature, media kind или encoding не поддержан.
- `permission_denied` — source/route/action не разрешён.
- `route_not_found` — нет совпавшего правила.
- `ambiguous_route` / `configuration_error` — startup config или правило неоднозначно/невалидно.
- `unavailable` — target не Ready до dispatch либо service закрывает приём.
- `resource_exhausted` — очередь, concurrency, message/schema/media limit исчерпаны.
- `deadline` — истёк deadline.
- `cancel_requested` — caller запросил отмену; это само по себе ещё не terminal cause.
- `module_error` / `provider_error` — target завершил вызов ошибкой; безопасная подкатегория/opaque diagnostic optional.
- `protocol_error` — нарушение envelope/framing/state machine.
- `transport_lost` — transport потерян до доказательного terminal result.
- `router_shutdown` / `router_failure` — router перестал принимать/обслуживать работу.
- `internal_error` — внутренняя ошибка компонента без безопасной более точной категории.

Реализация может иметь дополнительные diagnostic subcodes, но потребитель должен иметь возможность обработать общий cause category без знания о конкретном provider/module.

### Execution knowledge

- `not_started` — router доказуемо не dispatch-ил target invocation.
- `possibly_started` — request мог быть доставлен/принят; побочный эффект неизвестен.
- `completed` — target прислал валидный terminal result; это не является независимой проверкой внешнего побочного эффекта.
- `not_applicable` — операция не имеет target side effect или ошибка относится к созданию/валидации до execution.

Не обещать `not_started` после dispatch только потому, что не пришёл accept acknowledgement. Не считать `completed` гарантией транзакционной фиксации вне контракта target.

## 2. Сопоставление типовых ситуаций

| Ситуация | Outcome | Cause | Execution knowledge | Автоматический retry |
|---|---|---|---|---|
| Schema validation до dispatch | failed | invalid_input | not_started | Нет без исправления input |
| Route запрещён | failed | permission_denied | not_started | Нет |
| Target не Ready до dispatch | failed | unavailable | not_started | Только новая попытка по explicit policy |
| Queue/limit не позволили dispatch | failed | resource_exhausted | not_started | Возможен новый request по retry hint/deadline |
| Provider/module вернул terminal error | failed | module_error/provider_error | completed либо target-declared knowledge | Только согласно operation policy |
| Deadline до dispatch | failed | deadline | not_started | Возможно как новый request, если deadline изменён |
| Deadline после dispatch, cancel подтвердился | cancelled или failed* | deadline | possibly_started/completed по target result; rollback не обещан | Нет автоматически |
| Deadline/cancel после dispatch без terminal | unknown | deadline/cancel_requested/transport_lost | possibly_started | Нет; ручная/прикладная reconciliation |
| Transport потерян после dispatch | unknown | transport_lost | possibly_started | Нет автоматического повторения |
| Валидный terminal success | succeeded | none | completed | Не нужен |
| Router crash | нет гарантированного результата вызывающей стороне | router_failure | зависит от последнего локального состояния; внешне обычно unknown | Resume/replay запрещены в v1 |

*Требует выбрать единое mapping: если deadline остаётся trigger, предпочтительно `outcome=failed, cause=deadline` после подтверждённого stop; если protocol завершился как cancel, `outcome=cancelled, cause=deadline`. Важнее, чтобы отдельно передавались trigger и execution knowledge.

## 3. Retry policy и hints

- `retryable` — рекомендация по политике, не доказательство отсутствия side effect.
- Автоматический retry допустим только до dispatch либо при явной operation policy, ограниченном retry budget/deadline и корректной idempotency strategy.
- Retry всегда новая invocation identity. Логическая idempotency key должна быть стабильна между повторами и иметь явно заданные scope/retention.
- При `unknown` автоматический retry запрещён в v1, даже если временная причина выглядит transient.
- Модуль/provider может объявить terminal error как safe-to-retry only если это однозначно означает not executed или если idempotency защищена; transport adapters не должны угадывать по тексту ошибки.

## 4. Error payload и диагностика

Минимально безопасная error data содержит:

- общий outcome/cause category;
- краткое redacted сообщение;
- source/router diagnostic correlation ID;
- retry hint (optional) отдельно от guarantee;
- execution knowledge;
- correlation IDs runtime/request/invocation/route/target generation;
- optional namespaced diagnostic details, которые потребитель не обязан интерпретировать.

Нельзя включать credential, полный input/output или stack trace в публичное сообщение по умолчанию. Полные internal diagnostics управляются logging policy, которая ещё открыта. Error result не должен сообщать секреты даже при provider-specific failures.

## 5. Conformance cases

1. Один и тот же cause `deadline` до и после dispatch даёт различимые `execution_knowledge`.
2. `transport_lost` после dispatch даёт `unknown`, не `unavailable/not_started`.
3. Валидный `module_error` terminal не рвёт здоровое соединение, если протокол это допускает.
4. Некорректный envelope вызывает `protocol_error`; при утрате framing generation переводится в failed.
5. Retry hint не вызывает автоматический retry без operation policy.
6. Unknown provider/module code сохраняется как opaque diagnostic, но общий cause остаётся применим.
7. Terminal outcome immutable; поздний result/ошибка не переписывает результат.
8. Error payload/logs не содержат synthetic secret canary или полный payload по умолчанию.

## 6. Открытые решения

1. Подтвердить раздельные оси outcome/cause/execution knowledge.
2. Утвердить точные enum и mapping timeout/cancel/unknown outcomes.
3. Может ли target объявлять execution knowledge, и как router проверяет допустимые значения.
4. Retry hint vocabulary и operation idempotency metadata.
5. Допустимый размер/namespacing opaque diagnostic details.
6. Нужен ли standard `not_started` target acknowledgement для recovery до dispatch certainty.
