# RouterLink Next — план перехода на целевую реализацию

**Статус для 0.2.5: работа начата, переход не завершён.** Этот документ сохраняет начатый план E0–E7 для встраиваемого Router/Core. В `main` версии 0.2.5 поставляется standalone RouterLink Next v2; этапы Router/Core не считаются выполненными за счёт его проверок. Текущее состояние standalone описано в [плане его реализации](IMPLEMENTATION-ROUTERLINK-NEXT.md).

Записи ниже фиксируют состояние прежних ревизий и рабочих веток. Упоминания `main` и `origin/main` в них относятся к указанным там коммитам. Связанные документы, которых нет в standalone-дереве, доступны в истории Router/Core, в частности на `8b2a9f0`.

**Координация после объединения:** локальная `main` (`a00271c`) и наблюдаемая `origin/main` (`8b2a9f0`) сейчас имеют одинаковое дерево при разных историях. В рабочей копии `main` на `E:` закончилось место (`0` байт), поэтому новые срезы проверяются и коммитятся в отдельных рабочих копиях на `C:` перед интеграцией. Незакоммиченный E2-срез сохранён до переноса на `C:`. Полный диск пока блокирует интеграцию локальной `main`, но не реализацию и профильные проверки.

**E3 на `7d510bd`:** `35d3062` добавляет `CallHandle.iter_transfer_result()` поверх существующего ограниченного чтения. Проверены компиляция Python и сценарии с подставным native reader; pytest не собрал тесты без расширения. Проверка с установленным wheel и реальные TLS Transfer сценарии поручены отдельно; commit пока в рабочей ветке.

**Актуальный план ведётся в локальной `main`** (`git show main:development/ROUTERLINK-NEXT-MIGRATION-PLAN.md`, первый перенос — `fe38aa1`). В этой ветке сохранён исторический журнал. `main` уже включает более поздние native root/child/BranchGroup, source routing и Transfer, а также отдельную поставку Yami с несовместимым wire. В актуальном плане разведены контракты и зафиксированы три среза работ от `a49681b`: E1/E2 execution, E3 data/events и E0/E4/E6 native packaging. Проверки и выпуск базового профиля остаются открытыми.

**Координационная заметка (2026-12-22):** начата автономная разбивка на три непересекающихся среза (execution spine, data/event plane, lifecycle/operations). Каждый исполнитель ведёт отдельный подплан и фиксирует выбранный модуль, решения и минимальные проверки там. Текущий checkout не является чистой `main`: HEAD `49fa3b3` на `integration/python-native-main`, локальная ветка diverged (`ahead 214, behind 51`) и присутствуют пользовательские изменения. Их нельзя затирать или считать частью baseline. Рабочие отчёты и handoff содержат доказательства разных SHA; перед интеграционным sign-off обязательно получить единый актуальный SHA и заново проверить применимые gates. До этого E0 не пройден.

**Цель:** перейти от текущего частично интегрированного RouterLink Next к базовому профилю Router/Core из [`router-platform-specification.md`](router-platform-specification.md), сохранив обратимость до прохождения conformance и release gates. План не предусматривает перенос старого Python MVP-контракта: старый MVP используется как источник сценариев и рисков, но не как compatibility target.

## 1. Целевая и исходная точки

### Целевая точка

Целевой base profile — in-process Rust Router/Core, загружаемый Python host API; модули работают как внешние процессы или configured remote endpoints. Обязательные свойства:

- explicit routes и capabilities с immutable descriptor на module generation;
- unary/stream invocation, bounded concurrency, deadline/cancellation и ровно один immutable terminal outcome;
- runtime/task handles и host-owned orchestration без model/provider loop внутри Router;
- volatile source-event acceptance с явным ACK point;
- bounded inline data и transfer path;
- Linux UDS для local child, remote TLS с проверкой hostname/certificate и token только после TLS;
- startup typed config, generation pinning, drain/shutdown, safe diagnostics и conformance через независимые non-Rust peers.

Durable delivery/tasks, live media, live config reload и расширенная composition — отдельные versioned extensions, не критерии базового cutover.

### Исходная точка

На текущем срезе уже существуют и проверены отдельные части: Python `RouterInstance`, `RoutedRouter`, Connect lifecycle, unary/events, часть `items`, Linux launcher/UDS, remote TLS, route admission, Rust `RouteOwner`, deadline/grace, volatile acceptance, diagnostics, transfer manager/grants и Rust Transfer RPC. При этом по текущему handoff не закрыты сквозные child/branch/runtime пути, public/Python media delivery, source-event routing/gap, отдельные межъязыковые сценарии, полный conformance и release performance gate. Точную границу перед каждым этапом нужно брать из `IMPLEMENTATION-HANDOFF.md` на актуальном SHA.

## 2. Принципы перехода

1. **Сначала baseline, затем код.** Зафиксировать commit, дерево, матрицу возможностей, команды и артефакты. Результат другой ревизии не переносить молча.
2. **Две независимые оси готовности.** Функциональный переход к base profile и performance/release transition RouterLink Next идут параллельно, но не подменяют друг друга.
3. **Профиль за профилем.** Не объявлять capability по наличию IDL message; публикация возможна только после wire/API/integration evidence.
4. **Без скрытого replay.** При reconnect generation меняется, dispatched invocation не отправляется снова; unknown не преобразуется в обычный retryable failure.
5. **Dual-run до cutover.** Старый путь не удаляется до тех пор, пока новый path не прошёл обязательные gates и не существует явный rollback.
6. **Семантика раньше удобства API.** Если Python API не выражает generation, exact invocation, outcome или cancellation semantics, сначала закрыть seam, а не скрывать неопределённость фасадом.

