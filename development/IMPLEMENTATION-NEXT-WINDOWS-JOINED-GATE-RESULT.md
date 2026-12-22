# RouterLink Next: Windows focused joined gate

База: `83b15a01a3db97b889004e1666039cd10758ac73`, отдельный detached worktree `E:/yami-side-work/next-windows-joined-gate-83b15a0`. Проверки Python ниже выполнены с локальными правками smoke и теста поверх этой базы. Прогон собранного RouterLink и установленного wheel на точном `83b15a0` **отложен до окончания Windows-бенчмарка**.

## Доступность GitHub CI

Публичный `main` на `c1ef066`; `git ls-remote origin 'refs/heads/*' 'refs/tags/*' 'refs/pull/*'` не показал ref с кандидатом, `git branch -r --contains 83b15a0` не нашёл веток, а GitHub API вернул `422` для полного SHA кандидата. Windows workflow имеет `workflow_dispatch` без входного ref для checkout. Запустить точный checkout через доступный workflow без публикации ref не получилось; dispatch другого SHA не выполнялся.

## Найденные и исправленные расхождения

- Smoke для CI и release теперь идут через `yami.cli.launch`, `yami.client.RequestRejected` и `python -m yami.cli`. Первый ход читает штатные `next-minimal.json` и `next-full.json`; worker-команды в них уже используют штатные имена. `next-monitor.json` покрыт Python-тестами профилей и lifecycle.
- Старые самостоятельные v1 smoke при прямом запуске указывают на соответствующие Next scripts; `--boundary-worker` и импорты общих помощников по-прежнему работают для Next. Python README отделяет v1 профили от текущих и перечисляет тесты и примеры отдельного `router_native` профиля, которому недостаточно wheel `yami`.
- Тест bootstrap с имитацией Linux использует короткий фиктивный UDS-путь: реального bind в нём нет, а длинный Windows `TEMP` больше не блокирует проверку порядка bootstrap и подписок.
- Обе standalone CI запускают mocked publisher tests. `release.yml` и production-код не менялись.

## Результаты на Windows

- Список из `windows-ci.yml`: **67 тестов и 44 подтеста прошли** (`python -B -m pytest -q -p no:cacheprovider --basetemp …`, `PYTHONPATH` указывает на `python/` в worktree). Это проверка исходного Python-пакета; wheel не собирался. У трёх Next smoke проверен `--help`, у трёх v1 scripts — сообщение о замене и код 1. Эти проверки не запускают роутер.
- `python -B -m unittest discover -s .github -p test_publish_release.py`: **13 тестов прошли** с mocked API. `actionlint` 1.7.12 проверил Linux CI, Windows CI и release workflow. Дословный shell-блок release gate принял семь файлов: настоящие guide/reference/IDL и два синтетических архива со свежими `.sha256`. Publisher API в этой проверке не вызывался.
- Временные каталоги проверок были под `%LOCALAPPDATA%/Temp/opencode` и удалены. Scratch бенчмарка и план замеров не затрагивались. Cargo, Linux VM, GitHub Actions, push, PR и тег не запускались.

## Оставшийся Windows gate

После завершения замеров: из точного `83b15a0` собрать standalone binary и wheel в новом изолированном scratch, запустить Rust/Python suites и три Next smoke из внешнего каталога с установленным wheel. Отдельно проверить Unicode-ввод и настоящий Ctrl+C через штатный CLI в Win32 Console по [методике предыдущего прогона](IMPLEMENTATION-NEXT-WINDOWS-CONSOLE-RESULT.md#воспроизведение). Проверки с этим follow-up-коммитом фиксировать отдельно от результата на базовом SHA.
