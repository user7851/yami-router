# RouterLink Next: IDL и генерация bindings

Взять разделы адресов, состояния, публикаций, подписок, `Cancel` и multipart из [проекта wire](IMPLEMENTATION-NEXT-WIRE.md) за рабочий контракт базового среза. Добавить отдельный `router_link_next.proto` и параллельно генерируемые Rust/Python bindings, не подменяя текущий сервис и файлы v1. Обновить команду regeneration и добавить минимальный межъязыковой контроль wire и полный protobuf-размер границы. Сохранить свободные номера за будущими дополнениями: наличие функций вызова, presence и политика launcher Access согласуются отдельно и не блокируют базовую генерацию. Выпуск и переключение клиентов ждут этих решений и итоговой интеграции.

Проверить Rust codegen и установленный runtime Python, совместимый с `pyproject.toml`; оставить bindings пригодными для потребителей из других worktrees. Объяснить точная команда генерации, тесты и какие части wire проверены.

## Результат

Базовый [`router_link_next.proto`](protocol/router_link_next.proto) объявляет отдельный двунаправленный `/yami.router.v2.RouterLink/Connect`. Теги конвертов, вложенных сообщений и enum соответствуют [проекту wire](IMPLEMENTATION-NEXT-WIRE.md); JSON-документы и адреса передаются в `bytes`. Свободные теги конвертов оставлены для будущих расширений. Потребители могут использовать `router_protocol::link_next` в Rust и `yami.router_link_next_pb2` в Python. Рабочие сервер и `Peer` остаются на v1; вызовы, presence и launcher Access находятся за пределами этого среза.

### Генерация

Из корня репозитория, в отдельном Python-окружении:

```sh
python -m pip install grpcio-tools==1.81.1
python -m grpc_tools.protoc -I development/protocol --python_out=python/yami development/protocol/router_link.proto development/protocol/router_link_next.proto
```

Rust bindings генерируются при `cargo build --locked -p router-protocol` через `build.rs` в `OUT_DIR` с vendored `protoc` и tonic/prost. Python-генерация создаёт только сообщения и дескрипторы: существующий Python-клиент задаёт путь RPC сам. Повторный запуск Python codegen дал побайтово те же файлы для обеих схем.

### Проверки на Windows

- `cargo test --locked -p router-protocol`: 7 тестов, включая 4 для Next.
- `python -m pip install .`, затем `python -m unittest discover -s python/tests -p test_router_link_next_wire.py -v`: 3 теста. Проверены bindings из установленного wheel на Python 3.14 с `protobuf==6.33.5` (нижняя граница `pyproject.toml`).
- Оба языка независимо кодируют и декодируют одни и те же [19 золотых кадров](protocol/router_link_next_golden.txt): все варианты тел конвертов, оба режима `StateWrite`, три операции подписки, части с разрезом UTF‑8 вокруг `Publish`, корреляция ID и ответы отмены. Python также проверяет дескриптор двунаправленного RPC и все числовые значения enum.
- В обе стороны `encoded_len()` / `ByteSize()` совпадают с фактической сериализацией полного конверта для `8 388 607`, `8 388 608` и `8 388 609` байт. Покрыты переходы varint ID и индекса, короткие и длинные ID, промежуточные и последние части, а также `Publish`, который помещается, при `Delivery` с именем отправителя, которое превышает лимит. Проверки не запускают RPC и не проверяют поведение будущего сервиса.
