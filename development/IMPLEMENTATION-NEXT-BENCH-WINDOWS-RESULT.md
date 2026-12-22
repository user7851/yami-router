# RouterLink Next: Windows, шаг 5

Исходный кандидат `351fa37`, точное измеряемое дерево `f00e4d0ce465b00ae693abca31856e8ac985bd00`. Отдельный коммит меняет только benchmark-драйвер: ждёт правую границу окна публикаций и по `--setup-output` сохраняет операции подготовки и прогрева, в том числе при раннем выходе. Сверены v2 `Hello`/`Ready`, `Activate`/presence, подписка и `PublishAck`/`Delivery`, JSON state read/write, multipart `UploadPart`/`ResultPart` и timestamps наблюдателя. P0 сеет S/M/L без state-трафика в измеряемом окне, RP проверяет версию A, RWP — целую A либо B; shared использует один `Peer` для publisher/reader/writer и отдельный для подписчика. Scalar проверяется отдельно от основной матрицы.

## План и артефакты

Один release `yami-router.exe` с `-C target-feature=+crt-static`, target `x86_64-pc-windows-msvc`, и wheel из архива точного коммита, установленный в изолированный venv. Windows loopback TCP, штатные bootstrap, managed credentials и завершение по EOF, без gRPC compression. Параметр `result_part_bytes` совпадает с клиентской целью `--part-bytes`, верхняя цель учитывает полный protobuf-конверт. Новый router и клиент на каждый повтор; подготовка вне timed участка.

Полная заявка: **216 ячеек-повторов**, шесть размеров × 12 сочетаний × три повтора. Seed 42: первый перемешанный блок покрывает P0 и R0/RP/RWP на S для всех размеров, второй перемешанный блок — остальные ячейки (включая M/L и shared M/L). R0 — 20/200 операций; loaded — 1000/3000 слотов по 10 мс, дедлайн операции 10 секунд и 1024 pending publish. Сокращённый preflight хранится отдельно и исключён из сравнения. До старта зафиксированы пороги migration gate: ноль ошибок/потерь, p99 delivery каждого повтора ≤ `max(2 × p99 P0, p99 P0 + 5 мс)` того же размера и номера повтора, рост sampled working set роутера в L/RWP ≤256 МиБ, цель p99 S/R0 ≤1 с. p99 чтения с pooled `n < 100` помечается как недостаточно подтверждённый.

Устойчивый каталог вне source repo: `E:/yami-side-work/next-bench-evidence/windows-351fa37-f00e4d0/`. В нём лежат запуск `start.ps1`, host, platform/corpus manifest, полный план `matrix/manifest.json`, журнал статусов `matrix/status.jsonl` и каталоги повторов с sanitized argv, сырыми ops/mem, setup evidence, диагностикой и журналом standalone. `summarize_windows_matrix.py` использует штатный summarizer и сохраняет per-repeat/pooled и проверку бюджетов; пропущенные повторы отмечаются как `not_run`. В Git — этот компактный отчёт.

## Промежуточный результат

Windows 11 x64 build 26100, Ryzen 7 8840U (16 логических CPU), 13 756 272 640 байт RAM, Rust 1.100.1, Python 3.14.7, yami 0.1.1, grpcio 1.81.1, protobuf 6.33.5. Отдельный физический хост не резервировался; сборка закончилась до измерений. Восемь тестов драйвера прошли. На штатном бинарнике прошли шесть preflight: P0/S, R0/S, RP/S, RWP/S, RWP/M shared и scalar/L на верхнем контроле. Первая полная ячейка (№1: 1 МиБ, R0/S, повтор 1) прошла; p99 полного чтения 62,6 мс. Это снимок продолжающегося фонового прогона, актуальные статусы — во внешнем evidence.

| Артефакт | SHA-256 |
| --- | --- |
| `yami-router.exe` | `aaa72e499010ad43afdc3f43f18f43440e1555050aaad1a01b2ff222a269e2a8` |
| wheel | `c4e2c13bee92724328e09b0c71bcb49fedfe909529578398f98f480c56d7d9c4` |
| corpus manifest | `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615` |

## Подтверждённое пересечение на хосте и план повтора

15 декабря 2026, **14:39:16–14:44:19 UTC**: подтверждён параллельный независимый Windows gate на том же хосте. По timestamps запусков это ровно **№13–21**. №12 завершился в 14:38:53 UTC, №22 стартовал в 14:44:28 UTC. Дополнительные хвосты сборки не подтверждены. Матрица не останавливалась.

| № | Цель, байт | Нагрузка/профиль | Повтор |
| ---: | ---: | --- | ---: |
| 13 | 65536 | RP/S | 1 |
| 14 | 8388608 | R0/S | 3 |
| 15 | 2097152 | P0/S | 3 |
| 16 | 65536 | P0/S | 3 |
| 17 | 1048576 | P0/S | 3 |
| 18 | 2097152 | RP/S | 3 |
| 19 | 262144 | RWP/S | 1 |
| 20 | 2097152 | R0/S | 1 |
| 21 | 8388608 | RWP/S | 1 |

Оригинальные status/JSONL сохранены. В `matrix/exclusions.json` эти девять повторов исключены из выбора default; сводка не берёт их latency, память или P0 baseline. Координатор подтвердил приоритет benchmark: joined Windows gate и живой Windows F отложены до завершения replacement и очистки. В очередь поставлен повтор ровно этих номеров на `f00e4d0`, с прежними seed, режимами, размерами, номерами повторов и окнами. Очередь ждёт завершения и очистки основной матрицы, затем проверяет локальные процессы сборки по именам и при наличии активной сборки блокирует старт. Новый запуск сохраняется в `replacement-13-21-*` отдельно; подключение к чистой сводке описано во внешнем `README.md`.

