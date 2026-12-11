# Чек-лист целевой архитектуры и этапов

**Статус:** первоначальный список был ориентирован на утверждение минимального v1 и устарел после уточнения цели: строится надёжная расширяемая основа на несколько лет. Использовать его только как перечень тем, не утверждать ограничения минимального профиля. Целевое направление описано в `router-platform-foundation.md`; чек-лист нужно переработать вокруг долгосрочных сценариев, гарантий и этапов.

## A. Уточнения от владельца требований

Следующие вопросы относятся к раннему минимальному profile и больше не являются текущей рамкой согласования. Долгосрочную цель уточняет `router-platform-foundation.md`; для анализа использовать `router-platform-scenario-matrix.md` и `router-platform-decision-analysis.md`.

1. **Объём v1:** принять базовый профиль без transforms/fan-out/durable queues/live reload, с bounded inline media и без child detach — либо указать исключения.
2. **Payload schema:** ограниченный JSON Schema profile, Protobuf/IDL или сравнительная проверка обоих перед выбором.

## B. Исторические defaults раннего профиля (не утверждены и не целевые)

3. **Source event:** acknowledged acceptance в bounded in-memory queue; ack не означает обработку destination; crash может потерять принятые event.
4. **Invocation:** после dispatch не replay; cancel — request, а отсутствие terminal confirmation после grace period даёт unknown outcome.
5. **Terminal model:** `outcome kind + cause + execution knowledge` — три поля/оси, а не один неоднозначный error code.
6. **Route table:** static, one-to-one, exact/typed matching, ambiguity rejected; no wildcard/predicate/transform/fan-out in mandatory profile.
7. **Target identity:** stable configured module ID разрешается в текущую Ready generation; dispatched call не мигрирует при reconnect.
8. **Child runtime:** accepted create даёт уникальный handle; child result отдельный; parent cancel cascades; detach/durable mailbox отсутствуют.
9. **Startup config:** defaults → explicitly ordered files → explicit CLI; environment только через явную привязку; duplicate module/route IDs требуют explicit replace/remove.
10. **Resource limits:** категории лимитов обязательны; численные значения поставляются deployment profile/config до conformance freeze.
11. **Languages:** определить два language targets для проверочного harness с учётом предполагаемых module authors/runtime.
12. **Media:** решить, достаточно ли inline bounded для baseline, а transfer handle/stream оставить optional extension.

## C. Решения, которые можно принять инженерно после A/B

13. Exact payload schema dialect/keyword set, reference policy, nesting/size/time limits и cross-implementation fixtures.
14. Wire/schema/transport связка — feasibility test на одинаковых semantic cases, не выбор по оценочной таблице.
15. Конкретный error enum mapping и duplicate-ID retention windows.
16. TLS verification profile, token delivery, secret provider, rotation/revocation.
17. Linux process-group/session model и shutdown escalation guarantees.
18. Config syntax, path resolution rules и безсекретный diagnostic/provenance format.
19. Model loop ownership/action handoff и child result behavior при потере инициатора.
20. Numerical defaults и observable resource behavior under slow consumer/backpressure.

## D. Критерий перехода к нормативной спецификации

Можно писать normative protocol/process/config docs, когда:

- A/B и ключевые defaults раздела B явно выбраны или исключены;
- каждое семантическое состояние имеет детерминированный outcome, включая гонки/потери связи;
- каждый обязательный feature имеет conformance case с expected side effects;
- schema/wire/transport кандидаты прошли минимальную независимую feasibility validation;
- credential/logging, resource bounds и process lifecycle имеют явные операционные правила;
- decision log показывает статус `подтверждено` либо `закрыто инженерным выбором` с причиной; открытые вопросы не спрятаны в нормативный текст.
