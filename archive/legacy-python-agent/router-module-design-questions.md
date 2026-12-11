# Текущая реализация роутера, ядра и модулей

> Документ описывает существующий Python MVP по коду, конфигурации и тестам. Это справка для переписывания проекта, а не целевая спецификация. Формулировки «не реализовано» и «не найдено» означают, что соответствующего механизма в текущей реализации не обнаружено. Целевые планы прежней итерации сохранены в `archive/legacy-python-agent/ideas.md` и `archive/legacy-python-agent/session-handoff.md`; актуальный handoff новой реализации — `development/IMPLEMENTATION-HANDOFF.md`.

## 1. Краткая карта системы

```text
CLI / вызывающий код
   │ Request
   ▼
Router ───── OpenAICompatibleCore ───── OpenAI-compatible Chat Completions API
   │                 ▲
   ├─ Python modules ┘ ToolSpec / ToolCall
   ├─ MCP stdio adapter ── MCP server process
   ├─ block routes ─────── output/event handlers
   └─ JSONL session history and events
```

Основной путь выполнения:

1. `modular_agent.interfaces.cli:main` читает аргументы и вызывает `load_config()`.
2. CLI создаёт `Router(config, modules={"cli": CLIModule()})`.
3. Router формирует доступный реестр инструментов и запускает цикл модели для `Request`.
4. `OpenAICompatibleCore.complete()` отправляет сообщения модели, возвращая текст и/или вызовы инструментов.
5. Router исполняет вызванный инструмент, добавляет результат в историю, продолжает цикл и выдаёт `Event`-ы.
6. Завершённые блоки маршрутизируются; CLI выводит их обычным текстом или JSONL.
7. История и события сохраняются в JSONL. CLI закрывает Router в `finally`.

Точка входа пакета — `archive/legacy-python-agent/project/modular_agent/interfaces/cli.py`; скрипты `yami` и `modagent` объявлены в `archive/legacy-python-agent/project/pyproject.toml` и ведут к `main()`.

## 2. Состав текущей реализации

| Область | Фактически реализовано | Основной код |
|---|---|---|
| Вход | CLI: позиционный prompt, интерактивный режим, JSON из stdin; JSONL или текстовый вывод | `interfaces/cli.py` |
| Модель | Один OpenAI Chat Completions-совместимый HTTP-адаптер; native tools или JSON tool mode; SSE streaming | `model/core.py` |
| Роутер | Цикл model/tool, реестр инструментов, маршрутизация блоков, статусы и завершение | `routing/router.py` |
| Python-модули | `tools()` для объявления и `execute()` для вызова; legacy entry points тоже поддержаны | `contracts/protocol.py`, `routing/router.py` |
| Внешние модули | MCP через stdio; discovery/call через MCP SDK | `tools/mcp_client.py` |
| Каталог | `modules.json`, профили, enable/visibility, локальные конфиги | `configuration/loader.py`, `modules.json` |
| Маршруты | Сопоставление типа блока с получателем; стандартный маршрут `answer → caller` | `agent.manifest.json`, `routing/router.py` |
| Сессии | История и события append-only в JSONL, checkpoint и восстановление незавершённых вызовов | `routing/router.py` |

Текущий каталог содержит `answer` (output/caller, включён), `filesystem` (MCP, включён), `shell` (MCP, выключен) и `calculator` (Python, выключен). Профиль `development` включает filesystem и оставляет shell выключенным. См. `archive/legacy-python-agent/project/modules.json` и конфиги в `archive/legacy-python-agent/project/modules/`.

## 3. Конфигурация и загрузка

### Источники и приоритет

- Пользовательский JSON-конфиг задаётся через `--config`, `MODAGENT_CONFIG` или файл `agent.config.json` в корне проекта. При отсутствии файла используются `DEFAULT_CONFIG` из `configuration/loader.py`.
- `.env` читается при наличии для корня проекта; значения добавляются через `os.environ.setdefault`, поэтому существующие переменные среды сохраняются.
- Значения пользовательского конфига глубоко сливаются с defaults: словари сливаются рекурсивно, остальные значения заменяют прежние.
- Манифест по умолчанию — `agent.manifest.json`. Его `routes`, `mcp.catalog`, `mcp.default_config`, `mcp.profiles_dir` и `paths` задают defaults, если пользовательский router-конфиг не переопределил соответствующие значения.
- Если каталог не указан и в base directory есть `modules.json`, он используется как каталог.
- Эффективная конфигурация записей модулей формируется: базовый каталог → выбранный профиль → `router.mcp_overrides`. Для MCP применяется также содержимое `config_file`; overrides верхнего уровня добавляются поверх конфигурации.
- Параметры запроса могут перекрыть defaults запроса (например profile, system, max_steps).

