# Windows shared RWP/L: backpressure на границе response body

Продолжение [разбора response slot](IMPLEMENTATION-NEXT-BENCH-RWP-OUTBOUND.md): отделяем переполнение малой очереди от ожидания h2 capacity и от паузы между двумя poll серверного body.

## Детерминированный A/B от `e41c9d6`

Контракт Next описан в [IMPLEMENTATION-NEXT-WIRE.md](IMPLEMENTATION-NEXT-WIRE.md): малые кадры медленного peer ограничены очередью, state выдаётся частями лениво, а начатая запись gRPC не вытесняется. При истинном переполнении peer отключается с terminal status и backlog освобождается. Любое изменение должно сохранить эти свойства и не превращать молчаливую потерю ACK в нормальное завершение.

Диагностический `bounded_burst` (`85fcc4d`, `#[ignore]`, Windows only) вручную заполняет тот же response slot и один lookahead, затем добавляет 64 малых кадра через реальный `Owner::send`. Это синхронная проверка границы очередей и `Responses`, а не модель расписания Tokio, h2 или Python. Без таймеров, порядок A/B/A/B:

| Условие перед ответом №67 | Результат в обоих повторах |
|---|---|
| Не poll `Responses`: слот + lookahead + 64 заняты | 66 приняты; №67 отвергнут; `RESOURCE_EXHAUSTED` приходит раньше буфера, следующий poll даёт EOF, peer удалён |
| Poll `Responses`, перенести lookahead и взять один кадр из малой очереди | 67 приняты и извлечены по порядку, terminal отсутствует |

Контроль показывает, что достаточно короткого burst относительно текущей доступной ёмкости, чтобы получить предусмотренное закрытие; сам по себе он не указывает причину паузы потребителя в RWP. Первая попытка fixture остановилась на проверке длины тестового токена, до A/B; исправленная серия прошла 1/1. На исходном интегрированном `e41c9d6` последовательно прошли 14/14 `cargo test --locked -p yami-router --lib next_connect -- --test-threads=1`, включая admission. Evidence: `E:/yami-side-work/next-bench-evidence/windows-rwp-shared-queue/body-e41c9d6/`.

## Транспортный срез: границы измерения

Поверх диагностического `3decf57` probe подключён только к shared Connect. Hyper 1.13.1 копируется и инструментируется внутри scratch, обычный registry и продуктовый lockfile не изменяются. `h2_poll` — вход в `PipeToSendStream::poll`, его поля — наличие отложенного DATA и назначенная ёмкость. `h2_capacity_pending` — фактический `Pending` от `SendStream::poll_capacity`; `body_poll`/`body_pending`/`body_data` — вызов gRPC body и результат; `h2_sent` — передача чанка в h2, а не отправка по TCP. Отсутствие `h2_poll` после `body_pending` отделимо от явно наблюдаемого ожидания capacity, но без отметки wake→poll не различает очередь executor, доставку wake и планирование ОС. `inbound` фиксирует уже декодированный запрос на входе драйвера, без атрибуции задержки чтения запроса к TCP или клиенту.

У Python `read_decode` содержит начало `grpc.aio` read, момент возврата байтов и момент возврата `_receive` после protobuf decode. Это не время получения bytes в C-core; интервал read может включать ожидание транспорта и планирование Python. UTC-якоря разных процессов приблизительны; request ID связывает клиентские и серверные отметки внутри shared Connect. Первый запуск `h2-body-control` завершился до нагрузки: диагностический wrapper пытался дочитать отметку для read, начатого ещё на исходном stream. В `24cd7e2` исправлена принадлежность отметки; setup-only запуск исключён из сравнения нагрузки.

## Windows shared RWP/L №74 и №131

Незачётный `h2-body-ab` (`bd1cbce`, Windows release, один shared Connect для reader/writer/publisher, отдельный subscriber, неизменные wheel/corpus и профиль L). Обе ячейки завершили 1000/1000 ACK и delivery на прогреве; ниже — следующие 1000 запланированных слотов. `submitted` означает постановку в клиентский `Peer`.

| Ячейка | Submitted / ACK / delivery в measured | Макс. sampled backlog с lookahead | Исход |
|---|---:|---:|---|
| №74, 8 MiB | 903 / 834 / 901 | 65 | `small_full`, shared ID 1934 (публикация `seq=1900`, нумерация с нуля), клиент увидел `RESOURCE_EXHAUSTED` |
| №131, 1 MiB | 1000 / 1000 / 1000 | 41 | Успех |

