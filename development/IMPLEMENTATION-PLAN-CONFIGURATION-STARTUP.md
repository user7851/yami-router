# План модуля: production configuration API и startup admission

**Статус:** bounded config/startup admission slice завершён и локально проверен. Не входившие в этот slice runtime/transport/provider integrations и production grammar/API sign-off вынесены в отдельные follow-ups; этот план не утверждает их и не объявляет production readiness.

## Цель и границы

Подготовить `router-config` к использованию startup orchestration без скрытых решений о production grammar: получить полностью проверенный immutable config snapshot, связать его с descriptor/schema admission и поколением runtime, проверить references до side effects насколько возможно, а затем предоставить orchestration явные границы для запуска/подключения modules и допуска work только после Ready.

В этом модуле допустимы только реализации семантики, уже предписанной `development/router-platform-specification.md` §§8.1–8.3, 9 и 11. Выбор JSON/TOML/YAML, endpoint grammar, process/environment/TLS policy, provider/secret backend и прочие отсутствующие в нормативном контракте решения нельзя зафиксировать реализацией или тестовыми fixture незаметно.

Вне scope этого плана: полноценный Connect stream transport; общий process supervisor и production Linux UDS/TLS vertical slice; live reload control plane (startup-only допустим); разрешение credentials из конкретного secret store; runtime/task/routing execution; утверждение нового формата без решения владельца контракта.

## Источники истины

1. `development/router-platform-specification.md` §§8.1–8.3, 9, 11 — нормативные правила.
2. `crates/router-config/src/lib.rs` и `tests/startup.rs` — существующий ограниченный typed seam и его доказанное поведение.
3. `development/STARTUP-CONFIG-SCHEMA-QUESTIONS.md` — открытые решения о production grammar/API.
4. `development/IMPLEMENTATION-PLAN-STARTUP-CONFIG.md` и `development/IMPLEMENTATION-PLAN-STARTUP-CONFIG-AUDIT.md` — состояние и проверенные ограничения.
5. `development/IMPLEMENTATION-PLAN.md` — общая очередь.

## Нормативные инварианты

- Effective config строится в порядке: built-in defaults → файлы в явно заданном порядке → явные CLI overrides → только явно mapped environment values; полного env override нет.
- Module/route IDs уникальны; duplicate требует явного `replace`, определение заменяется целиком, deep merge запрещён. Relative path разрешается от owning file либо explicit base.
- Local command передаётся как program + structured argv, не как shell string по умолчанию. Remote endpoint задаётся явно.
- Config/descriptor/logging не содержат credential values; config содержит только credential references. Секреты разрешаются только из operator-controlled source, не раскрываются в errors/logs.
- Parse/merge/schema/route/model/credential-reference validation делается до side effects насколько возможно. Module готов только после handshake/descriptor validation; runtime work принимается только после Ready.
- Config snapshot immutable и pinned к execution; generation IDs сохраняются. Startup-only reload разрешён для первой production итерации. Не реализовывать dynamic publish/drain/rollback lifecycle в этом модуле.
- Всякий ресурс имеет конечный configured maximum; defaults и их допустимое изменение сверяются с §11.
- Remote TLS требует hostname/certificate verification; insecure production profile запрещён. Этот план задаёт только integration seam и проверки, не реализует transport security.

## Этапы

### A. Сверка требований и решения о незакрытых вопросах

- [x] Составлена таблица требований, текущих seams и gaps в `development/CONFIGURATION-STARTUP-REQUIREMENTS-MATRIX.md`: precedence/replace/path/limits/routes/model/credentials/generation.
- [x] Вопросы разделены: нормативная семантика (реализуема без grammar change), API seams (provenance/read-only access), production design questions (canonical format, endpoint/process/TLS/secret policy и field shape) — блокируют только production schema sign-off.
- [x] File format, field naming/schema, endpoint grammar, env inheritance, TLS trust options, process launch policy, secret provider и модель capabilities не выбирались; никаких нормативных изменений нет.
- [x] Для данного блока решения production grammar не требуются; decision proposal не нужен до начала именно этой bounded API integration работы.

