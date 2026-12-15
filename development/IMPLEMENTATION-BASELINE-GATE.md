# Проверка базовой ревизии самостоятельного Yami Router

На `8704879` сверить новый RouterLink с локальным планом перехода из `a49681b`. Составить краткий список действующих регрессий и обнаруженных пробелов. Запустить fmt, тесты `yami-router`, Python-тесты именно standalone-профиля и доступные сценарии установленного клиента с реальным бинарником. На Windows отдельно зафиксировать smoke запуска/остановки, reconnect и first-turn; Linux проверяется отдельно на интеграции. Записать платформу, ревизию, команды, результаты и неподтверждённые пункты. Не редактировать production-код.

## Результат

Проверено на Windows 11 x64 (10.0.26100), Rust/Cargo 1.100.1 `x86_64-pc-windows-msvc`, CPython 3.14.7. Исходная ревизия RouterLink — `8704879dee05ae6dc4df9a470da8c3212d228cb2`; detached worktree — `2437504d347dc82aed5565a162a39a3dbfaf0ce4`. Между ними изменены только четыре Markdown-плана в `development/`. Для сверки использован `development/IMPLEMENTATION-PLAN.md` из `a49681b6435ca6d4a6f2f8baa0f4f21fc6b57df0`.

### Сверка с планом перехода

- Wire-контракт `router_link.proto` не изменился с `a49681b`. Сохранились Rust-регрессии запрета запуска и регистрации токена при остановке, отключения медленного клиента без выгрузки очереди и дедлайна с учётом записи журнала (поздний ответ игнорируется, повторной передачи нет).
- В базу вошли Rust-регрессии отказа диагностического журнала без потери обмена и коррелированного отклонения неверного размера `Publish` без доставки или разрыва. Два Python-теста различают отказ одного `Publish` и фатальную некоррелированную ошибку протокола. Дублировать эти проверки не требуется.
- Reconnect проверяет новый `Peer` на прежнем экземпляре роутера: новое поколение и снимок, удаление временной переменной, отсутствие старой подписки и соблюдение прав новой. Автоматический reconnect и повтор запросов не проверяются и не обещаны. В профильных pytest и reconnect smoke нет адресной проверки отмены локального waiter или разрыва с запросом в полёте; это пробел покрытия для работы над жизненным циклом.
- Linux CI уже выбирает пять standalone-наборов pytest и запускает все три smoke. Для Windows сборка есть в release workflow, обычной профильной CI-проверки в базе нет. Штатный first-turn smoke использует POSIX-сигналы и отклоняет Windows на входе.

### Команды и результаты на Windows

Команды PowerShell выполнялись из `E:/yami-side-work/task-baseline-8704879`:

```powershell
$scratch = 'E:/yami-side-work/artifacts-baseline-8704879'
New-Item -ItemType Directory $scratch
cargo fmt --all -- --check
$env:CARGO_TARGET_DIR = "$scratch/target"
$env:CARGO_BUILD_JOBS = '1'
$env:CARGO_INCREMENTAL = '0'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:CARGO_PROFILE_TEST_DEBUG = '0'
cargo build --locked -p yami-router
cargo test --locked -p yami-router

$env:UV_CACHE_DIR = "$scratch/uv-cache"
$env:UV_NO_CONFIG = '1'
$env:UV_KEYRING_PROVIDER = 'disabled'
uv venv --python 3.14 "$scratch/venv"
$python = "$scratch/venv/Scripts/python.exe"
uv pip install --python $python --default-index https://pypi.org/simple '.[tools]' pytest
& $python -I -B -m pytest -q -p no:cacheprovider python/tests/test_first_turn.py python/tests/test_first_turn_integration.py python/tests/test_tools.py python/tests/test_context.py python/tests/test_router_client.py
```