### Валидация и ошибки

- Корни конфига и манифеста должны быть JSON-объектами. Манифест поддерживает version 1 (если поле отсутствует, считается 1); каталог требует `version: 1`.
- Валидируются известные типы, имена, уникальность, `kind`, `visibility`, профили, маршруты и отдельные поля. Это ручная проверка, не полная JSON Schema; в целом неизвестные поля не являются запретом.
- Ошибки чтения/версии/структуры базового каталога или манифеста могут прервать загрузку. Некорректный legacy `mcp_config` при загрузке серверов логируется и может быть пропущен, не отменяя Router целиком.
- Несуществующий выбранный профиль приводит к ошибке. Профиль должен быть простым именем.
- Относительные основные пути разрешаются от каталога конфига (defaults — от корня проекта). Для MCP `config_file` дополнительно проверяется путь относительно корня проекта.

Основной пример — `archive/legacy-python-agent/project/agent.manifest.json`; каталог — `archive/legacy-python-agent/project/modules.json`. В `archive/legacy-python-agent/project/agent.config.example.json` приведён пример настроек API и роутера.

## 4. Загрузка и жизненный цикл модулей

### Python-модули

- Источником разрешённых записей является каталог/legacy-манифест; наличие Python entry point само по себе не отменяет allowlist.
- `kind: python` загружается по `implementation` (путь `module:Class`); поддержан и legacy entry point механизм группы `modular_agent.modules`.
- Если `router.modules` содержит запрошенные имена, загружаются соответствующие доступные записи; если список пуст, Router автоматически запрашивает включённые Python/legacy записи каталога.
- Модуль должен предоставлять `tools()` и `execute(name, arguments)`. Повторная регистрация одного имени может группировать нескольких владельцев.

### MCP-модули

- Поддерживается transport `stdio`. Команда передаётся как executable и массив `args`; shell-строка не используется.
- MCPServer и его event loop/thread создаются при создании Router, но дочерний MCP-процесс и соединение создаются лениво при первом обращении к tools.
- При подключении выполняются MCP initialize/handshake и `list_tools()`. Перед исполнением вызывается повторное получение списка инструментов.
- Инструменты MCP получают имя с префиксом сервера: `server.tool`. Входная схема MCP переносится в `ToolSpec.parameters`.
- `cwd` по умолчанию — cwd процесса; при загрузке из каталога относительный cwd разрешается от base directory. Для дочернего процесса копируется всё родительское окружение и накладывается `env` из настроек.
- Сессия MCP живёт до `Router.close()`. Закрытие проходит по модулям, затем loop/thread останавливается; ожидание thread ограничено 5 секундами. Гарантия принудительного уничтожения зависшего процесса/его потомков не обнаружена.
- Другие transports, контейнеризация и sandbox в коде не реализованы.

### Отказы и коллизии

- Ошибка загрузки или discovery отдельного модуля логируется/отражается в предупреждениях; Router старается продолжить работу с другими.
- Совпавшие имена инструментов с одинаковыми схемами могут обслуживаться несколькими владельцами; конфликтующие схемы не публикуются/не вызываются.
- Ошибки вызова учитываются по модулю. После `router.module_failure_limit` последовательных исключений модуль выключается (`enabled = false`); успешный вызов сбрасывает счётчик.
- Текущий механизм повторов `router.tool_retries`: `default`, `by_error`, `by_module`. Число означает дополнительные попытки сверх первой; default — 0. Повторяется исключение, но обычный структурированный результат с `error` автоматически не ретраится. Backoff/jitter и идемпотентность не встроены.

## 5. Контракт и данные

Типы находятся в `archive/legacy-python-agent/project/modular_agent/contracts/protocol.py`:

- `Request`: текст `content`, опциональные `profile`, `session_id`, `system`, `metadata`, `max_steps`, `request_id`.
- `Block`: `type`, произвольный `content`, `metadata`.
- `ContextBlock`: `source`, произвольный `content`, `metadata`, `target` (обычно `next_model_call`, также используется `persist_only`).
- `Event`: `event` из `block/status/tool/finished`, возможные `block`, `status`, `metadata`, `destination`, `message`, `data`.
- `ToolSpec`: `name`, `description`, JSON Schema-подобный `parameters`.
- `ToolCall`: `id`, `name`, `arguments`.
- `ModelResult`: текст, tool calls, исходное assistant message, model и usage.
- `ModuleEvent` объявлен, но в основном рабочем event-dispatch потоке не используется.
- `Module` — минимальный Python `Protocol` с `tools()` и `execute()`.

