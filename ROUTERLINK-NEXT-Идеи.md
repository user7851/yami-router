# Router/Core Next — карта улучшений

**Назначение:** навигационный backlog по развитию Router/Core относительно нормативной целевой спецификации. Это не перечень уже реализованных гарантий и не замена плану реализации.

**Источники истины:** семантика — [`development/router-platform-specification.md`](development/router-platform-specification.md); wire mapping — [`development/protocol/router_module.proto`](development/protocol/router_module.proto); текущие задачи — [`development/IMPLEMENTATION-PLAN.md`](development/IMPLEMENTATION-PLAN.md) и [`development/IMPLEMENTATION-PLAN-BASELINE-CLOSURE.md`](development/IMPLEMENTATION-PLAN-BASELINE-CLOSURE.md); сценарии/DoD — [`development/protocol-conformance-plan.md`](development/protocol-conformance-plan.md); фактический прогресс — [`development/IMPLEMENTATION-HANDOFF.md`](development/IMPLEMENTATION-HANDOFF.md). При расхождении backlog не переопределяет нормативные документы.

## Как читать карту

- **Specified** — правило закреплено в нормативном контракте; это не доказательство реализации.
- **Implemented slice** — есть реализация/тест указанного среза; это не означает закрытия семейства требований.
- **Open** — требуется реализация, интеграция или проверка по актуальному handoff.
- **Extension** — вне base profile; не включать в базовую поставку без отдельного versioned design.

Статус меняется только по фактическому коду и проверке на названной ревизии. Наличие protobuf message, unit-теста или локального smoke отдельно не доказывает сквозную возможность. Перед началом любого пункта обновить HEAD, рабочее дерево и handoff: содержащиеся здесь срезы — карта областей, а не более свежий журнал результатов.

## Целевые инварианты

1. Router — универсальная Rust/native библиотека и транспортно-исполнительный слой; host владеет workflow/model loop, интерпретацией результата и порядком вызовов. Модули — внешние процессы или заранее настроенные remote endpoints; Router не знает о продуктовых сессиях, tools/MCP как специальных сущностях.
2. Каждая работа закреплена за конкретными runtime/config/module generations. Reconnect создаёт новое поколение; dispatched work не переигрывается и не перенаправляется на замену.
3. Терминальный исход один и неизменяем: `succeeded`, `failed`, `cancelled` или `unknown`; причина и знание о возможном исполнении независимы. Transport ACK не равен обработке или внешнему side effect; exactly-once не обещается.
4. Все очереди, конкуренция, payload и transfer ограничены. Отказ от admission — явный; после возможной отправки без доказательного terminal исход может быть только `unknown`, а не безопасный retry.
5. Python — основной host API, но семантический контракт не зависит от языка SDK. Rust и минимум две независимые non-Rust реализации проверяются общими fixtures.

## Приоритеты и незакрытые области

### P0 — целостность базового профиля и release gates

#### P0.1 Фактический baseline и единая матрица возможностей

- Сопоставить актуальный код и публичные seams с §14 спецификации, IDL, текущим планом и conformance-планом; не считать старые заметки о прогрессе актуальными автоматически.
- Для каждой возможности вести четыре раздельных факта: wire support, Rust API/owner seam, Python/public API, интеграционное подтверждение. Статус: `specified`, `implemented slice`, `integrated`, `verified` либо `open`.
- Отмечать поколения/профили, платформу, точный SHA и команду проверки; отдельно фиксировать что не проверялось. Проверки старой ревизии не переносятся на новый SHA.
- Кандидатный релиз RouterLink Next и Router/Core base profile — разные объекты: release/performance gate не подменять архитектурным backlog, а backlog не объявлять закрытым по релизному smoke.

**Готово, когда:** существует ревизионно-точная таблица покрытия, владельцы ближайших блоков и список блокеров; документы не противоречат друг другу по статусу.

#### P0.2 Довести сквозной RPC/runtime путь

Целевая семантика invocation, outcome, deadline, cancellation, generation pinning, admission и запрета replay уже нормативно задана в §4, §8 и §12. Работа — доведение seams и доказательств, не переизобретение правил.