## F, точные границы и область выводов

F не входит в latency-матрицу. Для полного F нужен отдельный live harness, удерживающий транспорт после первой части при том же standalone bootstrap: M/L на всех размерах, малый publish с подтверждённой доставкой до освобождения барьера, также в shared Connect, оборванный upload и старый хэш из нового reader, затем commit и новый хэш, активный read-снимок при конкурентной записи. У верхнего контроля M/L остаются multipart. Сценарии выбранного default (slow reader, 100 разрывов с памятью и scalar) зависят от выбора после обеих платформ. Обычный `Peer` выполняет upload и сборку результата автоматически; одного наблюдателя `StateTraffic` недостаточно для воспроизводимой паузы. Не считать паузу только в обработке JSON доказательством блокировки транспорта.

Существующие проверки для сверки сценариев, **со встроенным тестовым listener**:

```powershell
cargo test --release --locked --offline -p yami-router multipart_commit_abort_and_read_consistency_with_small_commands
cargo test --release --locked --offline -p yami-router frame_limits_use_full_protobuf_in_both_directions
```

Standalone probe `& $py -B development/tooling/check_next_result_parts.py $routerBinary` проверяет штатный bootstrap, скаляр больше 8 МиБ и cap-aware ответ, но не F и не все `8 МиБ − 1 / ровно / + 1` в обоих направлениях. Linux VM не входит в этот срез. Общий default по Windows не выбирается.

## Final Windows results

- Original: 216/216 attempts (driver_failed: 8; ok: 208). Original ordinals 13–21 remain excluded and unchanged.
- Replacement: 9/9 attempts (ok: 9) in `replacement-13-21-20261215-171454/` under the Windows evidence directory, with the same source, plan parameters and corpus. The replacement `manifest.json` records `grpcio 1.81.1` and `protobuf 6.33.5`, matching the original benchmark. Replacement router SHA-256: `920d22e7a35ea05f6cb567b682fe121d46c2266966f3d5d4c2b66e30ed08a511`; wheel SHA-256: `586fa57107e4b49b49a67d10896f3fac3499f0b91e06d482076283192362f9cd`. Both run-specific scratch cleanup markers confirmed.
- Combined evidence (one eligible attempt per original ordinal): driver_failed: 8; ok: 208. Valid load failures remain part of the result. No infrastructure or JSONL validation failures were reported.
- Among eligible successful repeats, budget misses: delivery relative to same-size/repeat P0: 136; L/RWP router working-set growth: 0; S/R0 p99 objective: 0. Pooled read populations below 100: 2. Check the machine-readable assessment for unavailable comparisons, including unsuccessful baselines.
- After session restoration, the original host and replacement queue were still running; no duplicate jobs were started. Windows benchmark execution and cleanup are complete; joined Windows gate and standalone F can use the host again in coordinated order. This does not close F or select a default.

| Ordinal | Part bytes | Load/profile | Shared | Repeat | Recorded errors |
| ---: | ---: | --- | --- | ---: | --- |
| 33 | 8388608 | RWP/L | True | 2 | measured:write:lost=1, measured:read:disconnect=1, measured:publish_ack:lost=76, measured:publish_ack:disconnect=2390, measured:publish_delivery:disconnect=2388, measured:publish_ack:rejected=6, measured:publish_delivery:timeout=27 |
| 74 | 8388608 | RWP/L | False | 1 | measured:publish_delivery:timeout=536, measured:publish_ack:timeout=535, measured:publish_ack:not_sent=118, measured:publish_delivery:not_sent=118, measured:unmatched=536 |
| 91 | 4194304 | RWP/L | False | 1 | measured:publish_ack:disconnect=796, measured:publish_delivery:disconnect=305, measured:publish_ack:lost=88, measured:publish_delivery:timeout=530, measured:publish_ack:rejected=1 |
| 139 | 8388608 | RWP/M | False | 3 | measured:publish_ack:timeout=1073, measured:publish_delivery:timeout=1073, measured:publish_ack:not_sent=283, measured:publish_delivery:not_sent=283, measured:unmatched=1073 |
| 157 | 8388608 | RWP/L | False | 3 | measured:publish_ack:timeout=1046, measured:publish_delivery:timeout=1046, measured:publish_ack:not_sent=552, measured:publish_delivery:not_sent=552, measured:unmatched=1046 |
| 160 | 8388608 | RWP/L | False | 2 | measured:publish_delivery:timeout=1196, measured:publish_ack:timeout=1195, measured:publish_ack:not_sent=899, measured:publish_delivery:not_sent=899, measured:unmatched=1195 |
| 161 | 8388608 | RWP/M | False | 1 | measured:publish_delivery:timeout=1103, measured:publish_ack:timeout=1100, measured:publish_ack:not_sent=847, measured:publish_delivery:not_sent=847, measured:unmatched=1101 |
| 193 | 8388608 | RWP/M | False | 2 | measured:publish_ack:timeout=1253, measured:publish_delivery:timeout=1252, measured:publish_ack:not_sent=596, measured:publish_delivery:not_sent=596, measured:unmatched=1251 |
