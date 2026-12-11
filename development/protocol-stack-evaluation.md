# Оценка кандидатов для v1: wire contract и transport bindings

**Статус:** предварительная инженерная оценка. Оценки и рекомендация не утверждены пользователем. Цель — сузить выбор по подтверждённым требованиям и выявить, какие вопросы нельзя решать одним выбором библиотеки.

## 1. Подтверждённые критерии

V1 требует: модули на любом языке; локальные процессы Linux и известные remote endpoints; одинаковую семантику local/remote; двунаправленные сообщения, concurrent invocation, correlation, cancellation и streams; typed capability descriptors; защиту remote через TLS + token; media transport, который не заставляет кодировать крупные объекты в JSON; чистый отказ без resume при падении router.

Приоритеты для сравнения:

1. Однозначная семантика независимо от языка/transport.
2. Сопоставимая реализация в Rust и сторонних языках.
3. Multiplexed concurrency, stream ordering, flow control/cancellation.
4. Один понятный local/remote protocol profile.
5. Проверяемость conformance и evolution schema.
6. Операционная простота запуска/остановки Linux process и remote endpoint.
7. Размер обязательной реализации и диагностика.

## 2. Независимые решения

Не смешивать следующие выборы:

- **Contract semantics:** descriptor, invoke, event, result/error, cancel, route_request, runtime create.
- **Wire envelope / RPC mapping:** имена операций, correlation, streaming RPC/frames.
- **Payload schema:** JSON Schema, protobuf messages, typed IDL, opaque JSON.
- **Transport binding:** stdio framing, HTTP/2, WebSocket, UDS/TCP/TLS.
- **Media data plane:** inline bounded data, stream, reference/lease.

Можно выбрать единый protobuf IDL для control и typed data, сохранив media transfer как отдельную capability, либо JSON Schema payload поверх RPC транспортов. Эти варианты имеют разные codegen/compatibility costs.

## 3. Сравнение финальных связок

Оценка 1–5: 5 лучше. Веса предварительные и отражают подтверждённые потребности; не являются пользовательским решением.

| Критерий | Вес | A. gRPC/HTTP2 + Protobuf, local UDS + remote TLS/TCP | B. JSON-RPC/envelope, stdio local + WebSocket/TLS remote | C. Собственный JSON envelope поверх HTTP/2/WebSocket обоих режимов |
|---|---:|---:|---:|---:|
| Межъязыковые SDK и typed evolution | 5 | 5 | 4 | 3 |
| Concurrent request/response + streams/cancel | 5 | 5 | 3 | 4 |
| Одинаковая local/remote semantics | 4 | 5 | 2 | 4 |
| Linux process lifecycle / без network listener local | 4 | 4 (UDS, platform checks) | 5 (stdio) | 3 (local server/UDS adaptation) |
| Ручная диагностика | 3 | 3 | 5 | 4 |
| Сложность независимого SDK/implementation | 4 | 3 | 4 | 2 |
| Media extensibility | 4 | 4 | 3 | 4 |
| Низкий риск самодельной семантики | 5 | 4 | 3 | 1 |
| Remote TLS + operator token | 4 | 5 | 4 | 4 |
| **Предварительная интерпретация** |  | Наиболее цельная общая binding; требует принятия IDL/codegen и проверки UDS в выбранных runtimes | Прост для локального запуска, но два binding создают риск расхождения и слабее standard streaming | Полный контроль, но высокий риск дорогого собственного стандарта |

Числа нужны только для структурирования trade-offs. До окончательного выбора связки необходимо задать реальные conformance acceptance criteria; баллы не заменяют тесты и не должны трактоваться как объективный benchmark.

## 4. Вариант A: gRPC/HTTP2 и Protobuf

### Предлагаемый профиль

- Один service definition и единый protobuf message model.
- Local Linux: router запускает процесс и подключается к Unix domain socket (UDS); локальный process channel не требует опубликованного TCP endpoint.
- Remote: router подключается к настроенному DNS/IP endpoint по TLS; token передаётся как metadata только после успешной проверки TLS identity.
- Streaming RPC/multiplexing используются для concurrency/control events; большие media требуют отдельно согласованного data plane, не безграничного protobuf/JSON payload.

### Преимущества

- Широкая поддержка generated clients на многих языках и формальная схема.
- Стандартные request/response, bidirectional streaming, metadata и status primitives.
- Один семантический service/API может использоваться в обоих deployments.
- Упрощается exact framing и message boundary; меньше самодельного протокола.

### Риски и условия

