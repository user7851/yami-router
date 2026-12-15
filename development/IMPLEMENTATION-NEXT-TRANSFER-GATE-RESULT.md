# RouterLink Next: standalone harness для F и границы кадра

База `a84af4e76c28c94ed8dcd45105da832eaea99fcd`, отдельный worktree `E:/yami-side-work/next-f-harness-a84af4e`. Готов dev-only [`check_next_transfer_gate.py`](tooling/check_next_transfer_gate.py). Он запускает уже собранный standalone RouterLink через штатный bootstrap, использует установленный `yami` той же ревизии и не подключён к CI, release или драйверу замеров.

## Проверки

| Проверка | Критерий |
| --- | --- |
| Upload, abort / commit | После первого непоследнего `UploadPart` тот же Connect отправляет малую publication. Без `last` harness ждёт `PublishAck` и подтверждение фактической доставки от отдельного управляемого `Peer`. Для abort он закрывает send-side и дожидается EOF; новый `Peer` сверяет хэш A. Для commit он посылает остаток, ждёт успешный результат записи и новым `Peer` сверяет хэш B. Обе операции используют документ больше 8 MiB. |
| Read, interleave / snapshot | После первого непоследнего `ResultPart` harness приостанавливает чтение и публикует через тот же Connect. Отдельный `Peer` подтверждает доставку и записывает A. После снятия барьера harness требует `Delivery` на самом читающем Connect **до** `last`, проверяет индексы и хэш B всего удержанного результата; новый `Peer` читает A. |
| Client → server | Inline `StateWrite` с полным protobuf-конвертом 8 388 607 и 8 388 608 байт должен успешно записать значение; 8 388 609 байт должен завершить RPC с `OUT_OF_RANGE`. Новый `Peer` проверяет, что осталось значение из второго принятого кадра. |
| Server → client | Подбирается допустимый `Publish`, из которого получилась бы `Delivery` каждого из тех же трёх размеров. Для первых двух проверяется длина **сырых** protobuf-байтов из gRPC, содержимое, поколение и ack. Для третьего ожидается коррелированный `FRAME_TOO_LARGE`: сервер отвергает команду до отправки oversized-кадра. Успешный multipart >8 MiB — отдельная проверка F. |

Использованы fixture/хэши из `run_next_bench.py`, wire-последовательности из `multipart_commit_abort_and_read_consistency_with_small_commands` и `frame_limits_use_full_protobuf_in_both_directions`, и публичный `yami.client.Peer` для независимых наблюдений, загрузки и readback. Ручной stub ограничен framing и sequencing; стандартный `Peer` сам дренирует read и посылает upload, а также не даёт передать искусственно oversized protobuf. Лимит gRPC у stub поднят на один байт, чтобы проверялся сервер, без учёта 5-байтового gRPC header и HTTP/2 framing.

**Граница read-барьера:** публичный клиентский API не даёт остановить сервер сразу после первой части. Пауза не вызывает новые `read()` на stub, но gRPC/HTTP/2 могут успеть буферизовать результат до завершения конкурентной записи. Порядок `Delivery` перед `last` проверяется по полученным заголовкам кадров; это не доказательство, что сервер ещё сериализовал результат в момент commit. Если `last` уже оказался перед `Delivery` (в том числе при крупной части), случай падает; результат не заменяется искусственной задержкой на сервере. `--slow-reader-ms` — отдельный контроль после барьера, не измерение latency. Скрипт выполняет один случай за запуск, без p99 и без endurance-серии из 100 разрывов.

## Воспроизведение после освобождения машины

Использовать release executable и wheel одной ревизии. Запускать из установленного wheel без `PYTHONPATH` на исходники. `$scratch` ниже — новый приватный каталог владельца проверки с коротким путём на Linux; `$router` и `$python` — пути к бинарнику и Python из venv. Не указывать активный каталог измерений.

```powershell
$tool = 'development/tooling/check_next_transfer_gate.py'
$corpus = Join-Path $scratch 'corpus'
& $python -B development/tooling/generate_next_bench_corpus.py --output-dir $corpus
& $python -B $tool $router frames --scratch-parent $scratch
& $python -B $tool $router f --scratch-parent $scratch --corpus $corpus --profile M --part-bytes 65536
& $python -B $tool $router f --scratch-parent $scratch --corpus $corpus --profile L --slow-reader-ms 1
& $python -B $tool $router f --scratch-parent $scratch --corpus $corpus --profile scalar
```

Повторить `M` и `L` с целями `65536`, `262144`, `1048576`, `2097152`, `4194304` и `8388608` (последний — cap-aware, учитывает envelope). Без `--part-bytes` bootstrap использует серверный default; harness отправляет upload с целью 64 KiB. Каждый запуск ограничен таймаутом и создаёт собственный временный подкаталог для журнала, сокета и маркеров. Он завершает дочерний router по штатному контракту и убирает подкаталог также при ошибке. Созданный оператором корпус следует хранить только в его отдельном scratch и удалять вместе с ним после серии.

## Статус проверки

На Windows: `--help` из исходного Python-пакета, `ast.parse` с синтаксисом Python 3.11, точные шесть размеров сериализованного кадра, нарезка документа больше 8 MiB при шести целях и разбор multipart с синтетическим потоком прошли. `git diff --check` прошёл. Лёгкие проверки выполнялись с `-B`, без каталога корпуса и без запуска роутера. **Живой прогон, включая воспроизводимость interleave с разными размерами частей, отложен.** Сборка, Linux VM и активный benchmark scratch не использовались.