### B. Укрепить validated snapshot API без изменения grammar

- [x] `ValidatedSnapshot` и `EffectiveConfig` предоставляют immutable read-only доступ к module/route/model/limits и их имеющейся provenance; добавлены snapshot accessors `module`, `route`, `model`, `model_source`, `limits`, `limits_source`. Model/limits source экспортирован без значения секрета.
- [x] Field-level provenance каждой mapped environment mapping не хранится отдельно; после merge snapshot сохраняет final model source, в том числе Environment. Этого достаточно для attribution эффективного model value на текущем seam; подробная provenance per field остаётся открытой только если потребуется approved diagnostics/audit контракт.
- [x] Проверен профильный config plan и audit: defaults/CLI/environment path inputs и coarse parse error paths — известные API ограничения, не установленные спецификацией нарушения; их расширение требует конкретного потребительского требования.
- [x] Новые APIs только читают уже разрешённый snapshot; filesystem/process environment, secret resolution и side effects не добавлялись.
- [x] Startup integration regression подтверждает read-only snapshot accessors, effective model provenance от mapped env и limits provenance от задавшего их файла; machine-readable JSON fixture по-прежнему test encoding, не нормативный формат.

### C. Связать snapshot с generation и descriptor/schema admission

- [x] Добавлен typed seam из `ValidatedSnapshot`: `descriptor_policy(module_id)` выводит configured identity, allowlist и обязательные target capabilities маршрутов; `connect_admission(module_id, protocol_range)` создаёт `ConnectAdmission` с политикой и schema limits. Snapshot остаётся immutable; неизвестный module возвращает `None`.
- [x] До bundle publication `validate_admitted_generation(module_id, admitted)` сверяет identity, allowlist, target route capabilities и input/output schema наличие для настроенных source/target operations в Ready generation. Core per-connection `ConnectAdmission` остаётся snapshot-agnostic; orchestration выполняет config-level проверки после adapter admission и до выдачи ServingStartup.
- [x] Добавлен startup admission bundle `ServingStartup`: caller supplies отдельный opaque `ConfigGenerationId`, bundle хранит неизменяемый snapshot и ровно по одному ready `AdmittedGeneration` на каждый configured module. ID валидируется как opaque ID; его генерация остаётся ответственностью вызывающего слоя.
- [x] Добавлен `PinnedExecution`, создаваемый из опубликованного `ServingStartup`: он владеет invocation ID, отдельным config-generation ID, `Arc` на immutable snapshot и клонированным набором `PinnedModuleGeneration`; каждый module pin несёт тот же config ID, module ID и `Arc` на Ready `AdmittedGeneration`. Это value/lifetime seam, не execution scheduler и не runtime wiring.
- [x] Добавлен `ServingStartup::admit_invocation` / `PinnedExecution::pin_route`: до выдачи route execution проверяются configured route, целевой module generation, route capability и наличие input/output schema для target operation; возвращаемый `PinnedRouteExecution` удерживает config/snapshot/module/schema generation на весь lifetime invocation. Fake test подтверждает согласованные IDs и конкретную pinned target generation. Это admission API, не transport dispatch/runtime scheduler.
- [x] Static config checks остаются в resolve; перед publication `validate_admitted_generation` проверяет module identity, capability allowlist, target route capability и наличие input/output schema для каждой configured source/target operation в `AdmittedGeneration::schemas`. AcceptedDescriptor отдельно действительно не экспортирует operation metadata, поэтому проверка основана на schema-admitted generation, а не на synthetic operation lookup. Operation version/media compatibility, отсутствующая в config contract, не синтезируется.
- [x] `ValidatedSnapshot::admit_startup` реализует fail-closed publication boundary: отвергает не-Ready generation, mismatch config identity/allowlist/route capability и неполное/избыточное множество модулей; успешный возврат создаёт immutable `ServingStartup` только после проверки всего набора.
- [x] Generic `start_serving` подключён к fail-closed bundle boundary: orchestration не выдаёт serving bundle до полной проверки fleet.
- [x] В пределах доступного config seam доказано, что `start_serving` не возвращает bundle, а `admit_invocation` невозможен без существующего ServingStartup; adapter fake подтверждает preflight/module/publication порядок и failure без bundle.
- [ ] Интегрировать serving token в реальный router dispatch gate, которого в текущем workspace нет.
- [x] Добавлены deterministic regressions: descriptor policy проецируется из snapshot, запрещённая capability отсекается core policy; missing required capability, unknown module и отсутствующая route capability отклоняются; startup bundle хранит separate config ID и snapshot, неполный module set отклоняется.
- [x] Coverage на bundle: exact empty module set успешно создаёт bundle с отдельным config ID; fake adapter создаёт позитивный Ready fleet, pin generation проверяется invocation test; identity/schema mismatch отклоняются при publication, неполный module set — отдельным regression; core покрывает matching Ready generation.

