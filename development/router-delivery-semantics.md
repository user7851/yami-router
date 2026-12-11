# Семантика доставки и terminal outcomes

**Статус:** ранний проект семантики для обсуждения. Это не утверждённые гарантии и не выбор wire/transport. Предложения о non-durable in-memory event queue и отсутствии durable child result относятся к ограниченному раннему профилю и не считаются долгосрочными решениями; целевые profiles и failure-model анализируются в `router-platform-foundation.md`, `router-platform-scenario-matrix.md` и `router-platform-decision-analysis.md`.

## 1. Цель

Термины «доставлено», «принято», «выполнено» и «успешно» нельзя использовать как синонимы. При разрыве соединения сторона может не знать, выполнился ли побочный эффект. Контракт должен сообщать только то, что подтверждается его состоянием, а не обещать exactly-once.

## 2. Invocation router → module

### Предлагаемые состояния

```text
created -> queued -> dispatched -> accepted -> running -> terminal
                    \-> not_dispatched terminal
```

- `created`: invocation зарегистрирован в router.
- `queued`: ожидает доступности/слота; модуль ещё не получил запрос.
- `dispatched`: router передал request transport binding. Сам факт записи не доказывает, что peer его прочитал.
- `accepted`: модуль подтвердил, что распознал invocation и взял ответственность за завершение/отказ. Это не подтверждает начало или завершение side effect.
- `running`: необязательное диагностическое состояние; не является гарантией о side effect.
- `terminal`: единственный окончательный результат invocation.

`accepted` и `running` могут быть необязательными wire events, но различие `not_dispatched` vs `possibly_dispatched` должно сохраняться в terminal outcome/diagnostics.

### Терминальные исходы

- **succeeded**: получен валидный конечный success result.
- **failed**: получена валидная конечная ошибка модуля; outcome side effect определяется полем outcome knowledge/operation semantics.
- **cancelled**: подтверждено, что invocation завершён как отменённый по контракту. Это не означает rollback уже совершённых эффектов.
- **timed_out**: deadline истёк; outcome known-not-started только если dispatch не происходил. После dispatch исход обычно unknown, если peer не подтвердил terminal.
- **unavailable/not_dispatched**: invocation не был передан target.
- **unknown_outcome**: сообщение могло быть принято/исполнено, но валидный terminal result не получен.

### Dispatch, retry и дедупликация

1. Router выполняет не более одной попытки dispatch на один invocation ID. Reconnect не возобновляет и не переотправляет старый invocation.
2. После `dispatched` потеря связи без terminal result даёт `unknown_outcome`, а не `unavailable` и не success.
3. Retry, если он разрешён policy, создаёт новый invocation ID. Стабильный idempotency key может связывать логические повторы, но дедупликацию побочного эффекта гарантирует только target, который её реализует и объявил.
4. Один invocation ID не может идентифицировать два разных payload. Повторный ID с тем же payload — duplicate protocol message; он не запускает второй handler. Точное поведение соединения при duplicate определяется protocol binding, но отсутствие повторного side effect — обязательное.
5. Router не заявляет exactly-once execution. «Одна dispatch-попытка» — гарантия поведения router, не гарантия внешней системы.

## 3. Cancellation и deadline races

Router хранит terminal state как атомарный переход в своей сериализованной модели invocation. Первый допустимый terminal transition, зафиксированный router, неизменяем; поздние terminal messages не переписывают результат и диагностируются.

- Cancel до dispatch: router завершает как cancelled/not-dispatched; module cancel не отправляется.
- Cancel после dispatch: router отправляет cancel request, если канал доступен. Cancel — просьба прекратить работу, не rollback.
- До валидного terminal acknowledgement/result от модуля invocation остаётся `cancel_requested`; по истечении cancellation grace period terminal становится `unknown_outcome`, если невозможно подтвердить отмену.
- Если success/failure terminal был принят раньше обработки cancel, terminal сохраняется; cancel отвечает уже зафиксированным состоянием.
- Deadline до dispatch: `timed_out` + known-not-started.
- Deadline после dispatch: router посылает cancel; если peer подтверждает cancellation, terminal `timed_out` с подтверждённой остановкой (без обещания rollback); если terminal result приходит первым, результат сохраняется; если grace истёк без terminal, `unknown_outcome` с причиной deadline.

Такое правило различает факт достижения deadline и знание об outcome. API может показывать оба значения: `terminal_kind=unknown_outcome`, `cause=deadline`.

## 4. Module-originated `route_request`

`route_request` — синхронное логическое ожидание результата target через router. Он получает собственный request ID и связанную с ним target invocation ID. Router возвращает ответ только если outcome известен; потеря связи после dispatch возвращает `unknown_outcome` с корреляцией. Caller может отменить request, что отменяет target invocation best-effort по тем же правилам.

Повтор `route_request` с тем же request ID не создаёт вторую target invocation: если исход ещё удерживается в таблице router, возвращается текущее состояние/результат; если срок хранения истёк — явный `duplicate_status_unavailable`/unknown, но не повтор dispatch. Надёжность этой дедупликации ограничена временем жизни router process и объявленным retention window. После router crash повторное создание старого запроса не поддерживается.

## 5. Source event delivery

### Сравнение