За 5 мс до отказа №74 драйвер принял 80 inbound и сделал 78 попыток поставить малый кадр; было 12 `slot_send`, 11 `tonic_take`, 11 DATA по 12 байт, ни одного `h2_capacity_pending`. Последний такой `Pending` был на 870,851 мс раньше. В последнем цикле Hyper вошёл без отложенного DATA, опросил пустой `Responses` и вернулся с `body_pending`. Через ~1 мкс отмечен `slot_send` ACK 1868 при sampled backlog 33. За следующие 0,108 мс до попытки ACK 1934: 33 попытки enqueue, 15 `reserve Pending` при нулевой ёмкости и наличии coop budget, без нового inbound, `h2_poll`, `body_poll` или `tonic_take`. Следовательно, финальная волна — обработка уже накопленной работы, а не 33 новых запроса во время паузы. Самая длинная завершённая задержка `slot_send → tonic_take` в последних 50 мс — 0,385 мс; `tonic_take → slot_send` при непрерывно наблюдаемом backlog — 0,028 мс.

У №131 вокруг максимума backlog был тот же порядок `body_pending → slot_send → пауза`, около 0,159 мс от последнего `slot_send` до пика, 34 попытки enqueue, без ожидания h2 capacity. Начальный backlog был 7. Такая пауза сама по себе не отличает отказ от успеха; различаются объём уже накопленной работы и остаток ёмкости. На всей трассе `h2_capacity_pending` встретился 51 раз у №74 и 777 у №131, то есть probe способен видеть этот путь и вне интересующего интервала.

Около отказа №74 клиент декодировал 11 ACK (±10 мс по приблизительному UTC-якорю), один успешно завершившийся read пересекает оценку момента отказа. Для этих ACK от возврата байтов до завершения `_receive` прошло 0,002–0,015 мс; для пяти связанных ACK №131 около пика — 0,004–0,008 мс. Нет признака длительного protobuf decode этих ACK; read-метки не позволяют исключить задержки C-core, Python scheduling или более раннее накопление inbound.

**Вывод:** в воспроизведённом отказе `Responses` не опрашивался, потому что Hyper после `body_pending` не вошёл снова в poll до заполнения очереди. В этой паузе он не ждал h2 send capacity с отложенным DATA. Трасса не измеряет отправку wake и задержку wake→poll, поэтому не устанавливает, почему задача не получила следующий poll за 0,108 мс. Наблюдение совместимо с обычным расписанием и burst поверх ограниченной очереди; дефект executor, tonic или клиентского reader не доказан. Исторические отказы №74 без body trace не получают задним числом ту же атрибуцию. Оснований для продуктового outbound-фикса нет.

В обеих ячейках `router.stop=true`, router exit 0; серверные, клиентские и публикационные буферы без пропусков. [Evidence](E:/yami-side-work/next-bench-evidence/windows-rwp-shared-queue/h2-body-ab/): `manifest.json` (SHA-256 EXE, wheel, corpus), `status.jsonl`, `h2-summary.txt`, `outbound-summary.txt`, `shared_queue-summary.txt`, `trace.sha256` (16 сверенных файлов), `cleanup.txt`. Separate и №91 в эту серию не входили.

## Положительный loopback-контроль h2 capacity

`loopback_reader_hold` (`9020106`, Windows release test, инструментированный Hyper) на двух свежих Connect последовательно послал один и тот же state read и burst из 32 publish. State — 512 KiB с частями по 128 KiB, клиентское stream window — 65 535 байт в обоих запусках. Единственное различие в нагрузке: во втором случае потребитель отложил первый `Streaming::message()` на 150 мс. В обеих ветках проверены все 32 уникальных ACK, индексы частей, весь state и штатный EOF. Это Rust/tonic loopback, отдельный от grpcio RWP.

| Клиент | Максимум `h2_capacity_pending → h2_sent` | Sampled backlog с lookahead | Декодировано |
|---|---:|---:|---|
| Читает сразу | 0,356 мс | 32 | 32 ACK, 1 state |
| Начинает читать после удержания | 156,833 мс | 31 | 32 ACK, 1 state |

В длинном интервале Hyper держал DATA: `h2_poll` с `buffered_data=1`, capacity=0, `h2_capacity_pending`, затем `h2_poll` с capacity=1 и `h2_sent`; между возвратом `Pending` и отправкой в h2 body не опрашивался. Это наблюдаемая сигнатура удержания окна, отличная от финального интервала №74 после `body_pending`. Burst ниже лимита, поэтому временная остановка потребителя не теряет ответы. [Evidence](E:/yami-side-work/next-bench-evidence/windows-rwp-shared-queue/h2-loopback-reader-final/): `source.txt`, `trace.txt`, `summary.txt`, `trace.sha256`, `cleanup.txt`; обе трассы без пропусков, scratch удалён. Две предварительные попытки остановились на ошибках диагностического fixture при сборке и при закрытии listener; в A/B они не включены.
