# Yami — coding assistant

Рабочий проект находится в `project/`: там CLI, ядро модели, роутер, инструменты и конфигурации MCP. Тесты, архитектурные заметки и локальная настройка OpenWork — в `development/`. Среда разработки (`.venv`), сессии (`data/`) и локальная конфигурация OpenWork (`.opencode/`) находятся рядом, но не входят в продукт.

## Структура

```text
project/                 основной продукт
  src/modular_agent/
    interfaces/           CLI и внешние интерфейсы
    configuration/        загрузка и слияние конфигурации
    model/                клиент модели и API
    contracts/            общие типы и протокол
    routing/              оркестрация, сессии и маршрутизация
    tools/                MCP-клиент и встроенные инструменты
  agent.manifest.json     единый манифест модулей, маршрутов и путей данных
  mcp.json                конфигурация MCP по умолчанию
  mcp-profiles/           именованные MCP-профили
development/
  tests/                  автоматические тесты
  architecture.md         описание архитектуры
  tooling/                настройки инструментария OpenWork
  pytest.ini              настройки запуска тестов

.venv/                    виртуальное окружение и скрипты CLI
data/sessions/            локальная история сессий
config/                   локальные настройки workspace OpenWork
```

## Установка и запуск

Нужен Python 3.11+. Все команды установки выполняются из папки `project/`.

Linux/macOS:

```bash
cd project
python3 -m venv .venv
source .venv/bin/activate
python -m pip install -e .
cp agent.config.example.json agent.config.json
```

Windows PowerShell (виртуальное окружение оставляем в корне workspace):

```powershell
Set-Location project
py -m venv ..\.venv
..\.venv\Scripts\Activate.ps1
python -m pip install -e .
Copy-Item agent.config.example.json agent.config.json
```

Задайте ключ API в переменной окружения `OPENAI_API_KEY` (или измените `core.api_key_env` в `project/agent.config.json`). Не храните ключ в репозитории. Запускайте команды из `project/`:

```bash
yami "Посмотри проект и предложи следующий шаг."
yami                         # интерактивный чат
yami --quiet-mcp "Привет"
yami --mcp-profile development --list-tools
```

CLI предлагает команды `yami` и `modagent`. Для параметров используйте `--profile fast|medium|hard`, `--session ID`, `--new-session`, `--json`, `--safe-mode` или `--no-safe-mode`.

## Конфигурация и MCP

- `project/agent.config.json` — локальные настройки агента; пример — `project/agent.config.example.json`.
- `project/mcp.json` — MCP-серверы по умолчанию; пример — `project/mcp.example.json`.
- `project/mcp-profiles/<имя>.json` — именованные профили, выбираемые через `--mcp-profile <имя>`.
- История сессий сохраняется в `project/data/sessions/`.

Относительные пути MCP, профилей и сессий задаются относительно каталога пользовательского `agent.config.json`, который обычно расположен в `project/`. Локальную конфигурацию и историю Git игнорирует.

## Ответы модели

Модель должна помещать каждый абзац или самостоятельную смысловую часть в отдельный `<answer>...</answer>` и закрывать тег, когда блок готов. Роутер выдаёт только завершённые блоки; незакрытые блоки и текст вне тегов не показываются.

## Тесты

Из корня workspace:

```powershell
.\.venv\Scripts\python.exe -m pytest -c development/pytest.ini -q
```

Или из Linux/macOS, если окружение создано в корне workspace:

```bash
../.venv/bin/python -m pytest -c development/pytest.ini -q
```
