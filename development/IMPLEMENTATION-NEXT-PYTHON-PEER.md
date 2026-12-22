# RouterLink Next: базовый Python Peer

Использовать [IDL Next](IMPLEMENTATION-NEXT-IDL.md) и [wire](IMPLEMENTATION-NEXT-WIRE.md). Реализовать рядом с v1 клиент для Next, чтобы проверить его с тестовым сервером до общего переключения. Один reader и один writer; сериализованная выдача начальных ID, демультиплексирование результатов и доставок, multipart для больших записей и ответов, независимая явная отмена, очередь небольших команд с возможностью прогресса между частями. Не делать fallback или автоматический повтор после разрыва. Проверять фактический protobuf-размер перед записью и выставлять лимиты gRPC в обе стороны.

Тестовый сервер проверяет handshake, envelope на границе, конкурентные операции, отмену без разрыва Connect, ошибку последовательности частей, сборку JSON после `last` и неопределённый исход записи при потере терминала. Launcher, first-turn и расширения вызовов и подключений принадлежат следующему срезу; не менять рабочие точки входа v1 до интеграции.

## Результат на базе `d443650`

[`yami.client_next.Peer`](../python/yami/client_next.py) подключается к явному gRPC target по `/yami.router.v2.RouterLink/Connect` и принимает команды после `Ready`. Команда возвращает `Operation` с `request_id`; `await operation.result()` выдаёт ack из IDL или полностью собранный JSON результата состояния (дробные числа — `Decimal`). `peer.deliveries()` выдаёт `Delivery` с именем отправителя и исходными байтами JSON.

Один writer отправляет начальные кадры в порядке выдачи ID и чередует их с частями активных загрузок. Лимит 8 МиБ проверяется по сериализованному конверту и настроен на gRPC send/receive; рабочий размер части 256 КиБ настраивается и пока не выбран по замерам. Reader коррелирует кадры и проверяет последовательность; разбор JSON начинается после `last`. Отмена ожидания `Operation.result()` не прерывает writer или Connect; `peer.cancel(operation)` выдаёт отдельную команду и свой ack. `RequestRejected` сообщает полученный `RequestError`. При потере или нарушении терминала уже начатой изменяющей команды возвращается `OutcomeUnknown`; автоматического повтора и fallback нет.

### Проверки на Windows

Python 3.14.7; сборка и установка wheel из временной копии в отдельное venv: `py -3.14 -m venv <venv>`, `uv pip install --python <venv>/Scripts/python.exe <project-copy> grpcio==1.81.1 protobuf==6.33.5 pytest`. Импорт `python -c 'import yami.client_next; print(yami.client_next.__file__)'` подтвердил запуск из `site-packages`.

| Команда в окружении | Результат |
| --- | --- |
| `python -m unittest discover -s python/tests -p test_client_next.py -v` | 10 тестов: loopback gRPC handshake, граница полного конверта в обе стороны, конкурентные загрузки и доставки, явная отмена чтения и загрузки, неверные части, результат больше 8 МиБ и потеря терминала записи. |
| `python -m unittest discover -s python/tests -p test_router_link_next_wire.py -v` | 3 теста: границы, золотые кадры, дескриптор RPC и enum. |
| `python -m pytest -p no:cacheprovider -q python/tests/test_router_client.py` | 4 теста v1. |
| `git diff --cached --check` | Без замечаний. |

Временные venv, копия проекта и кеши удалены. Проверки использовали тестовый сервер на Windows; интеграционные прогоны с Rust-сервисом Next и Linux-замеры относятся к последующим срезам.
