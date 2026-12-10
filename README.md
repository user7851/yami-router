# Modular Agent MVP

Минимальная модульная агентская система на Python: CLI передаёт нормализованный запрос, роутер вызывает ядро модели через OpenAI-совместимый Chat Completions API и доступные подключаемые модули. Наружу выдаются завершённые блоки и отдельное NDJSON-событие `finished`; сессии пишутся в JSONL.

## Установка

Требуется Python 3.11+. В Ubuntu/Linux из корня проекта:

```bash
python3 -m venv .venv
source .venv/bin/activate
python -m pip install -e .
cp agent.config.example.json agent.config.json
```

В Windows PowerShell:

```powershell
py -m venv .venv
.\.venv\Scripts\Activate.ps1
python -m pip install -e .
Copy-Item agent.config.example.json agent.config.json
```

`agent.config.json` — локальная конфигурация, ключи в неё не помещайте. Файл игнорируется git.

## Настройка

Задайте секрет в переменной окружения `OPENAI_API_KEY` (или измените `core.api_key_env`):

```bash
export OPENAI_API_KEY='ваш-ключ'
```

PowerShell:

```powershell
$env:OPENAI_API_KEY = 'ваш-ключ'
```

В `agent.config.json` настройте:

- `core.base_url` — базовый URL API;
- `core.endpoint` — путь Chat Completions. Можно указать `/chat/completions` относительно base URL или полный путь, например `/v1/chat/completions`;
- `core.models` — соответствие профилей `fast`, `medium`, `hard` ID моделей;
- `core.tool_mode` — режим вызова инструментов: `native` для API с OpenAI tool calling (по умолчанию) либо `json` для совместимых API, которые принимают только messages и возвращают структурированный JSON вида `{"tool":"calculator.evaluate","arguments":{"expression":"6 * 7"}}`;
- `core.profile_order` — порядок от меньшей к большей пригодности; если профиль отсутствует, выбирается ближайший настроенный профиль сверху, либо последний снизу, если сверху нет;
- `router.defaults` — параметры запуска по умолчанию. Явные параметры запроса имеют приоритет;
- `router.modules` — имена legacy Python-модулей (по умолчанию список пуст);
- `router.mcp_config` — путь к JSON-файлу списка MCP-серверов (по умолчанию `config/mcp.json`);
- `router.mcp_profiles_dir` — каталог именованных MCP-профилей (по умолчанию `config/mcp-profiles`);
- `router.block_type` — тип блока обычного текстового ответа (по умолчанию `answer`);
- `router.routes` — правила направления блоков по `type` (или `*`) в `caller` либо подключённый модуль.

## Запуск

```bash
modagent "Сколько будет 6 * 7? Используй calculator.evaluate."
```

CLI печатает текстовые блоки и в конце `[finished: completed]` (или другой статус). Для машинного протокола используйте JSONL:

```bash
echo '{"content":"Привет","profile":"fast","session_id":"demo-1"}' | modagent --json
```

Каждая строка будет JSON-событием `block` или `finished`. Альтернативно используйте `--profile fast|medium|hard` и `--session ID`. Без заданной сессии для запуска генерируется новая. История и события сохраняются в `data/sessions/<session_id>.jsonl`. Для истории передавайте постоянный `session_id`.

## MCP-серверы

Роутер подключает локальные MCP-серверы по `stdio`. Их список и включённость задаются одним файлом `config/mcp.json` (пример — `config/mcp.example.json`):

```json
{
  "servers": [
    {
      "name": "filesystem",
      "status": "enabled",
      "transport": "stdio",
      "command": "cmd",
      "args": ["/c", "npx", "-y", "@modelcontextprotocol/server-filesystem", "."]
    }
  ]
}
```

`config/mcp.json` — профиль по умолчанию. Дополнительные профили хранятся как отдельные файлы в `config/mcp-profiles/<имя>.json`; выберите один через `modagent --mcp-profile development "..."`. Для просмотра обнаруженных инструментов используйте `modagent --mcp-profile development --list-tools`. Имя профиля — простое имя файла, без пути. Неизвестный профиль считается ошибкой. Для долгой работы передайте стабильный `--session ID`; `--usage --session ID` покажет суммарные входные и выходные токены ответов модели, если API их предоставляет. В событии `finished` статистика также доступна в `metadata.usage`, вместе с числом шагов, вызовов инструментов и длительностью.

Сервер filesystem ограничивает операции переданными ему каталогами. Установите команду сервера отдельно. MCP-клиент держит долгоживущую `stdio`-сессию на протяжении работы агента, получает схемы инструментов и маршрутизирует вызовы с именами `имя_сервера.имя_инструмента`. Серверы со статусом `disabled` пропускаются.

Переменные окружения задаются через `env`, рабочий каталог — через `cwd`. `mcp-shell-server` запускает разрешённые программы с правами процесса агента: это не sandbox, а allowlist только прямых команд; для доверенной разработки добавьте нужные команды в `ALLOW_COMMANDS`. `sudo` работает только если настроен для учётной записи. Для недоверенного кода требуется внешняя изоляция VM/OS.

В профиле `development` filesystem включён, shell-сервер выключен по умолчанию. Чтобы использовать shell в Linux/macOS, установите `mcp-shell-server` в активное Python-окружение (например, `python -m pip install mcp-shell-server==1.1.15`), затем включите его статусом `enabled`. Его allowlist ограничивает имена запускаемых программ, но не изолирует файловую систему: разрешённые команды действуют с правами процесса агента. Включайте только для доверенного кода и дополните allowlist нужными программами. В Windows этот сервер несовместим из-за импорта отсутствующего модуля `pwd`.

Старые Python entry point-модули пока поддерживаются через `router.modules`, но новый рекомендуемый формат подключения — MCP.

## Проверки

```bash
python -m pip install pytest
python -m pytest
```

Тесты проверяют цикл модели и инструмента, выдачу блока/завершение, загрузку и выбор MCP-профиля, обработку неизвестного профиля, MCP discovery и вызов локального тестового сервера. Реальный внешний API и удалённый MCP-сервер в тестах не вызываются.