Ограничения текущего контракта:

- Он внутренний Python API, не сериализованный межпроцессный универсальный контракт; версионирование отсутствует.
- `Request.content` — строка; блоки допускают `Any`, но это не доказывает полноценную поддержку мультимодальных данных.
- `metadata` — произвольные словари; строгой схемы для большинства полей нет.
- Нет общего lifecycle для произвольных capability, здоровья/готовности, deadline/cancel, входных событий, backpressure или универсального stream.
- Корреляция опирается на session/run/request/tool-call IDs, но отдельного универсального ID каждого дочернего вызова нет.

## 6. Цикл модели и инструменты

1. Router строит системные инструкции и историю сообщений, добавляя восстановленные/сессионные данные.
2. Доступные инструменты передаются `core.complete()`.
3. Core выбирает модель по profile и `core.profile_order`; при отсутствии запрошенного профиля выбирает ближайший доступный по порядку и возвращает предупреждение.
4. Для `tool_mode: native` ToolSpec преобразуется в API function tools; точки в имени заменяются на `__` и преобразуются обратно. Для `json` список инструментов добавляется в system instruction, а JSON action распознаётся в ответе.
5. При streaming Core разбирает SSE `data:` chunks, собирает текст/tool calls/usage. Router может собирать текст в блоки, но наружу выдаёт завершённые блоки, а не поток каждого токена.
6. Router исполняет выбранные инструменты, добавляет результаты в историю и продолжает до ответа или достижения ограничений.

Ограничения выполнения задаются, среди прочего, `max_steps`, `max_tool_calls`, `max_repeated_tool_calls` и `max_runtime_seconds`. HTTP вызов модели имеет timeout (default 90 секунд). Общая отмена сетевого запроса не реализована; обработка модели в worker thread может продолжаться после превышения времени Router. Отдельный timeout на MCP tool call не найден.

Реализован только OpenAI-compatible Chat Completions адаптер (`model/core.py`). Других provider adapters в пакете не найдено. HTTP построен на стандартном `urllib`; API key берётся из переменной `core.api_key_env` (default `OPENAI_API_KEY`). SSE streaming включается при наличии callback. Энд-ту-энд мультимодальная передача не реализована/не подтверждена тестами.

## 7. Маршрутизация блоков и события

- Текущие правила имеют форму `{type, to}` и читаются из манифеста/`router.routes`.
- Router сопоставляет точный block type или `*`, затем вызывает обработчики по порядку.
- Если маршрутов нет, блок доставляется caller. Если список маршрутов задан, но совпадения нет, блок может не быть доставлен.
- `to: caller` создаёт выходной Event для вызывающей стороны; получатели вида `module.command` могут обрабатываться `handle_event`.
- CLI при запуске преобразует маршрут `answer → caller` в `answer → cli.answer`. Для `answer` есть caller fallback, если обработчик недоступен.
- `ContextBlock` может записываться и добавляться в следующий вызов модели; общий универсальный канал между любыми capabilities отсутствует.
- Доставка обработчикам последовательная. Параллельные цепочки, fan-in, произвольные преобразования, event sources и общий язык условий не реализованы.
- События включают status/think, status/tool_call, tool/tool_result или tool/error и finished; поля и дополнительные детали находятся в `routing/router.py`.

Специальные имена и ветви, включая CLI `answer`, `router.list_modules` и `router.list_tools`, означают, что текущий роутер пока не является полностью универсальным диспетчером без специальных случаев.

## 8. Сессии и сохранение

- `session_id` поступает из CLI/Request; Router создаёт ID при отсутствии. `run_id` берётся из `request_id` или генерируется.
- История/события пишутся в append-only JSONL `<session_id>.jsonl` в `router.session_dir`.
- Сохраняются сообщения модели, вызовы и результаты инструментов, события, usage и checkpoints.
- При продолжении Router восстанавливает историю; повреждённые JSONL-строки пропускаются. Checkpoint позволяет восстановить незавершённый вызов, но повторное исполнение такого вызова может повторить side effect.
- `/clear` в интерактивном CLI создаёт новый session ID; прежний файл не удаляется.
- Отдельного session store module, базы данных, межпроцессной блокировки, пространств памяти или сессионных overrides доступности/маршрутов и rollback нет.
- В JSONL записываются пользовательский текст и данные вызовов/результатов; общего механизма redaction или ограничения размера нет.

