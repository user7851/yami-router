# Yami — модульная агентская система

Текущая работа сосредоточена на нормативной архитектуре Router/Core и контракте модулей. Документы описывают целевую систему; они не означают, что новая реализация уже существует.

## Основные документы

- `development/router-platform-specification.md` — нормативная архитектурная спецификация.
- `development/payload-schema-profile.md` — профиль схем полезной нагрузки `router-json-schema-1`.
- `development/protocol/` — начальный protobuf IDL и материалы conformance.
- `development/IMPLEMENTATION-HANDOFF.md` — передача реализации.
- `development/router-core-next-steps.md` — план следующих шагов.
- `development/router-contract-decisions.md` — реестр принятых решений.
- `development/github-code-reuse-policy.md` — правила поиска, проверки лицензий/provenance и переноса исходного кода с GitHub внутрь собственных компонентов (без runtime-зависимости от чужих библиотек).

## Архив прежней реализации

Старая Python-реализация ядра и роутера, её конфигурация, модули, тесты и связанная документация перемещены в `archive/legacy-python-agent/`. Это исторический архив, не активный код и не основа целевой реализации. Описание состава — в `archive/legacy-python-agent/README.md`.