- Generated code и toolchain могут быть барьером для модулей на редких языках или для написания минимальной реализации вручную.
- Protobuf wire compatibility не задаёт compatibility всей capability descriptor semantics, cancellation race, unknown outcome, routing permissions и runtime lifecycle — это всё равно надо нормативно описать.
- Нужно проверить доступность UDS для выбранных gRPC implementations и поведение graceful shutdown/process cleanup.
- gRPC status codes не заменяют единый прикладной error taxonomy.
- Bidirectional stream может усложнить один multiplexed connection: требуется закрепить stream ownership, per-call correlation, per-call cancel и backpressure.

## 5. Вариант B: stdio + remote WebSocket/TLS

### Преимущества

- Child process lifecycle прост и естественен: router владеет stdin/stdout и может наблюдать exit status.
- JSON frames читаемы без generated SDK; mock modules просто писать на многих языках.
- Remote WebSocket доступен широко и поддерживает двунаправленный поток.

### Риски

- Локальная и удалённая стороны имеют разные transport binding/framing, больше случаев расхождения и conformance costs.
- JSON Schema/library variation создаёт сложности deterministic validation и evolution.
- WebSocket сам по себе не задаёт RPC concurrency, cancellation, backpressure policy или terminal semantics.
- Media требует двоичных attachments или отдельного data path; JSON payload не должен без ограничений содержать base64.

## 6. Вариант C: собственный envelope

Имеет смысл только если исследование покажет, что ни gRPC/IDL, ни JSON-RPC не дают нужной поверхности без тяжёлых несогласованных расширений. Для честного выбора потребуется специфицировать и тестировать framing, unknown fields, correlation, versioning, cancel, streams, resource limits и межъязыковые SDK самостоятельно. На данном этапе преимуществ, перевешивающих этот объём, не установлено.

## 7. Предварительная рекомендация

**Кандидат для прототипирования и дальнейшего выбора: A — protobuf/gRPC semantics/service с local UDS и remote TLS/TCP.** Это рекомендация для проверки, не утверждённое решение. Она лучше всего удовлетворяет цель одной общей local/remote семантики и межъязыкового контракта, если UDS поддержан в выбранных языковых библиотеках.

До фиксации необходимо выполнить targeted feasibility check:

1. Составить небольшой service schema с handshake, unary invoke, event/result stream, cancel, route_request и child runtime create/result.
2. Написать минимальный mock-модуль минимум на двух не-Rust языках, используя официальный/распространённый codegen.
3. Запустить один mock как Linux child с UDS и один как remote TLS server.
4. Проверить multiplexed interleaving, cancel/result race, disconnect unknown outcome, backpressure и shutdown.
5. Оценить, можно ли без Rust SDK реализовать protocol client разумного размера.
6. Отдельно проверить media: bounded inline bytes и stream/reference; не считать protobuf transport самим по себе решением blob lifecycle.

Если UDS или lightweight SDK оказываются недоступными/неприемлемыми, сравнить stdio+remote binding как fallback. Не строить полноценный router prototype: достаточно изолированного mock/framing feasibility harness после замораживания сценариев.

## 8. Payload schema: отдельный предварительный выбор

### P1: Protobuf для control и payload schemas

Плюсы: типизированность, evolution rules и generated SDK в одном toolchain. Минусы: каждое operation schema требует versioned IDL/registry workflow; arbitrary module-defined dynamic schemas менее удобны.

### P2: Protobuf control, JSON Schema payload descriptor

Плюсы: стабильное компактное control plane; capability payload можно описывать динамически в descriptor без общей codegen registry. Минусы: JSON Schema subset/dialect/validator behavior нужно сузить; payload менее типизирован в SDK.

### P3: JSON-RPC + JSON Schema

Плюсы: вручную реализуемо и inspectable. Минусы: независимый от JSON-RPC lifecycle/stream/cancel protocol требует существенных extensions; крупные данные отдельны.

**Предварительная рекомендация:** проверить P2 для универсальной системы с независимо добавляемыми модулями: фиксированный Protobuf control envelope/service, динамический JSON Schema subset для capability payload, typed bounded media descriptors/stream handles. Прежде чем выбирать, зафиксировать strict schema profile (dialect, refs, recursion, formats, unknown fields, max depth/size) и fixtures. Если модули всегда поставляются вместе со schema IDL/codegen, P1 может быть лучше.

## 9. Открытые вопросы для дальнейшей спецификации

1. Разрешить ли generated SDK как основной путь интеграции, или требуется легко реализуемая вручную wire-спецификация.
2. Обязателен ли один binding local/remote либо проще поддерживать stdio + отдельный remote binding.
3. Принимаются ли UDS для local IPC и какие process launch/readiness rules нужны.
4. Protobuf dynamic payload schemas или JSON Schema subset поверх protobuf control.
5. Какие language targets обязательно включить в feasibility matrix.
6. Нужен ли server-streaming, bidirectional streaming или достаточно unary request + event stream control.
7. Media transfer binding должен быть тем же HTTP/2 stream или отдельным opaque transfer API.
