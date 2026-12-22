# RouterLink Next: Windows live F на `5a1dbe0`

**Выполнены 12/12 F-ячеек: 9 прошли, 3 отказали на порядке кадров при чтении.** Upload abort/commit прошли во всех ячейках. Все шесть проверок границ protobuf прошли на той же паре.

Проверяемая ревизия: `5a1dbe02337424a89d3e916538ce9823bbc40023`, включая клиентский fast path `0267813` для multipart `StateWrite`. Из `git archive` этой ревизии собраны release EXE (`cargo build --release --locked -p yami-router --target x86_64-pc-windows-msvc`, `-C target-feature=+crt-static`, Rust `1.100.1`, MSVC `14.51`) и wheel. Проверен commit ID архива; имя импортированного `yami.client_next` указывает на `site-packages` отдельного venv. CPython `3.14.7`, grpcio `1.81.1`, protobuf `6.33.5`, Windows loopback TCP. SHA-256:

| Артефакт | SHA-256 |
|---|---|
| `source.tar` | `25dd7f30d2f46cbdd975dccb0f707eaa5917be3ed8dadcb74abf58b8b37bf866` |
| `yami-router-windows-x86_64.zip` | `9df26fb9b47760fffa45a34734796f727c8e622717cb1d3f306513b495d40f94` |
| Распакованный `yami-router.exe` | `4830377bf0e692a5bd9871c983af3ac60a5d899310d7b3a9fea97e6d453e2fed` |
| `yami-0.1.1-py3-none-any.whl` | `88a9975c9a6b72a1ce2a09ae3d9f1c92dd1e04198373fa3d221547f2710eed4f` |
| `check_next_transfer_gate.py` | `8454295492c833aae7c3849e0e83c75490dac6774cec6dd0b339be5b8c0b031f` |
| Corpus `manifest.json` | `df73674c4eb1d020c666d8d16d2dc4caa1857b4b3ff02d30a3c1166437204615` |

Использован штатный [live harness](tooling/check_next_transfer_gate.py) с отдельным роутером и явным размером частей upload/result на каждую F-ячейку. Он проверяет публикацию до снятия upload-барьера, хэш A при EOF, хэш B после commit, а затем delivery до `last` на том же Connect и консистентность удержанного чтения при конкурентной записи. Seed/readback и конкурентная запись используют установленный `Peer`; барьеры и проверка полных protobuf-кадров используют ручной wire stub. Проверка устанавливает порядок наблюдаемых кадров, без вывода о моменте сериализации в сервере. Верхняя цель 8 MiB учитывает полный protobuf envelope.

Первый вызов launcher с `-I` дал `ModuleNotFoundError: No module named 'run_next_bench'` до старта роутера во всех 13 вызовах. Они сохранены как ошибки запуска. Исправлен только внешний вызов Python (`-E -s -B`); live-серия использует те же проверенные EXE/wheel и неизменённый harness из архива.

## Штатные результаты

| Цель части | M (12 MiB) | L (32 MiB) |
|---|---|---|
| 64 KiB (`65536`) | PASS, №11 | PASS, №6 |
| 256 KiB (`262144`) | PASS, №1 | PASS, №7 |
| 1 MiB (`1048576`) | PASS, №2 | PASS, №12 |
| 2 MiB (`2097152`) | PASS, №3 | PASS, №8 |
| 4 MiB (`4194304`) | FAIL, №4: `last` раньше `Delivery` | PASS, №9 |
| 8 MiB (`8388608`, cap-aware) | FAIL, №5: `last` раньше `Delivery` | FAIL, №10: `last` раньше `Delivery` |

Номера — порядок запусков; №1–10 проверяют ранее отсутствовавшие сочетания. **Первая ошибка** в M/4 MiB, затем та же в M/8 MiB и L/8 MiB: `AssertionError: final ResultPart arrived before same-Connect Delivery` ([проверка](tooling/check_next_transfer_gate.py#L279)). К этому моменту подтверждены публикации и readback для abort/commit upload; во всех трёх случаях проверка остановилась до сверки хэша held read и нового read. Наблюдение фиксирует порядок кадров в этой серии; оно не устанавливает потерю доставки, порчу snapshot, причину буферизации или связь со StateWrite fast path.

**Frame boundaries:** в обоих направлениях проверены 8 388 607, 8 388 608 и 8 388 609 protobuf-байт. Два допустимых размера прошли; oversized input вернул `OUT_OF_RANGE` без нового commit, oversized output — `FRAME_TOO_LARGE` без delivery.

## Незачётные пробы и очистка

На той же паре при **явно заданных 64 KiB** прошли L slow reader (`--slow-reader-ms 1`) и отдельный read/write скалярного значения >8 MiB (`--profile scalar`), включая abort/commit и read interleave. Эти пробы не закрывают проверки выбранного default. Серия из 100 разрывов с проверкой освобождения staging/очередей отложена до выбора default.

Сырые stdout/stderr, `cells.jsonl`, `provisional-cells.jsonl`, SHA-256, provenance и внешний launcher сохранены в `E:/yami-side-work/next-bench-evidence/windows-f-5a1dbe0/`. Во всех строках штатной и незачётной серий `scratch_entries=0`. Три временные директории (сборка/первый вызов, штатная серия, незачётные пробы) удалены после проверки процессов; журналы `steps.txt`, `live-steps.txt`, `provisional-steps.txt` фиксируют очистку. Production и репозиторный harness не менялись.
