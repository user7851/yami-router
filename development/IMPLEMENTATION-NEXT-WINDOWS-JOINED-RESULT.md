# Windows joined gate — `d15d5e1`

Проверяемый кандидат: `d15d5e1f2bbf626b7cea7bb0c9dab863e0f55232`. Runbook и driver из `8588233`; запуск из отдельного worktree `E:/yami-side-work/next-windows-gate-d15d5e1`. Release marker от `2026-12-15T17:21:53.0846593Z` подтверждает 216 основных ячеек, девять повторов и cleanup. Файл Windows-отчёта из `aeffc8d56ac6ed8dcca0e63d797133d8e3c19f01`, указанного в marker, совпадает с файлом в кандидате. Перед сборкой не было активного Windows benchmark, router или Rust build.

## Артефакты

Сборка из Git archive точного `d15d5e1`: MSVC x64, Rust `1.100.1`, `cargo build --release --locked -p yami-router --target x86_64-pc-windows-msvc`, `-C target-feature=+crt-static`, wheel через CPython 3.14. Сборка router, упаковка ZIP и сборка wheel прошли; SHA-256 каждого файла прочитан повторно. Build scratch удалён. Сохранённые файлы и журналы — `E:/yami-side-work/next-bench-evidence/windows-gate-d15d5e1/`.

| Файл | SHA-256 |
|---|---|
| `source.tar` | `e82752152e2f7d26f1830b5671303d08c05b409727a11f965022952dcb723d92` |
| `yami-router-windows-x86_64.zip` | `168ef63f8260ed8202c1c9d7702ef5cfcdac892a44b150f71d064b6f575a7334` |
| `yami-0.1.1-py3-none-any.whl` | `dbf2a50c3b16c70c989fd3d5b07a7e61dafba7ff6d1067852de27cc90b54fa9c` |
| `yami-router.exe` | `8dc03c35f93f8a6ed0dcade497cedf618162976855d12bb43f363657155996ab` |

Источники: `build.txt`, `steps.txt`, `provenance.json`, checksum ZIP. Первая попытка gate завершилась до установки и тестов: оболочка не задала `$env:OS`. После перехода на `[Environment]::OSVersion.Platform` gate был перезапущен с теми же ZIP и wheel, сверенными с provenance. Параметр `-Candidate` фиксирует проверяемую ревизию; статусы независимых проверок записываются отдельно.

## Результат gate: PASS

Повторный запуск вернул exit 0. SHA-256 `yami-router.exe` из распакованного ZIP совпал с provenance. Результаты ниже взяты из `joined-gate.txt`.

| Шаг | Статус | Наблюдение |
|---|---|---|
| Установка wheel и импорт | PASS | Свежий venv, импорт из `site-packages`; CPython 3.14.7, grpcio 1.86.1, protobuf 6.33.6. |
| Windows Python CI и тесты transfer harness | PASS | 71 тест, 44 подтеста. |
| `smoke_router_next.py` | PASS | Next router smoke. |
| `smoke_reconnect_next.py` | PASS | Reconnect и restart router. |
| `smoke_first_turn_next.py` | PASS | Minimal: CRLF и незавершённая строка на EOF; full: history и изменение catalog. |
| Win32 Console | PASS | Отдельная консоль, точный `Echo: первая`, `first_turn.done`, `CTRL_C_EVENT`, exit 0 и последняя запись `router.stop`. |
| Live frames | PASS | 8 388 607, 8 388 608 и 8 388 609 байт protobuf в обоих направлениях; oversized input — `OUT_OF_RANGE` без commit, oversized output — `FRAME_TOO_LARGE` без delivery. |
| F corpus | PASS | SHA-256 manifest `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615`. |
| F M / 64 KiB | PASS | Upload EOF сохранил hash A, продолженный upload установил B; same-Connect delivery до последней части результата, held read вернул B, новый read — A. |
| F L / 1 MiB | PASS | Те же проверки прошли. |
| Gate cleanup | PASS | `Scratch removed` в transcript. |

**Блокер F в этих двух случаях не обнаружен.** Это узкий Windows gate, без зачёта latency и без проверки остальных комбинаций F. Версии зависимостей этого функционального прогона приведены в таблице выше; исходная нагрузочная матрица и девять её замен использовали `grpcio 1.81.1` и `protobuf 6.33.5`.

## Отдельный opt-in: №74 → №131

После очистки gate и повторной проверки свободного хоста последовательно запущены две separate RWP/L ячейки: 1000 слотов warmup и 3000 measured на ячейку. Использованы перепроверенные ZIP/бинарник и wheel **`d15d5e1`**, corpus с тем же SHA-256 и версии grpcio 1.81.1 / protobuf 6.33.5 из исходного Windows benchmark. Это сравнение двух ячеек на текущем кандидате, без зачёта latency и без утверждения о причине исторического отказа `f00e4d0`.

| Ячейка | Итог | Trace |
|---|---|---|
| №74, 8 MiB | `driver_failed` (exit 1) | Из 4000 плановых слотов 3210 получили ticket, 790 пропущены из-за `peer_pending_limit`. У 1737 слотов наблюдался timeout и ACK, и delivery; для 1736 из них ACK не наблюдался до окончания ожидания. Для 1736 доставок запись появилась после завершения слота; множество `seq` доставок совпало с множеством `seq` отправленных в очередь Peer публикаций. |
| №131, 1 MiB | `ok` (exit 0) | Все 4000 слотов получили ticket, ACK и delivery без ошибок. |

На №74 первая просрочка — `seq=1084`: слот +0,840 с, возврат `publish()` +0,853 с, ACK у waiter +10,848 с от начала измеряемого окна; первое срабатывание `peer_pending_limit` — `seq=2118`, +11,258 с. Это подтверждает накопление pending и поздние доставки в этом прогоне, но не локализует исходное ожидание между writer, транспортом, сервером и клиентскими задачами. Ни в одной ячейке не записано `peer_closed_observed`; буфер не терял события (`omitted=0`), в обеих `router_exit=0` и `router_stop=true`. №91 не запускалась: в паре не появилось наблюдаемого обрыва Connect.

Трассы, статусы и transcript — `E:/yami-side-work/next-bench-evidence/windows-gate-d15d5e1/diagnostic-74-131/`. Собственный диагностический scratch удалён; Linux VM не использовалась.
