# RouterLink Next: Windows smoke на production v2 candidate

Worktree `E:/yami-side-work/next-smoke-v2-c1ef066`, база `c1ef066c8442cc37433ebe200d18e90e1d1a5bf0`. Применены `80626ae` → `66ee1f25f6ccd11356242769202b85e4d785bcdb` (production listener) и `5bc9d11` → `4dfc17e43d155eb99df81ee618bbcfe7bc00130d` (smoke). `fb32263` и Next launcher уже входят в базу. Параллельный Python cutover не использован.

## Воспроизведение

- Из исходников кандидата собрать `cargo build --release --locked --offline -p yami-router`. Отдельно собрать `uv build --wheel` из временной копии `pyproject.toml` и `python/yami`; установить полученный wheel с extra `tools` во временный venv. Проверить импорт `yami.cli_next` из `sys.prefix` в `python -I`.
- Скопировать только smoke и `python/examples` в отдельный каталог, без исходников `python/yami`. Оттуда выполнить по очереди, используя интерпретатор venv и один и тот же абсолютный путь к release-бинарнику:

```text
python -B smoke_router_next.py <yami-router.exe>
python -B smoke_reconnect_next.py <yami-router.exe>
python -B smoke_first_turn_next.py <yami-router.exe>
```

Все сборки и прогоны использовали отдельный scratch под `%LOCALAPPDATA%/Temp/opencode`, свои `TEMP`, `TMP`, `UV_CACHE_DIR`, `PIP_CACHE_DIR`, `CARGO_HOME`, `CARGO_TARGET_DIR` и venv. Для offline Cargo копировались только `registry/index` и `registry/cache`. Удаление собственного scratch выполнялось в `finally`, включая прерванный предварительный прогон: первая проверка wheel остановилась на передаче кавычек в `python -c` из PowerShell, до сборки Rust и smoke; при повторе импорт проверялся отдельным скриптом.

## Результат Windows

Все три smoke прошли с одним release-бинарником production RouterLink **v2** и одним установленным wheel. Python 3.14.7 (AMD64), `yami==0.1.1`, `grpcio==1.81.1`, `protobuf==6.33.5`, `mcp==2.3.0`. Импорт `yami.cli_next` из venv подтверждён.

| Сценарий | Код выхода | Что прошло |
| --- | ---: | --- |
| `smoke_router_next.py` | 0 | Exchange, managed ACL, state и calls, дедлайн после handoff, restart budget, штатная остановка и Windows owner exit. |
| `smoke_reconnect_next.py` | 0 | Новое поколение, очистка подписок, сохранение state после disconnect и его сброс после рестарта роутера. |
| `smoke_first_turn_next.py` | 0 | Minimal: CRLF и строка без перевода перед EOF. Full: история и изменение каталога. Оба профиля через pipe. |

SHA-256 артефактов проверенного прогона:

```text
6cafc4ff0b05225eee7b4a991e3cf02a66cc53961f8b73857a5f78e17b4bb5d8  yami-0.1.1-py3-none-any.whl
30320387e56adc2da8a3b1dfb57d035371e63675a8e6f942f2b923405cd2e303  yami-router.exe
```

Оба временных каталога удалены; отсутствие каждого подтверждено после очистки. Ошибок smoke и сервера в этих сценариях не выявлено, поэтому отдельного коммита исправлений нет. Windows Console Unicode/Ctrl+C и Linux VM этим прогоном не проверялись. Push не выполнялся.
