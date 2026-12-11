# План conformance fixtures для контракта модулей

**Статус:** проект тестового плана, не нормативные fixtures. Конкретный wire format и bindings выбираются отдельно. Набор фиксирует ожидаемую семантику, которую любая реализация обязана будет демонстрировать.

## 1. Назначение

Один набор language-neutral scenarios должен проверять модульную реализацию и router bindings без зависимости от Rust SDK. Fixtures имеют три слоя:

1. **Semantic case** — входные действия и ожидаемый исход, независимые от кодировки.
2. **Wire fixture** — выбранная сериализация после утверждения формата, с положительными и отрицательными примерами.
3. **Harness case** — управление процессом/соединением, тайм-аутами, сбоями, сбором событий и проверкой отсутствия нежелательных side effects.

Не закреплять в fixtures поля/имена wire-сообщений до выбора протокола. Fixtures должны позволять одинаковые тесты для Linux local process binding и remote binding, где сценарий применим.

## 2. Требования к каждому тестовому случаю

Случай описывает: уникальный ID; предусловия и конфигурацию; начальное состояние; действия actor по шагам; временные/deadline условия; ожидаемые сообщения/terminal outcome; допустимые независимые interleavings; запрещённое поведение; очистку ресурсов. Недифференцированные «успешно» недостаточны — проверять correlation, количество terminal outcomes, отсутствие непредусмотренных model calls/retries и корректность isolation.

Fixtures не содержат реальных credential или user payload; секреты — synthetic canary values, ожидаемые быть скрытыми в логах.

## 3. Семейства сценариев

### A. Handshake, descriptor и generation

- A-01: совместимая версия и разрешённые capabilities → Ready со стабильным snapshot.
- A-02: несовместимая версия → отказ до вызовов.
- A-03: descriptor объявляет запрещённую capability → capability недоступна, согласно policy ошибка readiness или ограниченное Ready (выбрать единое правило).
- A-04: обязательная configured capability отсутствует → отказ readiness.
- A-05: duplicate module ID / generation mismatch → не принимать неоднозначную identity.
- A-06: descriptor/schema меняется без нового generation → protocol violation.
- A-07: unknown optional field / unknown operation / unknown media kind → поведение соответствует утверждённому unknown-field policy.

### B. Invocation, correlation и concurrency

- B-01: валидный типизированный request → один success terminal result с правильной correlation.
- B-02: два одновременных invocation с перемежающимися событиями → каждый получает только собственные события и terminal outcome.
- B-03: operation schema mismatch → `invalid_input`, target handler не выполняет действие.
- B-04: unknown operation → явная `unsupported`, соединение остаётся usable, если framing цел.
- B-05: два сообщения с повторным invocation ID → deterministic protocol error/rejection; второе не выполняет side effect.
- B-06: event sequence gap/duplicate/out-of-order → результат по утверждённой sequencing policy.
- B-07: terminal outcome дублируется или event приходит после terminal → первый terminal остаётся неизменным, позднее сообщение диагностируется.

### C. Cancellation, deadline и failure

- C-01: cancel до dispatch → handler не стартует.
- C-02: cancel после dispatch → cancel адресован только нужному invocation; соседний вызов завершается.
- C-03: cancel и success race → один terminal outcome по зафиксированному linearization rule.
- C-04: deadline до dispatch и после dispatch → разные, определённые outcomes; поздний result не меняет terminal.
- C-05: target process exits before dispatch → known unavailable/not-started.
- C-06: channel lost after dispatch and before terminal → unknown outcome, no automatic replay.
- C-07: malformed frame → канал/generation переводится в failed без попытки resync, если framing integrity утрачена.
- C-08: одного module connection failure достаточно, чтобы не останавливать независимый module/runtime.

### D. Direct routes и model boundary

- D-01: allowed module → module route → target operation invoked exactly once, response correlated, model adapter call count is zero.
- D-02: forbidden source/destination → `permission_denied`, target invocation count zero.
- D-03: no matching route → explicit route error; no implicit model fallback.
- D-04: ambiguous route table → startup validation fails.
- D-05: model destination rule → model adapter called exactly as configured.
- D-06: source event without model route → no model turn.
- D-07: model action not in offered/allowed set → no module dispatch.
- D-08: target unavailable before send vs disconnect after send → distinguish known unavailable from unknown outcome.