## 3. Этапы

### Этап 0. Freeze и инвентаризация

**Цель:** получить проверяемую исходную точку.

**Действия:**

1. Проверить git HEAD, clean/modified tree, актуальный `main` и наличие пользовательских изменений; не стирать чужие изменения.
2. Сверить `ROUTERLINK-NEXT-СТАТУС.md`, `IMPLEMENTATION-HANDOFF.md`, `IMPLEMENTATION-PLAN.md`, IDL и спецификацию. Устаревшие результаты пометить как historical.
3. Создать capability matrix по четырём evidence-колонкам: `wire`, `Rust seam`, `Python/public API`, `integration/conformance`; добавить `SHA`, ОС, profile, owner и blocker.
4. Зафиксировать baseline функциональных smoke и performance matrix на Windows/Linux. Для каждого FAIL сохранить параметры и raw logs.
5. Выбрать один интеграционный кандидат и запретить параллельное изменение IDL/семантики без decision record.

**Gate E0:** есть baseline report и matrix без неизвестных статусов, каждый открытый пункт имеет владельца и следующий тест. Если baseline не воспроизводится — переход не начинается, сначала исправляется воспроизводимость.

### Этап 1. Контрактный freeze и fixtures

**Цель:** сделать target contract исполнимым тестами.

**Действия:**

1. Для P0 invocation lifecycle, outcomes, cancellation/deadline, generation и overload выбрать/зафиксировать deterministic linearization cases из спецификации.
2. Дополнить semantic fixtures, wire fixtures и harness cases; гонки управляются barriers/virtual monotonic clock, не `sleep`.
3. Согласовать generated bindings с pinned protobuf toolchain; проверить reserved numbers, unknown required/optional policy и schema golden vectors.
4. Зафиксировать минимальные публичные Rust/Python seams: runtime handles, result query/retention, cancel exact invocation, diagnostics safe projection, shutdown.
5. Собрать два простых независимых non-Rust peers для обязательного base path; Rust SDK не использовать как доказательство межъязыковой совместимости.

**Gate E1:** fixtures могут отличить pre-dispatch failure, post-dispatch unknown, cancellation и terminal race; contract docs/IDL/fixtures согласованы. Не требуется пока полное прохождение всех сценариев, но каждый будущий gate имеет машиночитаемый expected outcome.

### Этап 2. Новый execution spine: runtime, invocation, routes

**Цель:** довести центральный путь от host до exact module generation.

**Порядок реализации:**

1. Связать `RouteOwner`/runtime registry с публичными root handles: admission, pinned config, deadline, cancellation, single terminal, bounded retention/query.
2. Интегрировать direct и routed invocation с единым `InvocationTiming` и общей classification matrix; исключить второй lifecycle timer.
3. Подключить child runtime: authenticated initiator, parent cascade, immutable allowed config, duplicate create policy, startup failure terminal и no resume после crash.
4. Подключить branch groups `all`/`any`: finite admitted target list, exact branch IDs, max parallelism, join semantics, cancellation remainder и partial outcomes.
5. Провести C/D/E targeted conformance на Rust path, затем через Python API и установленный wheel.

**Gate E2:** root/child/branch сценарии имеют единую correlation model; disconnect after dispatch приводит к unknown без replay; один failed runtime не меняет независимый вызов; quotas освобождаются в каждом terminal path.

### Этап 3. Data и event plane

**Цель:** перенести большие данные и source events из локальных примитивов в сквозной контракт.

**Порядок реализации:**

1. Сначала bounded inline: exact limit, schema/descriptor authorization, reject-before-allocation и unchanged accepted representation.
2. Затем Transfer RPC: grant readiness, exact owner/runtime/generation scope, one writer/authorized reader, sequence, finish digest/length, receipt, expiry и cleanup.
3. Интегрировать transfer/media parts в Rust owner и Python host API; не считать local manager или Rust-only RPC закрытием G.
4. Подключить volatile source events к instance owner и configured routes; сохранить ACK-after-bounded-queue semantics.
5. Добавить dedup digest mismatch, overload, ordered-source gap/window и close/reconnect no replay.
6. Провести F/G conformance на direct Connect, Python API и двух независимых peers.

**Gate E3:** accepted event/result имеет явно документированную точку acceptance; partial transfer не читается как complete; limits bounded; source event не может расширить permissions через payload/causal IDs; G/F сценарии проходят на применимых bindings.

### Этап 4. Process, security и operational lifecycle

**Цель:** сделать новый path пригодным для запуска и остановки без ручного вмешательства.

**Действия:**

1. Проверить typed startup config, deterministic precedence/replace, validation-before-side-effects и rollback при частичном Ready.
2. Закрыть Linux child → private UDS → handshake → Ready → invocation → terminal → shutdown и process-tree cleanup.
3. Закрыть remote TLS hostname/certificate, token-after-TLS, wrong token, rotation/revocation и старое generation drain.
4. Проверить concurrent close, close во время handshake/call/transfer, graceful/forced shutdown, bounded drain и отсутствие зависших waiter/tasks.
5. Включить opt-in diagnostics/metrics с общей квотой; secret canaries, payload и credentials не должны попадать в стандартные logs/errors.

