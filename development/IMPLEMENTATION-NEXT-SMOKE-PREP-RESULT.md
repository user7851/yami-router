# RouterLink Next: подготовка standalone smoke

Срез начат от `892871a`. Опубликованный launcher `5a1da9d` подключён отдельным коммитом `fde14e7`. Smoke используют `yami.cli_next.launch()` для прямого host и `python -m yami.cli_next` для CLI; платформенный bootstrap остаётся в общем launcher. Используются опубликованные `next-minimal.json` и `next-full.json`: в их временной копии подставляется только интерпретатор установленного пакета. CI, production listener и действующие команды v1 не переключены.

## Запуск после cutover

Из корня checkout, с установленным `yami[tools]` и standalone-бинарником **той же интеграционной ревизии**:

```text
python -B python/smoke_router_next.py <path-to-yami-router>
python -B python/smoke_reconnect_next.py <path-to-yami-router>
python -B python/smoke_first_turn_next.py <path-to-yami-router>
```

На Linux используйте короткий путь `TMPDIR`, чтобы вложенный UDS помещался в платформенный лимит 108 байт. Launcher сам создаёт credentials и передаёт их управляемым процессам. В командах, временных профилях и отчёте credentials не задаются.

| Сценарий | Проверки |
| --- | --- |
| Router | Двусторонняя доставка полного JSON с удостоверенным поколением, общий state read/write, точный echo и отсутствие исполнителя. Отказы managed publish/subscribe/replace/provide/call и нулевой fan-out для постороннего канала и смешанного документа. Без POSIX-сигналов: переданный вызов без `Complete` → `UNKNOWN/DEADLINE`, следующий вызов проходит. Переиспользуются проверки restart budget, штатного `router.stop` и смерти владельца на Linux/Windows. |
| Reconnect и рестарт | Один процесс worker открывает два Connect с теми же credentials. Явные барьеры отделяют `DISCONNECTED`, новый Connect и новое добавление подписки. Проверяются рост поколения, очистка зеркала и нулевой fan-out старой подписки, отказ постороннего add, новая доставка и сохранение прикладного дерева. Второй запуск роутера с тем же журналом проверяет пустое зеркало и отсутствие старого значения. |
| First-turn | Общие проверки stdin CRLF и последней строки без перевода перед EOF, текста, корреляции, метаданных и штатного завершения. Next дополнительно учитывает `ACTIVE` и `cli_generation`; full проверяет MCP, исчезновение и возврат каталога и SQLite-историю, на Linux включает restart context. Приостановка всего tools-процесса теперь остановила бы и lookup каталога до передачи вызова, поэтому deadline проверяется в exchange. Подсчёт строк v1 `call`/`call.reply` не переносится на Next: отдельный runtime не обещает этот формат журнала. |

## Граница проверки

Windows, Python 3.14.7, `grpcio==1.81.1`, `protobuf==6.33.5`, `yami[tools]` установлен из временной копии проекта. На Windows:

- **74 теста и 46 подтестов прошли**, включая существующие Next loopback и mock bootstrap для обеих платформ. Исключены `test_diagnostics.py`, `test_native_smoke.py` и `test_startup_config.py`: им нужно отдельно собранное native-расширение. Первый прогон с длинным путём scratch воспроизвёл ограничение UDS в mock Linux; повтор с коротким уникальным путём прошёл.
- `cargo build --locked --offline -p yami-router` и все три прежних smoke прошли с собранным Windows-бинарником **v1**, включая Windows owner exit и first-turn через pipe. У трёх новых скриптов проверен `--help`; с v1 все три ожидаемо завершились ненулевым кодом на Next ACL в bootstrap. Пустой профиль `python -m yami.cli_next` дошёл до RPC, получил `UNIMPLEMENTED` и оставил `router.stop`. Это отрицательные проверки совместимости.
- Уникальные Windows scratch, venv, кеши и Cargo target удалены через `finally`, включая неуспешные прогоны. Offline Cargo использовал копии локальных `registry/cache` и `registry/index`.

```text
python -I -B -m pytest -p no:cacheprovider --basetemp <scratch>/pytest -q --ignore=python/tests/test_diagnostics.py --ignore=python/tests/test_native_smoke.py --ignore=python/tests/test_startup_config.py python/tests
cargo build --locked --offline -p yami-router
git diff --cached --check
```

У standalone-бинарника на этой базе production listener остаётся v1. Серверный runtime `2c36d88` доступен на отдельном тестовом listener; подключение к штатному bootstrap, включая managed ACL и credentials, необходимо для сквозного запуска этих smoke. Linux VM не использовалась. Сквозные результаты Next, проверка Windows Console Unicode/Ctrl+C и timeout/отсутствие повтора внутри full-сценария остаются за интеграционным прогоном; проверка pipe и отдельный wire deadline их не заменяют.
