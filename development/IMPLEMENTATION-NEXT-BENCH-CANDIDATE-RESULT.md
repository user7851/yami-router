# RouterLink Next: benchmark на standalone-кандидате `2409168`

Worktree `E:/yami-side-work/next-bench-check-2409168`, исходное дерево `2409168`. Драйвер, Peer и production listener взяты из этой ревизии. Этот срез проверяет возможность прогона, а не выбирает новый default.

Ограничение на размер сервера ниже относится к `2409168`. Для ревизий с opt-in `result_part_bytes` применяйте [обновлённые инструкции запуска](IMPLEMENTATION-NEXT-BENCH-RESULT-PARTS.md).

## Результат Windows sanity

Четыре прогона через штатный bootstrap и живой production Next listener на Windows x64, loopback TCP. Python 3.14.7, wheel `yami==0.1.1` с `grpcio==1.81.1` и `protobuf==6.33.5`, импорт из venv подтверждён. Во всех прогонах драйвер и роутер вышли с кодом `0`, последний action — `router.stop`. Все измеряемые операции `ok`; summarizer принял каждый JSONL. Для PID клиента и роутера получены `idle`, `sample`, `drain`.

| Сценарий | Клиент / сервер, КиБ | Клиентских кадров на write¹ | Макс. write-кадр, байт | `ResultPart` на read | Макс. read-кадр ответа, байт | `wire_bytes` write / read² |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| R0/S, три чтения после одного прогрева | 64 / 64 | — | — | 65 | 65 548 | — / 4 195 188 |
| Scalar/L, один write + read, значение >8 МиБ | 64 / 64 | 146 | 65 549 | 145 | 65 549 | 9 439 069 / 9 439 050 |
| Scalar/L, один write + read, значение >8 МиБ | 256 / 64 | 38 | 262 156 | 145 | 65 549 | 9 437 756 / 9 439 050 |
| Scalar/L, один write + read, значение >8 МиБ | 1024 / 64 | 11 | 1 048 588 | 145 | 65 549 | 9 437 432 / 9 439 050 |

¹ Включая начальный `StateWrite`: частей upload соответственно 145, 37 и 10. ² Сумма байтов protobuf запроса и ответа, без HTTP/2/gRPC framing. Серверные кадры больше 65 536 байт на размер конверта; неизменные число кадров и объём ответа подтверждают, что клиентский параметр не переключает сервер. По этим коротким сериям нельзя сравнивать задержки, лимиты памяти или выбирать default. P0/RP/RWP, F с барьерами, граничные сценарии и Linux здесь не запускались.

```text
5c51f8579753f3acef8496b2f31e59876ef1b656e814da6e4efa8b8a9dd2a256  yami-router.exe
6ddaf25111cab4a2039fc0dee5e02fef660be52d36e15e918fa2b6899d18a333  yami-0.1.1-py3-none-any.whl
df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615  corpus/manifest.json
```

Отдельные `TEMP`/`TMP`, `CARGO_HOME` (с копией локальных `registry/index` и `registry/cache`), `CARGO_TARGET_DIR`, `UV_CACHE_DIR`, `PIP_CACHE_DIR`, venv, корпус, журналы и метрики находились в уникальном scratch под `%LOCALAPPDATA%/Temp/opencode`. Очистка ограничена этим каталогом через `finally`; отсутствие каталога после завершения подтверждено.

## Что требуется для выбора размера

| Цель полезной части | Клиент: `--part-bytes` | Серверный `ResultPart` на `2409168` |
| --- | ---: | --- |
| 64 КиБ | `65536` | `65536`, встроенный default |
| 256 КиБ | `262144` | Настройки нет; остаётся `65536` |
| 1024 КиБ | `1048576` | Настройки нет; остаётся `65536` |

