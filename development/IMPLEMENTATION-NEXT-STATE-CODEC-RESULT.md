# RouterLink Next: результат реализации JSON-команд состояния

## Решения по формату

- Предложение [wire](IMPLEMENTATION-NEXT-WIRE.md#чтение-и-редактирование-дерева) определяет начальное зеркало `router.subscriptions` и однозначно заменяет временный исход `WildcardProtectionPending`: хотя бы один фактический защищённый матч даёт `protected_path` для всего edit. Потенциальное совпадение без фактического матча внутри зеркала не блокирует edit.
- При удалении путь через скаляр или массив по ключу не совпадает (`not_found` либо `no_match`); `type_conflict` относится к записи через существующий необъектный промежуточный узел. При правках запрещён любой индекс, даже не представимый в `usize`. При чтении такой канонический индекс валиден и не совпадает ни с одним элементом.
- Порядок `paths` определяется исходными ключами объектов по байтам UTF-8; escape применяется только после сортировки. Например, `#0` идёт перед `*`, поэтому `~#0` предшествует `~*` в ответе.
- Проект не задаёт глубину JSON. Пока ядро работает с рекурсивным `Value`, codec сохраняет безопасный предел входа в 127 вложенных контейнеров (как стандартный `serde_json`); превышение — `resource_exhausted`. Это ограничение декодирования, без квоты по числу байт. Окончательное ограничение глубины для production остаётся решением интеграции.

## Реализация

- `crates/yami-router/src/state_codec.rs`: чтение из переданного снимка, проекция с точными путями, пакетные write/delete с одной фиксацией через `SharedState`, JSON-ответы. Модуль зарегистрирован под `#[cfg(test)]`.
- JSON разбирается целиком до передачи правок в ядро. Дубли проверяются после декодирования имён во всех объектах. В `serde_json` включён `arbitrary_precision` только для тестовой сборки; числа не проходят через `f64`. Написание показателя степени может нормализоваться без изменения его значения. Обычные JSON-объекты остаются объектами, в том числе с ключом `$serde_json::private::Number`.

## Проверка на Windows (PowerShell)

Из `E:/yami-side-work/next-state-codec-4643bb2`:

```powershell
cargo fmt -p yami-router -- --check
git diff --check
$scratch = 'C:\Users\user\AppData\Local\Temp\opencode\cargo-next-state-codec-4643bb2'
if (Test-Path -LiteralPath $scratch) { throw 'Scratch already exists' }
$seed = Join-Path $env:USERPROFILE '.cargo\registry'
New-Item -ItemType Directory -Path $scratch -ErrorAction Stop | Out-Null
$env:CARGO_HOME = Join-Path $scratch 'home'
$env:CARGO_TARGET_DIR = Join-Path $scratch 'target'
$env:CARGO_BUILD_JOBS = '1'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:CARGO_PROFILE_TEST_DEBUG = '0'
$env:CARGO_INCREMENTAL = '0'
try {
    $registry = Join-Path $env:CARGO_HOME 'registry'
    New-Item -ItemType Directory -Path $registry -ErrorAction Stop | Out-Null
    Copy-Item -LiteralPath (Join-Path $seed 'index'), (Join-Path $seed 'cache') `
        -Destination $registry -Recurse -ErrorAction Stop
    cargo test --offline --locked -p yami-router --lib
    if ($LASTEXITCODE) { throw "cargo test failed: $LASTEXITCODE" }
    cargo clippy --offline --locked -p yami-router --all-targets --no-deps -- -D warnings
    if ($LASTEXITCODE) { throw "cargo clippy failed: $LASTEXITCODE" }
} finally {
    Remove-Item -LiteralPath $scratch -Recurse -Force -ErrorAction Stop
    Write-Output "Scratch removed: $(-not (Test-Path -LiteralPath $scratch))"
}
```

Первый прогон выявил ошибку в ожидаемом порядке путей теста: байт `#` идёт раньше `*`. Исправлено ожидание; код уже сортировал исходные ключи в этом порядке. Каталог сборки и cache были удалены при выходе после сбоя.
