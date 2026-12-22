# RouterLink Next — переход встраиваемого Router/Core

**Статус:** реализация и проверка; базовый профиль и релиз не объявлены готовыми.

## Контракт и исходная точка

Задача этого плана — привести встраиваемый Router/Core к [целевой спецификации](router-core-specification.md). В этом профиле Python-хост владеет Rust-инстансом в своём процессе, а Router подключается к модулям по `ModuleLink` через Linux UDS или remote TLS. Прикладной сценарий остаётся у хоста; legacy Python MVP не является целью совместимости.

Отдельно поставляется [Yami](router-platform-specification.md): Python CLI запускает `yami-router`, а CLI и модули подключаются к нему по `RouterLink Next v2`. Переход на Router/Core выполняется как явный выбор профиля при развёртывании; автоматический выбор по наличию импорта и переключение живого обмена между протоколами не предусмотрены. Контракты несовместимы на проводе, а проверки одного профиля не доказывают готовность другого.

Сводный checkout объединяет три источника: встраиваемый Router/Core из `fe38aa1` (root/child, BranchGroup, ordered source, Transfer), доработки из `ef52c8c` (C‑06, дедупликация, Python async API, проверки и журнал), и standalone RouterLink Next из `8a2c8ee` (Yami 0.2.0, отдельный wire и CLI). Сборки пакетов раздельные. История исходного плана: `git show e8d0732:development/ROUTERLINK-NEXT-MIGRATION-PLAN.md` в исходном локальном репозитории; актуальные указатели на отчёты — в [release bundle](ROUTER-NEXT-RELEASE-BUNDLE.md). Исторические прогоны сохраняют исходные SHA; E0–E7 не закрыты этой интеграцией.

