# Linux stock RWP/L: ограниченный срез `e24fe72`

**Все шесть ячеек валидны по операциям; все четыре RWP/L не прошли оба порога: delivery p99 и sampled RSS.** Windows timeout в separate 1 МиБ на Linux не воспроизвёлся. Stock срез подтверждает блокер по p99, ранее наблюдавшийся в `2580697`, и показывает превышение RSS в этой ревизии. Причина изменения RSS этим срезом не установлена.

Измеряемая ревизия — `e24fe72a9cbe084374320f5ad7a3539a82c0c0bc`, та же, что в Windows stock focus. В ней уже есть multipart fast path `0267813`; следующий `1dbc525` меняет только документацию. Ближайший предыдущий Linux stock срез (`2580697`) старше fast path; в локальном архиве нет готовых exact stock замеров для этих ячеек.

Шесть ячеек из Windows reference manifest (seed 42, repeat 1): P0/S separate, RWP/L separate и RWP/L shared при 64 КиБ и 1 МиБ. На Linux — локальный UDS, на Windows reference — loopback TCP. Топология ролей, размеры частей на клиенте и сервере, корпус S/M/L, прогрев 1000 слотов / 10 с, измерение 3000 слотов / 30 с, 100 publish/с, и бюджеты штатного драйвера сохранены. Один serial runner запускал свежий stock release router на ячейку в одном Linux scratch. Wheel и ELF собраны из одного непатченного `git archive`; запуск сверял `/proc/PID/exe` в каждой ячейке.

Delivery p99 — latency от запланированного слота до подтверждённой доставки среди успешных операций. Лимит считается по валидному Linux P0 того же размера: `max(2 × P0 p99, P0 p99 + 5 мс)`. RSS — штатный sampled Linux `VmRSS` router, максимум по прогреву, измерению и drain минус seeded idle, с порогом 256 МиБ для RWP/L. State throughput — успешные read/write, делённые на 30 с. Ячейка, остановленная на warmup, не имеет measured p99, RSS и throughput; её warmup-операции и первая ошибка остаются в evidence.

Исторический Windows exact `e24fe72`: валидные P0 дали 15,83 / 15,81 мс (64 КиБ / 1 МиБ). Для RWP/L separate/shared — 445,00 / 460,49 мс на 64 КиБ и 9968,04 / 1115,41 мс на 1 МиБ; результат separate 1 МиБ включает только успешные доставки из окна с timeout и `not_sent` (первая ошибка — `publish_delivery timeout`, seq 2397, +23,974 с от первого measured slot). Это ориентир для сопоставления, не Linux baseline: различаются ОС, локальный транспорт и хост.

## Linux: результаты

| Ячейка | Размер | Delivery p99 / лимит, мс | Router RSS idle → peak (Δ), МиБ | Read / write, оп/с | Первая ошибка операции |
| --- | --- | ---: | ---: | ---: | --- |
| 106 P0 | 64 КиБ | 4,57 / — | 84,43 → 84,48 (0,05) | — | нет |
| 086 RWP/L separate | 64 КиБ | 195,15 / 9,57 | 88,04 → 579,48 (491,44) | 1,33 / 1,37 | нет |
| 037 RWP/L shared | 64 КиБ | 325,43 / 9,57 | 88,01 → 443,12 (355,11) | 1,33 / 1,33 | нет |
| 104 P0 | 1 МиБ | 4,74 / — | 95,14 → 95,20 (0,06) | — | нет |
| 131 RWP/L separate | 1 МиБ | 230,08 / 9,74 | 88,86 → 571,80 (482,94) | 1,70 / 1,77 | нет |
| 186 RWP/L shared | 1 МиБ | 446,41 / 9,74 | 94,55 → 577,09 (482,54) | 1,60 / 1,67 | нет |

В каждой ячейке 1000/3000 publish ACK и столько же delivery в warmup/measurement, все `ok`, без unmatched и без ошибок read/write, все PID штатно остановлены. Первое превышение порогов в порядке запуска — `086`: 195,15 мс против 9,57 мс и +491,44 МиБ против 256 МиБ. Медианный интервал штатного RSS sampler в RWP/L — 23,06–35,40 мс, максимальный разрыв по ячейкам — 253,80–353,56 мс. Это сравнение порогов на ограниченном срезе, без вывода по полной матрице.

## Воспроизведение

Linux 6.18.66 x86_64, glibc 2.44, Python 3.14.10, `grpcio==1.81.1`, `protobuf==6.33.5`. Сборка `cargo build --offline --locked --release -p yami-router`; установленный `yami.client_next` побайтно сверен с wheel. SHA-256:

| Вход | SHA-256 |
| --- | --- |
| `git archive --format=tar e24fe72a9cbe084374320f5ad7a3539a82c0c0bc` | `0cf85fae173e7a7a11d2c2789cabb32b20af84e5b36c6eb2879bdeefdb204f83` |
| Linux stock ELF | `56c56a38db23ecc4cb79710122a00004c7bc7c39c30a4aa84deb0a9e0357a96b` |
| Linux wheel | `41b7e7188cc16b2bef0599e7b1dd0ebf9be7ec08876ba5be03dea80edcd26be3` |
| Corpus manifest | `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615` |
| Windows reference manifest | `9d7139d8f22138bc89fba7189392d774cbcbc4a374c74f5becda2b4cc037fffe` |
| Stock driver из Git blob / исполнявшийся из архива | `b1e07f0a0b754a29ec250da7cd38bd626f591401b3fb1623f1584a3aec6bbace` / `89c67b9aaea06028cdc610bf7248a6ea04c3dce7e1eceb863e542a891a0c4f27` |
| Linux host adapter | `05b520f6a6685395a344de96efcc3e1bc284798cb06fd36f062df59d390cc129` |
| Linux focus runner | `4525f36061f782d4f5351b346a58775e6e23e016ee07888b63d71d4e207eb19a` |

Копия stock driver, снятая с Linux после запуска, отличается от Git blob только CRLF/LF. [Evidence](<E:/yami-side-work/next-bench-evidence/linux-stock-e24fe72/>) содержит обе версии, setup/metrics JSONL, команды, router journal и логи. Проверен 81 файл; SHA-256 `SHA256SUMS`: `e83c17ab5d784f2d08dd5ed38ee29d718ada27db436292daeadf9032a3022b3a`. `vm-cleanup.log` подтверждает отсутствие `/tmp/yr.EQqOrEG1` после проверки процессов и UDS.

Для воспроизведения положить `source.tar`, `source.sha256`, `windows-reference.json`, `tooling/yami_stock_focus.sh`, `tooling/yami_stock_focus.py` и `tooling/run_linux_matrix.py` в корень приватного scratch. Запустить `bash yami_stock_focus.sh`, затем `venv/bin/python -B yami_stock_focus.py first` (с `LD_LIBRARY_PATH` для Linux grpcio, см. build script). `python -B tooling/yami_stock_summary.py EVIDENCE` пересчитывает сводку из сырых данных.
