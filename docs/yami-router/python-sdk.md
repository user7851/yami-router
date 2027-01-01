# Подключение через Python SDK

Пакет `yami` версии `0.3.0` поставляется отдельно и требует Python 3.11+.
Установите доверенный wheel командой `python -m pip install <путь-к-wheel>`
или укажите checkout SDK. Публичные фасады `ModuleClient`, `ControllerClient`
и прикладные модели экспортируются из `yami`.

```python
import asyncio
import os

from yami import BranchRule, ModuleClient, Ownership, Path, VersionSet


async def main():
    module_id = os.environ["YAMI_PARTICIPANT"]  # worker в bootstrap примера
    endpoint = os.environ.get("YAMI_ADDRESS") or f"unix://{os.environ['YAMI_SOCKET']}"
    credential = os.environ["YAMI_TOKEN"].encode("ascii")
    jobs = Path.root().key("jobs").key("worker")
    results = Path.root().key("results").key("worker")
    ownership = Ownership(
        roots=(results,),
        readable=(jobs, results),
        subscriptions=(jobs,),
        default_rule=BranchRule(readable=True, writable=True),
    )

    async with ModuleClient(
        endpoint, module_id, ownership, VersionSet("1", ("1",)),
        credential=credential,
    ) as module:
        result = await module.state.read([jobs.key("42")], timeout=5)
        slot = result.values[0]
        if not slot.absent and not slot.denial:
            return slot.value


if __name__ == "__main__":
    asyncio.run(main())
```

Контекст выполняет handshake, регистрацию и `ready`. Для полного жизненного
цикла держите его открытым и обрабатывайте публикации и чекпоинты.
В [сценарии миграции](migration.md) используйте `MigrationControl.checkpoint`
и `MigrationProposal(checkpoint=...)`; решение контроллера передаёт ID
предложения, `module_id` и наблюдавшиеся поколения. Для реализации другого
SDK используйте gRPC и [правила потока](stream.md).
