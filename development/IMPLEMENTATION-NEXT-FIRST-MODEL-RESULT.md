# RouterLink Next: модель первого хода

База `c801118`. Отдельная точка входа: `python -m yami.first_turn_model_next [--tools-owner ID] [--session-id ID]`. Использует текущий Next `Peer` и чтение `YAMI_*` из общего адаптера workers. Сценарий хода, проверка запроса и аргументы запуска общие с v1. Штатные точки входа, CLI, launcher, конфиги и Rust остаются на прежнем пути интеграции.

- Модель подтверждает точную подписку `{"first_turn":{"request":true}}`, затем `Activate([])`. После ack берёт текущий `ACTIVE(cli)` из обзора Peer или ждёт lifecycle-события. `first_turn.ready` публикуется один раз для текущей пары поколений, без ожидания tools или context. При новом Connect модели подписка и активация выполняются заново; при reconnect CLI объявляется готовность для его нового поколения.
- При обработке `Delivery` проверяются удостоверенный отправитель `cli`, его совпадение с текущим `ACTIVE` и точное строковое значение `model_generation`. Задержавшаяся доставка от старого CLI отбрасывается. Ответы `delta/done/error` несут исходный `turn_id` и строковый `cli_generation` принятого запроса, включая случай смены CLI во время хода.
- Перед `uppercase` модель читает каталог через `tools_next.read_catalog()` у настроенного владельца. Runtime-план уточняет раннее предложение launcher о чтении дерева: решение основано на `CallResult` точного поколения, а `chat.tools.invoke` получает тот же `PeerRef`. Обычный ход не читает каталог. При отсутствии, смене поколения во время чтения или пустом списке остаётся Echo.
- `chat.context.load` и `chat.context.append` использованы с прежним форматом payload. Для них `target` опущен: профиль не задаёт отдельного имени владельца context, поэтому выбирает роутер по правилу единственного активного исполнителя операции. Общий сценарий считает до четырёх предыдущих ходов и сообщает `history_saved: true` только при подтверждённом успешном ответе append. Бюджеты сохранены: 1000 мс wire и 1,5 с локального ожидания. Серверный `UNKNOWN` и локальный таймаут отправленного вызова дают `unknown` без повтора; поздний ответ не меняет уже выбранный Echo.

## Проверки на Windows

Python 3.14.7. Wheel установлен из временной копии проекта через `uv pip install --python <venv>/Scripts/python.exe <project-copy>[tools] grpcio==1.81.1 protobuf==6.33.5 pytest`; venv создан командой `py -3.14 -m venv <venv>`. Импорт подтверждён из `site-packages`.

```text
python -I -B -m yami.first_turn_model_next --help
python -I -B -m pytest -p no:cacheprovider --basetemp <scratch>/pytest -q --tb=short python/tests/test_first_turn_model_next.py python/tests/test_first_turn.py python/tests/test_first_turn_integration.py python/tests/test_workers_next.py python/tests/test_tools.py python/tests/test_context.py python/tests/test_client_next.py python/tests/test_router_link_next_wire.py
git diff --cached --check
```

Прошли **44 теста и 46 подтестов**. Новые сценарии с loopback gRPC и реальным Next Peer покрывают оба порядка готовности, reconnect CLI и модели, чужого отправителя, старый буферизованный запрос и неверное поколение назначения, точный каталог и смену поставщика, context load/append, серверный `UNKNOWN` и локальный таймаут с поздним терминалом. Регрессия включает v1 first-turn и тесты Next workers с MCP и SQLite.

Собственные `TEMP`/`TMP`, копия проекта, venv, кеши uv/pip и временные файлы pytest удалены после каждого прогона, включая неуспешные. Linux VM и production router для проверок не использовались.