**Gate E4:** H/I scenarios проходят на Linux и Windows для соответствующих bindings; failure старта не оставляет активных процессов/сессий; operator может отличить router shutdown, remote loss и module failure.

### Этап 5. Dual-run, migration rehearsal и compatibility boundary

**Цель:** проверить эксплуатационный переход без удаления старого пути.

**Действия:**

1. Добавить явный feature/profile selector, по умолчанию выключенный для нового path до sign-off. Не выбирать Next по неявному presence import/IDL.
2. Запускать одинаковые host scenarios через legacy path и Next path там, где сравнение семантически корректно; сравнивать outcomes, side-effect count, correlation и resource bounds, а не текст ошибок.
3. Для каждого старого сценария определить `migrate`, `replace with generic operation`, `unsupported by target`, `retained outside Router` или `remove`; не переносить `answer`, model/tool/MCP/session semantics в Core.
4. Проверить rollback: остановка admission Next, завершение/unknown classification активной работы, возврат host на legacy path без повторной отправки dispatched work.
5. Провести rehearsal packaging: clean venv, installed wheel, generated bindings, Linux UDS, remote TLS, Python/Node peers и отчёты.

**Gate E5:** feature selector обратим, migration table полна, rollback tested, side effects не дублируются, а old/new paths не смешивают ownership или credentials.

### Этап 6. Conformance и release sign-off

**Цель:** доказать базовый профиль и отдельно закрыть RouterLink Next release gate.

**Порядок:**

1. На одном точном SHA прогнать A–I mandatory conformance, Rust workspace, strict Clippy/fmt, installed wheel smoke, Linux/Windows и независимые Python/Node peers.
2. Повторить применимые semantic cases через Linux UDS и remote TLS; зафиксировать unsupported transport cases явно.
3. Выполнить fault/race suite на acceptance, dispatch, terminal, ACK, transfer, config publish и shutdown boundaries.
4. Отдельно прогнать release performance matrix Windows/Linux с неизменными limits, topology и criteria; сохранять FAIL.
5. Проверить default-specific slow-reader, scalar >8 MiB и 100-interruption cleanup на выбранной release pair.
6. Подписать evidence bundle: SHA, artifacts/checksums, commands, environment, reports, open risks, rollback version и exact capability matrix.

**Gate E6:** base profile может быть объявлен только при выполнении §14 спецификации и отсутствии unqualified mandatory gaps. RouterLink Next release публикуется только после функционального, performance, packaging и CI sign-off обеих ОС.

### Этап 7. Cutover и post-cutover наблюдение

**Цель:** перевести host на target path и сохранить безопасный выход.

1. Заморозить release candidate и теги только после E6; сделать согласованный cutover в `main`.
2. Включить Next по явной конфигурации/profile selector, сохранив legacy fallback на ограниченный rollback window.
3. Наблюдать safe diagnostics: terminal classification, unknown rate, queue/resource rejects, disconnects, transfer failures, process cleanup и latency/RSS.
4. Не исправлять production semantics silent downgrade/replay. Любой incident с возможным side effect классифицировать unknown и проводить reconciliation на уровне host/target.
5. После rollback window удалить legacy только отдельным решением с подтверждённой миграционной матрицей и отсутствием потребителей.

**Gate E7:** cutover обратим, observed metrics стабильны, нет незакрытых критичных unknown/replay/security incidents; удаление legacy не является частью первого cutover.

## 4. Таблица перехода по текущим компонентам

| Текущий компонент/путь | Роль в переходе | Целевое действие | Критерий завершения |
| --- | --- | --- | --- |
| Legacy Python router | Источник сценариев и migration inventory | Не расширять; адаптировать host workflows к generic operations | Нет неявного требования legacy API в Router/Core |
| `RouterInstance` | Текущий Python host path | Сохранить рабочий smoke, затем перевести на typed runtime/invocation seams | Python path проходит E2/E3/E4, feature selector обратим |
| `RoutedRouter`/Connect | Переходный routed path | Довести exact generation, runtime scope, cancellation и no replay | D-сценарии и disconnect classification проходят end-to-end |
| `RouteOwner` | Основной Rust ownership seam | Сделать владельцем root/child/branch/event lifecycle | E2/E3 gates проходят без обходных глобальных очередей |
| `router-runtime` | Registry/accounting primitive | Подключить к Connect после owner/auth/correlation design | Child/branch outcomes совпадают с wire и Python handles |
| `router-transfer` | Локальный admission primitive | Подключить к Transfer RPC и host data parts | G-03–G-06 end-to-end, включая cleanup/expiry |
| Volatile source FIFO | Acceptance primitive | Подключить configured routing и ordered profile | F-01–F-06, ACK не называется processing receipt |
| Python/Node conformance peers | Независимые доказательства | Расширять общими fixtures, не Rust SDK | Один обязательный suite на двух языках |
| Linux launcher/UDS и remote TLS | Transport bindings | Повторить на release SHA и включить lifecycle/security gates | H-04–H-10 и packaging evidence |

## 5. Rollback и политика неопределённости

- До dispatch: можно вернуть явный `failed / not_started`, не создавая target side effect.
- После возможной отправки: только `unknown / possibly_started` (или другой нормативный terminal, если target уже подтвердил его первым); automatic replay запрещён.
- При отключении caller: прекращается доставка результата, но работа не откатывается и не переисполняется; действует bounded retention/query policy.
- При отключении module generation: old work не переносится на новую generation; старое поколение drain/retire по lifecycle policy.
- При shutdown: stop admission, bounded drain/cancel, затем forced process-tree cleanup; side effects remote module остаются потенциально неизвестными.
- Rollback release переключает host/profile на предыдущую проверенную версию, но не переписывает уже зафиксированные terminal outcomes и не повторяет dispatched work.

