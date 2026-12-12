# Конфигурация запуска роутера

**Статус:** supporting proposal, подчинённый `router-platform-specification.md` §§8, 10 и D-048. Конфигурация применяется при создании in-process Router instance из host; model/provider settings и adapter selection принадлежат host и не входят в Router config. Формат файла и конкретный Python API остаются открытыми implementation decisions.

## 1. Назначение

Router process получает при запуске значения для построения одной валидированной базовой конфигурации. Источник значений — CLI, файл, environment или вызывающий компонент — сам по себе не меняет семантику. Внешний компонент решает, какие значения передать; роутер не знает о веб-интерфейсе, пользовательских сессиях или UI state.

Пользовательский конфигурационный файл может заменять встроенные базовые определения модулей или добавлять новые. Роутер не должен требовать фиксированный каталог прикладных модулей: он загружает определения и правила из нормализованной конфигурации.

Изменение общей конфигурации в работающем процессе не входит автоматически в это описание. Начальное предложение — immutable startup snapshot; live reconfiguration требует отдельного решения.

## 2. Семантические разделы

Нормализованная конфигурация включает следующие логические группы:

### 2.1 Router process

- protocol compatibility range;
- максимальные размеры сообщений, очереди и общие concurrency limits;
- shutdown/drain deadlines;
- общая таблица routing rules;
- event/logging policy без секретных значений;
- пути поиска конфигурации, если источник файловой системы используется.

### 2.2 Model adapter selection

- обязательный `adapter_id` и `model_id` для тех runtime, которым задан model destination;
- параметры provider, endpoint и нужные capability preferences;
- credential reference, но не credential в документации или descriptor;
- явные runtime-аргументы, если отдельный runtime может выбирать модель из allowlist.

Секреты поступают через выбранный механизм secret provider/environment/credential store; формат такого механизма открыт. Отсутствие требуемого credential должно выявляться до первой model invocation, а не приводить к неясной ошибке.

### 2.3 Module definitions

Каждый module definition описывает уникальный стабильный ID и ровно один способ подключения:

- **local process:** executable path/command, структурированный `argv`, working directory, явно заданные env additions/overrides и process/channel settings;
- **remote module:** заранее заданный endpoint, TLS verification policy и credential reference для token.

Нельзя смешивать команду и аргументы в неразбираемую shell string по умолчанию. Если требуется shell semantics, это должно быть явной конфигурацией. Конкретный local binding и remote binding определяются transport specification.

Definition включает доверенные identity/expected capability policy и параметры timeouts/limits. Runtime descriptor handshake уточняет фактические operations; он не расширяет configured allowlist молча.

### 2.4 Module replacement and extension

Пользовательский файл может:

- добавлять module definitions с новыми ID;
- заменять базовое определение по стабильному ID целиком либо по явно определённым полям;
- отключать базовый модуль, если правило/ссылки на него разрешают конфигурацию;
- добавлять/заменять routing rules по явно определённому merge policy.

Рекомендация: один источник владеет каждым module ID после merge; повторное определение без явного `replace` — ошибка. Глубокий неявный merge вложенных полей избегать: он делает effective config трудно предсказуемым. При замене definition конфигурация должна иметь понятный полный результат, а не зависеть от скрытого runtime state.

Нужно отдельно утвердить приоритет базового файла, пользовательского файла, CLI overrides и environment. Предложение: builtin defaults → выбранные config files → CLI explicit overrides; переменные окружения используются только по явной ссылке/правилу и не переопределяют всё автоматически.

## 3. Startup resolution и валидация

Рекомендуемый порядок:

1. Получить начальные аргументы и источники конфигурации.
2. Разобрать их в source-specific структуры; сообщать ошибки с указанием источника/пути, не раскрывая секреты.
3. Выполнить детерминированное merge/replace и разрешить относительные пути относительно владельца файла либо по явно заданному base directory.
4. Построить typed effective config; проверить уникальность IDs, обязательные поля, endpoint/command shape, ссылки и route targets.
5. Проверить adapter/model и credential references (секрет не логировать).
6. Проверить route table против configured module identities/permissions и разрешённых model/runtime destinations.
7. Только после успешной валидации запускать процессы и принимать runtime work.