- **Best-effort:** проще для модулей источников, но события могут теряться без знания отправителя; трудно определить момент принятия и обрабатывать перегрузку.
- **Acknowledged acceptance:** sender повторяет событие до ack, router сообщает accepted/rejected и дедуплицирует ID; добавляет небольшой state/протокол, но даёт ясное управление очередью и backpressure.
- **Acknowledged processing:** ack только после downstream destination terminal outcome; связывает доступность и latency источника с графом маршрутизации, особенно при fan-out/нескольких шагах.

### Предварительная рекомендация для v1

Использовать **acknowledged acceptance**, а не best-effort и не end-to-end processing ack:

1. `event_ack(accepted)` означает: router проверил identity/schema/лимиты и принял ownership события в ограниченную in-memory очередь исполнения.
2. Ack не означает, что downstream route был исполнен или что конечный consumer обработал данные.
3. `event_rejected` означает, что событие не принято; причина и retryability явные (например, invalid input/permission denied/resource exhausted).
4. При временной потере соединения до ack sender повторяет тот же event ID и payload. В пределах retention window router возвращает сохранённый ack/state и не создаёт вторую route execution.
5. Повтор event ID с отличающимся payload — protocol error. Повтор после истечения retention window может быть признан новым событием только если это прямо описано policy; для v1 предпочтительно хранить dedup state до конца connection generation и отклонять более старые sequence, если ordering объявлен.
6. Очередь ограничена по количеству и байтам. Если нет capacity, router отклоняет с `resource_exhausted`/retryable, не подтверждая acceptance.
7. События и их результаты не durable. Router crash после ack, но до обработки может потерять event; контракт не обещает replay/resume. Это ограничение явно сообщается в handshake/deployment profile.
8. Одна source event по умолчанию соответствует не более чем одной route execution; fan-out/join остаются отдельной явной feature.

Если потребителю нужна гарантия «обработка завершена», это отдельный application-level result/event с его собственным ID, не переопределение acceptance ack.

## 6. Child runtime creation и result delivery

Child create имеет семантику `accepted` отдельно от результата child:

- **create rejected**: child не создан, capacity/resource slot не удерживается;
- **create accepted**: router выделил уникальную child runtime identity и handle; повтор того же create request ID в пределах retention не создаёт второго child;
- **child terminal**: ровно один correlated outcome, доставляемый родительскому invocation/runtime пока он жив.

Для v1 рекомендуется не предоставлять durable result queue или detach. Родительская отмена инициирует отмену дочерних runtime; child failure сам по себе не завершает parent. Если связь инициатора потеряна, runtime остаётся под parent lifecycle, но результат не durable; после router crash ничего не возобновляется. Точный выбор между немедленным terminal unknown при потере инициатора и сохранением до reconnect требует выбрать внешний entrypoint semantics.

Create ack подтверждает выделение runtime, не успешный старт дочерних модулей/модели. Если child не может стартовать после принятия, ошибка приходит как child terminal outcome через handle, а не как отказ create, который мог бы спровоцировать повторное создание.

## 7. Минимальный outcome envelope semantics

Независимо от wire-формата, terminal outcome должен позволять определить (точные enum/mapping — см. `development/router-error-model.md`):

- outcome kind отдельно от cause category;
- причину (module error, cancel, deadline, transport loss, router shutdown и т. п.);
- execution knowledge: `not_started`, `possibly_started`, `completed` либо `not_applicable`;
- correlation: runtime, invocation/request/event ID и causal parent;
- был ли outcome зафиксирован target или выведен router из потери связи;
- retry guidance отдельно от retry guarantee.

Не включать секреты и полный payload в error. Provider/module-specific diagnostics могут быть дополнительными opaque metadata.

## 8. Сценарии conformance, добавляемые к общему набору

1. Cancel до dispatch не запускает handler; cancel после dispatch не объявляется успешным до terminal подтверждения.
2. Timeout после dispatch без подтверждения не маскируется под known cancellation: outcome unknown, cause deadline.
3. Сетевой разрыв после dispatch даёт unknown и не вызывает автоматический replay.
4. Дублированный invocation/request/event ID не порождает вторую route execution; payload mismatch — protocol error.
5. Source event ack означает только acceptance в bounded queue; downstream failure не переписывает ack.
6. Full queue отвергает event до ack; sender может повторить согласно retry hint.
7. Router crash после event acceptance не восстанавливает событие; это соответствует объявленной non-durable гарантии.
8. Child-create acceptance выдаёт один handle; child startup failure доставляется как correlated child terminal outcome.
9. Поздний terminal result после router timeout/cancel не переписывает зафиксированный outcome, но учитывается как диагностическое расхождение.
10. Retry с новым invocation ID не получает гарантию dedup side effect без поддержки target idempotency key.

## 9. Открытые решения

1. Подтвердить acknowledged acceptance для source events и non-durable in-memory queue в v1.
2. Точные retention windows для invocation/request/event dedup state и действия при исчерпании памяти.
3. Подтвердить cancellation grace и различие между cancel request и terminal cancellation.
4. Точный набор `execution_knowledge` и его связь с общим error taxonomy.
5. Child result при отключении initiator и точка terminal outcome при невозможности доставки.
6. Требуется ли source ordering/sequence в v1 или достаточно независимых event IDs.
7. Нужен ли отдельный optional processing acknowledgement для source events.