Работы над определёнными функциональными пробелами идут параллельно с E0. Неполный baseline запрещает sign-off, но не блокирует локальные улучшения: это соответствует [§14 спецификации](router-core-specification.md#14-conformance-и-definition-of-done) и позволяет ограничиться профильными проверками до стабилизации.

## Этапы и условия закрытия

| Gate | Состояние на исходной `main` и следующий шаг | Когда закрывать |
| --- | --- | --- |
| E0 — baseline | Исходный SHA и границы двух контрактов зафиксированы. Собрать воспроизводимые команды и матрицу `wire / Rust / Python / integration` с ОС, SHA, profile, owner и следующей проверкой для каждого пробела. | Один чистый кандидат; Windows/Linux smoke и параметры performance matrix; сохранены результаты, включая failures и необязательные случаи. |
| E1 — исполнимый контракт | Native IDL `router_module.proto` уже включает opt-in causal work и same-session status/cancel, которых не было в старом плане. Сверить pinned schema/generation policy и переиспользовать общие fixtures и Python/Node peers. | Машиночитаемые ожидания различают pre-dispatch failure, post-dispatch unknown, cancellation и terminal race; IDL, bindings и fixtures согласованы. |
| E2 — execution | Root handles уже доступны в Python `RoutedRouter`; Rust-owner поддерживает child/BranchGroup, wire-операции проверялись с opt-in на точном Connect. Проверить поддерживаемый production entry point и host API, остаются authenticated reconnect/query, lifecycle/expiry и сочетания квот. | Direct/routed/root/child/branch сохраняют exact scope, единственный terminal, каскад и изоляцию; disconnect не воспроизводит вызов; квоты освобождаются, результаты ограниченно хранятся. Подтверждено на опубликованном API. |
| E3 — данные и события | В наличии Python inline и scoped TLS Transfer (`RouterInstance`), Rust owner configured volatile routing, ordered-source peer и F-05 crash fixture. Закрыть практический пробел в public/data path и проверить границы F/G. | Accepted ACK соответствует bounded queue, не обработке; ordering/dedup/gap/close не порождают replay, payload не даёт полномочий; partial Transfer не читается как complete, auth/expiry/cleanup работают на применимых bindings. |
| E4 — lifecycle | Typed startup, UDS/TLS и process-group drain есть в native lineage. Проверить их на свежем артефакте, включая старт до/после Ready, отозванные credentials, safe diagnostics и принудительную очистку. | Пройдены применимые H/I: bounded close, корректная остановка локального дерева в заявленных границах, отсутствие протекающего payload/secrets, понятная классификация shutdown/loss/failure. |
| E5 — выбор профиля и rollback | Раздельные entry points; native packaging в работе. Составить таблицу приложений и провести rehearsal. `Publish`, переменные и `Call` отдельного Yami не считать автоматическими эквивалентами configured source events, runtime state и invocation. | Оба профиля явно запускаются; сценарии сопоставлены там, где гарантии совпадают; rollback прекращает admission и никогда не повторяет dispatched work. Прикладные MCP/model/session функции остаются вне Router/Core. |
| E6 — conformance и выпуск | Исторические локальные и межъязыковые проверки остаются привязаны к исходным артефактам. После стабилизации — [native conformance A–I](protocol-conformance-plan.md), чистый installed wheel, независимые Python/Node peers, Linux UDS/remote TLS и отдельная release performance matrix на Windows/Linux. | На одном SHA зафиксированы workspace, fmt/Clippy, race/fault, packaging/CI, performance с прежними профилями и критериями (включая slow reader, scalar >8 MiB, 100 interruptions), hashes, команды, ограничения и rollback version. Suite выполняется один раз на финальном кандидате, с точечным повтором при изменении затронутого поведения. |
| E7 — cutover | Открыт до E6 и эксплуатационного окна. Standalone остаётся поставляемым, пока не принято отдельное решение. | Явный выбор Next, наблюдение за unknown, очередями, reconnect, Transfer, process cleanup и latency/RSS. Откат проверен; удаление прежней поставки — отдельное решение после подтверждения по потребителям. |

## Rollback и неопределённость

- До отправки допускается `failed / not_started`; если отправка могла состояться, при потере возможности установить исход фиксируется `unknown / possibly_started`. Первый подтверждённый terminal не переписывается.
- Активные вызовы не переносятся между поколениями, профилями или версиями. При откате остановить новые admissions, дать ограниченное время на завершение, классифицировать незавершённое и только затем вернуть хост на прежний путь. Сверка возможных побочных эффектов принадлежит хосту/исполнителю.
- Отсутствие клиентского результата, reconnect и истечение retention не являются разрешением перезапустить операцию.

## E5: границы миграции приложений

Репозиторный [аудит потребителей](TRANSITION-CONSUMER-AUDIT.md) нашёл прикладной CLI и демонстрационных участников только в `python/yami/`; внешние потребители не инвентаризированы. Архивный Python MVP не участвует в rehearsal. Прикладные демонстрации остаются эталоном поведения приложения, а не контрактом Router/Core.

| Сценарий | Действие для приложения, выбирающего Router/Core | Что сравнивать в rehearsal |
| --- | --- | --- |
| CLI monitor, startup и reconnect | Перенести выбор профиля в deployment/host; для Router/Core использовать async lifecycle и диагностику хоста. Снимок участников Yami не является API Router/Core. | Корректную остановку старого инстанса, независимое подключение и проверку прав нового; подписки и credentials не переносить. |
| `Publish`, динамические подписки, временные переменные | Отображать только явно согласованные источники и маршруты; batching, wildcard subscriptions и временные вклады не переносить как скрытый state-bus Router/Core. | Где есть соответствие, проверять ограниченную приёмку и число доставок, с отдельной проверкой отказа и переполнения. ACK не означает выполнение. |
| `Call`/`Reply` с одним исполнителем | Использовать generic invocation и явную destination, сохранить обработку неопределённого результата у хоста. | Возврат результата, отказ до dispatch и disconnect после dispatch — с корреляцией и подсчётом побочных эффектов. |
| Первый ход, каталог инструментов, MCP и SQLite-история | Оставить в host/прикладных модулях; смена профиля меняет только способ соединения и вызова. | При необходимости — детерминированный сценарий хода и неизменность семантики приложения; никаких параллельных вызовов реальных инструментов в обоих профилях. |

При rehearsal запускать оба профиля в отдельных чистых окружениях с независимыми тестовыми endpoints, входными данными и credentials. Для одного вызова с эффектом пересечь барьер dispatch, затем инициировать rollback до terminal: проверка должна наблюдать прекращение admission, допустимый `unknown` и одну отправку, даже после запуска второго профиля. Если приложение ещё не поддерживает оба профиля, доказать эти границы на тестовом хосте и зафиксировать отсутствие прикладного переключателя; E5 закрывается только после проверенного rollback выбранного deployment.

## Координационный журнал

- **2026-12-22 — восстановлена цель на `main`.** Документы двух профилей получили отдельные нормативные входы. Встраиваемый контракт сохранён по native checkpoint `0799007`; он совместим с исходной целью плана, а его описание exact-session ограничения causal work соответствует коду в `main`. Отдельная поставка Yami и её Linux evidence сохранены.
- **2026-12-22 — начаты три блока от `a49681b`.** E1/E2: сквозной execution (`ROUTER-NEXT-MAIN-EXECUTION-SUBPLAN.md`); E3: data/events (`ROUTER-NEXT-MAIN-DATA-SUBPLAN.md`); E0/E4/E6: native packaging и минимальная установленная проверка (`ROUTER-NEXT-MAIN-PACKAGING-SUBPLAN.md`). Каждый исполнитель владеет своим набором файлов и ведёт проверки в подплане. Совместный кандидат собирается после интеграции этих срезов.
- **2026-12-22 — Windows packaging checkpoint (`bb22730`).** На `a49681b` Rust-пакет и maturin wheel собраны, но wheel наследует имя `yami` и конфликтует с отдельной поставкой; установленный native API не проверялся. Попытка собрать standalone wheel в том же окружении остановилась из-за отсутствующего `setuptools.build_meta`. Уточнён DoD следующего среза: выделить native metadata, изолированно установить оба wheel и проверить соответствующие точки входа. Linux evidence и E0/E4/E6 остаются открытыми. Прерванные срезы E2/E3 возобновлены.
