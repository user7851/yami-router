# Python CLI и модули Yami

Встраиваемый Router/Core (`router_native`, протокол `ModuleLink`) собирается отдельно от CLI и демона Yami. Из корня репозитория:

```sh
cd python
python -m maturin build --release --locked --offline --out ../wheels
```

Установите полученный `router_native` wheel в отдельное окружение. Исходная директория `python/router_native` содержит Python API, но не скомпилированное расширение; проверяйте установленный пакет без `PYTHONPATH=python`. См. [план интеграции](../development/ROUTERLINK-NEXT-MIGRATION-PLAN.md) и [проверки ModuleLink](../development/protocol/conformance/README.md).

Linux-команды установки — в [README](../README.md). Python-пакет `yami` содержит CLI и клиент; отдельный `yami-router` собирается через Cargo.

Готовые конфигурации: [минимальный ход](examples/first-turn-minimal.json) и [ход с MCP и историей](examples/first-turn-with-history.json). Команды запуска и ожидаемый вывод — в [руководстве по прикладному сценарию](../development/TRANSITION-APP-INTEGRATION.md).

## Конфигурация

```json
{
  "subscriptions": ["example.*"],
  "variables": {"example.locale": "ru"},
  "modules": {
    "worker": {
      "command": [".venv/bin/python", "worker.py"],
      "restart_limit": 3,
      "access": {
        "publish": ["example.ready"],
        "subscribe": ["example.request"],
        "read_variables": ["example.locale"],
        "provide": ["example.echo"],
        "call": []
      }
    }
  }
}
```

Передайте файл через `--config`. Команда запускается с аргументами из массива, без оболочки, относительно текущего рабочего каталога CLI. Модули передают прикладной вывод через gRPC; `stdout` отключён, `stderr` наследуется. Все поля верхнего уровня необязательны. `restart_limit` по умолчанию `0`; отсутствующее право означает запрет. Начальные переменные появляются, когда CLI отправит их; модуль должен обрабатывать и снимок, и последующие изменения.

## Модуль `worker.py`

```python
import asyncio
import json

from yami.client import Peer


async def main():
    async with Peer.from_env(operations=["example.echo"], subscriptions=["example.request"]) as peer:
        await peer.publish([("example.ready", {"ready": True})])
        async for frame in peer.events():
            if frame.HasField("invoke"):
                await peer.reply(frame.id, json.loads(frame.invoke.json))


asyncio.run(main())
```

Супервизор передаёт `YAMI_SOCKET`, `YAMI_PARTICIPANT` и `YAMI_TOKEN`. Обрабатывайте события через одного потребителя `peer.events()`. `peer.snapshot` — начальный снимок, а не автоматически обновляемый кэш. Завершившийся `Peer` не переподключается и не повторяет вызовы.

## Разработка

Из корня репозитория, после изменения `router_link.proto`:

```sh
python -m pip install grpcio-tools==1.81.1
python -m grpc_tools.protoc -I development/protocol --python_out=python/yami development/protocol/router_link.proto
```

Минимальная сквозная проверка на Linux после установки пакета и сборки роутера:

```sh
.venv/bin/python python/smoke_router.py ./target/debug/yami-router
```
