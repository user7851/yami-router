# RouterLink Next: документационный срез

База `ee19725`, worktree `E:/yami-side-work/next-doc-cutover-ee19725`. Канонический Next guide перенесён в корневой `MODULE-GUIDE.md`; черновик-дубль удалён. README ведут к guide, platform spec описывает bootstrap и процессы, wire reference — правила кадров и сессии. В историческом design исправлена ссылка на v1. Guide и wire reference называют файлы так, как их складывает `release.yml`, включая плоский каталог артефактов.

На этой базе production listener уже v2-only, совместный Next-релиз не заявлен. `result_part_bytes` — верхнеуровневая настройка bootstrap, текущий серверный default 64 KiB, отдельно от клиентского `Peer(part_bytes=...)` и лимита protobuf-конверта 8 MiB. Linux/Windows матрица продолжается; итоговое значение не выбрано.

Публичный [v0.1.1](https://github.com/user7851/yami-router/releases/tag/v0.1.1) проверен через `GET /repos/user7851/yami-router/releases/tags/v0.1.1`: опубликован, содержит `MODULE-GUIDE.md` и `router_link.proto`. `git ls-remote origin 'refs/tags/v0.1.1*'` вернул `8704879dee05ae6dc4df9a470da8c3212d228cb2`; у локального одноимённого тега другой SHA. Guide и platform spec прочитаны с GitHub по публичному SHA; ссылки закреплены на нём.

## При включении Python-среза

Проверен доступный коммит `ebae4c505dc4bfb91a9882506dd3a14195d6a768` (`git show` и `git diff ebae4c5^ ebae4c5 -- python/yami python/examples`). Он ещё не входит в `ee19725`. Сигнатуры `Peer`, `launch` и `first_turn_cli_next.run`, а также последовательность `Ready` → подтверждение подписок → seed → активация в CLI сохранены. `result_part_bytes` остаётся настройкой прямого bootstrap; `launch` не принимает этот аргумент. После включения коммита:

| Место | Обновить |
| --- | --- |
| `MODULE-GUIDE.md`, введение и **Install and select a profile** | Снять оговорку о предстоящем переключении. В обеих командах использовать `python -m yami.cli` (или установленный `yami`). Ссылки на те же `next-*.json` сохраняются; в них уже переключены команды model, tools и context. |
| `MODULE-GUIDE.md`, **Python Peer and session setup** и **Example: supervised Next worker** | Заменить оба `from yami.client_next import Peer` на `from yami.client import Peer`. `router_link_next_pb2` остаётся прежним. |
| `MODULE-GUIDE.md`, **Example: launch from your own host** | Заменить `yami.cli_next.launch` в описании и `from yami.cli_next import launch` в примере на `yami.cli`. Ссылка на `first_turn_cli_next.run` в описании CLI остаётся корректной: именно её вызывает CLI. |
| `README.md`, **Install and run**; `python/README.md`, абзац перед **Regenerate bindings** | В README убрать оговорку об explicit Next CLI. В Python README описать штатные `yami` / `python -m yami.cli`, `yami.cli.launch`, `yami.client.Peer`; имена с `_next` остаются рабочими. Старые `first-turn-*.json` относятся к выпущенному v1, а не к новому wheel. |

## Проверки

- В семи обновлённых документах проверены 46 относительных ссылок и якорей. Два Python-примера прошли `ast.parse(..., feature_version=(3, 11))`; четыре блока JSON — `json.loads`; три shell-блока — `bash -n -s`; PowerShell-пример — `System.Management.Automation.Language.Parser::ParseInput`. Три профильных JSON прочитаны и сравнены с `ebae4c5`: отличаются только имена worker-модулей в `command`. Сигнатуры документированных методов сравнены через AST; реэкспорт `Peer` и `launch` подтверждён.
- `actionlint .github/workflows/release.yml` (1.7.12) прошёл. Дословный блок **Verify the Next release contract and publisher manifest** выполнен локально через `bash -e -o pipefail -s`: три настоящих документа/IDL и два синтетических архива с `.sha256` прошли проверку семи имён и контрольных сумм; подстановка guide только с `router_link.proto` дала код 1. Scratch удалён автоматически.
- `git diff --check` прошёл. Сборки, runtime-примеры, Linux VM и GitHub Actions не запускались. В коммите только Markdown; тега, релиза и push нет.
