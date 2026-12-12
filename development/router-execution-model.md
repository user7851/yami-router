# Общая модель исполнения роутера

**Статус:** историческое проектное предложение, частично заменённое нормативной `router-platform-specification.md` и решениями D-047–D-049. Отдельный долгоживущий Router process и Router-owned/model-core loop, описанные ниже, не являются целевым deployment: Router/Core загружается in-process host-программой; orchestration/model loop принадлежат host. Сохранять этот файл только как rationale; не использовать его как implementation plan при конфликте.

## 1. Цель и граница

Роутер исполняет явные, проверяемые конфигурационные инструкции. Он не реализует продуктовые понятия: UI, пользовательские сессии, историю диалогов, субагентов или бизнес-процессы. Для него вход — типизированное сообщение/event, а действия — явные route targets: module operation, model adapter request либо создание runtime.

Внешняя система решает:

- когда и с каким input создать runtime;
- как представить пользователю события/результаты;
- хранить ли историю/контекст вне runtime;
- какие modules/routes/model settings передать при старте.

Роутер отвечает за валидацию и исполнение runtime, корреляцию, вызовы, поток, ошибки, отмену и lifecycle.

## 2. Сущности и отношения

- **Router process:** долгоживущий Rust process, владеющий конфигурационным snapshot, внешними module connections и runtime manager.
- **Module instance:** процесс или remote connection конкретного module ID и generation. Может обслуживать вызовы разных runtime, если его контракт и конфигурация это допускают.
- **Runtime:** изолированное исполнение с собственным input, correlation namespace, lifecycle, budgets, активными вызовами и terminal outcome.
- **Execution instruction:** валидированное правило/операция, которое определяет обработку input/event и явный destination.
- **Invocation:** один вызов module operation или model adapter, принадлежащий runtime.

Один router process обслуживает много runtime конкурентно. Module instance может быть общим ресурсом, но каждый вызов к нему содержит runtime-scoped correlation, и внутреннее mutable состояние процесса не должно автоматически становиться общим runtime context.

## 3. Схематический control flow

```text
external launcher / caller
    -> create root runtime(input, allowed options)
    -> router validates against startup snapshot
    -> runtime enters running
       -> route input to module OR model OR declared no-op/terminal path
       -> module result/event -> explicit route rule
       -> model result/action -> explicit route rule
       -> module-to-module request -> allowed module operation, no implicit model call
       -> explicit child-runtime request -> independent child runtime
    -> one terminal outcome
    -> caller receives correlated result/events
```

Эта схема не предписывает, что любой runtime должен обращаться к модели. Runtime может исполнять только прямую operation, передавать source events, выполнять несколько явных steps либо сразу завершиться — если это поддержано конфигурацией/entrypoint.

## 4. Создание root runtime и вход

Root runtime создаётся внешним launcher/API в router process. Минимальный start request содержит typed input и correlation/optional caller metadata; допустимые настройки запускаются из заранее проверенной базовой конфигурации. Caller не передаёт произвольные module commands, endpoints, credentials или route definitions.

Приём root start request и создание child runtime используют общую внутреннюю операцию создания, но разные полномочия:

- root creation разрешён внешнему entrypoint, предоставленному интеграцией;
- child creation разрешён только module identity/generation и route policy в рамках активного parent runtime.

Кто именно предоставляет внешний API и каким транспортом он подключается — вне module protocol и требует отдельного deployment решения. Это не означает, что роутер содержит UI-specific API.

## 5. Исполнение событий

Для каждого входящего события роутер формирует доверенный execution context: router generation, runtime identity (если событие runtime-scoped), источник module instance/generation либо caller identity, deadline/cancellation context и причинную correlation. Идентификаторы, заявленные payload, не заменяют доверенный source identity.

Затем роутер:

1. проверяет lifecycle: runtime и источник должны принимать работу;
2. валидирует envelope/version, размеры, schema и correlation;
3. сопоставляет событие с нулём или одним однозначным route;
4. применяет authorization, deadline, concurrency/budget policy;
5. dispatch-ит ровно на явный destination либо возвращает определённый отказ;
6. коррелирует events/result обратно предусмотренному consumer;
7. сохраняет terminal outcome один раз.

Неявный fallback отсутствует: module route failure не превращается автоматически в model call; отсутствующий route не запускает «умное» действие; model response не запускает любую operation, которой не было в разрешённом action set.

## 6. Model interaction loop

Model adapter — явный destination. Возможны две модели, которые необходимо выбрать:

### Вариант A: ядро модели владеет turn loop

Core отправляет model request, принимает model action calls, просит router dispatch разрешённые module operations, возвращает результаты обратно adapter и продолжает до terminal answer/limit. Router обслуживает dispatch и runtime lifecycle, но не определяет provider request internals.