## 6. Definition of Done перехода

Переход считается завершённым только если одновременно выполнены все условия:

1. Capability matrix и migration table закрыты на точном release SHA.
2. Base profile §14 пройден или каждый непрошедший пункт явно исключён из заявленного профиля с versioned decision; mandatory semantics не скрыты статусом «частично готово».
3. Все обязательные публичные seams доступны из поддерживаемого host API; локальный Rust-only primitive не объявлен пользовательской возможностью.
4. Windows/Linux functional, packaging, security, lifecycle и performance gates имеют сохранённые отчёты.
5. Два независимых non-Rust peers проходят общие fixtures без Rust SDK.
6. Dual-run/rollback rehearsal доказал отсутствие blind replay и side-effect duplication.
7. Legacy boundary документирована: что мигрировано в generic Router, что осталось host logic, что не входит в target и почему.
8. Есть release SHA, artifact checksums, operator runbook, rollback version и список известных ограничений.

До этого момента формулировка должна быть: **«RouterLink Next находится в переходе; базовый профиль/релиз не объявлен готовым»**.

## 7. Координационный журнал

- **2026-12-22 — исходная точка:** просмотрены migration plan и `development/IMPLEMENTATION-HANDOFF.md`; подтверждено, что заявленные gaps остаются разнесены по историческим ревизиям. Git status показал изменённые `ROUTERLINK-NEXT-СТАТУС.md`, `development/LINUX-VM-TESTING.md` и новые пользовательские файлы/каталоги; сохранены без изменений. Нет чистого актуального `main` baseline, поэтому E0 остаётся блокирующим для release claims.
- **Параллельные рабочие срезы:** execution spine; data/event plane; lifecycle/operations. Их подпланы должны назвать touched files и dependency/overlap, а также указать, что конкретно осталось недоказанным. Отдельные локальные проверки не заменяют E0–E7 и не дают права объявлять base profile готовым.
- **Результат execution spine:** `development/ROUTER-NEXT-RUNTIME-SUBPLAN.md`, commit `fd1c12a5e5e2d6f005f0509cccaf7d34d635f1ae`. По результату инспекции уже имеющийся `RouteOwner::pump` дренирует inflight dispatch после ухода source-session, а dispatcher сохраняет exact terminal/grace/no-replay; поэтому код не менялся. Целевой тест `cargo test -p router-transport route_dispatch_ --lib`: 12 passed. Это закрывает только проверенный локальный seam, не E2 целиком.
- **Результат lifecycle slice:** `development/ROUTER-NEXT-LIFECYCLE-SUBPLAN.md`, commit `a379c4a` (`Add routed router async context lifecycle`). Добавлен async context-manager lifecycle для Python `RoutedRouter` и cleanup-тест на startup failure. Тест не был собран: отсутствует `router_native._router_native` extension; E4/E5 остаются открытыми.
- **Результат data/event slice:** `development/ROUTER-NEXT-DATA-SUBPLAN.md`, commit `58c48bf` (`Bound source event dedup retention accounting`). Добавлена фиксированная структурная allowance в расчёт dedup retention и граничная проверка квоты. Пройдены семь source-event тестов, отдельный dedup boundary test и `cargo fmt --all -- --check`. Это не закрывает E3: transfer delivery, Python/public API и F/G conformance остаются открытыми.
- **Примечание по журналу:** подплан runtime был дополнен commit hash после исходного commit `fd1c12a`; это документационная правка в рабочем дереве, не включённая в тот commit. Lifecycle subplan содержит commit hash `a379c4a`, хотя его отчёт об исходной попытке amend указывал на `index.lock`; проверять актуальный статус следует по git history, не объединять автоматически чужие правки.
- **Интеграция после срезов:** сверить коммиты и подпланы, разрешить пересечения без перезаписи пользовательских правок, обновить handoff/матрицу только по фактическим артефактам. Затем назначить один точный SHA для объединённого тестирования; Linux при необходимости — только через `vmssh` по существующей инструкции. Сборки Rust-кеша на Windows очищать не требуется; если какой-либо исполнитель собирал на Rust, он должен указать и выполнить согласованную очистку кеша после сборки, не удаляя пользовательские данные.
- **Открытые gates:** E0–E7 все не закрыты; конкретно остаются базовая capability/migration matrix, Python runtime/child/branch seams, сквозная transfer/source-event доставка, lifecycle/security на едином SHA, dual-run/rollback, полный независимый conformance и обе платформы performance/release evidence. Подпланы уточняют только свои модули, не снимая эти общие условия.

## 8. Активная координация оставшихся gates

После завершения трёх узких срезов переход продолжается. Запущены три автономных документационных аудита: E0 capability/baseline, E5 migration/rollback inventory и E6 conformance/release evidence. Их результаты должны стать входом для следующего реализуемого блока, а не заменой реализации или gate execution. Agents завершившие отдельную задачу не считаются активными; при появлении отчётов координация должна продолжаться до закрытия оставшихся пунктов либо до явной фиксации внешнего блокера/передачи владельцу.

