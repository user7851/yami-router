# RouterLink Next — Linux gate объединённого candidate

Проверяемая ревизия: `a84af4e76c28c94ed8dcd45105da832eaea99fcd`. На VM доставлен только `git archive` этой ревизии; `git get-tar-commit-id` вернул точный SHA, SHA-256 архива на обеих сторонах — `fbfc8f520668be94eac640630280db9d7e07abf176c349e1fdfa082c4fbf2b2e`. Отчёт ведётся в отдельном detached worktree `E:/yami-side-work/next-candidate-linux-a84af4e`.

## Окружение и команды

- NixOS, Linux `6.18.66` x86_64, CPython `3.14.10`, Rust/Cargo `1.100.1`. Отдельные временные каталоги для исходников, `CARGO_HOME`, `CARGO_TARGET_DIR`, `PIP_CACHE_DIR`, venv и запуска Python. Одна Cargo job, отключены Rust dev/test debug symbols. `LD_LIBRARY_PATH` в процессе прогона дополнен каталогом `libstdc++.so.6` из `cc -print-file-name` для manylinux wheel `grpcio`.
- Rust: `cargo fmt --all -- --check`, `cargo build --release --locked -p yami-router`, `cargo test --locked -p yami-router -p router-protocol`, `cargo build --locked -p yami-router`.
- Wheel: `python3 -m venv`, затем `python -m pip wheel --no-deps --wheel-dir <wheel-dir> .` и `python -m pip install '<wheel>[tools]' pytest` через Python из venv. Проверены `mcp.shared.memory` и путь импорта `yami.cli` внутри venv.
- В каталоге запуска без локального `yami` и с удалённым `PYTHONPATH`: `python -I -B -m pytest -q -rs -p no:cacheprovider` с абсолютными путями к 11 standalone-файлам из `.github/workflows/linux-ci.yml`; `python -B -m unittest discover -s <src>/.github -p test_publish_release.py`.
- В тот же каталог скопированы `python/smoke_*.py` и `python/examples`. Smoke: `python -B smoke_{router,reconnect,first_turn}_next.py <release-router>` — три отдельных вызова. CLI: `yami` и `python -m yami.cli` с `--router <release-router> --config examples/next-minimal.json --journal <journal>`. Для каждого проверяются код выхода 0, `Ready` и два завершённых хода с точным объединённым текстом `Echo: первая` и `Echo: partial`, включая CRLF и строку без финального перевода.
- Linux tar собирается по `release.yml`: `install -m 755` для `yami-router`, `install -m 644` для `THIRD-PARTY-NOTICES.txt`, затем `tar -czf yami-router-linux-x86_64.tar.gz` из каталога staging с этими двумя файлами. Проверки: точный состав, `sha256sum -c`, распаковка, наличие executable bit, `cmp` бинарника и notices. IDL, wire reference и руководство — отдельные соседние файлы. Это воспроизведение упаковки на NixOS; оно не проверяет переносимость бинарника, полученного на GitHub Ubuntu runner, или удалённую публикацию.

## Первый запуск

`fmt`, установка wheel, 66 Python-тестов + 44 подтеста (один Linux skip), 13 тестов publisher и проверка Next-руководства прошли. Wheel SHA-256: `9ae40b52523a23d448df9e607668d6a8fbb7477f93b3435e2ee4173d2e6233d6`. Зависимости: `grpcio 1.86.1`, `protobuf 6.33.6`, `mcp 2.3.0`, `pytest 9.2.0`.

**Owner: окружение Linux gate.** Release build остановился на сетевом сбое `static.crates.io`; Rust test/debug дополнительно не стартовали из-за рабочей директории обвязки. Scratch удалён, отсутствие подтверждено. Для повторного прогона исправлена рабочая директория и подготовлена изолированная offline-копия `registry/index` и `registry/cache` VM: в read-only проверке найдены все архивы из `Cargo.lock`.

## Offline-повтор

**Итог основного Linux gate: PASS.** Все этапы завершились с кодом 0. Scratch `/tmp/yami-candidate-a84af4e.oagHxjqebZ` штатно удалён; его отсутствие проверено.

