# RouterLink Next: CI и сверка поставки

База: `cdeb66dfbab9a8cef2cb48a57bd7c689788803a7`, worktree `E:/yami-side-work/next-ci-cdeb66d`.

- Linux и Windows CI собирают роутер с `--locked`, явно собирают и устанавливают wheel `yami[tools]`, проверяют импорт MCP и запускают три Next smoke (`smoke_router_next.py`, `smoke_reconnect_next.py`, `smoke_first_turn_next.py`). Скрипты и профили копируются в отдельный каталог без `python/yami`, чтобы smoke использовали установленный wheel. Сохранены прежние пять Python-проверок по их путям для параллельного Python cutover; добавлены шесть файлов Next-тестов и Rust-проверки `router-protocol`.
- Обычный PR с базой `main` запускает те же две CI jobs на тестовом merge commit без переключения `main`, с `contents: read` и без сохранения checkout credentials. Существующие `push` на `main` и `workflow_dispatch` сохранены. Отдельного workflow кандидата нет; GitHub Actions из этого среза не запускались.
- `release.yml` проверяет те же три smoke на release-бинарниках с установленным wheel. Формат архивов, notices и checksums сохранён. В staging входят `router_link_next.proto`, `routerlink-next-reference.md` и `MODULE-GUIDE.md`. Перед вызовом publisher проверяются ссылка на Next IDL в руководстве, точный состав манифеста и checksums. На этой базе руководство и манифест publisher ещё v1: для выпуска отдельно нужно обновить руководство/wire reference и `.github/publish_release.py` с его тестами. Синтетический staging подтвердил отказ проверки манифеста; 12 тестов текущего publisher прошли с подставным API. Тег, публикация и push не выполнялись.

## Локальные команды

```powershell
$actionlint = Join-Path $env:LOCALAPPDATA 'Temp/opencode/windows-gate-fc7ec55/actionlint/actionlint.exe'
& $actionlint -version
& $actionlint .github/workflows/linux-ci.yml .github/workflows/windows-ci.yml .github/workflows/release.yml
$python = uv python find 3.14 --no-project
& $python -B -m unittest discover -s .github -p test_publish_release.py
git -c core.safecrlf=false diff --check
git diff --cached --check
```

`actionlint` 1.7.12 прошёл для всех трёх файлов. Дополнительно многострочные shell-блоки проверены `bash -n -s` и PowerShell `System.Management.Automation.Language.Parser::ParseInput`. Временная подстановка Next-манифеста подтвердила, что проверка принимает совпадающий состав и корректные SHA-256 и отклоняет изменённый архив. Linux runner и VM не запускались.

На Windows использовались временная копия Python-исходников, свой venv, `TEMP`, `TMP`, `UV_CACHE_DIR`, `PIP_CACHE_DIR`, `CARGO_HOME` и `CARGO_TARGET_DIR` под `%LOCALAPPDATA%/Temp/opencode`. В Cargo home копировались только `registry/index` и `registry/cache`. Команды сборки и тестов:

```powershell
cargo build --locked --offline -p yami-router
cargo test --locked --offline -p yami-router -p router-protocol
uv venv --python 3.14 --no-project --seed (Join-Path $scratch 'venv')
$python = Join-Path $scratch 'venv/Scripts/python.exe'
$wheelDir = Join-Path $env:CARGO_TARGET_DIR 'wheels'
& $python -m pip wheel --no-deps --wheel-dir $wheelDir .
$wheel = (Get-Item (Join-Path $wheelDir 'yami-*.whl')).FullName
& $python -m pip install "${wheel}[tools]" pytest
& $python -c 'import mcp.shared.memory; import yami; print(yami.__file__)'
& $python -m pytest -q -p no:cacheprovider python/tests/test_router_link_next_wire.py python/tests/test_client_next.py python/tests/test_launcher_next.py python/tests/test_first_turn_cli_next.py python/tests/test_first_turn_model_next.py python/tests/test_workers_next.py python/tests/test_first_turn.py python/tests/test_first_turn_integration.py python/tests/test_tools.py python/tests/test_context.py python/tests/test_router_client.py
# Из временного каталога со smoke и examples:
$binary = Join-Path $env:CARGO_TARGET_DIR 'debug/yami-router.exe'
& $python smoke_router_next.py $binary
& $python smoke_reconnect_next.py $binary
& $python smoke_first_turn_next.py $binary
```

На базе: сборка Rust и 58 Rust-тестов прошли (50 `yami-router`, 8 `router-protocol`); wheel собран, импорт из venv подтверждён. Первый прогон только шести Next-файлов (`pytest` из блока выше без последних пяти путей) дал 55 passed, 2 failed: гонка `ExecuteBatchError` в тесте превышения лимита gRPC-конверта и слишком длинный временный путь в тесте, эмулирующем Linux UDS на Windows. Первый scratch удалён автоматически после ошибки.

Повтор: к копии Python-файлов базы применён снимок незакоммиченных изменений параллельного worktree `E:/yami-side-work/next-cutover-python-c1ef066` (HEAD `c1ef066c8442cc37433ebe200d18e90e1d1a5bf0`); использован короткий scratch `nc<8 hex>`. Все 67 Python-тестов и 44 subtests прошли. Все три smoke завершились кодом 0 на одном Windows-бинарнике и установленном wheel, включая minimal и full. При остановке full дочерние Python-процессы вывели `ConnectionClosed` вслед за `UNAVAILABLE: router shutting down`; проверки истории и изменения каталога прошли. Второй scratch и временные каталоги проверки манифеста удалены.
