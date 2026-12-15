# RouterLink Next: драйвер замеров

База `46211d6`. Dev-only `development/tooling/run_next_bench.py` запускает одну ячейку и один повтор на установленном Next Python Peer. Поддержаны `R0` (history S/M/L), `P0` (контроль публикаций), `RP`, `RWP`, включая общий Connect reader/writer/publisher для M/L с отдельным подписчиком, и последовательный `scalar` (write/read текста из L размером >8 МиБ). Для P0/RP/RWP готовятся одни и те же три ветви; RWP чередует версии A/B, а каждое чтение сверяется с одним из двух целых значений. По умолчанию R0 выполняет 20 прогревочных и 200 измеряемых чтений; P0/RP/RWP — 1000 прогревочных и 3000 измеряемых слотов с шагом 10 мс. Измеряемые слоты не сдвигаются при backpressure, акт отправки и ack учитываются отдельно от разбора доставки. Предел — 1024 публикации в обвязке, ожидание — до 10 с от слота/начала операции. Повторов отдельных операций нет.

## Подготовка и запуск после cutover

1. На каждой платформе запустить отдельный release router штатным host/bootstrap с локальным журналом. Подготовить отдельные provisioned credentials для используемых ролей; host передаёт их только в окружении процесса драйвера в парах `YAMI_BENCH_<ROLE>_PARTICIPANT` и `YAMI_BENCH_<ROLE>_TOKEN`. Для R0/scalar нужен `READER`; P0 — `PUBLISHER`, `SUBSCRIBER`, `WRITER` (подготовка); RP/RWP — дополнительно `READER`; `--shared` — только `SHARED` и `SUBSCRIBER`. Выдать publisher/shared право publish и subscriber право subscribe на `{"next_bench":{"sample":true}}`. Все роли активируются до начала прогона. Router PID и endpoint должны принадлежать одному экземпляру; на Windows используется `127.0.0.1:<port>`, на Linux `unix:/<absolute-path>`.
2. Установить wheel со срезом драйвера/Peer и подготовить синтетический корпус. `--seed` записывает A в выделенные ветви и проверяет чтением; `--verify-prepared` требует уже загруженную A и проверяет её без записи при подготовке. Нагрузочные записи RWP/scalar выполняются в обоих режимах. Router-side размер частей задаётся внешней подготовкой; `--part-bytes` управляет client upload. Выбрать один размер для обоих направлений, сохранять фактические protobuf-размеры и отдельно записывать release build flags, ревизию, CPU/RAM и штатную конфигурацию хоста в сопроводительный manifest без credentials. Для сравнимых ячеек использовать новые процессы, одинаковые окна/корпус, три повтора и перемешанный порядок с фиксированным `--order-seed`; планирование матрицы остаётся у внешнего запускающего скрипта. Не использовать короткие `--count`/`--warmup` как результаты gate.

Пример команд из корня checkout (PowerShell; placeholders заменяются параметрами запуска, credentials в команду не включаются):

```powershell
python -B development/tooling/generate_next_bench_corpus.py --output-dir $corpus
python -B development/tooling/run_next_bench.py --endpoint $endpoint --router-pid $routerPid `
  --router-binary $routerBinary --package-artifact $wheel --corpus $corpus --seed `
  --load RWP --profile M --part-bytes 262144 --variant candidate --repeat 1 --order-seed 42 --output $metrics
python -B development/tooling/summarize_next_bench_metrics.py $metrics
```

## Что фиксируется

- JSONL `run`/`op`/`mem` принят существующим summarizer. Записываются транспорт/платформа/версии, SHA-256 переданных binary и wheel и manifest корпуса, вариант/повтор, абсолютный монотонный старт и длительность, счётчики ошибок, число result parts, размеры protobuf request/result frames и их сумма (без HTTP/2/gRPC framing). Для shared-варианта суффикс `:shared` отделяет ячейку в summarizer. Результаты не содержат endpoint, имён участников, токенов, payload или дампа окружения. Выходной файл новый; ошибки измеряемых операций сохраняются в нём и дают ненулевой exit. Ошибка подготовки, прогрева или sampling прерывает прогон.
- Закрытый opt-in hook `Peer._state_observer` отдаёт только событийный тип, request ID, длину protobuf и признак последней части. `first_ns` — первый result frame после protobuf decode, `last_part_ns` — последний до JSON decode, `elapsed_ns` — до окончания разбора, перед публикацией результата в future. Хэш сверяется позже. Hook отключён по умолчанию; вызовы и публичный API Peer прежние. Для публикации `send_ns` — смещение вызова `Peer.publish` от слота; ack не подтверждает доставку. Получатель сверяет payload и удостоверенное поколение.
- Working set/RSS снимается для PID роутера и клиента перед нагрузкой, каждые 20 мс отдельным потоком и после drain. Windows: `GetProcessMemoryInfo`; Linux: `/proc/<pid>/status`. Summarizer считает sampled peak, прирост к idle, остаток и OS lifetime HWM. Короткий пик между семплами может быть пропущен; HWM включает подготовку.

## Проверки и границы

Windows, Python 3.14.7, `grpcio==1.81.1`, `protobuf==6.33.5`, пакет установлен из копии проекта во временный venv. **51 тест и 46 подтестов прошли** на синтетических данных, включая тестовый gRPC, multipart upload/результат и проверку JSONL существующим summarizer. Windows working set/HWM проверен на тестовом процессе.

```text
python -B development/tooling/run_next_bench.py --help
python -I -B -m pytest -p no:cacheprovider --basetemp <scratch>/pytest -q --tb=short development/tooling/test_run_next_bench.py development/tooling/test_summarize_next_bench_metrics.py python/tests/test_client_next.py python/tests/test_router_link_next_wire.py python/tests/test_workers_next.py python/tests/test_first_turn_cli_next.py python/tests/test_first_turn_model_next.py
git diff --cached --check
```

Собственные scratch, venv и кеши удалены через `finally`, в том числе после неуспешного прогона. Linux VM не использовалась. Реальный Next router не запускался: результаты gate, сверка router-side part size и измерения на двух ОС остаются до интеграционного запуска. Детерминированные F с барьером/разрывом и wire boundary fixtures остаются отдельными сценариями gate; драйвер включает только скалярный read/write из этого блока.
