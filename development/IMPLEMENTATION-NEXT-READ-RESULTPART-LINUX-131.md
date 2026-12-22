# StateRead ResultPart: проверка и Linux №131

База `6b68b234968ac624b12aaf79238d3d042d0facac`. Кандидат меняет подготовку `StateRead`: существующий serde-сериализатор заполняет отдельные буферы за один проход; успешное завершение делает весь результат доступным планировщику, который переносит буфер в `Chunk.data` после резерва writer slot. При `part_bytes < 64 КиБ` и для результатов write/delete сохранена прежняя нарезка. Контракт частей и границы описаны в [дизайне](IMPLEMENTATION-NEXT-READ-RESULTPART-DESIGN-D09B65C.md).

## Проверка перед A/B

`cargo test --offline --locked --release -p yami-router`: **56 passed**, включая три новых теста. Oracle сравнил каждый `ServerFrame::encode_to_vec()` с прежней нарезкой, проверил совпадение адреса payload-буфера при выдаче, inclusive 8 МиБ, `R−1 + 1`, точное кратное и границы varint. Тест с одноэлементным writer slot сравнил весь порядок закодированных ответов после отмены уже начатого read и подавление late completion для read, отменённого до готовности. Linux интеграционный тест multipart также прошёл. SHA исходников на runner сопоставлены с локальным code/test commit.

## Условия штатного среза

Один isolated Linux runner, последовательно base → candidate, свежий PID/UDS на плечо. Только `131`: 1 МиБ `result_part_bytes`, RWP/L separate (publisher, subscriber, reader, writer), UDS, seed 42, 100 publish/с, штатные 10 с warmup и 30 с measurement, без изменения budgets, topology и gate. Оба ELF собраны `cargo build --offline --locked --release -p yami-router` из одного exact архива; patch накладывается только после сохранения базового ELF. Оба прогона используют один wheel, venv, driver и корпус.

Linux 6.18.66 x86_64, glibc 2.44, Python 3.14.10, grpcio 1.81.1, protobuf 6.33.5. Исходный архив exact `6b68b23`: SHA-256 `19c728280c458742bc2ea7eb9040dd348058250385b72d962344e74d104fe059`. Из-за CRLF в `git archive` первая проверка применения LF-патча не прошла (`patch-crlf.log`); перед повтором были нормализованы окончания строк только в двух затронутых файлах распакованной копии. Патч и скрипт воспроизведения сохранены в evidence; wheel и уже собранный base ELF остались прежними.

| Артефакт | SHA-256 |
| --- | --- |
| Base ELF `6b68b234968ac624b12aaf79238d3d042d0facac` | `b88ac2777e66bfb9944618912d317cd34a3dc19bc73ba4287abebb1cbbd68cfc` |
| Candidate ELF `35ce14ec4790d15d75757a9a3d1fbb92376f9b75` | `d0fbf09cdd5b6eba8ead447573545ecbdcdb9db48321cd5178b443a3195f007f` |
| Наложенный патч | `3d85133863c01770858775867a80ad358aba4b67ea3a66b7b9525eb55a0ca2b2` |
| Общий wheel | `9a1075f09f45e735fdb10af663175eea796e25b3f433d98885cf4a2dc1f15b95` |
| Corpus manifest | `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615` |

Delivery p99 — по успешным доставкам от запланированного слота. RSS — непрерывная штатная выборка router `VmRSS`, максимум по прогреву, измерению и drain минус seeded idle; это выборка, не allocator capacity. State throughput — успешные операции за 30 с, включая завершение начатых в окне операций при drain. Условие сопоставимости — валидные окна, совпадение объёмов успешно завершённых публикаций и state work. Эта пара не оценивает штатный парный лимит p99: P0 в её план не входит.

## Результат: оба окна валидны, объём state work различается

| Метрика | Base | Candidate |
| --- | ---: | ---: |
| Publish ACK / delivery, warmup | 1000 / 1000 | 1000 / 1000 |
| Publish ACK / delivery, measurement | 3000 / 3000 | 3000 / 3000 |
| Delivery p99 от слота, мс | 248,27 | 251,49 |
| Read→first part p99, мс | 212,84 | 225,15 |
| Read p99 / write p99, мс | 540,12 / 718,92 | 519,34 / 682,29 |
| Read / write, warmup | 17 / 18 | 17 / 17 |
| Read / write, measurement с drain | 54 / 56 | 51 / 52 |
| Read/с / write/с | 1,80 / 1,87 | 1,70 / 1,73 |
| Read result parts / write result parts, measurement | 1782 / 56 | 1683 / 52 |
| Read wire bytes / write wire bytes, measurement | 1 811 967 354 / 1 879 078 320 | 1 711 302 501 / 1 744 858 440 |
| Router idle / sampled peak, МиБ | 98,52 / 547,93 | 109,04 / 640,60 |
| **Router sampled peak − seeded idle, МиБ** | **449,41** | **531,56** |
| Router drain RSS, МиБ | 451,09 | 575,84 |

Нет ошибок, unmatched delivery или потери запланированных публикаций; оба driver и router завершились с кодом 0. Пики RSS наблюдались на 28,20 / 27,89 с от первого измеряемого слота; медианный интервал выборки 36,88 / 35,96 мс, максимальный 272,00 / 312,44 мс. Read p99 в обоих окнах опирается менее чем на 100 операций. Размеры `wire_bytes` включают запрос и ответ.

Оба плеча превысили штатный бюджет роста RSS 256 МиБ. У кандидата наблюдался рост RSS над idle на 82,15 МиБ больше, но он завершил на три read и четыре write меньше в measurement и на один write меньше в warmup. Объём wire state work в measurement отличается на 234 884 733 байта. **Matched-work сравнения нет; эта пара не позволяет приписать разницу RSS патчу или считать его улучшением по RSS.** Повторных прогонов не было.

## Evidence и cleanup

[Evidence](<E:/yami-side-work/next-bench-evidence/linux-read-parts-6b68b23/>) содержит исходные логи, `setup.jsonl`, `metrics.jsonl`, манифесты, скрипты и проверяемую сводку. Для повторного вычисления: `python -B tooling/yami_stock_summary.py EVIDENCE`; для проверки файлов: `python -B tooling/yami_peak_manifest.py EVIDENCE --verify`.

Проверено 55 файлов; SHA-256 `SHA256SUMS`: `ed29a0002f75ba0904a410ee62428c2c5828fc728759e5286b16363a2593afc5`. На Linux перед удалением изолированного `/tmp/yr.gdHPw8cb` проверено отсутствие процессов и сокетов, привязанных к нему; после удаления проверено отсутствие самого каталога. Посторонний `/tmp/yami-shell-check` сохранён. Windows-прогонов и push не было.
