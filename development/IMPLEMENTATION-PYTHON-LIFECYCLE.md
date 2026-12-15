# Жизненный цикл Python-клиента

База `8704879`. Сверить `python/yami/client.py`, точку запуска `python/yami/cli.py`, Python-тесты и smoke reconnect со спецификацией и руководством модуля. Проверить завершение Connect, отмену локального waiter, незавершённые запросы при разрыве и отсутствие переноса состояния в новый Peer. В приоритете один подтверждённый поведенческий дефект, если есть. Починить в существующем шве, добавить адресную регрессию и запустить целевые Python-тесты. Не менять IDL и не расширять публичное API; если дефект не подтверждается, дать короткий отчёт с привязкой к тестам.

## Результат

Проверено в detached worktree `E:/yami-side-work/task-peer-8704879` от `2437504`: клиент, запуск/остановка CLI и reconnect сверены со спецификацией и §§ 3–5 руководства модуля. В рамках этих путей код и контракт совпадают с `8704879`.

Подтверждён один дефект: если отмена локального вызова попадает в ожидающий `grpc.aio.write()`, gRPC отменяет весь `Connect`. Регрессия с управляемой записью воспроизвела это до правки. Теперь начатая запись принадлежит соединению и держит блокировку до завершения; отмена очищает локальное ожидание, а поздний ответ игнорируется. Запись, уже начатая до отмены, может дойти до роутера. Регрессия проверяет, что следующий запрос записывается после первого и получает свой ответ на том же `Connect`. Отдельная проверка EOF подтверждает, что два незавершённых запроса получают `ConnectionClosed`, а очередь ожиданий очищается.

### Проверки

Windows, Python 3.14.7, grpcio 1.86.0. Команды PowerShell из worktree:

```powershell
$env:PYTHONPATH = 'python'
python -m pytest -q python/tests/test_router_client.py
python -m pytest -q python/tests/test_router_client.py python/tests/test_tools.py python/tests/test_first_turn_integration.py
python -m pytest -q python/tests/test_first_turn.py -k 'not monitor_does_not_read_stdin'
$router = 'E:/yami-side-work/artifacts-windows-first-turn/release/yami-router.exe'
python python/smoke_router.py $router
python python/smoke_reconnect.py $router
git diff --check
```

- До правки `test_router_client.py`: 1 падение новой регрессии (`stream.cancelled`), 3 прохода. После правки: 9 проходов в объединённом запуске; ещё 3 теста и 2 подтеста прошли в `test_first_turn.py`.
- Оба smoke прошли на имеющемся Windows-артефакте. `smoke_router` проверил обмен, штатную остановку и завершение дерева процессов при выходе владельца. `smoke_reconnect` подтвердил новый `generation`, истечение состояния первой сессии, свежий snapshot и отсутствие старой подписки.
- `test_monitor_does_not_read_stdin` падает на Windows также с базовым `client.py` из `2437504`: тест ожидает установку Linux-обработчика сигнала и вызывает `None`. `python python/smoke_first_turn.py $router` требует Linux; для проверки исправленного пути он не нужен. Бинарник не пересобирался.
