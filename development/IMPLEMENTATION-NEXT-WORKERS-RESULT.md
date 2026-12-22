# RouterLink Next: Python workers tools и context

База `99144ff`. Добавлены отдельные команды `python -m yami.tools_next [--disable-flag PATH]` (нужен `yami[tools]`) и `python -m yami.context_next DATABASE`. Существующие `yami.tools`, `yami.context` и их CLI сохраняют v1. Конфигурация поставляемых профилей, launcher, first-turn, Next Peer и сервер не изменены.

- `tools_next` использует существующие MCP server/session, проверку запроса и ограничение результата. Начальное `list_tools` выполняется до `Activate`; запрос `chat.tools.catalog` принимает `{}` и возвращает текущий `{"tools":[...]}`. `--disable-flag` сохраняет опрос каждые 250 мс: успешное обновление заменяет целый список, ошибка MCP/таймаут делает каталог недоступным до следующего успеха. Пустой список — успешный каталог. `chat.tools.invoke` снова проверяет доступность и аргументы через MCP.
- `context_next` открывает ту же SQLite-базу с тем же lock timeout до `Activate`. `chat.context.load` и `chat.context.append` используют прежние schema, валидацию, ограничения и ключ `(session_id, turn_id)`. `Complete(NOT_FOUND)` после дедлайна не повторяет обработчик и не отменяет уже завершённую транзакцию; повтор идентичного append по новому обращению возвращает `inserted: false`, а изменённого — `turn_conflict`.
- Оба worker используют текущий `client_next.Peer`: ждут `Activate`, принимают `Invoke`, отвечают `Complete` и потребляют lifecycle-события, чтобы не заполнить очередь. При разрыве выходят с ошибкой, оставляя повторный запуск супервизору. У Next Peer нет `from_env()`; общий адаптер workers подставляет существующий `YAMI_ADDRESS` на Windows или `unix:<YAMI_SOCKET>` на Linux и читает `YAMI_PARTICIPANT`/`YAMI_TOKEN`. Нового формата конфигурации нет.
- Для доверия к каталогу применено уточнение [runtime compatibility](IMPLEMENTATION-NEXT-RUNTIME-COMPAT.md#каталог-которому-могут-доверять-cli-и-модель), которое заменяет чтение общего дерева из раннего [плана launcher](IMPLEMENTATION-NEXT-LAUNCHER.md#first-turn-без-snapshot-дерева-и-его-уведомлений). `tools_next.read_catalog(peer, owner)` вызывает `chat.tools.catalog` у точного текущего `ACTIVE` поколения настроенного `owner`. Возвращает `(PeerRef, catalog)` только для валидного `SUCCEEDED` с совпадающим и всё ещё актуальным `executor`; иначе `None`, без кеша и повтора. Возвращённый `PeerRef` предназначен для привязки последующего `chat.tools.invoke`. Потребители подключат этот helper в отдельном срезе.

## Проверки на Windows

Python 3.14.7, `mcp==2.3.0`, `grpcio==1.81.1`, `protobuf==6.33.5`. Wheel собран и установлен из временной копии проекта: `py -3.14 -m venv <venv>`, затем `uv pip install --python <venv>/Scripts/python.exe <project-copy>[tools] grpcio==1.81.1 protobuf==6.33.5 pytest`. `TEMP`, `TMP`, venv, кеши и `pytest --basetemp` размещены в отдельном scratch.

```text
python -I -B -c 'import yami.tools_next, yami.context_next; print(yami.tools_next.__file__)'
python -I -B -m yami.tools_next --help
python -I -B -m yami.context_next --help
python -I -B -m pytest -p no:cacheprovider --basetemp <scratch>/pytest -q python/tests/test_workers_next.py python/tests/test_tools.py python/tests/test_context.py python/tests/test_client_next.py python/tests/test_router_link_next_wire.py
git diff --cached --check
```

Прошли 33 теста и 44 подтеста. Проверки включают loopback gRPC с настоящими MCP и SQLite, обновление и недоступность каталога, неподходящий источник или поколение, неопределённый исход без повтора, поздний `Complete`, повторное открытие SQLite и проверки v1 workers. Импорт подтверждён из `site-packages`. Scratch удалён после каждого прогона, в том числе после первого сбоя тестов на ожидаемом EOF. Linux VM и production-сервис не использовались.
