# RouterLink Next: подготовка Python launcher и профилей

База `5d95f21`. Обычные `yami`, `python -m yami.cli` и `yami.cli.launch()` остаются на v1. Сервер, `client_next.py`, v1-профили и smoke-скрипты не менялись.

## Команда переключения

После появления **Next-бинарника той же интеграционной ревизии** запустить из корня репозитория с активированным окружением, где установлен `yami` (`yami[tools]` для full):

```sh
# Linux
python -m yami.cli_next --router ./target/release/yami-router --journal ./yami-next.jsonl --config ./python/examples/next-minimal.json
```

```powershell
# Windows
python -m yami.cli_next --router .\target\release\yami-router.exe --journal .\yami-next.jsonl --config .\python\examples\next-minimal.json
```

Для полного демо выбрать `next-full.json`, для наблюдения без чтения stdin — `next-monitor.json`. Можно подставить абсолютный путь к бинарнику; `python` в argv workers берётся из `PATH`, поэтому окружение должно быть активировано и доступно супервизору. Профили находятся в checkout; пути к SQLite и `disable-uppercase` в full относительны к рабочему каталогу запуска. Ключа выбора протокола или fallback нет.

## Контракт интеграции

- `yami.cli_next.launch(binary, journal, modules, *, subscriptions=())` — async context manager. Использует общий `_router_process` из `yami.cli`: главный поток, временный UDS и PID родителя на Linux, loopback и открытый до остановки stdin на Windows, прежние таймауты и остановка процесса. Bootstrap по-прежнему ограничен 256 КиБ и содержит только параметры процесса; `modules` (включая `access`) передаётся без трансляции. Next `Peer` получает `unix:<path>` либо loopback-адрес. Launcher ждёт `Ready` и ack каждого переданного add (`OK`/`NO_CHANGE`) до выдачи `Peer`. Для прямого host активация и seed остаются явными шагами.
- CLI-профиль принимает `modules`, `subscriptions`, `seed`, `first_turn`. Отсутствие `first_turn` выбирает monitor. Отсутствующий `access` и отсутствующие списки передаются как есть и означают deny по соответствующим направлениям на сервере. Файловый профиль проверяет точные каналы и имена операций, лимит 32 входных правил на список, отвергает дубли ключей и v1 `read_variables`. Параметры процесса и окончательное решение об ACL проверяет сервер.
- `seed` — список `{"address":{"example":{"locale":true}},"value":"en"}`. Допустимы непустые точные адреса ключей. CLI после `Ready` подтверждает профильные подписки, отправляет одну пачку `StateWrite` и проверяет число и статус всех правок до активации или запуска first-turn. Отказ завершает процесс через штатное закрытие; успешные правки той же пачки не откатываются, неизвестный исход не повторяется. Супервизор может запустить workers до seed.
- Minimal и full используют существующий `first_turn_cli_next.run` и Next model. CLI первого хода добавляет свои подписки и активируется сам. Full передаёт ему единственного настроенного поставщика `chat.tools.catalog` из `access.provide`; несколько поставщиков в first-turn профиле считаются ошибкой, без поставщика опрос отключён. Full даёт модели четыре нужных `call` и запускает Next `tools` и `context` с их точными `provide`; MCP и SQLite остаются в этих процессах. Для вывода lifecycle используется callback существующего потребителя событий CLI первого хода, без второго читателя `peer_changes`.
- Monitor активируется без операций, показывает исходный `Ready` и последующие lifecycle-события с поколениями, а также публикации с удостоверенным отправителем. Профиль запускает имеющийся Next model, подписан на `first_turn/*` и `example/*` и демонстрирует явный seed `example.locale`. Отдельный worker `example.echo` из сценария будущего Module Guide не входит в эту поставку.

## Проверки

Windows, Python 3.14.7, grpcio 1.86.1 и protobuf 6.33.6:

- `python -m pytest -q -p no:cacheprovider --ignore=python/tests/test_diagnostics.py --ignore=python/tests/test_native_smoke.py --ignore=python/tests/test_startup_config.py python/tests` — 74 теста и 46 subtests прошли. Три исключённых модуля требуют отдельного native-расширения `router_native._router_native`; первоначальный полный сбор тестов остановился на его отсутствии. Неизменённый `test_exact_envelope_limits_and_framing` однажды упал при отправке сверхлимитного сообщения в gRPC fixture, затем прошёл и на `5d95f21`, и при повторном прогоне пакета.
- Новые тесты проверили mock bootstrap/остановку Windows и Linux, Next loopback для monitor и обоих вариантов first-turn, последовательность подписки → seed → активация, обработку отказа подписки, отказа отдельной правки и неполного ответа seed без повтора. Остальные Next-тесты проверяют CLI, модель и workers по отдельности; loopback не заменяет сквозной запуск на Rust Next.
- `cargo build --locked --offline -p yami-router`; исходные `python/smoke_router.py`, `python/smoke_reconnect.py` и `python/smoke_first_turn.py` прошли с собранным v1-бинарником. Подтверждены minimal/full, CRLF/EOF, история и отключение/возврат инструмента.
- Собран и установлен wheel в отдельное окружение: `yami --help` и `python -m yami.cli_next --help` работают. Next launcher с бинарником v1 завершился ожидаемым `UNIMPLEMENTED` без fallback, в журнале подтверждён `router.stop`.
- Linux: только mock платформенной ветки на Windows. VM не запускалась. Изолированные venv, кэши Python/Rust, target, wheel и scratch удалены; секреты не читались и не передавались.

## Что остаётся для общего cutover

Подключить production v2 listener, серверные `Activate`/presence/call и Next access в bootstrap/router, сохранив текущий supervisor. В том же интеграционном наборе перевести штатные точки входа `yami`, `yami.cli.launch`, публичный Peer и команды workers на Next и обновить примеры и smoke. Затем проверить wheel и реальный Next-бинарник одной ревизии на Windows/Linux: ограничения ролей и fan-out, поведение при reconnect и рестарте, minimal/full с каталогом и историей, lifecycle и завершение владельца/процессов, Windows Console Unicode/Ctrl+C. Замеры и обновление руководства остаются в [плане cutover](IMPLEMENTATION-NEXT-CUTOVER.md).