- `cargo fmt` — код 0.
- `cargo build --locked -p yami-router` и `cargo test --locked -p yami-router` — код 0, все **5 Rust-регрессий** прошли.
- Установлен локальный пакет `yami` 0.1.1 с `grpcio` 1.86.1, `protobuf` 6.33.6, `mcp` 2.3.0 и `pytest` 9.2.0. Целевой pytest — код 1: **13 прошли, 2 подтеста прошли, 1 ошибка**. В `test_first_turn.py::FirstTurnTests::test_monitor_does_not_read_stdin` заглушка вызывает `stop()`, который остался `None`: тест рассчитывает на регистрацию Unix signal handler, которой в Windows-ветке `cli._run` нет. Тест не подтверждает проверяемую гарантию на Windows; это ошибка тестовой оснастки, а не воспроизведённый отказ CLI. Тест не исключался.
- `test_diagnostics.py`, `test_native_smoke.py`, `test_startup_config.py` и смоки из `development/protocol/conformance/` относятся к историческому `router_native`/`ModuleLink` и не запускались.

Сквозные сценарии выполнялись с установленным пакетом и свежим MSVC-бинарником:

```powershell
$router = "$scratch/target/debug/yami-router.exe"
$env:PYTHONDONTWRITEBYTECODE = '1'
& $python -I -B python/smoke_router.py $router
& $python -I -B python/smoke_reconnect.py $router
& $python -I -B python/smoke_first_turn.py $router
& $python -I -B "$scratch/windows-first-turn.py" $router
& $python -I -B -c 'import asyncio; from yami.first_turn_cli import stdin_lines; asyncio.run(anext(stdin_lines()))'
& $python -I -B "$scratch/windows-first-turn.py" $router --adapt-stdin
```

- `smoke_router.py` — код 0: обмен событиями, переменные и вызовы, один перезапуск упавшего модуля с исчерпанием лимита, штатная остановка с `router.stop`. При принудительном завершении владельца прекращаются модуль и его дочерний процесс, журнал заканчивается `router.stop`.
- `smoke_reconnect.py` — код 0: проверены поколение, очистка и права подключения, как описано выше.
- Прямой запуск `smoke_first_turn.py` — код 2 (`Linux is required`). Временный `windows-first-turn.py` вне worktree загружает `launch` и `read_journal` через `runpy.run_path("python/smoke_first_turn.py")`. С исходными JSON-профилями и неизменённым `python -m yami.cli` минимальный сценарий завершился кодом 1 ещё до готовности модели: CLI напечатал пустое `yami: `, драйвер получил `demo exited before the expected event`. Прямой вызов `stdin_lines()` — код 1: `NotImplementedError` на `loop.add_reader` в Windows ProactorEventLoop.
- В режиме `--adapt-stdin` драйвер запускает CLI через временный `windows-stdin-adapter.py`, который заменяет `stdin_lines` на асинхронный генератор с `await asyncio.to_thread(sys.stdin.readline)` и вызывает `cli.main()`. Проверки `Demo.turn`/`Demo.until` остаются исходными. **Оба профиля прошли, код 0**: минимальный получил `Echo: hello-minimal` без вызовов в журнале; полный выполнил `/uppercase hello`, `/uppercase disabled` с флагом `disable-uppercase` и `/uppercase restored` после снятия флага. Подтверждены ответы, исходы `succeeded` / `unavailable` / `succeeded`, использование 0 / 1 / 2 записей истории, успешное сохранение и ровно два вызова `chat.tools.invoke`. `launch` закрыл stdin CLI и проверил его нулевой код завершения. Результат подтверждает обмен через реальный Windows-роутер; штатный first-turn CLI на Windows остаётся заблокирован чтением stdin.
- Нативный Linux, в том числе Unix-сокет, `SIGKILL` владельца и полный first-turn с перезапуском менеджера и дедлайном после `SIGSTOP` исполнителя, оставлен отдельной интеграционной проверке. VM не использовалась.

После smoke измерен и удалён только выделенный Rust target (474 049 558 байт): `Remove-Item -LiteralPath "$scratch/target" -Recurse -Force`; `Test-Path -LiteralPath "$scratch/target"` вернул `False`. Отдельный `CARGO_HOME` не создавался.