### E. Multi-runtime and child runtime

- E-01: two root runtime run concurrently with independent input, model selection, IDs and outputs.
- E-02: authorized module creates child; parent correlation and child terminal result are preserved.
- E-03: forbidden config override is rejected before child creation.
- E-04: parent cancel cascades to children; child cancel does not cancel parent.
- E-05: child failure is visible to parent but does not automatically fail unrelated runtime.
- E-06: concurrency/depth/fan-out limit rejects request without leaking capacity slot.
- E-07: terminal parent rejects a late child creation.
- E-08: duplicate child-create request follows the selected idempotency policy.
- E-09: router shutdown cancels/drains all runtimes; restart does not resume/replay.
- E-10: initiator disconnect after accepted child creation has the explicitly chosen result/delivery behavior.

### F. Source events

- F-01: valid event with permitted source operation is acknowledged only after bounded-queue acceptance, then routed only by configured rules (if this proposal is approved).
- F-02: forbidden source or schema-invalid event is rejected with correlation.
- F-03: repeated event ID within configured dedup window returns prior acceptance/rejection and does not execute route twice.
- F-04: backpressure/full queue rejects before acceptance; memory remains bounded.
- F-05: disconnect before ack permits retry with same event ID; router crash after ack can lose the event because queue is non-durable; no replay/resume is promised.

### G. Media and transfer

- G-01: bounded inline text/binary at exact limit accepted; over-limit refused before unbounded allocation.
- G-02: media kind supported but encoding unsupported → explicit error.
- G-03: reference is scoped to authorized consumer and expires/revokes as specified.
- G-04: partial transfer, checksum/length mismatch or disconnect → transfer failure, not valid content.
- G-05: concurrent transfers are correctly correlated and backpressured.
- G-06: module cannot convert opaque handle into an unrestricted host filesystem/network path unless contract explicitly grants it.

### H. Configuration and process lifecycle

- H-01: config malformed/duplicate identity/invalid route → startup rejected before serving.
- H-02: module add/replace behavior follows explicit merge rules.
- H-03: local process stdout diagnostic bytes cannot corrupt protocol channel under chosen binding.
- H-04: handshake timeout, graceful shutdown, grace expiry and process-tree cleanup have deterministic results.
- H-05: remote endpoint wrong hostname/certificate or wrong token → reject before Ready.
- H-06: TLS token canary absent from diagnostics and protocol descriptor.
- H-07: router crash/restart does not restore prior invocation/runtime.

### I. Resource bounds and observability

- I-01: frame/message limit; queue/event limit; active call limit; runtime/fan-out limit each fail deterministically.
- I-02: slow consumer causes backpressure or declared drop/reject policy, not unbounded buffering.
- I-03: secret canary absent from standard logs/errors; payload logging follows selected policy.
- I-04: correlation metadata sufficient to diagnose a scenario without logging full payload.
- I-05: one failed component does not mask which operation/runtime failed or change unrelated outcomes.

## 4. Fixture representation

After wire selection, maintain:

- human-readable scenario document in Markdown;
- machine-readable request/expected-event files with exact protocol version;
- small mock module programs in at least two non-Rust languages;
- runner harness that supports deterministically held gates for race tests instead of sleep-based timing;
- expected exit codes/states and event traces;
- negative fixtures with malformed/truncated/oversized frames.

Предлагаемый обязательный профиль v1 и список обязательных случаев собраны в `development/router-v1-semantic-profile.md`. Пока профиль не утверждён, этот план остаётся семейством кандидатных fixtures. Дальнейшее разделение на core и optional profiles (media streaming, source-event acknowledgement, bidirectional live stream) и их versioning требует решения; если acknowledged source events приняты как v1 baseline, они не должны ошибочно считаться optional.

## 5. Acceptance criteria for specification freeze

- Every semantic rule referenced by a mandatory fixture is normative and unambiguous.
- Every accepted/rejected input has an expected class/outcome and side-effect expectation.
- Race cases use a stated linearization rule, not timing assumptions.
- No fixture requires product semantics, UI, session store or Rust-only implementation detail.
- Local/remote bindings pass the same semantic cases where their setup allows.
- At least one independent non-Rust mock implementation can execute the mandatory profile.
