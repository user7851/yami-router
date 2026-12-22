# Linux: проверка релизной упаковки `54d761c`

Проверяемый исходник — `54d761c84d875a1a515026eefef5400940b7fdfa`. На Linux VM передан `git archive` именно этого коммита, без локальных изменений и диагностических feature. До запуска поиск в сохранённых Linux evidence не нашёл упаковочных артефактов с этим SHA. Порядок взят из [offline runbook `a84af4e`](IMPLEMENTATION-NEXT-LINUX-JOINED-GATE-RESULT.md#offline-повтор): изолированные Cargo cache/target, wheel и venv, упаковка как в `.github/workflows/release.yml`. Сам workflow, publisher и три smoke-скрипта между ревизиями не менялись. Здесь smoke используют именно распакованный бинарник.

Среда прогона: NixOS на x86_64, Linux `6.18.66`, glibc `2.44`, Python `3.14.10`, Rust/Cargo `1.100.1` (rustc `20ddd0171`), GNU tar `1.35`. SHA-256 exact source tar: `cb759051522b146d633afaadcb3d9a34d98e35df3954b550d2a8ee3e83f3f352`. SHA совпал при передаче, а `git get-tar-commit-id` подтвердил полную ревизию на VM.

## Воспроизведение

Из корня репозитория создать архив, затем передать его на Linux вместе с checksum и сохранённой обвязкой `tooling/yami_packaging_54d761c.sh` (SHA-256 `2f241d0bc2ed6bbea53f624b1acfd4cdc03e42aa2159a90f90fd0ba92953dca0`) в новый приватный scratch. Исходная обвязка `a84af4e` сохранена рядом для сравнения.

```sh
git archive --format=tar -o source.tar 54d761c84d875a1a515026eefef5400940b7fdfa
sha256sum source.tar > source.sha256
# В scratch на Linux:
bash yami_packaging_54d761c.sh
# После ожидаемого сбоя проверки mode в исходной обвязке, в том же scratch:
bash yami_packaging_54d761c_resume.sh
```

Обвязка сверяет `git get-tar-commit-id` и SHA-256, копирует `registry/cache` и `registry/index` в приватный `CARGO_HOME`, использует toolchain из `rust-toolchain.toml` и выполняет `cargo build --offline --release --locked -p yami-router`. Для `grpcio` в среде NixOS добавляется каталог `libstdc++.so.6` из `cc -print-file-name`. В отдельном venv выполняются `pip wheel --no-deps --wheel-dir "$s/wheels" .`, `pip install "${wheels[0]}[tools]"` и `pip check`; вне исходников проверяются `mcp.shared.memory` и импорт `yami.cli` из этого venv. Cargo и publisher tests работают offline; pip использует обычный индекс, точные версии сохранены в `logs/venv-freeze.txt`.

Сборка tar использует `install -m 755` для `yami-router`, `install -m 644` для notices и `tar -C "$s/package" -czf "$s/dist/yami-router-linux-x86_64.tar.gz" yami-router THIRD-PARTY-NOTICES.txt`. Проверяются `sha256sum -c`, точный состав, права, `cmp` распакованных файлов с исходными и побайтовое совпадение трёх соседних файлов контракта с `git archive`. Smoke-скрипты и `examples` копируются из исходников в отдельный каталог запуска; после исправления проверки прав бинарник берётся из `extracted-verified/`:

```sh
python3 -IB -m unittest discover -v -s "$s/src/.github" -p test_publish_release.py
cd "$s/run"
for name in router reconnect first_turn; do
    timeout 180 "$s/venv/bin/python" -EsB "smoke_${name}_next.py" "$s/extracted-verified/yami-router"
done
```

Publisher tests используют `FakeAPI`: строки `Published release 17 for v1.2.3` в логе относятся к тестовым данным. Release workflow и удалённая публикация не запускались. Проверка ограничена Linux-упаковкой на NixOS: без повторной матрицы, Windows или изменения gate, без утверждений о бинарнике Ubuntu runner.

Архив, wheel, файлы контракта, полные логи и команды сохранены в `E:/yami-side-work/next-bench-evidence/linux-packaging-54d761c/`. Wheel сохранён как артефакт проверки, отдельно от состава Linux release.

## Результат

**PASS после исправления проверки прав в локальной обвязке.** На первом запуске `linux_archive` вернул `1`: приватный `umask 077` при обычном `tar -xzf` дал `0700`, хотя в заголовке tar был `0755`. Первый запуск сохранил архив и прошедшие результаты сборки, установки wheel и тестов publisher; smoke тогда не запускались. В том же scratch `yami_packaging_54d761c_resume.sh` распаковал **тот же архив** с `tar --same-permissions -xzf` в новый каталог. Проверки `0755` / `0644`, состава, checksum и побайтового совпадения прошли. Сборку, wheel и publisher tests не повторяли. Других FAIL не было.

| Проверка | Результат |
| --- | --- |
| Штатный release build без feature | PASS, 2m 36s |
| Linux tar и три соседних файла контракта | PASS после исправления распаковки; в tar только `yami-router` и `THIRD-PARTY-NOTICES.txt` |
| Wheel `[tools]` и `pip check` | PASS, `yami 0.1.1`, `grpcio 1.86.1`, `protobuf 6.33.6`, `mcp 2.3.0`; импорт из `site-packages` |
| Три smoke с распакованным бинарником | 3/3: router, reconnect/restart, first-turn (minimal/full и restart manager) |
| Offline publisher tests | 13/13 |

| Артефакт | SHA-256 |
| --- | --- |
| Linux tar.gz | `504d3cc10812d05c503fc3ee06974f67bae4b7a1fee25f44ae615e809866fcdc` |
| Бинарник до упаковки и после распаковки | `0ea73e2639c131824ac795c24fb92e41aee9542d7521d3baeab4be2a9135f92c` |
| Wheel | `d713def5d1540bfebc4c7af869e8de358338aaf6c66c797d191bbc82d7d7a8f0` |

После выгрузки артефактов VM scratch `/tmp/yr.FEl1t4De` удалён; проверены отсутствие процессов и сокетов с путём внутри него и отсутствие самого каталога. Локальный verifier заново сверил сохранённый tar, wheel и файлы контракта с точным `git archive` и логами VM. См. `verification.txt` и `SHA256SUMS`.
