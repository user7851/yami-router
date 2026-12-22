# RouterLink Next: настройка размера части ответа для benchmark

Срез от `c921c7d`. Владелец standalone-процесса может задать `result_part_bytes` целым числом байтов в верхнем уровне стартового JSON (в той же строке, что `journal`, `owner`, `token` и `modules`). Пример изменения bootstrap в dev-host:

```python
bootstrap["result_part_bytes"] = server_part_bytes
```

Поле можно опустить: default остаётся **65 536 байт**. Допустимы целые от `1` до `8388608` включительно. `0` и превышение лимита отклоняются до `ready`; отрицательные значения, строки и `null` не соответствуют типу JSON-поля. Параметр принадлежит bootstrap владельца, действует на весь экземпляр до остановки и не меняется по RPC. Обычные профили, CLI и IDL прежние.

## Команды для замеров

1. Собрать один release-бинарник с этой настройкой. Для каждой ячейки запустить свежий процесс с соответствующим `result_part_bytes`, используя [bootstrap и расписание матрицы](IMPLEMENTATION-NEXT-BENCH-CANDIDATE-RESULT.md#полная-матрица-на-каждой-ос) со списком `sizes` из всех шести значений ниже. Тот же бинарник поддерживает все цели:

   | Цель | `result_part_bytes` сервера и `--part-bytes` клиента |
   | --- | ---: |
   | 64 КиБ | 65536 |
   | 256 КиБ | 262144 |
   | 1 МиБ | 1048576 |
   | 2 МиБ | 2097152 |
   | 4 МиБ | 4194304 |
   | Верхний контроль | 8388608 |

2. Согласовать клиентскую нарезку multipart upload с серверной целью, например (PowerShell, `$py` — venv с установленным wheel, переменные endpoint/PID получены от того же запущенного процесса):

   ```powershell
   & $py -B development/tooling/run_next_bench.py --endpoint $endpoint --router-pid $routerPid `
     --router-binary $routerBinary --package-artifact $wheel --corpus $corpus --seed `
     --load R0 --profile S --part-bytes $serverPartBytes --variant candidate `
     --repeat $repeat --order-seed 42 --output $metrics
   & $py -IB development/tooling/summarize_next_bench_metrics.py $metrics
   ```

3. В manifest записывать оба целевых размера и SHA бинарника. В JSONL `part_bytes` — клиентская цель; `result_frame_bytes` — фактический размер полного ответа в protobuf-байтах. В частности, `8388608` — верхняя **цель**, а не допустимый размер полезных данных поверх заголовков: `ResultParts::next` использует существующий расчёт размера полного protobuf с текущими `request_id`, индексом и флагом `last` и при необходимости обрезает полезную часть. Прочие размеры тоже измеряются с конвертом. Inline upload, который целиком помещается в один кадр, клиентским параметром не дробится.

## Короткая проверка Windows

Из корня checkout, с release-бинарником и wheel этой ревизии, установленным в venv с `grpcio==1.81.1` и `protobuf==6.33.5`:

```powershell
cargo fmt --all --check
cargo build --release --locked --offline -p yami-router
& $py -B development/tooling/check_next_result_parts.py $routerBinary
cargo test --release --locked --offline -p yami-router
```

Проверка запускает реальный loopback listener через bootstrap, записывает скаляр 9 МиБ, читает его обратно и сверяет содержимое. Она считает `ResultPart` и измеряет каждый полный protobuf-кадр через наблюдатель benchmark-драйвера. Для каждого валидного запуска ожидаются код `0` и финальный `router.stop`. Невалидные bootstrap не должны создавать журнал или выдавать `ready`.

Фактический результат на Windows x64, Python 3.14.7, установленный `yami==0.1.1`:

| `result_part_bytes` в bootstrap | Частей ответа | Максимальный protobuf-кадр | Завершение |
| --- | ---: | ---: | --- |
| Опущено (64 КиБ) | 145 | 65 549 байт | Код `0`, `router.stop` |
| `8388608` (верхний контроль) | 2 | 8 388 608 байт | Код `0`, `router.stop` |

`0`, `-1`, `8388609` и строка `"65536"` отклонены до готовности и открытия журнала. `cargo fmt --all --check`, release-сборка и все 50 тестов `yami-router` прошли. SHA-256 бинарника: `4bab5cdc26a325749c563fc355bc59d83631b95e6fbac5906ecfa42f531532ee`; wheel: `8d7cde00999026ee098ba577a7195e6a4d9cda4017cec7320d02144edd155c1a`. Это проверка двух конфигураций и границы кадра. Полная матрица и Linux VM не запускались.

Сборка и проверка выполнялись с отдельными `TEMP`/`TMP`, `CARGO_HOME`, `CARGO_TARGET_DIR`, `UV_CACHE_DIR`, `PIP_CACHE_DIR` и venv под уникальным scratch. Каталоги удалены через `finally` после успешного прогона и после предварительной остановки на `cargo fmt --check`; отсутствие обоих scratch подтверждено.