На текущем HEAD `58c48bffa593823435d49798a28d610d2a8da827` новые runtime, lifecycle и data подпланы описывают отдельные срезы, но не образуют release candidate: lifecycle smoke заблокирован отсутствующей native extension; Python root handles/child/branch wiring, transfer delivery, source-event configured routing, dual-run, cross-platform suite и performance evidence не доказаны на одном SHA. Не объединять статусы из разных ревизий в «pass».

### Результаты инвентаризаций

- **E0:** `development/ROUTER-NEXT-E0-SUBPLAN.md` содержит capability matrix и blockers, E0 не пройден. Документ восстановлен/уточнён в рабочем дереве после случайного включения pre-staged версии в commit E6; его текущее изменение не следует смешивать с чужими правками без проверки diff.
- **E5:** `development/ROUTER-NEXT-E5-SUBPLAN.md`, commit `125fc1b560b2f539b34a6834382ad39ae3d1eb93`. Есть inventory сценариев, классификации и rollback constraints; реализации selector и rehearsal нет, E5 открыт.
- **E6:** `development/ROUTER-NEXT-E6-SUBPLAN.md`, commit `474db53` (`Document RouterLink Next E6 evidence gaps`). Gap audit фиксирует различия SHA/platform и недостающие артефакты; E6 открыт.
- **Следующий шаг:** инвентаризации готовы как планирующие артефакты, но осталось выполнить крупные E2/E3/E4 implementation slices и затем на чистом, согласованном candidate SHA повторить обязательные E0/E6 checks. Нельзя продолжать только документированием: каждый следующий исполнитель должен брать конкретный неподтверждённый seam, реализовать/проверить его и обновить handoff с exact SHA либо зафиксировать проверяемый blocker.

### Активные implementation slices

- **Transfer delivery / E3:** автономная работа над сквозным или ближайшим public data seam; результат должен включить smallest meaningful test и commit либо конкретный blocker.
- **Python runtime handles / E2:** root invocation query/cancel/outcome seam, без параллельного изменения transfer plane.
- **Configured source routing / E3:** bounded downstream routing/consumer seam с сохранением ACK-after-acceptance и no-replay.
- Эти три задачи могут менять близкие transport crates: каждый исполнитель обязан перечислить touched paths и ограничивать commit своими файлами. При конфликте не объединять автоматически — выбрать владельца по семантической области и повторно сверить diff. После срезов координация должна переходить к child/branch integration и одному-SHA operational/release rehearsal; если нужная native/Linux среда недоступна, зафиксировать точный внешний блокер, не останавливаться на аудите.

### Промежуточный результат следующей волны

- **Source routing:** `development/ROUTER-NEXT-SOURCE-ROUTING-SUBPLAN.md` установил конкретный auth blocker: существующий `RouteDispatcher` требует живой parent `RouteScope`; causal metadata source event не может легально создать его. Не введён небезопасный fallback. Два узких owner теста и fmt прошли, но downstream dispatch не реализован. Документальный commit ещё запрашивается отдельно.
- **Python CallHandle:** добавлена async iteration поверх существующего `next_update()` с остановкой на `closed`, плюс fake-native тест. Тест заблокирован отсутствующей compiled extension при pytest collection; изменения Python/test/subplan пока незакоммичены. Это не даёт evidence E2 runtime semantics.
- **Transfer:** найдено незакоммиченное изменение `crates/router-transport/src/transfer_grants/result_rpc.rs`; его автору поручено проверить ownership, выполнить один профильный тест и зафиксировать только свой файл и подплан. До commit/результата не считать transfer slice завершённым.
- **Продолжение:** после закрытия безопасных commits следующий крупный blocker — создать доверенный source-event route authorization/dispatch контракт (координация config + route owner), затем E2 child/branch Connect wiring. Не маскировать отсутствие native wheel как passed tests; обеспечить воспроизводимую сборку установленного пакета до claims о Python API.

### Подтверждённый результат implementation wave

- **Source routing blocker record:** `development/ROUTER-NEXT-SOURCE-ROUTING-SUBPLAN.md`, commit `2d1fd18`. Подтверждены две узкие owner проверки и fmt; полноценный dispatch намеренно не добавлен без trusted parent scope/source-specific API.
- **Transfer narrow slice:** `development/ROUTER-NEXT-TRANSFER-SUBPLAN.md`, commit `1a817c0`. Добавлен focused тест `complete_checked_receipt_retains_exact_scope_through_success` (scoped completed-transfer read, offset/range behavior); targeted test прошёл (1 passed), fmt прошёл. Это regression/evidence improvement, а не Python delivery или полный E3.
- **Остаётся незавершённым:** Python `CallHandle` async iteration в `python/router_native/__init__.py` и fake-native test/subplan остаются рабочими изменениями без commit; установленный native extension отсутствует, поэтому pytest их не выполнил. Child-runtime slice работает отдельно. До проверки overlap не объединять Python изменения с другими файлами.

