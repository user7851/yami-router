# RouterLink Next: интерактивная Windows Console

Проверяемое дерево `4dfc17e43d155eb99df81ee618bbcfe7bc00130d`: база `c1ef066`, production v2 из `80626ae` (`66ee1f2` в этом worktree), smoke из `5bc9d11`. `git diff --exit-code 80626ae 66ee1f2 -- crates Cargo.toml Cargo.lock` подтвердил совпадение серверных исходников и lockfile. [Предыдущий Windows pipe-прогон](IMPLEMENTATION-NEXT-SMOKE-WINDOWS-RESULT.md) сохранён отдельным коммитом `deca4e4`. Параллельный Python cutover и Linux VM в этой проверке не использовались.

## Результат

**Пройдено** на Windows 11 x64 (сборка 26100), CPython 3.14.7, установленный wheel `yami==0.1.1` с `grpcio==1.81.1`, `protobuf==6.33.5`, `mcp==2.3.0`. Импорт `yami.cli_next` из venv подтверждён.

- `GetConsoleMode(stdin)` вернул `0x1f7`; драйвер очистил одну стартовую запись из очереди ввода. После `first_turn.ready` список консольных процессов подтвердил, что CLI прикреплён к этой же выделенной Win32 Console. Ввод шёл через консольный stdin.
- `первая` и Enter дали ровно `Echo: первая`. Получен `first_turn.done` с тем же `turn_id`, значения `cli_generation` в `ready`, `delta` и `done` совпали.
- Через 0,5 с CLI оставался запущен, очередь ввода была пуста. Драйвер отправил и зарегистрировал `CTRL_C_EVENT`. CLI завершился с кодом **0 за 0,033 с** от отправки события; stderr — 0 байт, последняя запись журнала — **`router.stop`**. Код выхода драйвера — 0.

SHA-256 артефактов:

```text
f77be8581384b22ee15a37a1d10d5982a803a3a3f300443c452b3331aa0d75b0  yami-0.1.1-py3-none-any.whl
0b28aec5be2d13cec232314887d49ec12346c810563279bb6bc8d16ba698a631  yami-router.exe
```

Архив, копия драйвера, venv, Cargo target, журналы и кеши находились в одном новом scratch под `%LOCALAPPDATA%/Temp/opencode` с собственными `TEMP`, `TMP`, `CARGO_HOME`, `CARGO_TARGET_DIR`, `UV_CACHE_DIR` и `PIP_CACHE_DIR`. Для offline Cargo в scratch были скопированы `registry/cache` и `registry/index`. Очистка только этого scratch настроена через `finally`; после прогона подтверждено его отсутствие. Исходники и production entry points не менялись.

## Воспроизведение

1. Распаковать `git archive 4dfc17e43d155eb99df81ee618bbcfe7bc00130d` в уникальный scratch. Собрать из этого дерева `cargo build --release --locked --offline -p yami-router`, wheel через `uv build --wheel` и установить wheel с extra `tools` в новый venv. Проверить через `python -I`, что `yami.cli_next` импортируется из `sys.prefix`.
2. Взять копию исторического драйвера `E:/yami-side-work/artifacts-windows-console-c77e636/console_check.py`, описанного в [результате `e243211`](IMPLEMENTATION-WINDOWS-CONSOLE-CHECK.md). Заменить команду CLI с `-m yami.cli` на `-m yami.cli_next` и дополнительно сверять положительное строковое `cli_generation` из `first_turn.ready` с `delta`/`done`. Передать драйверу профиль `python/examples/next-minimal.json` из архива; драйвер меняет только путь к интерпретатору модели во временной копии профиля.
3. Выполнить `python -I -B -X utf8 console_check.py <release/yami-router.exe> <python/examples/next-minimal.json> <scratch/run>`. Драйвер создаёт отдельную консоль через `CREATE_NEW_CONSOLE`, проверяет `GetConsoleMode` на stdin и `GetConsoleProcessList`, запускает CLI с наследуемым stdin (`stdin=None`) и пишет только stdout/stderr в файлы. После `first_turn.ready` он вводит `первая` и Enter через `WriteConsoleInputW`; после точного `Echo: первая` и соответствующего `first_turn.done` ждёт пустой очереди ввода при живом CLI. Для прерывания включает доставку Ctrl+C (`SetConsoleCtrlHandler(NULL, FALSE)` до запуска CLI), затем отправляет `GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0)` и проверяет получение события своим обработчиком. EOF не подаётся. Критерий: код выхода `0` не позднее 10 с и последняя запись `router.stop`.
