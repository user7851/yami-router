# План проверок базового профиля Router/Core

Сопутствующий [плану перехода](ROUTERLINK-NEXT-MIGRATION-PLAN.md) документ: сценарии и критерии закрытия встраиваемого профиля по [§14 спецификации](router-core-specification.md#14-conformance-и-definition-of-done). Формат — [protobuf IDL](protocol/router_module.proto) поверх gRPC/HTTP2. Исторические результаты доступны через `git show 0799007:development/IMPLEMENTATION-HANDOFF.md`. Два [независимых модуля на Python и Node.js](protocol/conformance/README.md) проверяли unary, перемежающиеся `events` и отказ при нарушении последовательности. Linux UDS и remote TLS проверялись отдельными smoke; полное прохождение профиля не зафиксировано.

## 1. Назначение

Один набор language-neutral scenarios должен проверять модульную реализацию и router bindings без зависимости от Rust SDK. Fixtures имеют три слоя:

1. **Semantic case** — входные действия и ожидаемый исход, независимые от кодировки.
2. **Wire fixture** — положительный или отрицательный пример для текущего protobuf IDL.
3. **Harness case** — управление процессом/соединением, тайм-аутами, сбоями, сбором событий и проверкой отсутствия нежелательных side effects.

Wire fixtures следуют опубликованному IDL. Сценарии должны одинаково проверять Linux UDS и remote TLS там, где применимы оба транспорта.

## 2. Требования к каждому тестовому случаю

Случай описывает: уникальный ID; предусловия и конфигурацию; начальное состояние; действия actor по шагам; временные/deadline условия; ожидаемые сообщения/terminal outcome; допустимые независимые interleavings; запрещённое поведение; очистку ресурсов. Недифференцированные «успешно» недостаточны — проверять correlation, количество terminal outcomes, отсутствие непредусмотренных model calls/retries и корректность isolation.

Fixtures не содержат реальных credential или user payload; секреты — synthetic canary values, ожидаемые быть скрытыми в логах.

## 3. Семейства сценариев

### A. Handshake, descriptor и generation

- A-01: совместимая версия и разрешённые capabilities → Ready со стабильным snapshot.
- A-02: несовместимая версия → отказ до вызовов.
- A-03: descriptor объявляет capability вне allowlist → capability недоступна; отсутствие обязательной capability проверяется отдельно (A-04).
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
- C-08: разрыв одного соединения не останавливает независимый module/runtime.
- C-09: закрытие во время handshake и несколько параллельных `close()` после Ready завершают cleanup без зависания и оставшихся задач.

### D. Direct routes и model boundary

- D-01: allowed module → module route → target operation invoked exactly once, response correlated, model adapter call count is zero.
- D-02: forbidden source/destination → `permission_denied`, target invocation count zero.
- D-03: no matching route → explicit route error; no implicit model fallback.
- D-04: ambiguous route table → startup validation fails.
- D-05: Router не инициирует model turn при обработке маршрута или события; model/action orchestration принадлежит host.
- D-06: модуль указывает активный parent другого Connect-сеанса или уже завершённого runtime → `permission_denied`, цель не получает вызов. Корректные runtime ID и invocation ID не заменяют привязку к исходному потоку.
- D-07: после замены Ready-сессии опоздавшее уведомление о разрыве старого потока не удаляет новую сессию. Вызов, закреплённый за старым admission, не переносится на новую сессию.
- D-08: target unavailable before send vs disconnect after send → distinguish known unavailable from unknown outcome.
- D-09 (Rust Connect, профиль `route-cancel` 1.0): `RouteCancel` до отправки не запускает target; после отправки `Cancel` указывает точную target invocation на закреплённом соединении. Поздняя отмена не меняет уже принятого результата; истечение grace без результата оставляет `unknown / possibly_started`. Повтор исходного request ID не запускает вызов снова и не даёт право отменить его с другого потока. Без согласования профиля `RouteCancel` не отменяет запрос и `CANCELLED_CAUSE` не отправляется источнику.

Rust loopback evidence for shared capacity and bounded drain (§§11–12, §14):

- C-09: close while waiting for handshake ACK; repeated Ready close requests with the consumer still attached and its only update slot full. The terminal already applied in Core survives; the unanswered dispatched call settles as `unknown / transport_lost / possibly_started` and its Connect permit is released. Join does not require consuming the queued update.
- D-08/D-09: one owner dispatch slot is shared across target sessions. A held target call causes a second route to fail `resource_exhausted / not_started`; completing the held call frees capacity for fresh work, while the rejected request ID stays tombstoned. A separate negotiated wire fixture fills the per-stream RouteCancel tracker, verifies that a tracked duplicate still shares cancellation intent, and checks that finishing a tracked request frees capacity without replaying the rejected ID.
- Scope: these checks cover the existing owner dispatch semaphore and per-Connect limits. A unified router-wide active-call budget across roots, children, direct routes, and BranchGroups requires joint quota wiring and conformance after BranchGroup integration. Service/process-tree drain and independent UDS/TLS peers are separate checks.

Windows MSVC integration evidence: `693a76e922591d7f3b91638b4793c81c5fcf7eba` on `c820320` (the code-equivalent base of published `5e826cf`, excluding the two VM paths) passed formatting, locked offline workspace tests (310 passed, 4 ignored), and strict workspace Clippy (`--all-targets -- -D warnings`). Direct runs of the two C-09 tests, two D-08 capacity/loss tests, and five Rust D-09 tests passed. The independent Python/gRPC D-09 runner passed both negotiated cancellation and legacy success using stubs generated from the checked-out IDL and the same Rust test executable. The independent runner covers exact target cancellation and grace, while tracker saturation is covered by the Rust fixture.

Shutdown review against Python Transfer: the owner still lets root work drain within its configured budget before closing sessions. Session close revokes the exact Ready transfer grants before signaling the driver; the driver also closes grants on exit, fences outbound sends, and settles remaining Core calls without waiting for inbound update delivery. Already-applied terminals are preserved. RouteCancel authority remains scoped to the exact verified, negotiated source stream, and an admitted route still cancels only its pinned target invocation. This run included the published Python Transfer code but preceded BranchGroup integration; it does not establish combined BranchGroup conformance or repeat the installed-wheel Transfer shutdown smoke.

Combined Windows MSVC publication evidence: `bb5f0a62d0622e5ff0d64a38d70ea0d1cca75892` on credential-free `d4e2adab2932214859cd5e530e79333b2bf649f5` passed `cargo fmt --all -- --check`, locked offline workspace tests (316 passed, 0 failed, 4 ignored; transport: 136 passed, 3 ignored), and locked offline workspace Clippy (`--all-targets -- -D warnings`). The base matched published `88637c427a8dbd86cd515fde6fe0892a920929b9` outside `ClaudeNixOS` and `development/LINUX-VM-TESTING.md`. Targeted reruns passed all 13 BranchGroup cases (7 runtime, 6 transport), the F-05 OS-process crash test, both C-09 drain cases, both D-08 capacity/loss cases, and all five in-process D-09 cancellation cases.

The four default-ignored tests were `official_es6_number_corpus` (external corpus not run), `fixture_process` (launched by F-05), `d09_python_grpc_peer`, and `python_grpc_transfer_peer`. The latter two passed with independent Python/gRPC runners using the same transport binary and stubs generated from the checked-out IDL: D-09 negotiated cancellation and legacy success, and Transfer success, receipt error, wrong reference, and early reference. The combined run did not repeat the installed-wheel smoke. Unified owner quotas across roots, children, direct routes, and BranchGroups, and service/process-tree drain remain open.

### E. Multi-runtime and child runtime

- E-01: two root runtimes run concurrently with independent input, IDs and outputs.
- E-02: authorized module creates child; parent correlation and child terminal result are preserved.
- E-03: forbidden config override is rejected before child creation.
- E-04: parent cancel cascades to children; child cancel does not cancel parent.
- E-05: child failure is visible to parent but does not automatically fail unrelated runtime.
- E-06: concurrency/depth/fan-out limit rejects request without leaking capacity slot.
- E-07: terminal parent rejects a late child creation.
- E-08: duplicate child-create request follows the selected idempotency policy.
- E-09: router shutdown cancels/drains all runtimes; restart does not resume/replay.
- E-10: после disconnect проверить получение результата при reconnect и истечение срока хранения по контракту.
- E-11: ветки `all`/`any`, частичный отказ, отмена остальных веток, дубли результата и исчерпание бюджета.

Rust trusted-host BranchGroup coverage for E-06/E-11: six Connect loopback tests cover atomic rejection and quota reuse, `all` with a correlated partial failure and an attempted duplicate terminal, `any` with queued, enqueue-blocked and sent losers, first-terminal preservation through grace, parent loss, retained results, and no replay on a replacement with the same wire generation ID. Budgets are checked both in the scheduler queue and while outbound capacity remains blocked. Config router/module ceilings count branches separately; the owner dispatch and target Connect invocation limits are shared.

The negotiated Rust `causal-work/1.0` loopbacks cover child acceptance and terminal correlation, wrong causal task and forbidden override rejection, idempotency-key conflict and duplicate-handle reuse, and BranchGroup atomic rejection and admission with a single accepted-record slot. They also exercise a foreign stream, a terminal parent, a replacement with the same wire generation, `any` partial publication, and normal legacy invocation with the profile unselected. The Windows combined run with Connect drain also verified that a parent can settle while a BranchGroup reply waits for control capacity and that one correlated reply follows when capacity returns. This is partial E-02/E-03/E-06/E-07/E-08/E-11 evidence.

The Rust `causal-work-status/1.0` fixture adds same-Connect query and targeted cancel, including while both child notice slots are held. It checks task/message correlation, retained terminal equality, missing and foreign records, expiry and subsequent removal, and denial on a replacement with a reused generation. The [independent grpcio TLS gate](protocol/conformance/README.md#causal-work-and-child-status-e-slice) adds legacy, base-only and fully negotiated interoperability, including correlated BranchGroup, child creation and status/cancel, retained outcomes, and exact-session denial. This is partial E-04/E-10 evidence: reconnect retention requires a stable authenticated owner identity and is not implemented.

### F. Source events

- F-01: valid event with permitted source operation is acknowledged only after bounded-queue acceptance, then routed only by configured rules.
- F-02: forbidden source or schema-invalid event is rejected with correlation.
- F-03: repeated event ID within configured dedup window returns prior acceptance/rejection and does not execute route twice.
- F-04: backpressure/full queue rejects before acceptance; memory remains bounded.
- F-05: disconnect before ack permits retry with same event ID; router crash after ack can lose the event because queue is non-durable; no replay/resume is promised.
- F-06: повтор того же event ID с изменённым digest отклоняется; разрыв последовательности обрабатывается по контракту.

Rust `RouteOwner` evidence for configured dispatch (`6aa144b`):

| Case | Evidence and boundary |
| --- | --- |
| F-01 | `source_routing_ack_dedup_capacity_and_ordered_gap_are_independent` holds the target open and still observes acceptance ACKs. `source_routing_does_not_retarget_a_reused_wire_generation` verifies that a same-ID target replacement cannot take over the pinned dispatch. |
| F-02 | The loopback tests verify correlated permission and source schema rejection. `source_routing_rebinds_schema_identity_and_validates_target_input` verifies that target schema failure is reported separately after positive ACK, with no invocation. |
| F-03 | Retained accepted IDs get the prior positive ACK without another dispatch on that admission. Pre-acceptance rejections are evaluated again; there is no retained negative-ACK contract. In particular, `resource_exhausted` from a full queue must allow retry when capacity frees (§6.1). |
| F-04 | Holding an in-flight target fills the sole pending FIFO slot, rejects the next event, and allows retry once space opens. Transport tests separately exercise byte limits and dedup capacity/retention. |
| F-05 | `source_routing_lost_ack_can_be_retried_on_a_fresh_admission` gates the ACK writer before disconnect; the sender explicitly retries the same ID. `source_routing_owner_restart_discards_an_acknowledged_pending_event` drops the owner with a known ACKed event pending and verifies a fresh owner processes only new work. These tests alone do not establish OS-process crash conformance. |
| F-06 | The routed loopback test rejects an accepted ID with changed digest, processes the ordered prefix once, reports `event_gap` separately, and keeps a second route serving. |

On Windows MSVC, the code commit passed `cargo fmt --all -- --check`, `cargo test --workspace --locked --offline -j 2 --quiet` (305 passed, 3 ignored), and `cargo clippy --workspace --all-targets --locked --offline -j 2 -- -D warnings`. The workspace runtime tests need the Python 3.14 DLL directory on `PATH` in this environment. This run covers the source-routing candidate on `8fe1b53`; it does not cover the parallel BranchGroup or Python Transfer candidates.

The separate F-05 test commit `87cffee` adds `kill_after_ack_loses_pending_event_without_replay`. The parent kills its fixture child after a flushed ACK marker while a target invocation is held open. A fresh process starts the same configuration, processes a new sentinel event, and checks that the target stream stays quiet during the observation window. This exercises an abrupt process exit with synthetic loopback peers; it does not exercise an external peer surviving a router-service restart. Windows transport library tests passed on that commit (126 passed, 3 ignored), as did formatting and strict transport Clippy.

The [independent ordered-source gRPC block](protocol/conformance/README.md#ordered-source-routing-f-slice) exercises the existing wire profile against a typed Rust owner. It covers exact Ready and profile selection, explicit route selection, zero and missing sequence presence, forward gaps, unrelated-route isolation, acceptance ACKs versus local dispatch outcomes, and loss of ACKed pending work on source-session replacement. The separate Rust F-05 process and lost-ACK cases still provide the crash and retry evidence; this peer runner does not repeat those cases or cover all of F-01–F-06.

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

H-04 process-side candidate: `5cc3c5bd718dc9562d999effc48f793972967747`. Linux local shutdown sends `SIGTERM` to the launched group, waits for both leader reap and group disappearance, then sends `SIGKILL` on grace expiry and applies a separate two-second bound to the same exit checks. Startup rollback uses the same path with a 100 ms grace, preserves the startup error, and retains best-effort kill ownership on cancellation or failed verification. The typed `RouterInstance` host closes admission and joins Connect before process shutdown; only verified exit permits recursive endpoint removal. An error can leave artifacts for diagnosis; ordinary endpoint drop still attempts socket/empty-directory cleanup. This is a process-phase bound, not an end-to-end service deadline. Remote processes, descendants that leave the group, and router-crash cleanup are outside this evidence.

Review limits: `Child::wait` reaps the leader, not descendants. Group verification waits for `ESRCH`; a surviving group member, including an orphan zombie awaiting its external reaper, can cause `ShutdownTimeout`. Signal and probe operations still address a numeric PGID. If the leader has already been reaped and the group disappears before a later signal (including fallback `Drop`), reuse is not excluded by this implementation. A stronger ownership guarantee requires retaining a stable group owner through cleanup or a different containment primitive. Standalone fixtures exercise graceful exit with a cooperating descendant, leader-only escalation, and cancellation of the startup wait while the owner remains alive; they do not establish forced orphan-descendant cleanup.

Verification status: workspace/standalone formatting and Git diff checks passed on `5cc3c5b`. Its credential-free archive was checked against the hashes and executable modes of all 205 Git blobs (SHA-256 `55e1d4d47ea45f71a111c50c1646ca24b74132616bfb284b9f50f0fbcf6d27a8`). Earlier Linux-target check and strict Clippy passed before the final fixture edits; exact-candidate local reruns hit disk exhaustion. The authorized VM preflight failed before authentication with an SSH banner EOF, so hostname, kernel, disk and lock ownership were not observed, and no archive was uploaded or VM build started. Exact Linux standalone test/Clippy and the installed-wheel typed `RouterInstance` smoke (`python/examples/run_scripted_smoke.py`, covering UDS close, repeated close, rejected admission and stalled startup close/cancellation/timeout) remain unverified. The intended reusable target is the resolved `router-gate-b02676b/target`, only under the existing `router-gate-b3648de/gate.lock` and with a separate source/log directory.

Ownership follow-up (`dd36834502350ec059e8ac5a2482c88f3a43657d`): this supersedes the numeric-PGID signaling limitation above. The host must let the launcher reap its own child. The unreaped leader pins the numeric ID; after reap or a failed wait, shutdown, startup cancellation and `Drop` no longer signal that ID. If grace expires after leader reap and group exit was not verified, shutdown returns `ProcessGroupOwnershipLost` and recursive endpoint cleanup remains gated on success. If escalation was sent while the leader was still owned, the post-signal deadline still covers leader reap and group disappearance; any remaining group entry, including a zombie, can prevent verification even if no live work remains. Post-reap probes are read-only and can conservatively fail if the ID was reused. The regression uses an explicitly reaped leader and a same-group member owned by the test: it checks the bounded ownership error and waits for the member to acknowledge a signal after shutdown returns. It does not require or establish orphan reaping or cleanup of detached descendants.

Follow-up verification: workspace and standalone formatting and Git diff checks passed. The VM still closed the connection before sending the SSH banner. Local Linux-target check and Clippy were deferred because another Cargo job was active; no competing build or new target was started. The new lifecycle regression and typed-host Linux smoke still require execution.
- H-05: remote endpoint wrong hostname/certificate or wrong token → reject before Ready.
- H-06: TLS token canary absent from diagnostics and protocol descriptor.
- H-07: router crash/restart does not restore prior invocation/runtime.
- H-08: installed-wheel Linux smoke covers child → UDS → Ready → invocation → terminal → close, private socket permissions and rollback on failed startup. Repeat the loopback smoke on the same revision.
- H-09: pinned work retains its admitted generation; failed startup cleans up partial admissions. Verify publish/drain/rollback according to the declared configuration profile; live reload is not a base feature.
- H-10: проверка ротации и отзыва remote credentials по утверждённой политике.

### I. Resource bounds and observability

- I-01: frame/message limit; queue/event limit; active call limit; runtime/fan-out limit each fail deterministically.
- I-02: slow consumer causes backpressure or declared drop/reject policy, not unbounded buffering.
- I-03: secret canary absent from standard logs/errors; payload logging follows selected policy.
- I-04: correlation metadata sufficient to diagnose a scenario without logging full payload.
- I-05: one failed component does not mask which operation/runtime failed or change unrelated outcomes.

Первый сквозной срез I-03–I-05: связать host invocation A и выданный Router идентификатор target invocation B в существующем bounded sink. Записывать ребро только после успешной постановки B в очередь Connect; само ребро не доказывает доставку или начало выполнения. Отдельная запись о terminal B использует тот же ID и типизированные outcome/cause/execution. Для отказа до dispatch не создавать фиктивный target invocation. Не копировать сырые `RouteRequest` IDs, peer `CausalContext`, payload, metadata или тексты ошибок. Проверка через `RoutedRouter.drain_diagnostics()` сопоставляет два независимых вызова и отказ одного из них, включая canary в payload/credentials; при переполнении действуют существующие счётчики.

The Rust owner/Connect fan-out slice (`branch_diagnostics_*`) covers I-03–I-05 and the diagnostic overflow policy in I-02. A two-target `all` group correlates each enqueue and terminal by router-owned parent/target invocation IDs and target Connect attempt IDs. A peer-reported `module_error` does not mask the successful sibling or change its result. An atomically rejected group leaves no dispatch records. The fixture checks JSON projection, Display and Debug for canaries in payloads, bearer metadata, wire IDs and peer terminal details. The same scenario with a one-record drop-oldest sink preserves both operation outcomes and accounts for all evictions.

Owner diagnostics correlate accepted groups with a process-local diagnostic ID and the router-created parent invocation. Rejections after parent ownership verification record only that parent and a typed cause; foreign handles produce no event. Branch settlement records use the router-created invocation ID and typed terminal facts even for work that never enqueued. Join records give the decision, remaining branch count and, for `any_success`, the winning invocation. Drain is a separate event; retention expiry is not a second join or drain. Trusted host children record admission, start and terminal by parent invocation and router-created child runtime ID. Rejected child creates and status reads produce no child lifecycle events. The Rust fixtures cover rejected preflight and capacity, partial join and cancellation, sink eviction, and child cancellation, independent success and retirement. These are best-effort events, not handles or authoritative status.

The installed Python smoke (`python/examples/run_routed_smoke.py`) adds I-02–I-05 evidence for single routes originating from roots started through the typed `RoutedTlsConfig` API. It correlates safe exports for a failed target and a successful target and checks that wrong-runtime denial does not dispatch or fabricate a record. At capacity one, only the typed terminal survives per dispatched route; eviction counters survive drain and root outcomes are unchanged. The fixture also checks draining after close, that cancelling a held root that never routes does not invent routed records, and that exported snapshots omit payload, credential, peer ID and terminal-detail canaries. This covers routed-invocation records correlated to public roots, not standalone root lifecycle records. The Python API does not start trusted BranchGroups or host children; their owner lifecycle remains Rust-tested only. Wire-child lifecycle, child rejection diagnostics and broader resource-limit and overload cases remain open.

## 4. Fixture representation

Maintain:

- human-readable scenario document in Markdown;
- machine-readable request/expected-event files with exact protocol version;
- small mock module programs in at least two non-Rust languages;
- runner harness that supports deterministically held gates for race tests instead of sleep-based timing;
- expected exit codes/states and event traces;
- negative fixtures with malformed/truncated/oversized frames.

Обязательный объём задают §§14–15 спецификации. Volatile event acknowledgement входит в базовый профиль. Durable delivery и live media требуют собственных проверок после утверждения соответствующего расширения.

## 5. Критерии готовности базового профиля

- Every semantic rule referenced by a mandatory fixture is normative and unambiguous.
- Every accepted/rejected input has an expected class/outcome and side-effect expectation.
- Race cases use a stated linearization rule, not timing assumptions.
- No fixture requires product semantics, UI, session store or Rust-only implementation detail.
- Local/remote bindings pass the same semantic cases where their setup allows.
- Two independent non-Rust modules pass the mandatory profile without a Rust SDK; the Rust implementation passes the same golden fixtures.
- Linux installed-wheel smoke, relevant workspace checks and fault/race suites pass on the integration revision. Record the revision and any unverified cases in the handoff.

## 6. Порядок интеграционных проверок

1. На одной ревизии запустить root workspace с `--locked`, отдельный Linux `router-process`, fmt и строгий Clippy. Для исключённых тестов указать причину и условие запуска; внешний числовой corpus не заменять коротким smoke.
2. На той же Linux-ревизии собрать native release wheel, установить без зависимостей из сети в чистое окружение, проверить путь импорта с `python -I` и запустить `python/examples/run_scripted_smoke.py` и `python/examples/run_routed_smoke.py` с fixture binaries той же ревизии. Smoke не заменяет pytest и независимые реализации.
3. Через установленный wheel повторить [проверки Python и Node.js](protocol/conformance/README.md). Для каждого сценария указывать роли, transport, вывод результата и код завершения отдельно. Утверждать покрытие только перечисленных сценариев, пока не пройдена обязательная матрица для двух языков.
4. Для каждого следующего среза записывать в подплане из [журнала перехода](ROUTERLINK-NEXT-MIGRATION-PLAN.md#координационный-журнал) ревизию реализации, ревизию прогона (если отличается), платформу и точную границу проверки. Для release sign-off нужны результаты совместного прогона, включая функциональные семейства, отсутствующие в текущих smoke.

Для доступа к Linux использовать `vmssh`. Перед сборкой проверить доступ и свободное место на рабочей машине и Linux VM. Переиспользовать один изолированный Cargo target для связанных проверок. После прогона удалить созданный target, сохранив wheel, отчёты и журналы проверок.

### Что именно ещё не закрыто

Исторический native checkpoint — `fb737e5ce16d31ddd144bfcd357c7881b7b78db2`. Таблица сводит доказательства на указанных в деталях ревизиях; это не результаты единого прогона на HEAD. Кандидаты `2c1e7df` и `6984e12` входят в этот срез; их совместные native проверки требуют повторного прогона. Дальнейший порядок — в [плане перехода](ROUTERLINK-NEXT-MIGRATION-PLAN.md).

| Сценарии | Доказанное покрытие опубликованных срезов | Что остаётся для §14 |
| --- | --- | --- |
| A, B | Native admission и pinned schemas; независимые Python/gRPC и Node.js/gRPC peers через установленный wheel: unary, перемежающиеся `events`, B-06 и opt-in `items` с gap, duplicate и out-of-order | Общие golden fixtures для handshake/version/identity/descriptor и отказов, включая schema reject до side effect, duplicate invocation ID и single terminal; полная streaming/fault-матрица на обоих применимых transports |
| C, D | Connect deadline/grace и fault tests; разрешённый TLS-маршрут, отказ и разрыв без replay; D-09 с Rust и независимым Python/gRPC peer. Rust loopback проверяет bounded C-09 drain при полном update slot, общий dispatch slot и насыщение RouteCancel tracker; последний случай не входит в peer runner | Единая активная квота для roots/children/direct routes/BranchGroups, service/process-tree drain и общий race/fault gate с независимыми UDS/TLS peers |
| E | Rust roots и trusted-host children; Connect `all`/`any` с атомарным admission, отменой и retention. Rust loopbacks проверяют opt-in `causal-work/1.0` для wire child/BranchGroup и `causal-work-status/1.0` для query/cancel и expiry на том же Connect. Python wheel покрывает конкурентные roots и адресную отмену | Независимый causal-work peer и типизированный Rust opt-in опубликованы; требуется совместный прогон, authenticated reconnect retention, Python opt-in, публичные Python child/BranchGroup handles, BranchGroup + Transfer и совместные проверки каскада, изоляции и квот |
| F | Configured dispatch с Ready-bound FIFO, ACK/dedup, bounds и fail-stop при gap. Независимый ordered-source grpcio peer проверяет negotiated routing и replacement; отдельные Rust lost-ACK и F-05 OS-process fixtures проверяют retry и потерю ACKed pending work без replay | Повторить полный F-01–F-06 на общей ревизии и применимых transports; дополнить Python owner API и проверить сбой/перезапуск с внешним peer, переживающим рестарт сервиса |
| G | Bounded inline, scoped grants/leases и Transfer RPC. `transfer-grant-ready/1.0` подтверждает grant до Open и разрешает ссылку в `OperationEvent.data` после Receipt и OK trailers; независимый grpcio fixture и установленный TLS `RouterInstance` проверяют ограниченную выдачу/read, ошибки receipt/reference, expiry/cancel/close в проверенных сценариях | Совместная матрица partial/disconnect/length/digest, backpressure и revocation; multi-session/deployment и BranchGroup + Transfer, другие payload roles по применимости |
| H | Typed precedence, Ready/rollback, отдельные Linux UDS/remote TLS smokes, типизированный запуск TLS-набора и H-10 с тестовым сервером. Connect drain проверен отдельно от process-tree shutdown | Linux runtime-проверки H-04 кандидата, полный актуальный Linux gate, malformed/oversized framing и совместные проверки publish/drain/rollback. Проверить операторский сигнал и отзыв затронутых сессий в развёрнутом модуле |
| I | Bounded sink и безопасная корреляция parent → target после enqueue; Rust evidence для branch fan-out, group join/drain и trusted-host child lifecycle. Установленный Python smoke проверяет routed records от typed roots, изоляцию, eviction/drain и отсутствие canary | Wire-child lifecycle и child rejection diagnostics, standalone root lifecycle и публичный экспорт child/group при наличии API; оставшиеся resource-limit/overload сценарии и сохранение причинной цепочки под нагрузкой |