## 9. Безопасность и наблюдаемость: фактические границы

- API key модели читается из env. MCP наследует всё окружение процесса и может переопределять его конфигурацией `env`; allowlist env отсутствует.
- MCP процессы работают с правами текущего пользователя ОС. Sandbox/изоляция файлов и ресурсов не реализованы.
- Каталог ограничивает объявленные модули, а пути MCP config ограничиваются корнем проекта в соответствующем загрузчике; универсальной проверки команд, аргументов и прав на операции нет.
- Исключения tool обычно скрываются от вызывающего как безопасная ошибка действия; logger может получить диагностические детали. Общего redaction для секретов нет.
- CLI печатает статусы/события; JSON-режим выдаёт NDJSON. Router/MCP используют Python logging. JSONL сессия одновременно служит историей и частью восстановления.

Это описание поведения, не рекомендация: фактические границы безопасности не следует принимать за sandbox или полноценную систему секретов.

## 10. Что именно не следует считать реализованным

По текущему коду и проверочным заметкам не обнаружены:

- Rust ядро/роутер или Rust plugin API — текущая реализация Python.
- Универсальный, версионируемый wire-контракт для внешних модулей.
- Независимая модель capability/operation и общий lifecycle любого модуля, помимо инструмента.
- Универсальные правила маршрутизации событий и преобразования блоков.
- Таймауты/отмена для MCP-вызовов и гарантированное завершение зависших процессов.
- Sandbox, изоляция env, секретный broker, общая redaction логов.
- Типизированный end-to-end контракт для image/audio/video.
- Сессионные overrides инструментов/правил и rollback.
- Отдельные подключаемые модули памяти, контекста, prompt, tokenizer, browser, Telegram/web или subagents.
- Полноценная параллельность инструментов, асинхронный запуск/fan-in и многопользовательское разделение.

## 11. Тесты и проверка реализации

Основные тесты находятся в `archive/legacy-python-agent/tests/`:

- `test_router.py` — цикл модели/инструментов, маршруты, ошибки, повторы, сессии и восстановление.
- `test_cli.py` — CLI, конфигурация, ввод и вывод.
- `test_core_http.py` — локальный HTTP сервер, API payload, tools, usage и streaming-поведение.
- `test_mcp_client.py`, `test_mcp_router.py`, `test_mcp_profiles.py` — MCP stdio, catalog/profile/allowlist и ошибки.

Тесты в основном используют FakeCore/FakeModule, локальный HTTPServer или локальный MCP fixture; для обычного прогона внешний модельный API не требуется. Handoff фиксирует последнюю известную проверку 83 теста, но это исторический результат, не новая проверка текущего состояния.

Известные пробелы тестирования: зависший процесс и гарантии отмены, process resource limits, секреты в полном наборе логов, мультимодальный round-trip, universal wire contract, межъязыковые fixtures, параллельные маршруты и exactly-once для side effects.

## 12. Файлы для быстрого чтения

| Файл | Для чего смотреть |
|---|---|
| `archive/legacy-python-agent/project/modular_agent/routing/router.py` | загрузка модулей, цикл запуска, инструменты, маршруты, сессии, ошибки |
| `archive/legacy-python-agent/project/modular_agent/contracts/protocol.py` | Python типы и минимальный Module protocol |
| `archive/legacy-python-agent/project/modular_agent/model/core.py` | API запрос, выбор модели, native/JSON tools, SSE |
| `archive/legacy-python-agent/project/modular_agent/tools/mcp_client.py` | MCP stdio lifecycle, discovery и вызовы |
| `archive/legacy-python-agent/project/modular_agent/configuration/loader.py` | defaults, чтение и валидация конфигов, catalog/profile layers |
| `archive/legacy-python-agent/project/modular_agent/interfaces/cli.py` | фактический CLI entry point и сборка компонентов |
| `archive/legacy-python-agent/project/agent.manifest.json` | пути и block routes |
| `archive/legacy-python-agent/project/modules.json` | допустимые модули и профиль development |
| `archive/legacy-python-agent/architecture.md` | краткое сверенное описание MVP и границ |
| `archive/legacy-python-agent/ideas.md` | целевые идеи, отдельно от текущей реализации |
| `archive/legacy-python-agent/session-handoff.md` | состояние проекта и дальнейший план; не считать будущие пункты реализованными |
| `archive/legacy-python-agent/tests/` | поведенческие примеры и регрессионные тесты |