### Вариант B: конфигурационные instructions владеют циклом

Каждый turn/action/result — отдельный routed event; общие instructions определяют переходы и явно указывают, когда повторно вызывать модель. Core предоставляет один-shot model request/response semantics, а orchestration loop управляется router execution engine.

**Предварительная рекомендация:** выбрать A для v1, если целевой продукт требует классический tool-call loop. Это изолирует provider-specific stream/action handling в core и не превращает конфигурацию роутера в полноценный workflow language. Прямые module-to-module и source-event routes остаются в роутере и не входят в model loop, если route явно не указал model destination. Если нужны произвольные multi-step workflows без model, их следует выражать ограниченными route primitives, не заставляя core быть workflow engine.

Ни один вариант не утверждён. Требует решения, где хранится turn-local context и как нейтральный model action связывается с route allowlist.

## 7. Терминальные исходы и локальные ошибки

Каждый runtime завершается ровно одним terminal outcome: success, failure, cancellation, timeout или unknown outcome, если не удалось выяснить результат уже dispatched side effect. Invocation имеет собственный terminal outcome; invocation failure не обязана провалить runtime, если execution instruction явно обрабатывает такую ошибку.

Рекомендуемый принцип: transport/protocol failures локализуются на module connection/generation; operation failures локализуются на invocation; runtime terminal outcome принимает execution owner по configured semantics. Независимый runtime не затрагивается, кроме router process fatal failure или глобального shutdown.

Роутер не сообщает success, если target не подтвердил terminal result. Потеря связи после возможного выполнения даёт unknown outcome, а не retry.

## 8. Параллельность и упорядочивание

Параллельные runtime независимы. Внутри runtime порядок определяется только причинными зависимостями и per-invocation sequence; глобальный порядок между независимыми runtime не гарантируется. Если несколько модулей подписаны на event, fan-out/join должны быть явно описаны route rule; начальный профиль рекомендуется ограничить одним destination, пока не утверждена семантика fan-out.

Shared module connection multiplexes invocations, но ответы и cancellation demultiplexed по уникальным invocation identities. Backpressure и ограничения очередей применяются до бесконтрольного buffering; перегрузка возвращает определённый resource outcome.

## 9. Shutdown

Router process имеет состояния `starting`, `serving`, `draining`, `stopped`, `failed`. На штатный shutdown он перестаёт принимать новые root/child runtime, отменяет или дренирует активные runtime по общей политике, останавливает local module processes после grace period и закрывает remote connections. На аварийное завершение request replay/resume отсутствует в v1. Remote modules должны считать connection loss terminal для старых invocations или outcome unknown согласно handshake contract.

Отдельный module crash не переводит весь router process в `failed`; это только connection failure, если внутренняя ошибка не повредила router process.

## 10. Диагностические события

Роутер должен предоставлять структурированные события lifecycle для process, module generation, runtime, invocation и route decision. Минимально нужны correlation IDs, timestamps/duration, state transition, error category и target identity. Payload и secret values не входят в diagnostic event по умолчанию; политику аудита payload требуется решить отдельно.

Diagnostic stream не является durable audit log и не заменяет terminal protocol outcome. Потеря лог-системы не должна менять семантику вызова.

## 11. Conformance-сценарии

1. Root runtime создаётся внешним launcher с typed input; runtime не зависит от UI/session store.
2. Runtime без model destination завершается/маршрутизируется без model adapter call.
3. Explicit model destination вызывает выбранный adapter; запрещённый model action не вызывает module.
4. Прямой module route никогда не делает implicit model turn.
5. Module-originated request не может подменить source identity из payload.
6. Ошибка одного invocation обрабатывается согласно execution instruction, независимые runtime продолжают.
7. Два runtime multiplex через один module connection без пересечения IDs/results/cancel.
8. Shutdown перестаёт принимать новые runtime и не возобновляет запросы после restart.
9. Отсутствие/неоднозначность route даёт определённую ошибку, а не fallback.
10. Runtime terminal outcome фиксируется единожды даже при позднем module/model result.

## 12. Открытые решения

1. Кто предоставляет root runtime entrypoint (stdin/API/socket/embedding) и минимальная доверенная caller identity.
2. Model turn loop: core-owned (A, рекомендовано) или instruction-owned (B).
3. Нужно ли в v1 ограниченное route instruction model-independent workflow.
4. Где нормализуется model action set и как action names привязываются к module routes.
5. Какая ошибка invocation должна завершать runtime, а какая передаётся как recoverable result.
6. Нужен ли structured diagnostic event stream API, отдельный от обычных логов.
7. Нужно ли fan-out в v1 или оставить one-to-one routing.