Ошибка конфигурации должна завершать startup до side effects насколько возможно. Результат resolution — один immutable snapshot с provenance для диагностических сообщений без чувствительных данных. Логи показывают, какой файл/ключ дал ошибку, но редактируют token/password/private key и payload по policy.

## 4. Runtime start arguments

Внешняя точка входа и разрешённые module requests создают runtime из базового snapshot плюс ограниченного `RuntimeStartRequest`. Аргументы содержат стартовый typed input, optional selected profile/model из allowlist и execution budget. Они не могут произвольно вводить новые команды модулей, endpoint, credential, trust policy или route rule.

Набор полей и наследование child определяются `router-runtime-model.md`. Runtime получает immutable effective view и отдельное runtime-scoped состояние; изменение base config не предполагается в v1.

## 5. Конфигурация и полномочия

Подтверждённая среда предполагает доверенные процессы с правами root. Конфигурационная валидация не является sandbox и не должна вводить скрытое ограничение файловых/системных действий. Валидация нужна для предсказуемого запуска, обнаружения ошибок, определения доверенной identity и проверки маршрутов.

Remote TLS + token защищает control channel и identity endpoint; это не меняет полномочия процесса после подключения. Credential reference — ссылка на внешний источник секрета, а не сам secret.

## 6. Диагностика и логирование

Не включать secret values в errors или обычные логи. Для пользовательских payload сохраняется открытый вопрос о требованиях аудита; предложение для v1 — metadata/correlation и классификация ошибок без полного содержимого payload в обычных диагностических логах. Политика должна быть конфигурируемой и не записывать payload незаметно.

Ошибки config должны сообщать поле/источник и безопасное пояснение. Не сериализовать целиком effective config при диагностике, если она может включать секреты или пользовательский input.

## 7. Пример семантической структуры (не формат файла)

```text
router:
  limits: ...
  routes: ...
model:
  adapter: ...
  model: ...
  credential_ref: ...
modules:
  - id: ...
    kind: local | remote
    connection: ...
    allowed_capabilities: ...
    limits: ...
```

Это иллюстрация логических частей, не предложение утвердить YAML и не готовая schema.

## 8. Conformance-сценарии

1. Отсутствующая, malformed или противоречивая конфигурация останавливает запуск до обслуживания.
2. Пользовательский файл добавляет новый module ID.
3. Явный replace меняет базовый module definition; случайный duplicate ID без replace отклоняется.
4. Невалидная ссылка route/model/module выявляется при старте.
5. Локальный executable, argv, working directory и environment разрешаются без shell string parsing по умолчанию.
6. Remote endpoint требует проверяемый TLS и настроенный credential reference; секреты не отображаются в diagnostics.
7. Runtime override вне allowlist запрещён; разрешённый model/profile override применяется только в новом runtime.
8. Переменные окружения или CLI precedence соответствуют явно утверждённому порядку.
9. Путь/relative path resolution детерминирован и одинаков для разных working directories согласно правилам.
10. Startup config snapshot не меняется от редактирования исходного файла после запуска, если live reload отдельно не включён.

## 9. Открытые решения

1. Формат файла/schema (TOML, YAML, JSON, иной) и поддержка нескольких файлов.
2. Точные precedence rules: built-in defaults, config files, CLI, env.
3. Политика замены: full replace или ограниченный field-level patch; merge правил и отключение базовых модулей.
4. Секреты: credential reference syntax и интеграция с secret store/environment.
5. Пути: canonicalization, относительный base path, executable lookup и shell option.
6. Формат TLS verification, CA/pinning policy, токен передача и rotation.
7. Logging/audit payload policy.
8. Нужно ли live reload; рекомендация — не включать в v1.
9. Кто создаёт root runtime и как внешний launcher передаёт типизированный input.
