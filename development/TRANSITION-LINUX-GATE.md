# Проверка отдельного роутера на Linux

Первый шаг [перехода](ARCHITECTURE-TRANSITION.md): на актуальном `main` собрать `yami-router` на Linux, поставить пакет `yami` и выполнить `python/smoke_router.py` с собранным бинарником. Зафиксировать команды, ревизию и результаты обмена, перезапуска, штатного и принудительного завершения. Не считать кросс-проверку заменой Linux-прогона.

Если smoke падает, локализовать сбой; изменение кода ограничить воспроизводимой проблемой процесса или теста. Зафиксировать в этом файле итог и ограничения, в том числе если среда недоступна. Учётные данные и адрес тестовой среды в Git не добавлять.

## Результат

**Gate пройден** с исправлением `df68878`: на NixOS успешно выполнены сборка, 3 Rust-теста, 12 Python-тестов и 2 подтеста, а также `smoke_router.py`, `smoke_first_turn.py` и `smoke_reconnect.py`. Для всех smoke использован один бинарник. Подробности причины сброса, версии среды и проверка очистки — в [отчёте о Connect](TRANSITION-LINUX-CONNECT.md).

### Предыдущий прогон

**Gate не пройден.** На чистом архиве `66cad1175f440f0a4fc2432ddad7e62de08454bc` (NixOS, Linux 6.18.66 x86_64, Rust 1.100.1, Python 3.14.10) `cargo build --locked -p yami-router`, `cargo test --locked -p yami-router` (3 теста) и `pip install '.[tools]' pytest` завершились успешно. Набор `test_first_turn.py`, `test_first_turn_integration.py`, `test_tools.py`, `test_context.py`: 12 тестов и 2 подтеста прошли.

| Сценарий на `66cad11` | Результат на VM |
| --- | --- |
| `python/smoke_router.py` | Код 1: первый `Connect` не получил snapshot (`INTERNAL`, сброс HTTP/2-потока). Обмен, перезапуск, штатное завершение и проверка `SIGKILL` не подтверждены. Сценарий с дочерним процессом модуля не стартовал; его исход после `SIGKILL` неизвестен. |
| `python/smoke_first_turn.py` | Код 1: первый `Connect` сброшен; CLI вышел до `first_turn.ready`. Ни минимальный, ни полный профиль не подтверждён. |
| `python/smoke_reconnect.py` | Код 1: первый `Connect` сброшен до snapshot; повторного подключения сценарий не достиг. |

Сбой первого `Connect` воспроизвёлся с `grpcio` 1.86.0 и 1.81.1 (`RST_STREAM`, код HTTP/2 1; в одной попытке 1.81.1 клиент сообщил `Internal error from Core` при записи Hello). Причина сброса пока не установлена. Для импорта PyPI-колеса `grpcio` путь к системной `libstdc++.so.6` был добавлен в `LD_LIBRARY_PATH` только на время прогона. На VM также отсутствуют `/bin/false` и `/bin/sleep`, на которые ссылается smoke роутера; текущий сбой не дал проверить эти участки. Временный каталог прогона, включая Cargo target и Python venv, удалён, отсутствие каталога проверено.

Ранее на `1b06caa` прежнее CI-демо первого хода также завершилось на `Connect` с `RST_STREAM` (код 1). Первоначальная недоступность SSH на `dd07b33` устранена.

Резервный вариант — [GitHub Actions на `main`](TRANSITION-LINUX-CI.md), без доступа к VM и без секретов окружения. Результат прогона фиксируется там отдельно от локальных тестов.

Команды для повторной проверки из корня исходников на Linux:

На тестовой VM запускать не более одной Rust-сборки одновременно (`CARGO_BUILD_JOBS=1`). Каждому прогону выделять отдельный временный `CARGO_TARGET_DIR`, очищать его до и после прогона; общие кэши и рабочие каталоги других задач не трогать.

```sh
(
  set -eu
  scratch=$(mktemp -d)
  trap 'rm -rf -- "$scratch"' EXIT
  export CARGO_BUILD_JOBS=1 CARGO_TARGET_DIR="$scratch/target"
  cargo build --locked -p yami-router
  cargo test --locked -p yami-router
  python3 -m venv "$scratch/venv"
  "$scratch/venv/bin/python" -m pip install '.[tools]' pytest
  "$scratch/venv/bin/python" -m pytest -q python/tests/test_first_turn.py python/tests/test_first_turn_integration.py python/tests/test_tools.py python/tests/test_context.py
  "$scratch/venv/bin/python" -B python/smoke_router.py "$CARGO_TARGET_DIR/debug/yami-router"
  "$scratch/venv/bin/python" -B python/smoke_first_turn.py "$CARGO_TARGET_DIR/debug/yami-router"
  "$scratch/venv/bin/python" -B python/smoke_reconnect.py "$CARGO_TARGET_DIR/debug/yami-router"
)
```