Узкая точка: [`service.rs`](../crates/yami-router/src/service.rs) разбирает `Bootstrap` с `deny_unknown_fields` и вызывает `NextRouter::bootstrap(owner, token, access)` без размера. [`NextRouter::bootstrap`](../crates/yami-router/src/next_connect.rs) всегда передаёт `DEFAULT_PART_BYTES = 64 * 1024` во внутренний `NextRouter::new`. В [`connection.rs`](../crates/yami-router/src/next_connect/connection.rs) `ResultParts::next` берёт этот размер и при необходимости уменьшает его, чтобы весь protobuf-конверт уложился в 8 МиБ. Test-only listener может выбрать другой размер через `new`; это не конфигурация standalone. Параметр драйвера задаёт только клиентскую нарезку multipart upload; inline write, который помещается в один protobuf-кадр, не дробится.

Для сравнения нужен согласованный способ передать целевой `result_part_bytes` из standalone startup в `NextRouter::new`, сохранив default 65536 и существующую проверку полного конверта. Достаточны отдельные benchmark-сборки с единственным отличием в значении этой константы либо узкая проверяемая настройка startup; публичный CLI-флаг не нужен. Здесь ни один вариант не внесён. Для каждого запуска фиксировать **два** размера, SHA бинарника и фактические кадры; поле `part_bytes` в JSONL — только клиентская цель. Асимметричные пробы хранить отдельно от симметричных ячеек.

## Воспроизведение Windows sanity

1. Из архива `git archive 2409168` собрать `cargo build --release --locked --offline -p yami-router`. Собрать `uv build --wheel`, установить этот wheel в новый venv с `grpcio==1.81.1` и `protobuf==6.33.5`; проверить импорт `yami.client_next` из venv в режиме `-I`. Запустить `python -IB development/tooling/generate_next_bench_corpus.py --output-dir <corpus>`.
2. Для каждой команды запустить свежий release `yami-router.exe`, с stdin/stdout host-каналами. Передать одну строку JSON с абсолютным `journal`, `owner: "bench"`, свежим случайным `token` и `modules: {}`. Держать stdin открытым, прочитать `ready 127.0.0.1:<port>`. В окружение **только** дочернего драйвера передать `YAMI_BENCH_READER_PARTICIPANT=bench` и `YAMI_BENCH_READER_TOKEN` с тем же токеном. Endpoint и PID взять у этого процесса, не из другого listener. После выхода драйвера закрыть stdin и дождаться кода `0` и финального `router.stop`.
3. Общая команда для одной ячейки (`$py` — интерпретатор venv; пути к артефактам абсолютные):

```powershell
& $py -B development/tooling/run_next_bench.py --endpoint $endpoint --router-pid $routerPid `
  --router-binary $routerBinary --package-artifact $wheel --corpus $corpus --seed `
  --load $load --profile $profile --part-bytes $clientBytes --variant sanity `
  --repeat 1 --order-seed 42 --warmup $warmup --count $count --output $metrics
