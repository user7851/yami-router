# RouterLink Next: результат Python-среза cutover

База: `c1ef066`. Worktree: `E:/yami-side-work/next-cutover-python-c1ef066`. Этот коммит предназначен для совместного включения с сервером Next, мигрированными smoke и workflow.

## Что переключено

- Установленный `yami` и `python -m yami.cli` используют `cli_next.main`; `yami.cli.launch(binary, journal, modules, *, subscriptions=())` использует `cli_next.launch`. Результат `launch` — открытый owner `Peer` после `Ready` и подтверждения переданных подписок; активация и seed внешнего host остаются у вызывающего. CLI сохраняет порядок `Ready` → подписки → seed → активация. Bootstrap subprocess вынесен в `_launcher.py`: Linux — UDS, аргумент PID родителя и закрытие stdin после bootstrap; Windows — loopback и открытый stdin до остановки.
- `yami.client.Peer` и типы/ошибки операций — из `client_next`. На сервере только с v1 открытие завершается `UNIMPLEMENTED`, без вызова v1. Отправленные мутации без пригодного терминала дают `OutcomeUnknown`, без автоматического повтора. Публичный `encode` сохраняет ASCII-экранирование по умолчанию для существующих SQLite/MCP/first-turn лимитов; Next Peer сохраняет прежнюю UTF-8 сериализацию команд.
- Штатные `python -m yami.first_turn_model`, `python -m yami.tools`, `python -m yami.context` и три `next-*.json` используют Next. Суффиксные модули остались рабочими именами той же реализации. MCP и SQLite остаются в соответствующих workers. Каталог читается вызовом `chat.tools.catalog` у настроенного активного поколения; вызов инструмента закрепляется за тем же поколением. Строка CLI `variable=chat.tools` оставлена как формат вывода; это не переменная RouterLink и не чтение общего дерева.

## Замена v1-тестов и исторические артефакты

| Прежний тест | Проверка на Next |
| --- | --- |
| `test_router_client.py::test_correlated_protocol_error_rejects_only_its_publish` | `test_correlated_request_error_rejects_only_its_publish`: `RequestError` отклоняет только свой запрос, следующие публикации работают. |
| `test_router_client.py::test_uncorrelated_protocol_error_remains_connection_fatal`, `test_connect_eof_fails_all_pending_requests` | `test_eof_or_uncorrelated_error_settles_all_inflight_commands`: EOF или некоррелированная ошибка завершают все отправленные вызовы с `OutcomeUnknown`. Добавлен отдельный тест v1-only endpoint без fallback. |
| `test_router_client.py::test_cancelling_call_during_write_leaves_connect_open` | `test_client_next.py::test_cancelling_wait_does_not_cancel_writer_and_wire_cancel_is_separate`, `test_call_timeout_keeps_late_terminal_correlated`. |
| `test_first_turn.py::test_monitor_does_not_read_stdin` | `test_launcher_next.py::test_monitor_loopback_orders_setup_and_reports_ready_lifecycle_and_delivery`: monitor без first-turn, подтверждение setup, lifecycle и delivery. |
| `test_first_turn.py::test_two_turns_in_each_connection_order`, `test_connected_is_not_ready_and_disconnect_ends_pending_turn` | `test_first_turn_cli_next.py::test_ready_order_disconnect_and_terminals_before_or_after_ack`, `test_cli_exchanges_turn_with_next_model`; обе очередности и отдельный сценарий двух ходов через штатные точки входа wheel. |
| `test_first_turn_integration.py::test_catalog_change_during_load_only_affects_next_turn`, `test_explicit_tool_request_surfaces_unknown_without_retry` | `test_first_turn_model_next.py::test_full_model_uses_exact_catalog_target_and_does_not_replay_unknown`: каталог больше не snapshot v1; проверены смена поставщика, пустой список, неизвестный исход и поздний ответ без повтора. |
| `test_first_turn_integration.py::test_full_turn_uses_bounded_history_after_manager_reopen` | То же имя, теперь Next RPC со штатным model, настоящей MCP-сессией и SQLite reopen между ходами. |
| `test_context.py::test_participant_reopens_history_and_replays_safely` | `test_workers_next.py::test_context_next_reopens_sqlite_and_keeps_idempotence_after_late_complete`: штатный worker, смена поколения, поздний `Complete`, идемпотентный append, конфликт и изоляция сессий. |
| `test_tools.py::test_participant_lists_and_invokes_real_mcp_and_refreshes_its_catalog` | `test_workers_next.py::test_tools_next_initial_catalog_refresh_failure_recovery_and_real_mcp`: штатный worker, реальные MCP list/invoke, отключение, отказ refresh, восстановление и прикладные лимиты. |

