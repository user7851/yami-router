# Политика изучения и переноса кода с GitHub

**Статус:** краткие рабочие правила для личного проекта. Подчиняются `router-platform-specification.md` и не должны замедлять получение работающего Linux-продукта формальными аудитами или provenance-процессами.

## 1. Основное правило

Для первой рабочей поставки целимся в Linux. Runtime-зависимости по возможности статически собираются в native binary/Python package; приложение не скачивает зависимости во время работы и не требует отдельного daemon/service. Допустимые системные Linux libraries фиксируются практически по мере сборки, не через отдельный заранее составляемый список.

Можно использовать подходящие сторонние библиотеки, SDK или готовые реализации, если это заметно ускоряет функциональный путь и не нарушает целевую архитектуру, wire contract или границы ownership. Предпочитать зрелые поддерживаемые зависимости и не добавлять ненужный framework/sidecar. Выполнять минимальную проверку условий лицензии и сохранять обязательные notices, когда они требуются; SBOM, формальная provenance-карточка для каждой зависимости и плановые security-аудиты не являются обязательными gates для личного проекта.

Если выбранная зависимость или подход блокирует функциональный путь, меняет утверждённые семантики или создаёт отдельную обязательную службу, остановиться и согласовать только это конкретное архитектурное последствие.

## 2. Где повторное использование может дать наибольший эффект

Кандидатные области ниже — идеи, где повторное использование может сэкономить время. Это не обязательный аудитный процесс.

| Подсистема | Что исследовать/перенести | Что остаётся собственным |
|---|---|---|
| MCP module | Отдельный optional module (внешний процесс) может предоставлять MCP servers как обычные operations общего module contract. Его собственные MCP transports, discovery, mapping, error/cancel handling и server lifecycle проектируются и реализуются в MCP component, не Router/Core. Зрелые MCP-реализации могут быть изучены/перенесены по §3. | Router не содержит MCP protocol/types/discovery/SDK или special routing branch; descriptor/generation и общий module wire contract остаются единственной Router-facing integration. MCP module не является обязательной runtime-зависимостью Router/Python package. |
| JSON Schema `router-json-schema-1` | Структуры обхода схемы, компиляция refs, эффективная проверка типов/ограничений и техники bounded validation | Строгий parser, ровно утверждённый keyword subset, binary64/JCS equality, deterministic work accounting, запреты на внешние refs/coercion/defaults и ошибки профиля. Универсальный validator нельзя переносить без адаптации. |
| JSON и JCS | Корректная canonicalization по RFC 8785, Unicode handling, escaping, numeric formatting и тестовые векторы | Точная числовая семантика профиля, strict duplicate-key rejection, limits, digest identity и ошибки. Не подменять canonical JSON обычной сериализацией. |
| Protobuf/gRPC bindings | Использовать code generator как закреплённый build-time tool; изучить алгоритмы framing/flow control только если они нужны собственному transport layer | Собственный IDL, protobuf совместимость, semantic envelope/outcomes, security policy и conformance fixtures. Generated code не является источником семантики. |
| Process lifecycle | Алгоритмы безопасного завершения дерева процессов, обнаружение выхода, readiness и platform-specific primitives | Router-owned lifecycle states, deadlines, restart policy, generation fencing, no replay, stdout/stderr separation и доказательство descendant cleanup на Linux. |
| Configuration | Детерминированные техники layered parsing, source provenance, диагностика и validation | Порядок precedence, explicit replace/no deep merge, path resolution, credential references, конечные limits и immutable config generations. Не импортировать чужую модель конфигурации целиком. |
| Python/native binding dependencies | Брать практичные binding/build/packaging решения, чтобы быстрее получить рабочий Python API и Linux package | Host API и ownership остаются проектными; native dependencies входят в пакет, отдельный обязательный sidecar/service не вводится. Model/provider adapters не являются частью Router/Core. |
| TLS/HTTP и устойчивость | Проверенные схемы hostname verification, bounded streaming, backpressure, timeout propagation и безопасная обработка протокольных ошибок | Список разрешённых endpoint, secret references, retry/idempotency semantics, limits и запрет небезопасного fallback. Поведение должно тестироваться для поддерживаемых платформ. |
| Observability и secret-safe diagnostics | Полезные схемы spans/metrics, correlation и структурированной диагностики | Redaction, запрет payload/секретов по умолчанию, retention/access policy, ID и causal semantics. |
| Conformance/fault injection | Техники deterministic race harness, protocol golden vectors и fault injection | Language-neutral fixtures, ожидаемые результаты проекта и тестовая матрица по спецификации. |

## 3. Практические правила

- Брать только ту часть зависимости/реализации, которая ускоряет текущий функциональный этап; не тащить большой framework ради малого helper-а.
- Сохранять проектные API, типы, ошибки, лимиты и ownership; upstream API не должен диктовать архитектуру.
- На ранней стадии проверять быстро: компиляция затронутого crate и короткий профильный smoke/regression check, который ловит явные поломки текущего пути. Не требовать отдельного теста на каждый edge case и не запускать полный workspace gate после каждого блока. Полные conformance-матрицы, гонки/fault injection, fuzzing и security campaigns отложить до стабилизации или до появления конкретного риска; перед крупной интеграционной вехой достаточно одного релевантного end-to-end smoke плюс compile check, если полного прогона ещё рано делать.
- Обновлять зависимости по необходимости, например при несовместимости, исправлении нужной ошибки или найденной уязвимости; фиксированные сроки обновления не вводятся.
- При переносе исходного кода или выборе runtime dependency достаточно записать ссылку/имя и лицензию в подходящем месте проекта, если это полезно для сопровождения; формальная карточка на каждый случай не нужна. Обязательные лицензионные notices сохраняются.

## 4. Что не упрощать

- Не менять утверждённые границы: Router не владеет model loop, MCP остаётся внешним optional module, Python host вызывает native Router in-process, отдельный обязательный Router daemon не вводится.
- Не отключать проверки, которые непосредственно защищают корректность текущего функционального пути: admission/schema validation, correlation, cancellation/outcome semantics, конечные очереди и secret-safe logging.
- Не утверждать, что незавершённый компонент уже работает end-to-end. За пределами этих инвариантов выбирать кратчайший реализуемый путь; не добавлять аудитные gates и процессы сопровождения без конкретной пользы для личного продукта.

## 5. Связанные документы

- Нормативная архитектура: `router-platform-specification.md`.
- Нормативные решения и их статус: `router-contract-decisions.md`.
- MCP и другие внешние протоколы, которые поддерживаются, реализуются собственными адаптерами; их спецификации остаются нормативными источниками семантики.
