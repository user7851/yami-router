# Исторический план реализации Yami Router v0.1.1

Актуальный план 0.2.5: [standalone RouterLink Next v2](IMPLEMENTATION-ROUTERLINK-NEXT.md).

База этого исторического плана — опубликованный коммит `8704879`: [спецификация v1](https://github.com/user7851/yami-router/blob/8704879dee05ae6dc4df9a470da8c3212d228cb2/development/router-platform-specification.md), [wire-контракт v1](https://github.com/user7851/yami-router/blob/8704879dee05ae6dc4df9a470da8c3212d228cb2/development/protocol/router_link.proto) и [руководство модуля v1](https://github.com/user7851/yami-router/blob/8704879dee05ae6dc4df9a470da8c3212d228cb2/MODULE-GUIDE.md).

В текущую базу уже вошли тесты отказа записи диагностического журнала, коррелированного отклонения неправильного размера `Publish` и проверка клиента в Linux CI. Не переносить их дублями из локальных веток.

На `8704879` прошёл [Linux CI](https://github.com/user7851/yami-router/actions/runs/49305819051): Rust, Python, обмен, повторное подключение и оба профиля первого хода. В [релизном прогоне](https://github.com/user7851/yami-router/actions/runs/49305818896) прошли сборка, тесты и упаковка на обеих платформах; шаг публикации завершился ошибкой. [Релиз v0.1.1](https://github.com/user7851/yami-router/releases/tag/v0.1.1) доступен с архивами для Linux и Windows.

## Модули

1. [Windows CI для standalone-профиля](IMPLEMENTATION-WINDOWS-CI.md): проверка обычной ветки, включая реальный процесс и TCP loopback.
2. [Жизненный цикл Python-клиента](IMPLEMENTATION-PYTHON-LIFECYCLE.md): сверка публичных гарантий и устранение подтверждённых пробелов.
3. [Проверка базовой ревизии](IMPLEMENTATION-BASELINE-GATE.md): независимый прогон опубликованного состояния и определение уже покрытых гарантий.
4. [Первый ход CLI на Windows](IMPLEMENTATION-WINDOWS-FIRST-TURN.md): чтение stdin и проверка режима monitor; оба дефекта выявлены базовым прогоном.
5. [Интерактивная консоль Windows](IMPLEMENTATION-WINDOWS-CONSOLE-CHECK.md): проверить кириллицу и Ctrl+C отдельно от перенаправленного stdin.
6. [Повтор публикации релиза](IMPLEMENTATION-RELEASE-RETRY.md): завершать повтор для полного релиза и безопасно продолжать частичный черновик.

## Интеграционная проверка

На `fc7ec55` в чистом Windows-окружении CPython 3.14.7 проверили локально установленный `.[tools]`: пять standalone-наборов дали 17 прошедших тестов и 2 подтеста. Прошли `smoke_router.py`, `smoke_reconnect.py` и `smoke_first_turn.py` (минимальный и полный профиль) на официальном Windows-бинарнике v0.1.1. Контрольная сумма архива совпала, а Rust-исходники, Cargo и IDL совпадают с тегом. Также прошли `cargo fmt --all -- --check`, `actionlint` и `git diff --check`.

Опубликованный коммит `0d149b0` прошёл пересборку, тесты и smoke в [Linux CI](https://github.com/user7851/yami-router/actions/runs/49524160007) и [Windows CI](https://github.com/user7851/yami-router/actions/runs/49524160019) с первой попытки.
