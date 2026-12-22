# RouterLink Next: lifecycle и вызовы в Python Peer

База `e7ea799`. Реализация в [`python/yami/client_next.py`](../python/yami/client_next.py) использует фактический [Next IDL](protocol/router_link_next.proto) и порядок из [runtime compatibility](IMPLEMENTATION-NEXT-RUNTIME-COMPAT.md). Изменения ограничены клиентом, его тестами и этим отчётом.

- `Peer.generation` и `Peer.peers` устанавливаются из `Ready`; reader применяет `PeerChanged` в порядке кадров, независимо от приложения. `Peer.peers` возвращает копию текущего обзора, `peer_changes()` — поток изменений. При закрытии кэш и очереди lifecycle/вызовов очищаются. `Delivery.sender_generation` и `Invoke.caller` проверяются по живому поколению на момент приёма кадра. Уже полученная доставка сохраняет поколение своего отправителя, даже если оно сменилось до обработки приложением.
- `activate(operations)` выдаёт команду с отдельным ID. Собственное `ACTIVE` принимается после соответствующего `ChangeAck(OK)`. `invocations()` выдаёт удостоверенные `Invocation`; `complete(invocation, value, succeeded=...)` привязан к тому же Connect. `ChangeAck(NOT_FOUND)` сообщает, что ответ не принят, например после дедлайна. Ограниченные очереди событий закрывают Connect при переполнении.
- `call(operation, value, timeout_ms=..., target=...)` поддерживает точный `PeerRef`. `Operation.result()` возвращает проверенный protobuf `CallResult`, сохраняя JSON-байты и различие между `FAILED` с JSON (в том числе `null`), серверным `UNKNOWN` с причиной/исполнителем и отказами до handoff. `RequestRejected` — отдельный терминал запроса. У ответа `SUCCEEDED`/`FAILED` сверяются заявленная операция и поколение исполнителя в порядке приёма кадров; для `UNKNOWN` исполнитель может уже отключиться.
- Локальное ожидание `Operation.result(timeout=...)` для `Call` по умолчанию ограничено объявленным бюджетом handoff плюс 5 секунд. Если writer ещё не взял команду, она снимается с очереди с `CallNotSent`. После начала записи потеря RPC или таймаут без терминала дают `OutcomeUnknown`. При локальном таймауте корреляция сохраняется до терминала или разрыва, поэтому поздний ответ относится к исходному ID. Обычная отмена задачи ожидания не отменяет writer, не посылает `Cancel` и не повторяет вызов.

## Проверки на Windows

Python 3.14.7. Изолированные `TEMP`/`TMP`, `UV_CACHE_DIR`, `PIP_CACHE_DIR`, venv и копия проекта размещены в отдельном scratch. Установка: `py -3.14 -m venv <venv>`, затем `uv pip install --python <venv>/Scripts/python.exe <project-copy> grpcio==1.81.1 protobuf==6.33.5 pytest`. `python -I -B -c 'import yami.client_next; print(yami.client_next.__file__)'` подтвердил импорт установленного wheel.

| Команда из корня worktree (`python` из venv) | Результат |
| --- | --- |
| `python -I -B -m unittest discover -s python/tests -p test_client_next.py -v` | 18 тестов с loopback gRPC и проверкой размеров: базовые handshake/multipart/отмена, старое и новое поколение, reconnect с повторным номером, Activate/Invoke/Complete, очередь вызовов, поздний терминал, таймаут до и после начала отправки, `FAILED` и два вида `unknown`. |
| `python -I -B -m unittest discover -s python/tests -p test_router_link_next_wire.py -v` | 3 теста: золотые кадры, дескриптор и размеры. |
| `python -I -B -m pytest -p no:cacheprovider -q python/tests/test_router_client.py` | 4 теста v1. |
| `git diff --cached --check` | Без замечаний. |

Scratch удалён после прогонов. Linux VM и production-сервис в этом срезе не использовались.
