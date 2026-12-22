# Первый ход CLI на Windows

База и воспроизведение — [отчёт Windows](IMPLEMENTATION-BASELINE-GATE.md). На Windows `stdin_lines()` вызывает неподдерживаемый `loop.add_reader`; проверка режима monitor ожидает Unix-обработчик сигнала и падает. Это отдельный срез от lifecycle `Peer`.

Исправить чтение stdin в Windows CLI с корректной обработкой EOF и отмены ожидания при завершении. Сохранить на Linux действующее неблокирующее чтение. Проверить, что прекращение CLI не ждёт ввода бесконечно; не переносить проблему в shutdown default executor. Исправить оснастку monitor, чтобы она завершала цикл на Windows и всё так же проверяла отсутствие чтения stdin.

Критерий: целевой pytest проходит на Windows; минимальный и полный первый ход проходят через штатный CLI на реальном роутере, без подмены реализации stdin. По возможности расширить существующий smoke переносимыми сценариями и подключить в Windows CI, сохранив отдельные Linux-only проверки остановки сигналом и дедлайна. Если это требует чрезмерного расширения, зафиксировать точный фактический Windows-прогон и границы.

## Результат

База — `1aeb325ed19a0fd0714bb11e2c65bc4c5ad031f4`. В Windows CLI читает байты из raw stdin отдельным daemon-потоком по запросу очередной порции. Отмена ожидания завершает асинхронный генератор; даже если системное чтение ещё ждёт ввода, оно не удерживает интерпретатор и не участвует в остановке default executor. Общий разбор сохраняет CRLF, декодирование stdin и последнюю строку без перевода строки. Linux по-прежнему использует `add_reader` и `os.read`. Тест monitor завершает `_run` через закрытие потока событий и проверяет, что чтение stdin не запускалось.

### Проверка на Windows

Windows 11 x64 (10.0.26100), CPython 3.14.7, локально установленный пакет `.[tools]`, pytest 9.2.0. Использован [официальный релиз `v0.1.1`](https://github.com/user7851/yami-router/releases/tag/v0.1.1), архив `yami-router-windows-x86_64.zip`: SHA256 `bb25aa356e2d65b8662c697c82e9fb3c49db312fb38aa4481de035e03e28cdb9` совпал с опубликованным `.sha256` до распаковки. Rust и Cargo-файлы совпадают с тегом; локально выполнен `cargo fmt --all -- --check`, повторной сборки и прогона Rust-тестов не было.

```powershell
$scratch = 'E:/yami-side-work/artifacts-windows-first-turn'
$python = "$scratch/venv/Scripts/python.exe"
$router = "$scratch/release/yami-router.exe"
& $python -I -B -c 'import mcp.shared.memory'
& $python -I -B -m pytest -q -p no:cacheprovider python/tests/test_first_turn.py python/tests/test_first_turn_integration.py python/tests/test_tools.py python/tests/test_context.py python/tests/test_router_client.py
& $python -I -B python/smoke_router.py $router
& $python -I -B python/smoke_reconnect.py $router
& $python -I -B python/smoke_first_turn.py $router
```

- Pytest: **15 тестов и 2 подтеста прошли**. Новый регрессионный тест проверяет, что subprocess завершает `asyncio.run` после отмены чтения с неполной строкой и открытым stdin.
- Startup/shutdown и reconnect smoke прошли. First-turn smoke запускает штатный `python -m yami.cli`: минимальный профиль проверил CRLF, последний ход на EOF и отсутствие вызовов; полный — историю (0/1/2), отключение и восстановление инструмента, ровно два вызова. Оба CLI завершились с кодом 0; журналы заканчиваются `router.stop`.
- Отдельный локальный прогон: после готовности модели завершён роутер, запущенный тестовым CLI. При открытом stdin с неполной строкой штатный CLI сам завершился с ожидаемым кодом 1 в пределах 8 секунд.
- First-turn smoke подключён к Windows CI. Linux CI сохраняет сценарии `SIGKILL` менеджера и дедлайна при `SIGSTOP` инструмента. GitHub Actions, нативный Linux и интерактивный ввод из Windows-консоли в этом прогоне не проверялись.
