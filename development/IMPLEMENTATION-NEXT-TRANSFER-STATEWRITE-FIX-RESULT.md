# RouterLink Next: исправление raw StateWrite в F harness

База `70330c270c568d512f2e239d93dc7d03474e75eb`, отдельный worktree `E:/yami-side-work/next-f-statewrite-70330c2`. Отчёт Linux `ebbc725` зафиксировал три отказа: граничная inline-запись и multipart commit в F для M / 64 KiB и L / 1 MiB. Abort уже сохранил A в обоих запусках; до проверки read interleave они не дошли.

`Peer.state_write` сериализует `{"edits":[…]}` один раз и передаёт те же байты inline либо частями. В Rust inline и завершённый staging идут через один `state_codec::write`; `command_items` требует объект с единственным ключом `edits` и непустым массивом. Harness теперь использует один encoder с таким конвертом для обоих путей. У граничной записи padding пересчитывается по полному protobuf `ClientFrame` с фактическим request ID; проверка после oversized input сравнивает состояние с последним подтверждённым значением. При сверке также исправлен raw `StateRead` в snapshot: `{"addresses":[…]}` соответствует `Peer.state_read` и тому же `command_items`.

## Проверки без запуска роутера

- `python -B -m pytest -q -p no:cacheprovider development/tooling/test_check_next_transfer_gate.py` с `PYTHONPATH=<worktree>/python`: **4 passed**. Собранные upload parts побайтно совпадают с документом `Peer.state_write`, включая UTF‑8 и экранирование. Inline-векторы декодируются как объект `edits` и сериализуются ровно в 8 388 607, 8 388 608 и 8 388 609 байт; проверен request ID с многобайтовым varint.
- Отдельная проверка protobuf-сериализации подтвердила те же три размера для `ServerFrame.Delivery`; соответствующие `ClientFrame.Publish` помещаются в входной предел. Изменённые Python-файлы разобраны с синтаксисом 3.11; `git diff --check` прошёл.

Живой повтор `frames`, F M / 64 KiB и F L / 1 MiB отложен до освобождения машин. Проверки не использовали компиляцию, сетевой транспорт, Linux VM или scratch замеров. Production и CI не менялись.