- **CallHandle commit:** `development/ROUTER-NEXT-HANDLES-SUBPLAN.md`, commit `3cf10e1` (`Add async iteration to Python call handles`). Async iteration завершает поток на `closed`; `compileall` прошёл. Pytest/native runtime не проверены из-за отсутствующей extension.
- **Child runtime prerequisite:** `development/ROUTER-NEXT-CHILD-SUBPLAN.md`, commit `7f55bbeb605e20e600d65914aa5498cba93f91ac`. `router-runtime` уже имеет child/cascade primitives, но Connect frame API не задаёт child-create/lifecycle correlation contract. Не придумывали wire semantics; `cargo test -p router-runtime --locked` прошёл (17 integration tests). E2 остаётся открытым до versioned contract и adapter.
- **Root result lifecycle:** `development/ROUTER-NEXT-RESULT-SUBPLAN.md`, commit `1ec164d` (`test router root handle clone lifecycle`). Добавлен focused RouteOwner regression: clone root handle остаётся query/cancel capability после drop исходной обёртки; тест прошёл (1 passed). Это укрепляет Rust owner seam, но не добавляет Python root handles и не закрывает E2.
- **Branch runtime prerequisite:** `development/ROUTER-NEXT-BRANCH-SUBPLAN.md`, commit `3c3c599`. RuntimeRegistry branch lifecycle уже исполняем, но Connect не имеет branch-dispatch/correlated lifecycle contract. Существующие `router-runtime` тесты прошли (7 branch + 10 lifecycle); нового transport поведения не добавлено, E2 остаётся открытым.
- **C-06 shared fixture:** `development/ROUTER-NEXT-FIXTURE-SUBPLAN.md`, commit `e97f2d0` (`Add C-06 no-replay semantic fixture`). Добавлен language-neutral outcome fixture для disconnect-after-dispatch/no replay; JSON/assertion validation прошла. Общего harness consumer пока нет, поэтому это fixture readiness, не conformance pass; E1/E6 остаются открытыми.
- **Shutdown drain ordering:** `development/ROUTER-NEXT-SHUTDOWN-SUBPLAN.md`, commit `464b7fa` (`Test route update shutdown drain ordering`). Добавлен deterministic test: queued route update precedes stable end reason и повторные reads сохраняют тот же reason; focused тест прошёл. Это ограниченный Rust queue/lifecycle regression, не полные E4 H/I gates.
- **Текущая очередь:** fixture C-06 требует peer harness; wheel reproduction и branch/Connect контракт анализируются отдельно. Последний migration-plan файл остаётся локальным пользовательским изменением — интеграционные изменения в нём не коммитить без явного контроля diff.
- **Outcome fixture validator:** `development/ROUTER-NEXT-FIXTURE-HARNESS-SUBPLAN.md`, commit `2c2b663` (`Add executable outcome fixture validator`). `python development/fixtures/check_outcome_semantics.py` проверил все шесть semantic cases и C-06 observations. Это исполняемая валидация fixture JSON/ожиданий, не transport conformance; E1/E6 остаются открытыми.
- **Native wheel reproducibility:** `development/ROUTER-NEXT-WHEEL-SUBPLAN.md`, commits `fdc9346` (`Document reproducible Python native wheel workflow`) и `ce14a78` (`Record successful Windows native wheel import`). Windows `maturin build --release --locked --offline` успешно произвёл CPython 3.14 wheel; установлен в чистый venv и native `.pyd` import подтверждён. Это снимает сборочную/импортную причину pytest collection blocker на Windows, но lifecycle tests и широкие E4 gates ещё нужно запустить на установленном wheel; Linux не подтверждён.
- **Первый wheel-focused rerun:** `development/ROUTER-NEXT-WHEEL-SMOKE-FOLLOWUP.md` сообщает 1 passed / 1 failed: `CallHandle` async iteration прошла; RoutedRouter cleanup test остановился при конструировании из-за того, что fixture задаёт одинаковое TLS endpoint name (`127.0.0.1`) для source/target. Сам cleanup путь не достигнут. Нужна корректировка fixture на два допустимых distinct TLS names и повтор только этого теста; failure не классифицировать как дефект cleanup.
- **Исправление wheel fixture:** commit `d426798` использует `source.example` и `target.example` при сохранении недоступных портов; focused installed-wheel test `test_routed_router_context_manager_closes_on_startup_failure` прошёл (1 passed). Теперь оба узких Python tests (CallHandle iteration и startup-failure cleanup) подтверждены по отдельности на Windows wheel; широкие E4 gates и Linux всё ещё открыты.
- **Wheel evidence detail:** `development/ROUTER-NEXT-WHEEL-SUBPLAN.md` уточнён: Windows wheel изолированно импортируется, focused pytest дал ровно `1 passed, 1 failed`, повтор дал тот же результат. README change committed separately; scope остаётся только wheel reproducibility, а не полный E4.
- **Полный focused Windows checkpoint:** `development/ROUTER-NEXT-WINDOWS-CHECKPOINT.md`, commit `036dbf9` (`Record Windows wheel smoke evidence`). Новый offline release wheel собран, поставлен в clean venv, import проверен; targeted Python tests: 22 passed, 1 Linux-only skip. Есть SHA-256 wheel и точные команды. Это не широкая suite, не TLS/network examples и не Linux evidence; относится к SHA окружения из checkpoint.
- **Linux checkpoint:** `development/ROUTER-NEXT-LINUX-CHECKPOINT.md`, commit `7be81e5` (`Document Linux wheel checkpoint blocker`), привязан к source SHA `036dbf9e5ed3483a6e2462e521361b15cfea6d60`. VM доступна, но в ней нет maturin и pip; wheel build/import/tests не запускались. Это явный blocker, не Linux failure/pass. Следующий шаг — подготовить доступный Python build tooling/venv по VM инструкции и повторить минимальный gate на явно выбранном SHA.
- **Linux transient tooling follow-up:** `development/ROUTER-NEXT-LINUX-CHECKPOINT-FOLLOWUP.md`, commit `b171a0b`. Nix transient shell получил maturin/pytest, но Python/pip pairing, удалённый exact-SHA checkout и надёжный `vmssh` compound-command invocation не подтверждены. Поэтому Linux wheel/import/pytest остаются unverified; следующий шаг — staged reviewed script в verified checkout и aligned interpreter/toolchain.
- **Linux exact-revision checkpoint:** тот же `development/ROUTER-NEXT-LINUX-CHECKPOINT-FOLLOWUP.md`, commit `f226962`, после блокера выполнен на SHA `036dbf9e5ed3483a6e2462e521361b15cfea6d60`: transient Nix packages, offline locked wheel build, install/import passed, два focused tests passed. Wheel SHA-256 `db678b0794c2731a1658ce8c6e694512fb239d36f4affd735d75a3f357afc230`. Это снимает Linux environment blocker для данного historical SHA, но не даёт same-SHA cross-platform evidence для текущего candidate и не является broad Linux gate.
- **Provenance audit:** `development/ROUTER-NEXT-PROVENANCE-AUDIT.md`, commit `3a129ea`, точно фиксирует HEAD `4eac4de1c3aeeae534f9dbca75452510ab8d7bd4` на момент аудита и перечисляет исторические/cross-SHA доказательства. Он подтверждает отсутствие замороженного clean candidate и даёт same-SHA rerun checklist; audit-only, без test/build.
- **Source-event contract proposal:** `development/ROUTER-NEXT-SOURCE-CONTRACT-PROPOSAL.md`, commit `02e5a2a` (`docs: propose source-event routing contract`). Задокументированы решения для authorization/config mapping/scope/correlation/ACK vs processing/gap/deadline/versioning и владельцы; это proposal, не approved contract и не implementation. Source dispatch blocker остаётся.
- **Source-contract implementation scan:** `development/ROUTER-NEXT-SOURCE-CONTRACT-SUBPLAN.md`, commit `dd5daf1` (`docs: record source contract implementation gaps`). Проверено, что в текущем коде нет уже утверждённого безопасного dispatch seam: admission/owner-reader bounded и протестированы, но target authorization отсутствует, а `RouteDispatcher` требует live parent `RouteScope`, которого causal metadata не создаёт. Код намеренно не менялся; требуется нормативное решение.
- **C-06 peer CLI compatibility:** commit `a20ac6f` (`Fix C-06 loopback parser compatibility`) восстановил двухзначный возврат общего parser для Python runner; Node C-06 flag читается отдельно. Python/Node syntax и diff checks прошли. Самый Node peer scenario не запущен из-за отсутствующего `router_native` в найденных средах; no-replay при reconnect остаётся недоказанным.
- **C-06 installed-wheel smoke:** `development/ROUTER-NEXT-C06-PEER-SUBPLAN.md`, commit `7aa8214` (`Record C-06 installed-wheel smoke result`). Node fixture scenario прошёл с установленным wheel: один observed invocation/side effect, disconnect до terminal, exit 0. Caveat сохраняется: сценарий не выполняет Router reconnect и не доказывает production no-replay. Это closest peer evidence, не C-06 conformance.
- **Release bundle:** `development/ROUTER-NEXT-RELEASE-BUNDLE.md`, commit `fcc39b0`. Создан same-SHA evidence template/matrix с различением source/run/evidence/artifact SHA и оставленными open gates. Он отмечает normative blockers (branch-group Connect lifecycle/correlation и source-event mapping/auth) и executable work (Linux tooling, clean frozen candidate, platform reruns, C-06 real seam); сам bundle не является release evidence.
- **Routed Windows wheel smoke:** `development/ROUTER-NEXT-ROUTED-WINDOWS-SUBPLAN.md`, commit `1cacc10`. Installed-wheel routed startup-failure lifecycle smoke прошёл (1 passed, 0.28s); test-checkout SHA и wheel-build source SHA зафиксированы отдельно. Это один focused smoke, не полная routed/TLS/E4 матрица.
- **C-06 peer run:** commit `a20ac6f` устранил совместимость parser между Node- и Python-runner путями; `7aa8214` подтвердил только closest-evidence peer-сценарий с установленным wheel, не Router reconnect/no-replay. Оба результата исторические и не доказывают C-06 на текущем candidate.
- **Текущий same-SHA порядок:** отдельный clean worktree на выбранном exact SHA; сначала identity/status и clean build inputs, затем свежие Windows/Linux wheel/hash/import/mandatory tests и peer matrix. Решения по source-event auth/mapping и branch-group lifecycle нужны до соответствующих implementation tests; E0–E7 остаются открытыми до полного matrix/sign-off.
- **Обновлённый release bundle:** commit `b22d9df48269d18ce57d90e367259263964a0e7a` обновил `development/ROUTER-NEXT-RELEASE-BUNDLE.md`: записан Linux historical focused PASS для SHA `036dbf9…` с wheel hash и двумя тестами; текущие candidate gates оставлены открытыми, dirty worktree отмечен. Bundle — инвентарь/шаблон, не sign-off.
- **Clean candidate checkpoint (pending tests):** сохранён отдельный clean worktree `C:\Users\user\OpenWork Chat-clean-candidate` на exact SHA `1cacc10e1433739e3de3461223c3e6c4492ea4a3`; wheel build/install/native import прошли, wheel SHA-256 `57F93828757AAEAB106A62A583AAC3BF2EB3A49A28F205C5B9BFC4AB6BD49137`. Targeted pytest не стартовал, потому что в `--without-pip` scratch venv отсутствует pytest. Пока тесты не будут запущены, это build/import-only evidence, не Windows test gate. Исходный dirty worktree оставлен нетронутым.
- **Clean candidate checkpoint record:** `development/ROUTER-NEXT-CLEAN-CANDIDATE-CHECKPOINT.md`, commit `9d80eb2f89bd0a4b73985b68b0d6ce0015024845`. Подтверждены clean status, SHA `1cacc10e1433739e3de3461223c3e6c4492ea4a3`, wheel hash и build/install/import; pytest blocker записан явно. Это не меняет открытый статус Windows test gate.
- **Clean candidate focused Python tests completed:** тот же checkpoint обновлён commit `75deda1` (`docs: record clean candidate pytest checkpoint`). На clean source SHA `1cacc10e1433739e3de3461223c3e6c4492ea4a3` свежий Windows wheel установлен изолированно; `test_native_smoke.py` и `test_startup_config.py`: **22 passed, 1 skipped** (Linux-only). Артефакт этого запуска SHA-256 `C2BA20B9A806B8FC27B339142DA78D110A8152AEBB290AAB448968D545AA33E7`. Это focused Windows evidence для `1cacc10`, не полный E4/E6 и не evidence для текущего HEAD.
- **Сопоставление платформ:** теперь есть узкие focused wheel evidence для Windows (`1cacc10`, 22 passed/1 skipped) и Linux (`036dbf9`, 2 passed), но они получены на разных исторических SHA и не образуют cross-platform same-SHA pass. Требуется выбрать/freeze один candidate и повторить обе platform suites на нём.
- **C-06 exact-wheel retry:** `development/ROUTER-NEXT-C06-CANDIDATE-CHECKPOINT.md`, commit `b9658ab`. Требуемый wheel SHA `C2BA20B9…` не найден в доступных копиях; найденный `57F93828…` — иной артефакт. Сценарий не запускался на неподходящем wheel; C-06 same-artifact run остаётся открытым.
- **Linux 1cacc10 rerun in progress:** подтверждён `vmssh` доступ, source archive SHA `1cacc10e1433739e3de3461223c3e6c4492ea4a3` передан в `/tmp/router-clean-1cacc10`; временный Nix maturin доступен. Build/tests ещё не выполнены, поэтому не считать Linux evidence.
- **Linux same-SHA focused checkpoint completed:** `development/ROUTER-NEXT-LINUX-SAME-SHA-CHECKPOINT.md`. На source SHA `1cacc10e1433739e3de3461223c3e6c4492ea4a3` подтверждены locked/offline Linux wheel build/install/import и те же два targeted test files, **22 passed, 1 skipped**, что и на Windows. Linux wheel SHA-256 `f97b95c49d424e991d74447504e394673d2846200f6ad1e3961ddbbe4e7609c4`; source archive SHA-256 `654202c7525bc0d16e28aa9fce998c5ad8649a96443721df64e4edc2652cb9b9`. Это первый focused cross-platform same-SHA evidence pair, не полный E0/E4/E6 и не release sign-off.
- **Стадия на 2026-12-22 после агентской интеграции:** current branch `integration/python-native-main` получил cherry-pick только owned commits без конфликтов по production semantics: formatting checkpoint `a2a3d45`, C-06 barrier `4bd97af`, rollback harness `b0e9ea2`, source-owner boundary `296e3e6`, residual Rust gate report `e3df900`, fixture consumer `1f2fea4`, credential decision proposal `31291df`, branch contract draft `49c2685`, performance harness `95c083e`, router-core fixture correction `d04876c`, security matrix `f77e842`, TLS subplan `5b4bccf`, evidence matrix `905c524`, and latest DLL diagnostic `c1dc081`. Эти commits перенесли соответствующие agent-owned files в основной checkout; gates не закрыты.
- **Consistency result:** `router-core` package после stale fixture fix имеет 86 passed/0 failed; Windows broad installed-wheel evidence — 25 passed/6 skipped на SHA `1cacc10`/wheel `57F938…`; C-06 Rust seam — 1 passed; connector/transport security slices — 10/120 passed; clippy workspace passed. Полный workspace/release matrix не проходит: `router-python` ранее дал `STATUS_DLL_NOT_FOUND`, isolated wheel import успешен и указывает на setup/source-shadowing; full Linux lifecycle/UDS, approved source-event and child/branch contracts, exact-wheel C-06 peer provenance, rollback parity and performance criteria remain open.
- **Side-worktree closure/provenance:** чистые agent worktrees, чьи owned commits перенесены выше, считаются закрываемыми после проверки status; `C:\Users\user\OpenWork Chat-clean-candidate` и `C:\Users\user\AppData\Local\Temp\router-dll-diag-1cacc10` оставляются, потому что содержат dirty/untracked evidence (`wheels/`) и нужны для provenance/diagnostic follow-up. Исторические `E:/yami-side-work/*`, integration branches и worktrees, не созданные для этой волны RouterLink Next, не удаляются автоматически и не считаются неперенесёнными текущими агентскими задачами.
- **Текущий release posture:** E0–E7 остаются OPEN/BLOCKED; текущий dirty worktree сохранён. План отражает рабочую стадию и интеграцию evidence, но не является release sign-off.