Сохранены проверки логики payload, stdin, лимитов истории, ошибок SQLite и MCP timeout. `python/yami/router_link_pb2.py` и v1 IDL — историческая схема; standalone regression использует binding только для сравнения в `test_router_link_next_wire.py`. `python/examples/first-turn-minimal.json` и `first-turn-with-history.json` — исторические v1 профили к предыдущей версии пакета. Embedded `router_native`, его smoke/diagnostics и routed-примеры — отдельный профиль. `python/smoke_{router,reconnect,first_turn}.py` всё ещё содержат v1 ожидания на этой базе; это активная работа общего cutover, а не исторические тесты для нового wheel. Smoke и CI здесь не редактировались.

## Windows: проверка установленного wheel

Windows x64, CPython `3.14.7`, `grpcio 1.86.1`, `protobuf 6.33.6`, `mcp 2.3.0`, `pytest 9.2.0`. Из worktree в PowerShell, wheel собирался в отдельной копии, тесты запускались из scratch с `-I`:

```powershell
$s = 'C:/Users/user/AppData/Local/Temp/opencode/yami-python-cutover-c1ef066-win'
New-Item -ItemType Directory -Path $s | Out-Null
$env:UV_CACHE_DIR = "$s/cache"
$env:TEMP = $env:TMP = $s
uv venv --python (py -3 -c 'import sys; print(sys.executable)') "$s/venv"
$p = "$s/venv/Scripts/python.exe"
uv pip install --python $p pytest 'setuptools>=77' wheel 'mcp>=2.3,<3' 'grpcio>=1.81.1,<2' 'protobuf>=6.33.5,<7'
$stage = "$s/source"
New-Item -ItemType Directory -Path "$stage/python" -Force | Out-Null
Copy-Item pyproject.toml "$stage/"
Copy-Item python/yami "$stage/python/" -Recurse -Force
uv build --wheel --no-build-isolation --python $p --out-dir "$s/dist" $stage
uv pip install --no-deps --reinstall --python $p (Get-ChildItem "$s/dist/*.whl").FullName
$tests = (Resolve-Path python/tests).Path
Push-Location $s
& $p -I -B -m pytest -q -p no:cacheprovider (Get-ChildItem "$tests/test_*.py" | Where-Object Name -notin 'test_native_smoke.py','test_startup_config.py','test_diagnostics.py').FullName
Pop-Location
```

Итог: **67 passed, 44 subtests passed**. Включены профильный setup, настоящие grpc.aio Connect, ACL-ошибка, lifecycle, reconnect, framing, multipart, first-turn, MCP и SQLite. Platform lifetime для обеих веток `_launcher` проверен тестом с подставным subprocess; это не запуск на Linux.

Дополнительно в scratch одноразовый `fixture_router.py` обслуживал только `yami.router.v2.RouterLink/Connect`, проверял Hello по временному bootstrap token, подтверждал подписки, активацию и публикацию и возвращал модельные события с поколениями. `fixture_router.exe` только передавал унаследованные stdin/stdout в установленный Python. `check_entrypoints.py` проверял установленный `yami.cli.launch` (Ready, subscription ack, ещё не ACTIVE), затем запускал `yami.exe --router <fixture> --config <next-minimal>` и `python -I -X utf8 -m yami.cli` с теми же аргументами. Оба вернули Ready и два хода для `первая\r\npartial`; все три штатные worker команды также прошли `--help`, а их функции совпали с Next-аналогами. Команды этого прогона из worktree (файлы fixture временные, вне коммита):

```powershell
$env:YAMI_TEST_PYTHON = $p
$env:YAMI_TEST_ROUTER = "$s/fixture_router.py"
$profile = (Resolve-Path python/examples/next-minimal.json).Path
Push-Location $s
& C:/Windows/Microsoft.NET/Framework64/v4.0.30319/csc.exe /nologo /target:exe /out:fixture_router.exe fixture_router.cs
& $p -I -B "$s/check_entrypoints.py" "$s/fixture_router.exe" $profile
Pop-Location
```

