# Резервная Linux-проверка без VM

Если тестовая VM недоступна, добавить компактный Linux workflow для проверки нового профиля на `main` и ручного запуска. Использовать GitHub-hosted Ubuntu, минимальные разрешения, не передавать секреты. Установить проект с опциональным MCP, собрать и протестировать `yami-router` с `--locked`, запустить существующий `python/smoke_router.py` с настоящим бинарником и целевые Python-тесты только нового профиля. По готовности добавить запуск примера первого хода как самого короткого прикладного smoke. Не отмечать проверку успешной без результата конкретного запуска.

## Workflow

[Linux standalone profile](../.github/workflows/linux-ci.yml) запускается при push в `main` или вручную из Actions. Один job на `ubuntu-24.04` использует Python 3.14 и Rust из `rust-toolchain.toml`. Для checkout достаточно `contents: read`; токен checkout не сохраняется в рабочей копии, секреты не передаются.

Проверяются сборка и тесты `yami-router` с `--locked`, базовый Linux smoke и повторное подключение с собранным бинарником, целевые тесты первого хода, интеграции, инструментов и контекста (`.[tools]`), затем минимальный и полный профили через `python/smoke_first_turn.py`. Cargo использует один поток сборки и выделенный временный target, который удаляется в конце, в том числе при ошибке.

Локально на Windows: `actionlint` и `bash -n` для сценария первого хода прошли; целевые Python-тесты — 9 тестов и 2 подтеста, `cargo test --locked -p yami-router` — 3 теста. Кросс-проверка `cargo check --locked -p yami-router --tests --target x86_64-unknown-linux-gnu` прошла. Эти проверки не запускали Linux smoke.

## Результат GitHub Actions

Workflow опубликован в `main` коммитом `b00f9e0`. `actionlint` и проверка синтаксиса Bash прошли локально. [Страница запусков](https://github.com/user7851/yami-agent/actions/workflows/linux-ci.yml) недоступна без авторизации; результат GitHub Actions пока не подтверждён.
