# RouterLink Next: IDL для lifecycle и вызовов

База `c87428d`, раздел [«Дополнение wire»](IMPLEMENTATION-NEXT-RUNTIME-COMPAT.md#дополнение-wire). Расширен только [`router_link_next.proto`](protocol/router_link_next.proto) и его bindings/проверки. Путь `/yami.router.v2.RouterLink/Connect`, двунаправленный стрим, существующие поля и значения enum сохранены. Rust по-прежнему генерируется в `OUT_DIR` через [`build.rs`](../crates/router-protocol/build.rs); Python-модуль `yami.router_link_next_pb2` пересоздан. Production-сервис, `Peer` и launcher на Next в этом срезе не переключались.

## Сверка с IDL

| Место | Фактические имена и номера |
| --- | --- |
| `ClientFrame.body` | `activate=10`, `call=11`, `complete=12` |
| `ServerFrame.body` | `peer_changed=9` (`Presence`), `invoke=10`, `call_result=11` |
| `Ready`, `Delivery` | `Ready.generation=1`, `Ready.peers=2` (`repeated Presence`); `Delivery.sender_generation=3` |
| `PeerRef`, `Presence` | `PeerRef.participant=1`, `generation=2`; `Presence.peer=1`, `phase=2`, `operations=3` |
| `Activate`, `Call`, `Complete` | `Activate.operations=1`; `Call.operation=1`, `json=2`, `timeout_ms=3`, `target=4`; `Complete.invocation_id=1`, `succeeded=2`, `json=3` |
| `Invoke`, `CallResult` | `Invoke.invocation_id=1`, `caller=2`, `operation=3`, `json=4`, `timeout_ms=5`; `CallResult.outcome=1`, `json=2`, `reason=3`, `executor=4` |
| `Phase`, `CallOutcome` | `PHASE_UNSPECIFIED/CONNECTED/ACTIVE/DISCONNECTED=0/1/2/3`; `CALL_OUTCOME_UNSPECIFIED/SUCCEEDED/FAILED/UNAVAILABLE/AMBIGUOUS/UNKNOWN/RESOURCE_EXHAUSTED=0/1/2/3/4/5/6` |
| `CallReason`, `ErrorCode` | `CALL_REASON_NONE/NO_EXECUTOR/MULTIPLE_EXECUTORS/TARGET_QUEUE_CLOSED/DEADLINE/TARGET_DISCONNECTED/PENDING_CAPACITY=0/1/2/3/4/5/6`; `ERROR_CODE_PERMISSION_DENIED=10` |

Интерпретация таблицы проекта: `PeerChanged` — имя варианта конверта, его тело непосредственно `Presence`, без wrapper. Новые enum используют префиксы по образцу базового IDL; нулевые значения `Phase` и `CallOutcome` существуют для proto3 и недопустимы для рабочих сообщений. `CallReason.NONE=0` — допустимый default. Поля типа `PeerRef` имеют встроенное присутствие; отдельный `optional` не нужен. `bytes` без данных в `CallResult` означает отсутствие JSON, а `b"null"` — JSON `null`; `Complete.succeeded=false` кодируется стандартным default proto3. Старые пустой `Ready` и `Delivery` без поколения сохраняют свои байты как контрольные векторы; это не разрешение использовать нулевое поколение при миграции сервиса. Соотношение ID, обязательность полей, ACL, проверка JSON, дедлайны и порядок кадров остаются правилами будущего runtime, не валидацией protobuf.

## Генерация и проверка на Windows

Из корня worktree, с временным venv под отдельным scratch. Команды `python` ниже используют интерпретатор этого venv:

```powershell
python -B -m pip --isolated --disable-pip-version-check install --no-cache-dir grpcio-tools==1.81.1 protobuf==6.33.5
python -B -m grpc_tools.protoc -I development/protocol --python_out=python/yami development/protocol/router_link_next.proto
cargo test --locked --offline -p router-protocol
rustfmt --check --edition 2024 crates/router-protocol/tests/link_next_wire.rs
```

Для Cargo заданы отдельные `CARGO_TARGET_DIR` и `CARGO_HOME`; для `--offline` копируются только `registry/index` и `registry/cache` из локального Cargo home. `TEMP`/`TMP`, venv и wheel build размещены в том же scratch. Для проверки установленного пакета скопированы `pyproject.toml` и отслеживаемые `python/yami/*` с обновлённым binding в `$scratch/src`, затем из корня worktree:

```powershell
python -B -m pip --isolated --disable-pip-version-check wheel --no-cache-dir --no-deps --no-build-isolation --wheel-dir "$scratch/wheel" "$scratch/src"
python -B -m pip --isolated --disable-pip-version-check install --no-cache-dir --no-deps (Get-ChildItem "$scratch/wheel" -Filter '*.whl').FullName
python -I -B -m unittest discover -s python/tests -p test_router_link_next_wire.py -v
```

Rust: прошли 8 тестов `router-protocol`, из них 5 для Next. Python 3.14 с `protobuf==6.33.5`: три теста прошли из установленного wheel. Повторная генерация в scratch дала идентичный Python binding. В общий [golden corpus](protocol/router_link_next_golden.txt) добавлены 13 кадров поверх неизменённых 19: обзор двух поколений, источник доставки, пустая и непустая активация, вызов с адресом и без него, `Invoke`/`Complete` с отдельным ID, успех, отсутствие исполнителя, disconnect/`UNKNOWN` и отказ ACL. Hex рассчитан по тегам и varint, затем проверяется кодированием и декодированием в обоих языках. Базовые проверки 8 МиБ сохранены, дополнительно проверены три байта `Delivery.sender_generation=128` в полном конверте. Проверки не запускают RPC. Собственный Windows scratch удалён после проверок; Linux VM не использовалась.