& $py -IB development/tooling/summarize_next_bench_metrics.py $metrics
```

Выполнить `R0 S` с `65536`, `warmup=1`, `count=3`; затем `scalar L` с `65536`, `262144`, `1048576`, каждый с `warmup=0`, `count=1`. У каждой ячейки свой файл JSONL; сохранять вывод summarizer отдельно.

## Полная матрица на каждой ОС

См. [migration gate](IMPLEMENTATION-NEXT-MIGRATION-GATE.md). Перед сериями зафиксировать thresholds, одинаковый корпус и версии зависимостей, CPU/vCPU/RAM, OS, toolchain/flags и no compression. Использовать release-конфигурацию поставки, отдельную машину или выделенную VM без параллельной сборки. Windows — loopback TCP и закрытие bootstrap stdin; Linux — короткий абсолютный путь `socket` в bootstrap (`unix:/…` для клиента), закрытие bootstrap stdin после отправки и SIGTERM своему роутеру при завершении. Для каждой ячейки — новые процессы, локальный журнал и отдельные артефакты; Linux VM требует предварительного разрешения.

Для R0 и scalar достаточно owner-роли. Для loaded-режимов у `run_next_bench.py` должны быть разные live credentials для каждой используемой роли. В production bootstrap перечислить managed-модули и их команды: роутер сам генерирует их credentials и выдаёт `YAMI_PARTICIPANT` / `YAMI_TOKEN` дочерним процессам. Внешний host должен собрать их через приватный локальный канал от собственных живых managed-процессов и передать агрегированному дочернему драйверу в `YAMI_BENCH_<ROLE>_PARTICIPANT` / `YAMI_BENCH_<ROLE>_TOKEN`. Не завершать managed-процессы до конца ячейки: супервизор отзывает credential на exit. Не передавать токены в args, журналы или manifest. Роли: P0 — `PUBLISHER`, `SUBSCRIBER`, `WRITER`; RP/RWP separate — дополнительно `READER`; RWP shared — `SHARED`, `SUBSCRIBER`. `PUBLISHER`/`SHARED` получают grant publish, `SUBSCRIBER` — subscribe на `{"next_bench":{"sample":true}}`. Драйвер сам подтверждает подписку, активирует роли и подготавливает дерево до замера. Для этого среза managed role host не запускался.

Сформировать список `(server_part_bytes, load, profile, shared, repeat)` и перемешать весь список `random.Random(42).shuffle(cells)` отдельно для каждой ОС. Включить `repeat=1,2,3` для каждой комбинации:

| На каждый симметричный размер | Профили | Флаги и окна |
| --- | --- | --- |
| P0 | S (служебная метка; предзагрузка всех S/M/L) | `--load P0 --profile S`, 1000/3000 слотов |
| R0 | S, M, L | `--load R0 --profile <S/M/L>`, 20/200 чтений |
| RP | S, M, L | `--load RP --profile <S/M/L>`, 1000/3000 слотов |
| RWP separate | S, M, L | `--load RWP --profile <S/M/L>`, 1000/3000 слотов |
| RWP shared | M, L | `--load RWP --profile <M/L> --shared`, 1000/3000 слотов |

Генерация расписания для хоста (на текущем кандидате задать `sizes = (65536,)`):

```python
import json
import random

sizes = (65536, 262144, 1048576, 2097152, 4194304, 8388608)
loads = [("P0", "S", False)]
loads += [(load, profile, False) for load in ("R0", "RP", "RWP") for profile in "SML"]
loads += [("RWP", profile, True) for profile in "ML"]
cells = [(size, load, profile, shared, repeat)
         for size in sizes for load, profile, shared in loads for repeat in (1, 2, 3)]
random.Random(42).shuffle(cells)
print(json.dumps(cells, indent=2))
```

Использовать ту же команду, что выше, с `--variant candidate`, `--repeat <n>`, `--order-seed 42`, `--part-bytes <server_part_bytes>` и **без** коротких `--count`/`--warmup`. Для 64/256/1024 КиБ это 108 ячеек-повторов на ОС; полный gate дополнительно включает `2097152`, `4194304` и верхний контроль `8388608` как цель с обрезкой по полному конверту. Шесть размеров дают 216 ячеек-повторов на ОС. Сейчас для симметричных запусков доступен только первый размер. Для сводки объединить JSONL успешных **и неуспешных** измеряемых повторов в один UTF-8 JSONL по платформе и эксперименту (одна строка `run` на ключ ячейки и повтор), затем `python -IB development/tooling/summarize_next_bench_metrics.py <combined.jsonl>`. Отдельно зафиксировать сбои подготовки/прогрева, если JSONL не создан. Сохранять per-repeat и pooled, ошибки, throughput, tail latency и семплы памяти; p99 чтения с выборкой <100 помечать либо одинаково расширять окна вариантов и P0.

F и `boundary` — отдельные детерминированные проверки, не флаги текущего драйвера. После сверки фактических размеров на standalone: M/L на каждом размере с барьером после первой части, публикацией до снятия барьера, разрывом upload до commit и read-снимком при конкурентном обновлении; на выбранном default также медленный reader, 100 повторов с разрывом и `--load scalar --profile L` с тем же размером. Отдельно проверить 8 МиБ − 1 / ровно 8 МиБ / 8 МиБ + 1 **полного protobuf** в обоих направлениях. Rust-тесты `multipart_commit_abort_and_read_consistency_with_small_commands` и `frame_limits_use_full_protobuf_in_both_directions` дают ориентир для обвязки, однако их встроенный listener нельзя засчитать как standalone gate. Для F и границ перцентили не считать.