### D. Startup orchestration seam и порядок side effects

- [x] Добавлен generic `start_serving` orchestration seam поверх pure snapshot: preflight выполняется прежде module adapter calls; для каждого configured module передаются descriptor policy и schema limits; adapter должен вернуть Ready `AdmittedGeneration`; только после сбора полного fleet вызывается fail-closed `admit_startup` и возвращается ServingStartup.
- [x] Side effects отделены через injectable `StartupAdapter` (`preflight`, `start_and_admit`, `cleanup`); crate не запускает процессы/сеть и не читает host environment. Fake tests проверяют порядок вызовов.
- [x] Typed `StartupError` классифицирует preflight/module-admission/publication failure; после частичного старта adapter сначала очищает potentially partial текущий module, затем успешно admitted modules в reverse order; cleanup ошибки возвращаются безопасной общей категорией. Никакого serving bundle не возвращается до полного admission. Fake regression подтверждает порядок и redaction preflight details.
- [x] Startup seam делает cleanup best-effort для текущего частично начатого module первым, затем ранее admitted modules в reverse order; publication failure очищает полный fleet в reverse order. Ошибки cleanup безопасно классифицируются, но не гарантируют фактическое завершение внешних ресурсов.
- [ ] **Отдельный runtime integration follow-up:** runtime work gate и фактическую cleanup гарантию конкретных children/connections обеспечить router-owned runtime/adapter; config crate не владеет этими ресурсами.
- [x] Сохранить distinction выполнения: этот config admission слой выдаёт route pin до dispatch и сам не отправляет work; downstream обязан маркировать pre-dispatch failure как `not_started`, а после possible dispatch не обещать отмену side effects, replay или exactly-once.
- [ ] **Отдельный runtime/transport follow-up:** встроить route pin boundary в полноценный invocation lifecycle и transport dispatch; этот config slice не добавляет replay/cancel policy.
- [x] Typed config хранит только credential reference; startup `preflight` — boundary для проверки доступности внешнего resolver, startup errors наружу не включают adapter details/secrets.
- [ ] **Вне этого slice / integration decision:** реальный resolver, provider policy и rotation/revocation lifecycle требуют выбора provider и отдельного решения.
- [ ] **Вне этого slice:** production process manager, TLS connector, shutdown tree semantics и reconnect policy — отдельная transport/process vertical slice; config plan их не реализует и не утверждает.

### E. Validation, docs и handoff

- [x] Fake regressions покрывают preflight failure без module calls, успешную preflight→module admission→ServingStartup цепочку с Ready generation pins, и partial-start failure с cleanup начатого и неуспешного текущего module.
- [x] Fake regressions проверяют publication rejection при module identity mismatch и неуспешный cleanup, а также route operation/schema mismatch до выдачи ServingStartup; конкретные ошибки cleanup безопасно обобщены.
- [ ] **Оставлено вне этого плана:** связать admission token с реальным dispatch gate после создания router-owned serving runtime; не симулировать runtime gate внутри config crate.
- [x] Обновить профильный config plan, этот план, MAIN plan и handoff по реально поставленной границе; оставшиеся decision gates оставить открытыми.
- [x] На текущем diff пройдены `cargo fmt --all -- --check`, `cargo test -p router-config --offline` (25), `cargo test -p router-core --offline` (61), `cargo test --workspace --offline` (все прошли, один ignored corpus test), Clippy workspace `-D warnings` и `git diff --check` после уточнения rollback order.
- [x] Не заявлять transport, production security, Linux/VM readiness или полную config format conformance: этот slice ограничен локальными tests/fakes и чистыми admission APIs; Linux/VM и end-to-end gates не запускались.
- [ ] **Вне этого slice:** получить transport/security, Linux/VM и production grammar conformance evidence в соответствующих интеграционных checkpoints.

