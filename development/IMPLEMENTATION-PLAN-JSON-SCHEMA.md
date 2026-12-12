# План интеграции и сопровождения `router-json-schema-1`

**Статус:** Side A перенесён в основной workspace и закоммичен в `4f3dfc7`. Этот документ — актуальный implementation/handoff ledger, а не утверждение о полной production conformance. Следовать спецификации и `development/payload-schema-profile.md`, не старым отметкам Side A.

## Источники истины

1. `development/router-platform-specification.md` §3.1 и §11.
2. `development/payload-schema-profile.md` — нормативный subset и numeric/equality semantics.
3. `development/IMPLEMENTATION-PLAN.md` — интеграционная очередь и общие правила.

## Реализация в main

- Production workspace path: `crates/router-json-schema/`; crate включён в root Cargo workspace.
- `src/lib.rs`: строгий JSON parser, `Limits`, `ErrorClass`/`ValidationError`, schema compiler, local JSON Pointer refs, immutable `CompiledSchema`, JCS/SHA-256 identity и payload validation.
- `src/tests.rs`, `fixtures/*.json`: golden vectors, numeric/JCS/shared vectors, parser/schema/payload/resource boundary tests, properties и deterministic mutation robustness test.
- `fuzz/`: cargo-fuzz target `compile_validate`, пять corpus seeds и собственный fuzz lockfile.
- Нормативный профиль использует IEEE-754 binary64 для numeric type/bounds/equality/enum/const/uniqueItems; `1`, `1.0`, `1e0` эквивалентны, signed zero равен нулю.
- `router-core::GenerationSchemas` интегрирует compiler в generation-scoped immutable schema snapshot: admission проверяет profile, compile и declared canonical digest; дубликаты operation/role отклоняются. `ValidatedHandshake::admit_schemas` связывает compilation с generation, а `accept_ready_with_schemas` запрещает Ready с отсутствующим/чужим snapshot.
- `GenerationSchemas::validate_payload` проверяет schema ID/profile/digest и возвращает `ValidatedJsonPayload` с исходными bytes, parsed value, identity и generation. Input errors map к `invalid_input`, output/event errors — к `protocol_error`, лимит — к `resource_exhausted`. `InvocationLifecycle::dispatch_validated` выполняет validation до перехода в dispatched.
- Реализованная граница остаётся pure semantic API без transport I/O: `ConnectAdmission` проверяет Ack/Ready и runtime envelope headers; `ConnectRuntime` добавляет limited server body/correlation dispatch для `Accepted`, `Started`, ordered `OperationEvent` и `Terminal`, с lifecycle transition и generation-pinned validation output/event JSON перед выдачей updates. Неподдержанные server body families возвращают explicit error; invalid runtime body/state закрывает admission gate. `validate_then_accept` остаётся отдельной schema API. Regression tests покрывают handshake-to-ready, correlation, ordered sequence, unknown invocation, invalid event payload, terminal first/late и descriptor output-mode constraints. Сетевой handler, client egress processing, bounded queues, sinks и сквозные эффекты не реализованы.

## Что уже проверено

- В основном workspace перед коммитом `4f3dfc7`: `cargo fmt --all -- --check`; `cargo test --workspace --locked` (73 passed, 1 ignored); Clippy `--workspace --all-targets --locked -- -D warnings`; `git diff --check` — успешно.
- В Side A ранее прошёл optional official RFC 8785 ES6 numeric serialization corpus (100,000,000 чисел), ограниченные независимые JCS/schema cross-checks, property tests, 65,536 seeded mutation cases и ограниченный 100-second cargo-fuzz run без найденных crash/timeout.
- Эти проверки не доказывают полную Draft 2020-12/profile conformance, cross-language work-accounting equivalence или production readiness. VM/Linux gate интегрированного коммита ещё нужен ближе к общему checkpoint.

## Приоритетные следующие шаги

1. Закрыто на pure semantic API уровне: `ConnectAdmission` проверяет protobuf Ack/Ready ServerFrame envelope, применяет protocol/descriptor/schema admission и generation pinning; после Ready frame validators обеспечивают protocol/message/generation ID checks для runtime client/server envelopes. `ConnectRuntime` dispatch-ит ограниченный набор correlated server invocation bodies и event/terminal payloads; остальные body families и transport handler остаются следующими этапами.
2. Input до dispatch закрыт lifecycle seam-ом; output/event validation и consumer callback `validate_then_accept` гарантирует, что consumer не вызывается при отказе. Реального sink/runtime wiring по-прежнему нет.
3. Integration unit tests в `router-core`: handshake/schema generation match, invalid schema digest/profile/duplicates, descriptor conversion, payload identity, input reject-before-dispatch, output/event no-callback-on-rejection и budget-exhaustion mapping. Pure runtime regression tests покрывают correlated invocation lifecycle, sequence, invalid payload и terminal immutability; при реализации реальных sinks добавить reject-before-forward тест.
4. API/type ownership выбраны без стороннего runtime crate: `router-core` владеет generation binding/error mapping, `router-json-schema` — parsing/compile/validation.
5. Оставить полную conformance matrix, дополнительные независимые validators и длительный fuzzing отдельными follow-up пунктами; не блокировать ими обычную работу.

## Известные ограничения

- `serde_json` deserialization и JCS canonicalization — непрерываемые library calls. Deadline checkpoints ограничивают собственные обходы, но не гарантируют hard 100 ms worst-case; в спецификации deadline best-effort.
- Независимая validator cross-check охватывала только часть payload vectors; schemasafe отказался компилировать часть разрешённых enum + numeric-bound комбинаций по собственному ограничению. Не трактовать это как успешную полную conformance.
- Deterministic work accounting и границы schema-node/ref graph покрыты существенными targeted/property/regression tests, но полная исчерпывающая матрица не закрыта.
- Семантика `binary64` является принятой в профиле; не возвращать exact-decimal сравнение.

## Границы изменений

- Текущий код находится в `crates/router-json-schema/`; root workspace manifests уже обновлены коммитом `4f3dfc7`.
- `crates/router-json-schema/fuzz/target` и artifacts являются генерируемыми/игнорируемыми; corpus seeds отслеживаются.
- Любые новые нормативные решения — только через спецификацию/profile, а не через этот план.
