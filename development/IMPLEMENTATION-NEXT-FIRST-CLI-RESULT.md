# RouterLink Next: сторона CLI первого хода

База `f4850c0`. `yami.first_turn_cli_next.run(peer, model, *, tools_owner=None, lines=None)` принимает уже открытый owner Peer `cli` и доверенные имена модели и, опционально, поставщика инструментов. Хост владеет Connect; функцию вызывают один раз за подключение. По умолчанию используется общий платформенный stdin (Windows/Posix), разбор строк и вывод ошибок. Ответы сохраняют JSON-формат stdout `sender/type/value`. Штатный CLI и точки входа v1 остаются на прежнем пути до cutover.

- CLI по очереди подтверждает четыре точные подписки `first_turn/{ready,delta,done,error}` и `Activate([])`. Затем отображает готовность только от текущего `ACTIVE` выбранной модели и только для собственного `cli_generation`. Запрос фиксирует `turn_id` и пару поколений, передавая `model_generation` канонической десятичной строкой. Ответы сверяются с текущим удостоверенным поколением модели и с обоими поколениями и `turn_id` открытого хода.
- Lifecycle и доставки потребляются параллельно. CLI использует актуальный обзор Peer: задержавшаяся в очереди доставка от уже отключившегося поколения не показывается. Смена или потеря текущей модели сбрасывает ready и завершает открытый ход как `model_disconnected`, даже если `PublishAck` ещё не пришёл. Уже принятый `done/error` остаётся терминалом; дубликаты и терминалы закрытых ходов игнорируются. `queued=0` до прикладного терминала даёт `request_not_queued`. Локальные ожидания ограничены 10 секундами; отменяется только ожидание ack, без повтора или `Cancel` на wire.
- При заданном `tools_owner` выполняется начальный и дальнейший последовательный опрос через `tools_next.read_catalog()` (пауза 250 мс, предел ожидания 1,5 с). Вывод `variable=chat.tools` показывает только каталог подтверждённого поколения. При смене/отключении поставщика или неуспешном чтении представление очищается (`value: null` после ранее показанного каталога); подтверждённый пустой список показывается как `{"tools":[]}`. Без явно заданного владельца опроса нет. Готовность и ввод от каталога не зависят.

## Проверки на Windows

Python 3.14.7. Пакет установлен из временной копии проекта (`py -3.14 -m venv <venv>`, `uv pip install --python <venv>/Scripts/python.exe <project-copy>[tools] grpcio==1.81.1 protobuf==6.33.5 pytest`). Импорт нового модуля подтверждён из `site-packages`.

```text
python -I -B -m pytest -p no:cacheprovider --basetemp <scratch>/pytest -q --tb=short python/tests/test_first_turn_cli_next.py python/tests/test_first_turn_model_next.py python/tests/test_first_turn.py python/tests/test_first_turn_integration.py python/tests/test_workers_next.py python/tests/test_tools.py python/tests/test_context.py python/tests/test_client_next.py python/tests/test_router_link_next_wire.py
git diff --cached --check
```

**50 тестов и 46 подтестов прошли.** Контролируемые loopback gRPC-сценарии включают оба порядка старта, reconnect модели и CLI, чужие и устаревшие ready/ответы, disconnect до ack, терминал до ack и поздние кадры после таймаута без повтора. Проверены обмен с текущим `first_turn_model_next`, точный поставщик каталога, инвалидирование и публикация пустого каталога, а также регрессия v1 и Windows stdin с открытым pipe.

Собственные `TEMP`/`TMP`, venv, кеши, копия проекта и pytest basetemp удалены после прогонов. Linux VM и production router не использовались.