## Текущее состояние и audit

- `router-config` реализует чистый ordered merge/validation и immutable `ValidatedSnapshot`; его JSON parser/fixtures не утверждены как production config format.
- В этом рабочем блоке добавлены read-only snapshot getters для module/route/model/limits и provenance model/limits. `router-config` не получил IO, environment lookup, secret resolution или side effects.
- Requirements → API → evidence → gap matrix: `development/CONFIGURATION-STARTUP-REQUIREMENTS-MATRIX.md`.
- Per-module descriptor policy/`ConnectAdmission`, `ServingStartup`, `PinnedExecution`, route-specific `PinnedRouteExecution` и generic adapter-based `start_serving` orchestration реализованы. Fake tests покрывают preflight gating, успешный Ready fleet, route pins, publication reject, best-effort cleanup и безопасные errors. Локальные fmt/config/core/workspace/Clippy/diff gates прошли (один существующий schema corpus test ignored). Реальный serving gate, transport/process и credential-provider lifecycle, production grammar/API решения и Linux/VM conformance явно остаются вне bounded slice; этот план закрывает только config/startup admission seam.
- Path/default/env coverage и parse-path precision отмечены audit-ом как API limitations; требований спецификации, доказывающих defect, не выявлено. Per-field provenance/override history требует требования потребителя.
- Исторические промежуточные gate results выше не являются текущим checkpoint; итоговый gate на текущем diff зафиксирован в разделе E и включает повторные fmt, профильные/workspace tests, Clippy и diff check.
- `router-config` теперь зависит от `router-core` и `router-json-schema` для typed admission/limits bridge; dependency graph ацикличен (core не зависит от config).

## Блокирующие решения для production grammar/API

Перед окончательным утверждением production schema/API закрыть вопросы из `STARTUP-CONFIG-SCHEMA-QUESTIONS.md`, как минимум:

1. **Production grammar/API sign-off:** canonical format, field names/shape, unknown-field policy, полный module/route/model definition и descriptor-dependent fields.
2. **Endpoint/trust/launch policy sign-off:** endpoint grammar, transport-specific trust, process environment/working-directory/launch fields.
3. **Credential integration decision:** reference syntax/provider boundary, resolver behavior и rotation/revocation lifecycle.
4. **Diagnostics contract (если требуется):** field-level provenance и error-path precision; не требуется для текущего admission seam без approved consumer need.

Эти вопросы не блокируют подготовку pure integration seams и тестирование уже утверждённой семантики, но блокируют заявление о готовом production config format.

## Acceptance criteria

- Нормативная precedence/path/replace/limits/secret invariants сохраняются; ни одно незакрытое design question не зафиксировано молча.
- Candidate snapshot immutable и целиком validated до startup side effects; startup bundle выдаётся fail-closed только для полного Ready fleet, а route invocation admission возвращает pinned target generation. Интеграция work gate с внешним runtime остаётся вне этого slice.
- Config generation identity и execution pinning имеют явный typed boundary; dynamic reload не заявлен.
- Descriptor-dependent route/capability/schema-presence checks выполняются до startup bundle publication, а config validation errors указывают source/path без секретных значений; runtime dispatch и operation version/media compatibility остаются вне этого slice.
- Чистые config APIs не имеют filesystem, environment, process, network или secret-store side effects.
- Все gates проходят; оставшиеся production-format, transport и Linux/VM gaps перечислены явно.