- Связать Python host handles с `RouteOwner` и подтверждённым runtime ownership; покрыть независимые root runtimes и удержание/query/expiry результата.
- Подключить child runtime и `BranchGroup` к Connect только после фиксации owner, causal scope, admission, quotas, exact dispatch correlation и доставки outcome. Не трактовать поля `model_selection` как команду Router к model provider.
- Завершить routed/branch cancellation и deadline пути: точный invocation, один terminal, grace, late terminal, отсутствие replay и освобождение quota.
- Довести общие конечные лимиты, admission отказ и fairness между runtime/modules; не создавать вторые неограниченные очереди между слоями.
- Уточнить/закрыть публичные seams для retention/query и безопасного отказа при disconnect; результат после dispatch без terminal остаётся unknown.

**Уже есть отдельные реализованные срезы:** Rust `RouteOwner`, direct/routed Connect lifecycle, deadline/grace, `RouteCancel` профиль, runtime registry и `all`/`any` primitives. Точная граница — handoff и runtime/transport README; их наличие не закрывает child/branch Python+Connect end-to-end.

**Готово, когда:** conformance E-01–E-11 и применимые C/D сценарии проходят на интегрированном пути; независимые вызовы и соединения изолированы; нет implicit retry/fallback.

#### P0.3 Закрыть release/performance-блокеры Next отдельно

- Повторять только сопоставимые A/B-профили на идентичном SHA, параметрах и платформенных условиях; сохранять все FAIL и исходные артефакты.
- Разобрать latency/RSS причинно на Windows и Linux; оптимизацию принимать только при одинаковом функциональном контракте и проходе исходных бюджетов.
- Закрыть live F/order проверкой причинного порядка, не заменяя критерии барьерами, изменённым порядком нагрузки или ослаблением ожиданий.
- Выбрать transport/chunk defaults лишь после прохода обязательной матрицы; после выбора повторить default-specific slow-reader, oversized scalar и interruption cleanup.
- Финальная проверка — на точной release-паре/ревизии, включая Linux/Windows CI, packaging, bindings, smoke и проверки publisher. До прохождения gate не делать cutover/tag/publish.

**Основание:** `ROUTERLINK-NEXT-СТАТУС.md` фиксирует провал нагрузочных бюджетов обеих ОС и незакрытый live F; это отдельный релизный блокер, а не основание менять нормативную семантику.

### P1 — полнота data/event path и жизненного цикла

#### P1.1 Transfer/data plane

- Интегрировать Transfer RPC с host/runtime и public API: readiness grant, публикация `DataPart`/ссылки, authorized consumer, сохранение scope exact generation и cleanup.
- Покрыть end-to-end quotas, partial/disconnect, length/digest mismatch, expiry, cancellation, concurrent transfer и backpressure; не выдавать локальный manager/RPC smoke за сквозной media path.
- Зафиксировать только необходимые неоднозначные представления inline/mixed/zero limit и расширять wire исключительно через versioned decision при контрактном пробеле.
- Обеспечить справедливость control frames относительно data chunks и bounded staging; до проверки целостности финальный объект недоступен.

**Реализованные срезы:** inline validation в Rust Connect и первый Rust result Transfer RPC/grants. **Открытая граница:** independent module, grant readiness, Python delivery и end-to-end payload roles — сверяться с handoff и `TRANSFER-INTEGRATION-REVIEW.md`.

#### P1.2 Source events, ACK и ordered delivery

- Подключить configured downstream routing к owner-consumer и публичному API; identity/permissions брать из проверенной Ready-сессии и pinned config, не из входного causal payload.
- Реализовать ordered gap/window policy только в объявленном профиле; зафиксировать sequence baseline, timeout и terminal gap outcome.
- Проверить queue/dedup count+bytes, same-ID/same-digest, mismatch, overload reject-before-acceptance, slow consumer и close/reconnect без replay.
- Сохранять различие acceptance ACK и processing receipt. Base `volatile-accepted-1` не является durable; crash после ACK может потерять event.

**Реализованные срезы:** bounded volatile acceptance/ACK/dedup и Rust owner consumer; downstream routing, gap semantics и публичное потребление остаются самостоятельной работой.

#### P1.3 Lifecycle, startup, shutdown и diagnostics

