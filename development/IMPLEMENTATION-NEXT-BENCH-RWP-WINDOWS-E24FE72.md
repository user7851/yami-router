# Windows: штатный RWP/L после интеграции StateWrite fast path (`e24fe72`)

**Оба P0 валидны. Все четыре RWP/L завершили 10 с прогрева и 30 с измерения и превысили парный бюджет delivery p99.** В трёх ячейках драйвер вышел с `0`, в separate на 1 MiB — с `1` из-за ошибок публикаций. Sampled router RSS growth во всех четырёх ниже 256 MiB. Ни один из двух provisional размеров не прошёл эту ограниченную проверку RWP/L.

## Постановка

Точный `e24fe72a9cbe084374320f5ad7a3539a82c0c0bc` включает production fast path `026781306fc57723ceea288f1513b0514f3cb3e1`. Windows release EXE, Python wheel, benchmark driver и генератор corpus получены из одного `git archive`, чей embedded commit проверен перед сборкой. Это свежий срез после интеграции; [старый Windows focus](IMPLEMENTATION-NEXT-BENCH-RWP-WINDOWS-45D8C36.md) не является причинным A/B-контролем.

Один последовательный изолированный runner, новый процесс роутера на ячейку. Порядок: 64 KiB — №106 P0/S, №86 RWP/L separate, №37 RWP/L shared; 1 MiB — №104 P0/S, №131 RWP/L separate, №186 RWP/L shared. Повтор 1, seed 42. Штатный historical Windows host использован без изменений; внешний launcher выбирает шесть ячеек, одну попытку на ячейку. Shared использует один Connect для reader/writer/publisher и отдельный subscriber; separate — четыре Connect. Штатный driver задаёт 1000 слотов прогрева (10 с), затем 3000 слотов измерения (30 с) при успешном прогреве. Таймаут операции — 10 с, транспорт — loopback TCP.

Для p99 delivery бюджет равен `max(2 × P0, P0 + 5 мс)` для того же размера и повтора. P0 считается валидным только после успешного завершения, 1000/1000 ACK и delivery на прогреве, 3000/3000 на измерении и нуля unmatched в обеих фазах. Для RWP/L предел sampled router RSS growth — 256 MiB от idle. Статус драйвера, бюджет p99 и RSS проверяются раздельно; p99 считается по успешным delivery. State throughput — успешные read и write за секунду штатного 30-секундного окна. Время первой ошибки берётся по `at_ns + elapsed_ns` внутри фазы.

## Измерение

| Размер / ячейка | Exit драйвера | ACK / delivery OK | Delivery p99 / бюджет, мс | Router RSS idle → peak (Δ), MiB | State read / write, успешных/с |
| --- | ---: | ---: | ---: | ---: | ---: |
| 64 KiB P0 №106 | 0 | 3000 / 3000 | 15,825 / — | 62,19 → 62,23 (+0,04) | — |
| 64 KiB separate №86 | 0 | 3000 / 3000 | 444,998 / 31,650 | 61,63 → 173,08 (+111,45) | 1,03 / 0,97 (31 / 29) |
| 64 KiB shared №37 | 0 | 3000 / 3000 | 460,487 / 31,650 | 60,96 → 174,91 (+113,95) | 1,17 / 1,03 (35 / 31) |
| 1 MiB P0 №104 | 0 | 3000 / 3000 | 15,808 / — | 61,27 → 61,32 (+0,05) | — |
| 1 MiB separate №131 | 1 | 2262 / 2262 | 9968,044 / 31,617 | 61,49 → 172,28 (+110,79) | 1,43 / 0,97 (43 / 29) |
| 1 MiB shared №186 | 0 | 3000 / 3000 | 1115,408 / 31,617 | 61,43 → 158,68 (+97,25) | 1,03 / 1,03 (31 / 31) |

Прогрев во всех шести ячейках — 1000/1000 ACK и delivery, без unmatched или ошибок state. В измерении №131 первый ошибочный результат — delivery `timeout` на `seq=2397` через 23,974 с от первого слота (10,004 с от планового слота операции). У ACK и delivery по 588 `timeout` и 150 `not_sent`, у delivery также 586 unmatched; unmatched не складываются с timeout как отдельные потери. p99 №131 описывает 2262 успешных delivery. State-операции во всех четырёх измерениях завершились без ошибок; других ошибочных ячеек по статусу драйвера нет. Во всех шести случаях роутер вышел с `0` и записал `router.stop`.

На Windows после интеграции сохраняется превышение задержки delivery под RWP/L для обеих топологий и обоих размеров. Эти наблюдения не устанавливают эффект fast path или причину таймаутов, не выбирают release default и не закрывают release gate.

## Артефакты проверки

[Внешний каталог evidence](E:/yami-side-work/next-bench-evidence/windows-rwp-e24fe72/) содержит launcher, неизменённый Windows host, выбор ячеек, команды, установку, host status, журнал роутера, raw setup/metrics, сводку, SHA-256 входов и `SHA256SUMS`. Cargo build: `cargo build --locked --release -p yami-router --bin yami-router`; wheel установлен в scratch venv. Corpus проверен по SHA-256 исторического manifest. Для воспроизведения нужны сохранённый historical Windows host и его matrix manifest из соседнего `windows-351fa37-f00e4d0`; `Invoke-Focus.ps1 -Repository <checkout>` запускается из свежего каталога evidence со скриптом `run_focus.py`.

Windows 11 `10.0.26100`, 16 logical CPUs, CPython `3.14.7`, `grpcio 1.81.1`, `protobuf 6.33.5`. SHA-256 архива: `0cf85fae173e7a7a11d2c2789cabb32b20af84e5b36c6eb2879bdeefdb204f83`; EXE: `2adb2758c6eb133125f36df287990880077427d843ca97fbf19e24667459509b`; wheel: `0fb337e3d3b3ece1eca3d3f8d686a4f95d9079fe4473c977d5e95313872d461d`. Хеши EXE, wheel и corpus совпали в manifest и во всех шести raw измерениях. Scratch удалён, его процессов не осталось. Linux, push и tag не использовались.