- `fmt`, release build (2m 14s), установка wheel, Next guide и 13 тестов publisher прошли. Release router SHA-256 `0f553b83d3e6cd3b1a69fd9df1804e553d1e3fd34552e7982c850c7db535cae0`, wheel SHA-256 `2232bbe3de0a3502a82fb6ca222d6e2f74133def6c0fc4cedc8e2fa447ce3c0c`.
- 66 Python-тестов и 44 подтеста прошли, один Windows-only skip. Три Next smoke прошли с реальным release router через Linux UDS: обмен и ACL, reconnect/restart, minimal/full first-turn с историей и перезапуском manager. Оба публичных CLI прошли отдельно.
- `cargo test`: 58 Rust-тестов (3 + 5 + 50); `cargo build` debug прошёл.
- Linux tar: `sha256sum -c` успешно; точный двухфайловый состав, executable bit и побайтовое совпадение распакованных бинарника/notices проверены. SHA-256 tar: `d7312472036d5997437a26000cb4f0d3c265f168a196c02d11c9edbc27d23e16`.

## Связанные результаты

После восстановления VM собраны логи предыдущего `aac69c7`, проверен SHA и удалён его собственный scratch. История и пересечение Windows gate с матрицей зафиксированы в локальном коммите `3fca27162b67de57abec838ddedc8078df1d2423` отдельного worktree. `MODULE-GUIDE.md` на `a84af4e` проходит обязательный grep после `5580b8d` / `83b15a0`. Новые Windows-компиляции не запускались.

## Дополнительный harness F/frames

Ревизия harness: `6ad3ddc8eeb8cbfecc4e248494bd79fca555e459`. `git diff --exit-code a84af4e 6ad3ddc -- crates python Cargo.lock Cargo.toml pyproject.toml` подтвердил отсутствие изменений в production Rust/Python и build manifest. Архив harness и его tooling-зависимостей: SHA-256 `3705b9344d6066896944699449117d5f540010a4115abf26d2bcaac82c0498e6`. Использованы копии release router и venv с установленным wheel из offline-прогона `a84af4e76c28c94ed8dcd45105da832eaea99fcd`: хеш бинарника совпал, импорт из скопированного venv подтверждён. Harness стартовал после успешного основного gate и его штатной очистки.

| Проверка | Итог | Наблюдение |
| --- | --- | --- |
| `frames` | FAIL (1) | На этапе записи `check_limits` (строка 364) для `request_id=5` пришёл `request_error` вместо ожидаемого `result_part`. Полная проверка границ в обоих направлениях не завершена. |
| F, M / 64 КиБ | FAIL (1) | Upload abort: публикация доставлена после части 0, EOF сохранил хеш A. Upload commit: для `request_id=1` пришёл `request_error` вместо `result_part`; установка B не подтверждена. |
| F, L / 1 МиБ | FAIL (1) | Тот же результат: abort подтвердил A, commit завершился `request_error`. |

Оба F остановились до проверки `Delivery` на том же Connect перед последним `ResultPart`. Read interleave и snapshot не проверены. **Owner: standalone harness.** Статическая сверка выявила общий дефект тестовых запросов: harness отправляет в raw `StateWrite` массив `[{…}]` и при `frames`, и при multipart commit F. `state_codec::command_items` на `a84af4e` принимает только объект `{"edits":[…]}`; установленный `Peer.state_write` добавляет этот конверт при обычных вызовах. Такой массив отклоняется как `InvalidCommand`; в самом прогоне код `request_error` не был записан. Исправленный harness не запускался; этих результатов недостаточно для вывода о соблюдении границ и read interleave роутером. Scratch `/tmp/yami-f-6ad3ddc.8cv0lkQcvP` удалён, отсутствие проверено.

Логи сохранены отдельно: `E:/yami-side-work/next-bench-evidence/linux-gate-a84af4e/offline-gate.log` и `E:/yami-side-work/next-bench-evidence/linux-gate-a84af4e/frames-f-6ad3ddc.log`.