- Закрыть конфигурационную проверку до side effects, atomic readiness/rollback при частичном старте, управление локальным process tree на Linux и remote TLS identity/credential policy.
- Интеграционно проверить concurrent close, close во время handshake/reconnect/transfer/call, bounded drain, waiter wakeup и cleanup без осиротевших задач/процессов.
- Довести полезную causal диагностику с конечными очередями и безопасной проекцией; по умолчанию payload/secret не логировать. Метрики различают queue wait, transport, dispatch, execution и result delivery.
- Linux UDS, Windows/remote TLS и packaging проверять на поддерживаемых профилях; Health означает диагностическую готовность и не подменяет application readiness.

### P2 — совместимость и обязательный conformance sign-off

#### P2.1 Независимая wire/conformance матрица

- Дополнить language-neutral semantic cases, protobuf golden fixtures и harness cases для негативных/гонковых сценариев. Gates — deterministic barriers/virtual monotonic time, не `sleep`.
- Python и Node.js peers должны проходить одинаковые сценарии без Rust SDK; включить `items`, cancellation, generation, overload, events, transfer и межъязыковые отказные случаи по мере реализации.
- Прогнать одинаковые применимые semantics через Linux UDS и remote TLS; отдельно проверять packaging и startup process lifecycle.
- Покрыть crash/ack boundary только согласно объявленному volatile profile. Durable ACK/recovery не включать и не подразумевать без отдельной спецификации, storage implementation и fault-injection gate.
- В handoff указывать SHA, ОС, команду, артефакт/путь журнала и непокрытую границу. Unit/mock тест не доказывает поведение production server/peer.

#### P2.2 Versioning/security guardrails

- Не переиспользовать protobuf field/enum numbers; unknown required capability/profile отклонять до Ready/use; immutable descriptor остаётся привязан к generation.
- Protocol version, operation semantic version, payload schema profile и extension profile независимы. Любое изменение поведения — явное решение/version, не тихий downgrade.
- TLS hostname/certificate verification и token-after-TLS обязательны для remote; проверить rotation/revocation и отсутствие synthetic secret canaries в error/trace/log.
- Transfer handles не bearer credentials; ни произвольные URL/host paths, ни неограниченный resource allocation не выдаются модулю.

### Отложенные расширения — не часть base profile

- Durable events/tasks, journal, crash recovery и replay — отдельный versioned profile с commit point, failure domain, retention, fencing и crash matrix.
- Live audio/video/media — отдельный negotiated профиль с timestamps/clock, codec, bounded buffering, slow-consumer/drop policy.
- Live config reload — отдельная capability; startup snapshot остаётся допустимым base-поведением.
- Quorum и более богатая композиция — именованное versioned extension; Router не становится workflow/model engine.

## Правила принятия изменений

1. Сперва искать нормативное правило и открытый пункт в implementation/conformance plan. Не дублировать семантику в backlog.
2. Если код расходится со спецификацией — исправлять реализацию; если спецификация противоречива/невыполнима — оформить решение с последствиями и versioning до смены wire/семантики.
3. Малый функциональный slice: указать owner/crate/API, конкретный сценарий и side-effect expectation, минимальный тест и проверку сборки. Полную матрицу запускать на интеграционных gates, не подменяя точечный тест smoke-утверждением.
4. Изменения IDL, reference docs, SDK и fixtures выпускать согласованно. Старые/архивные Python MVP интерфейсы не являются compatibility target.
5. Нагрузочные оптимизации не менять вместе с gate-порогами. Сначала воспроизводимый baseline, затем одна причинная переменная за раз.

## Основные документы

- [Нормативная спецификация](development/router-platform-specification.md)
- [Wire IDL и protocol README](development/protocol/router_module.proto), [conformance fixtures](development/protocol/conformance/README.md)
- [Основной план реализации](development/IMPLEMENTATION-PLAN.md), [ближайшие срезы](development/IMPLEMENTATION-PLAN-BASELINE-CLOSURE.md)
- [Conformance plan](development/protocol-conformance-plan.md), [handoff](development/IMPLEMENTATION-HANDOFF.md)
- [Релизный статус RouterLink Next](ROUTERLINK-NEXT-СТАТУС.md)
- [Supporting delivery semantics](development/router-delivery-semantics.md), [error model](development/router-error-model.md) — supporting docs; при конфликте приоритет у нормативной спецификации.
