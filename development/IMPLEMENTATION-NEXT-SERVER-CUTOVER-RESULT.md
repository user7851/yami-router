# Серверная половина RouterLink Next cutover

База: `fb3226335d94460a789197e532aca41927cc58d9`. Этот коммит предназначен для совместной интеграции с переключением Python и заменой smoke. Ветка не публиковалась отдельно. Python, CI, профили, платформенные адаптеры и прежние smoke не изменены.

## Bootstrap и завершение

- Платформенный listener регистрирует только `/yami.router.v2.RouterLink/Connect`, с лимитом 8 МиБ на полный protobuf-конверт. Формат bootstrap и `ready`, Linux UDS и Windows loopback сохранены. Старые Rust-тесты v1 остаются библиотечными; бинарник v1 RPC не обслуживает.
- `modules.<id>.access` разбирается правилами Next (`publish`, `subscribe`, `provide`, `call`). Пропущенный `access` означает пустые grants. Неограниченная политика назначается роутером только bootstrap-владельцу. Сохранились прежние ограничения имени, длины credential, общего числа участников и бюджета рестартов. Общий state сохраняет Next-семантику.
- Credential модуля генерируется для каждой попытки и устанавливается только после успешного spawn. Установка, Connect и shutdown сериализованы. Выход процесса отзывает credential до записи о выходе и до следующей попытки; живой Connect закрывается, а очистка подписок и pending выполняется для точной сессии. У выжившего вызывающего `DISCONNECTED` предшествует `UNKNOWN` для переданного вызова. Новый процесс подключается с новым credential и получает новое поколение. Обычный EOF самого Connect не отзывает credential пока соответствующий процесс жив.
- При платформенной остановке роутер закрывает Connect, удаляет credentials и pending, запрещает дальнейшие spawn и ждёт супервизоров. Сохранены stdin EOF/Job Object на Windows, сигналы, parent-death и завершение группы дочернего процесса на Linux. Журнал продолжает фиксировать запуск, остановку и ход попыток, без credentials. Вызовы используют дедлайны Next, без legacy polling. Временные настройки multipart: 64 КиБ полезных данных на исходящую часть, 30 с idle; это не результат замеров migration gate.

## Проверки Windows

Из этого worktree, в отдельном scratch под `%LOCALAPPDATA%\Temp\opencode`, с собственными `TEMP`, `TMP`, `CARGO_HOME`, `CARGO_TARGET_DIR` и `UV_CACHE_DIR`. Для offline Cargo копировались только `registry/index` и `registry/cache`.

```powershell
cargo fmt --all -- --check
cargo test --locked --offline -p yami-router -p router-protocol
cargo clippy --locked --offline -p yami-router -p router-protocol --all-targets -- -D warnings
cargo build --locked --offline -p yami-router --bin yami-router
cargo check --locked --offline -p yami-router --target x86_64-unknown-linux-gnu --all-targets
git diff --check
```

Прошли 50 тестов `yami-router` и 8 тестов `router-protocol`, fmt и clippy. Новый RPC-тест проверяет отсутствие credential после неудачного spawn, отзыв живого Connect, порядок `DISCONNECTED` → `UNKNOWN`, отказ со старым credential после старта новой попытки, политику новой сессии и запрет запуска и Connect после shutdown. Кросс-проверка Linux — `cargo check` на Windows; она не запускает Linux-бинарник и не подтверждает платформенный shutdown на Linux.

SHA-256 проверенного `%CARGO_TARGET_DIR%\debug\yami-router.exe`: `4cb43f8323b06189c15a17a4ef749b4ca91a19c2eeb263898eda66cf5aa57983`.

Для проверки пары в `$source` (внутри `$scratch`) скопированы только `pyproject.toml` и `python/yami` из worktree. Установлен собранный пакет `yami==0.1.1` с `tools` (CPython 3.14.7, grpcio 1.86.1, protobuf 6.33.6, mcp 2.3.0). Команды установки и запуска:

```powershell
uv venv --python 3.14 --no-project (Join-Path $scratch 'venv')
$python = Join-Path $scratch 'venv/Scripts/python.exe'
uv pip install --python $python "$source[tools]"
$binary = Join-Path $env:CARGO_TARGET_DIR 'debug/yami-router.exe'
$profiles = Join-Path (Get-Location) 'python/examples'
$env:PATH = "$(Split-Path $python);$env:PATH"
$env:PYTHONUTF8 = '1'; $env:PYTHONNOUSERSITE = '1'
Remove-Item Env:PYTHONPATH -ErrorAction SilentlyContinue
# Выполнялось из нового каталога внутри $scratch:
& $python (Join-Path $scratch 'check_pair.py') $binary $profiles
```

Временная обвязка `check_pair.py` (вне репозитория) запускала точный бинарник напрямую с именем владельца `host` и одним управляемым worker. Владелец подписывался на `example/ready`, worker на `example/request`; rule `publish: [{"example":{"ready":true}}]` пропускал `example/ready` и запрещал `example/forbidden` с `PERMISSION_DENIED`. Первая попытка worker завершалась кодом 9, вторая получала новое поколение и доставляла `example/ready`; отправка Unicode в `example/request` давала `queued=1`. Запрос v1 вернул `UNIMPLEMENTED`. Закрытие stdin владельца закрыло Connect и остановило роутер с кодом 0; журнал подтвердил ровно две попытки.

Та же обвязка запускала следующие команды установленного `cli_next` с pipe stdin/stdout:

```powershell
& $python -m yami.cli_next --router $binary --journal minimal.jsonl --config (Join-Path $profiles 'next-minimal.json')
& $python -m yami.cli_next --router $binary --journal full.jsonl --config (Join-Path $profiles 'next-full.json')
```

Minimal: `Привет Next` после `first_turn.ready`, затем EOF; получены Unicode delta и `first_turn.done`. Full: `/uppercase next cutover` после `first_turn.ready`, каталога `tools` и `context ACTIVE`, затем EOF; получены `NEXT CUTOVER`, `first_turn.done` и одна запись в SQLite. При первой попытке full ввод был отправлен раньше готовности `tools` и `context`, поэтому получился штатный echo без инструмента и истории; повтор с барьерами прошёл на том же бинарнике. Отдельного прогона Windows Console/Ctrl+C не было. Временная обвязка, wheel, venv, журналы, SQLite, Cargo и target удалены вместе со scratch.
