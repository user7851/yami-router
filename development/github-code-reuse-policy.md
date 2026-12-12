# Политика изучения и переноса кода с GitHub

**Статус:** нормативная политика разработки Router/Core. Применяется совместно с `router-platform-specification.md`; не меняет wire contract, профили или ответственность подсистем.

## 1. Основное правило

Ядро и router не используют чужие библиотеки, SDK, framework или готовые программы как runtime-компоненты. Мы можем исследовать открытые реализации на GitHub, чтобы сократить объём собственной разработки, и переносить подходящие алгоритмы или крупные согласованные блоки кода в собственные подсистемы. Перенесённый код адаптируется, тестируется и сопровождается проектом как собственный исходный код с соблюдением лицензии и атрибуции.

Не подключать crate только потому, что его API удобен; не запускать внешний sidecar/bridge, чтобы скрыть отсутствие нужной реализации в router. Это правило не запрещает закреплённые инструменты разработки/codegen, создающие артефакты из собственных исходников проекта. Исключения для runtime dependencies требуют отдельного решения пользователя и записи в этом документе.

## 2. Где изучение upstream может дать наибольший эффект

Кандидатные области ниже — направления исследования, не утверждение, что код уже найден, проверен или перенесён. Каждый перенос требует отдельного технического предложения и аудита по §3.

| Подсистема | Что исследовать/перенести | Что остаётся собственным |
|---|---|---|
| MCP client и протокольные transports | Парсинг/сериализация сообщений, state machine initialization/capabilities, stdio и Streamable HTTP, пагинация и обработка ошибок из зрелых MCP-реализаций | Собственный MCP adapter, connection/process lifecycle, auth policy, limits, retries/cancellation и сопоставление MCP с моделью router. MCP не заменяет контракт пользовательских/сгенерированных модулей. |
| JSON Schema `router-json-schema-1` | Структуры обхода схемы, компиляция refs, эффективная проверка типов/ограничений и техники bounded validation | Строгий parser, ровно утверждённый keyword subset, binary64/JCS equality, deterministic work accounting, запреты на внешние refs/coercion/defaults и ошибки профиля. Универсальный validator нельзя переносить без адаптации. |
| JSON и JCS | Корректная canonicalization по RFC 8785, Unicode handling, escaping, numeric formatting и тестовые векторы | Точная числовая семантика профиля, strict duplicate-key rejection, limits, digest identity и ошибки. Не подменять canonical JSON обычной сериализацией. |
| Protobuf/gRPC bindings | Использовать code generator как закреплённый build-time tool; изучить алгоритмы framing/flow control только если они нужны собственному transport layer | Собственный IDL, protobuf совместимость, semantic envelope/outcomes, security policy и conformance fixtures. Generated code не является источником семантики. |
| Process lifecycle | Алгоритмы безопасного завершения дерева процессов, обнаружение выхода, readiness и platform-specific primitives | Router-owned lifecycle states, deadlines, restart policy, generation fencing, no replay, stdout/stderr separation и доказательство descendant cleanup на Linux. |
| Configuration | Детерминированные техники layered parsing, source provenance, диагностика и validation | Порядок precedence, explicit replace/no deep merge, path resolution, credential references, конечные limits и immutable config generations. Не импортировать чужую модель конфигурации целиком. |
| Model provider adapters | Provider-specific HTTP payload mapping, streaming event parsing и нормализация ошибок/usage | Собственный нейтральный интерфейс ModelAdapter, action handoff/allowlist, cancellation, limits, credential handling и model-loop ownership. Не переносить opinionated agent framework как архитектуру ядра. |
| TLS/HTTP и устойчивость | Проверенные схемы hostname verification, bounded streaming, backpressure, timeout propagation и безопасная обработка протокольных ошибок | Список разрешённых endpoint, secret references, retry/idempotency semantics, limits и запрет небезопасного fallback. Поведение должно тестироваться для поддерживаемых платформ. |
| Observability и secret-safe diagnostics | Полезные схемы spans/metrics, correlation и структурированной диагностики | Redaction, запрет payload/секретов по умолчанию, retention/access policy, ID и causal semantics. |
| Conformance/fault injection | Техники deterministic race harness, protocol golden vectors и fault injection | Language-neutral fixtures, ожидаемые результаты проекта и тестовая матрица по спецификации. |

## 3. Обязательная карточка каждого переноса

До копирования крупного блока создаётся краткая карточка в `development/code-provenance/` (один Markdown-файл на источник/перенос) с полями:

- подсистема и проблема, которую решает перенос;
- upstream repository URL и неизменяемая ссылка на commit/tag; дата проверки;
- точные файлы, символы и приблизительный объём переноса;
- лицензия файлов и репозитория, copyright/attribution obligations, совместимость и место сохранения notices;
- почему выбран этот фрагмент, а не самостоятельная реализация или другой источник;
- исключённый upstream код и зависимости;
- внесённые изменения и интерфейс собственного компонента;
- требования спецификации, от которых зависит корректность;
- локальные тесты и общие conformance/golden fixtures;
- известные ограничения, security review и план сравнения с upstream.

Если переносит код без механического копирования (например, алгоритм переписан по публичной спецификации), всё равно указывать источник алгоритма и явно отделять идею/поведение от буквального заимствования. При сомнении о copyright/licensing перенос остановить и запросить проверку, не маскировать происхождение переписыванием имён.

## 4. Правила адаптации и сопровождения

- Переносить минимально неразрывную реализацию, достаточную для ощутимого сокращения работы; не тащить framework, API surface, тестовые harnesses или feature-матрицу upstream без необходимости.
- Встраивать код в ожидаемый модуль, применять проектные типы, ошибки, лимиты и ownership. Не оставлять скрытые глобальные singleton, неявное I/O, network fetch, unsafe defaults или лишний background runtime.
- Сохранять требуемые copyright notices и предоставлять attribution там, где требует лицензия. Совместимость проверять по конкретным файлам/зависимостям, не только по общему README репозитория.
- Добавлять тесты, которые выражают нормативный контракт; upstream tests могут быть адаптированы, но сами по себе не считаются доказательством conformance.
- Сохранять upstream revision в карточке. Обновление не выполняется автоматически: сравнить upstream diff, повторить лицензионную и security проверку, тесты и review локальных патчей.
- При обнаружении upstream исправления безопасности оценить применимость; не переносить его механически, если это нарушит контракт или создаст регрессию.
- До интеграции проверить toolchain/MSRV, target platforms (как минимум Linux; Windows — где применимо), размер/стоимость кода, unsafe code и все транзитивные runtime assumptions. Проверка MSRV служит совместимости исходного проекта, а не основанием подключить crate как зависимость.

## 5. Запрещённые короткие пути

- Считать «популярный crate», «официальный SDK» или passing upstream tests достаточным основанием для прямой runtime-зависимости.
- Копировать существенный объём кода без проверки лицензии, исходной ревизии и обязательной атрибуции.
- Переносить целиком протокол/фреймворк, если проекту нужен только один алгоритм или ограниченный профиль.
- Удалять ограничения, ошибки, security checks или conformance требования ради совместимости с upstream API.
- Утверждать, что компонент интегрирован/совместим/безопасен до review provenance, лицензии и тестирования в проекте.

## 6. Связанные документы

- Нормативная архитектура: `router-platform-specification.md`.
- Нормативные решения и их статус: `router-contract-decisions.md`.
- Реестр конкретных переносов: `code-provenance/` (создаётся при первом переносе).
- MCP и другие внешние протоколы, которые поддерживаются, реализуются собственными адаптерами; их спецификации остаются нормативными источниками семантики.
