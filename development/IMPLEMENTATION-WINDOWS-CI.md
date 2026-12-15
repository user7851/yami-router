# Windows CI: standalone-профиль

База `8704879`. Linux уже проверяет standalone на `main`; Windows-сборка сейчас предусмотрена в release workflow. Добавить профильную Windows-проверку для обычных изменений на `main` и возможность ручного запуска, используя текущие закреплённые версии действий. Сохранить релизные этапы без изменений.

Проверка должна собирать и тестировать `yami-router` с lockfile, устанавливать Python-профиль и запускать поддерживаемые Windows сквозные сценарии с собранным бинарником, включая запуск/штатное завершение и reconnect. Платформенные ограничения определить по уже существующим сценариям; не скрывать ошибки как skips. Использовать отдельный `CARGO_TARGET_DIR`, убрать его даже при ошибке. Код клиента и роутера вне этого модуля.

Критерий: workflow пригоден для `windows-2025`, команды локально проверены там, где это возможно, и точно указано, что проверено локально, а что ещё требует GitHub Actions.

## Результат

Добавлен [Windows standalone workflow](../.github/workflows/windows-ci.yml) для `push` в `main` и ручного запуска. На `windows-2025` он использует те же закреплённые версии `checkout` и `setup-python`, что и Linux CI, устанавливает `.[tools]` и `pytest`, затем выполняет `cargo build --locked -p yami-router` и `cargo test --locked -p yami-router`. Целевой каталог Cargo создаётся под `RUNNER_TEMP` для каждого запуска и удаляется на шаге с `always()`, в том числе при ошибке предыдущего шага. Linux CI и release workflow не изменены.

- `python/smoke_router.py` запускает собранный `yami-router.exe`, проверяет обмен и штатное завершение (`router.stop`), а на Windows также проверяет выход после принудительного завершения владельца и остановку модуля с дочерним процессом. Ветка `abrupt_exit` использует Linux `/proc`, `pidfd` и `SIGKILL`; на Windows сам сценарий выбирает `windows_owner_exit`.
- `python/smoke_reconnect.py` проверяет переподключение, смену поколения и сброс состояния соединения на том же экземпляре роутера. Оба smoke завершают job ошибкой при сбое.
- Python-набор совпадает с Linux CI: `test_first_turn`, `test_first_turn_integration`, `test_tools`, `test_context` и `test_router_client`. Отдельный импорт `mcp.shared.memory` не даёт незаметно пропустить MCP-проверки из-за отсутствующего импорта. `python/smoke_first_turn.py` не включён: его точка входа требует Linux, а сценарий использует `SIGKILL`, `SIGSTOP` и `SIGCONT`.

Локально на Windows прошли `actionlint` 1.7.11, разбор всех семи `run`-блоков парсером PowerShell 5.1, проверка синтаксиса семи указанных Python-файлов на CPython 3.14.7 и `git diff --check`. Rust локально не собирался. Установка зависимостей, сборка и тесты Rust, оба smoke, `pytest` и фактическая очистка на `windows-2025` ещё требуют интеграционного прогона в GitHub Actions.
