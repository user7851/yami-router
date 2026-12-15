# Linux: регенерация Next protobuf и standalone CI на `55ada4d`

Проверяемый исходник — `55ada4d9fb1dbb4fd630e98535a6fa567493a390`. На VM передан `git archive` этой ревизии; обвязка проверила полный commit ID и SHA-256 `01ba5d7757dcbff4199c0bae93b8429d01ce1ba9df2df707ef0aec243bf050bc` перед распаковкой. Cargo использует toolchain из `rust-toolchain.toml`, приватные `CARGO_HOME` и `CARGO_TARGET_DIR`, offline-копию registry cache/index и одну сборочную задачу. Dev feature и диагностические переменные не включены.

Между `54d761c` и `55ada4d` изменены только три документа. [Отчёт упаковки `54d761c`](IMPLEMENTATION-NEXT-LINUX-PACKAGING-54D761C.md) остаётся свидетельством для неизменных файлов упаковки, но там не выполнялся suite standalone pytest. Для этого прогона wheel собран заново из точного `55ada4d`; Rust, Python и регенерация также используют точный исходник. Smoke, tar, publisher tests и матрица не повторялись.

Среда: NixOS x86_64, Linux `6.18.66`, glibc `2.44`, Python `3.14.10`, Rust/Cargo `1.100.1` (rustc `20ddd0171`). Для manylinux-зависимостей Python использован каталог `libstdc++.so.6` из `cc -print-file-name`. Pip использовал обычный индекс, окружения регенерации и тестов разделены.

## Воспроизведение

Передать `source.tar`, `source.sha256` и `tooling/yami_ci_55ada4d.sh` в новый приватный scratch на Linux. В исходном репозитории, затем в scratch:

```sh
git archive --format=tar -o source.tar 55ada4d9fb1dbb4fd630e98535a6fa567493a390
sha256sum source.tar > source.sha256
# В scratch на Linux:
bash yami_ci_55ada4d.sh
```

Регенерация из корня распакованных исходников идёт в отдельном venv и каталоге вывода:

```sh
"$s/proto-venv/bin/python" -m pip install grpcio-tools==1.81.1
"$s/proto-venv/bin/python" -m grpc_tools.protoc --version
"$s/proto-venv/bin/python" -m grpc_tools.protoc -I development/protocol \
  --python_out="$s/generated" development/protocol/router_link_next.proto
```

Сравниваются байты `router_link_next_pb2.py` после замены `CRLF` на `LF` с обеих сторон, без других преобразований. Записываются и сырые, и нормализованные SHA-256; tracked-файл не перезаписывается.

```sh
cargo fmt --all -- --check
cargo build --locked -p yami-router
cargo test --locked -p yami-router -p router-protocol
```

Python-профиль использует тот же список из 11 файлов, что [Linux workflow](../.github/workflows/linux-ci.yml). Отдельный venv устанавливает свежий wheel через `pip install "${wheels[0]}[tools]" pytest`; `pip check`, импорт `mcp.shared.memory` и путь `yami.cli` проверяются вне исходников. `python -IB -m pytest -q -rs -p no:cacheprovider` получает абсолютные пути к этим 11 файлам, чтобы использовать установленный пакет. Это локальный прогон на Linux VM, без запуска GitHub Actions.

## Protobuf

`grpcio-tools==1.81.1` запустил `libprotoc 33.5`. Регенерация прошла: raw-байты отличаются, поскольку в архивной копии tracked-файла 96 CRLF, а в сгенерированном — ни одного. После замены CRLF на LF байты совпадают полностью. Нормализованный SHA-256 совпадает и с историческим результатом `a84af4e`. Сырые хеши IDL и tracked Python относятся к распакованному `git archive`; архивные байты обоих файлов совпали с `54d761c`.

| Файл | SHA-256 |
| --- | --- |
| Next IDL | `cbc9c4bc71d722a9dcdc194d897e256742eb9d8a8c311dd52055aca59151f40b` |
| Tracked Python, raw | `efe4114e75eab2b02e71a47f44965b444aa76ff6a6cf5b6dee5907b0ea5f3aaa` |
| Сгенерированный Python, raw; оба Python после CRLF → LF | `154570fd7616727dab2025668fd8b90ea44cb0af79c13e595d91092c4ee884d3` |

## Результат standalone CI

Все шесть этапов завершились с кодом 0, FAIL не было.

| Этап | Итог |
| --- | --- |
| Clean Next protobuf regeneration | PASS по правилу CRLF → LF |
| `cargo fmt --all -- --check` | PASS |
| `cargo build --locked -p yami-router` | PASS, debug build за 1m 22s |
| `cargo test --locked -p yami-router -p router-protocol` | PASS, 58 тестов, 0 failures |
| Установка wheel `[tools]` c pytest | PASS, `pip check` и `import mcp.shared.memory`; `yami.cli` загружен из `site-packages` |
| Standalone pytest, 11 файлов workflow | 68 passed, 52 subtests passed, 1 skip (`Windows stdin reader`), 8.54 s |

Версии test venv: yami `0.1.1`, grpcio `1.86.1`, protobuf `6.33.6`, MCP `2.3.0`, pytest `9.2.0`. SHA-256 wheel: `707c08536fcdefb9a7523b0c0c3bec74f8a91bf2cf35202e0a44303adbbbe799`.

[Артефакты и команды](<E:/yami-side-work/next-bench-evidence/linux-ci-55ada4d/>) включают сгенерированный Python, wheel, оба `pip freeze`, полные логи и `SHA256SUMS`. Локальный verifier заново сверил архив, сохранённые файлы, список тестов и результаты с exact source. VM scratch `/tmp/yr.9PgW92c0` удалён; отсутствие каталога подтверждено после проверки процессов и сокетов. Production, gate и Windows не менялись; push не выполнялся.