## Linux: проверка установленного wheel

Для Linux использовалась NixOS VM (`Linux 6.18.66`, CPython `3.14.10`, `grpcio 1.86.1`, `protobuf 6.33.6`, `mcp 2.3.0`, `pytest 9.2.0`). Исходники переданы через SFTP из архива точной ревизии Python-среза:

```powershell
git archive --format=tar --output="$s/revision.tar" ebae4c505dc4bfb91a9882506dd3a14195d6a768 pyproject.toml python/yami python/tests python/examples development/protocol
```

Команды в отдельном каталоге от `mktemp -d /tmp/yami-py-linux.XXXXXXXXXX` на VM (`$s` ниже — этот каталог; `revision.tar`, `fixture_router.py` и `check_entrypoints.py` переданы в него):

```bash
cd "$s"
tar -xf revision.tar
export TMPDIR="$s/tmp" PIP_CACHE_DIR="$s/cache" PYTHONUTF8=1 PIP_PROGRESS_BAR=off
export LD_LIBRARY_PATH="$(dirname "$(cc -print-file-name=libstdc++.so.6)")${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
mkdir -p "$TMPDIR" "$PIP_CACHE_DIR" "$s/dist" "$s/run"
python3 -m venv "$s/venv"
p="$s/venv/bin/python"
"$p" -m pip --isolated install --cache-dir "$PIP_CACHE_DIR" pytest 'setuptools>=77' wheel 'mcp>=2.3,<3' 'grpcio>=1.81.1,<2' 'protobuf>=6.33.5,<7'
"$p" -m pip --isolated wheel --cache-dir "$PIP_CACHE_DIR" --no-build-isolation --no-deps --wheel-dir "$s/dist" "$s"
"$p" -m pip --isolated install --cache-dir "$PIP_CACHE_DIR" --no-deps "$s"/dist/*.whl
cd "$s/run"
tests=()
for f in "$s"/python/tests/test_*.py; do
    case "${f##*/}" in
        test_native_smoke.py|test_startup_config.py|test_diagnostics.py) ;;
        *) tests+=("$f");;
    esac
done
"$p" -I -B -m pytest -q -p no:cacheprovider "${tests[@]}"
cat > "$s/router-fixture" <<'EOF'
#!/bin/sh
test "$#" -eq 1 && test "$1" -gt 1 || exit 64
exec "$YAMI_TEST_PYTHON" -I -B "$YAMI_TEST_ROUTER" "$1"
EOF
chmod +x "$s/router-fixture"
export YAMI_TEST_PYTHON="$p" YAMI_TEST_ROUTER="$s/fixture_router.py"
"$p" -I -B "$s/check_entrypoints.py" "$s/router-fixture" "$s/python/examples/next-minimal.json"
```

Итог: установлен `yami-0.1.1-py3-none-any.whl`; **66 passed, 1 skipped, 44 subtests passed**. Пропущен Windows-only `test_stdin_cancellation_exits_with_pipe_open`. На NixOS для импорта бинарного wheel `grpcio` потребовался `libstdc++.so.6` из системного GCC; `LD_LIBRARY_PATH` задан только для прогона. Каталог на VM вместе с venv и cache удалён после завершения.

Контролируемый сервер слушал реальный Unix domain socket, проверил PID родителя и EOF на bootstrap stdin. Установленный `yami.cli.launch` дождался `Ready` и подтверждения подписки; `yami` и `python -m yami.cli` выполнили по два хода с Unicode, CRLF и последней строкой без завершающего перевода. `--help` штатных worker-модулей прошёл, их функции совпали с Next-аналогами. MCP и SQLite дополнительно проверены в standalone suite.

## Оставшийся интеграционный прогон

На объединённой ревизии нужно повторить проверки с настоящим бинарником на обеих платформах. Требуются production v2 listener, аутентифицированный bootstrap/access, lifecycle `Ready`/`PeerChanged` и `Activate`/`Call`/`Invoke`/`Complete`. Проверить перенос активных smoke на `next-*`, reconnect/state и очистку процессов в реальном supervisor, полный first-turn с перезапуском SQLite worker, а также Windows Console Unicode/Ctrl+C. Контролируемый gRPC подтверждает Python-контракт, но не эти свойства production-сервера. Release assets, публикация и выбор размера multipart-части относятся к совместному cutover.
