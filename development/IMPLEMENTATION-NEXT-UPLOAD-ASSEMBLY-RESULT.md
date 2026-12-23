# RouterLink Next: результат проверки сборки загрузки

[`upload_staging.rs`](../crates/yami-router/src/upload_staging.rs) собирает один входной документ. `UploadStaging::new` принимает ненулевую точную длину `u64` и создаёт пустой буфер. `push` проверяет индекс, ненулевую часть, сумму длин и флаг `last` перед добавлением байтов. Буфер растёт по принятым частям; отказ выделения памяти возвращает `ResourceExhausted` и освобождает staging. Ошибка протокола возвращает `InvalidMultipart` и также освобождает staging.

До `Complete` метод `document()` не отдаёт байты. После `Complete` он даёт срез для подготовки записи, а лишняя часть ещё аннулирует staging. `cancel()` освобождает как неполную, так и полную сборку; при разрыве достаточно удалить экземпляр. `Inactive` — внутренний сигнал для обращения к уже закрытому экземпляру. Будущий владелец Connect хранит ID и таймеры, решает судьбу поздних частей по состоянию запроса и арбитрирует между отменой, лишней частью и commit. Разбор JSON выполняется следующим слоем. Модуль подключён только для тестов.

## Проверки на Windows

Из рабочего каталога на ревизии `4643bb2`, PowerShell. Временный harness компилирует файл как дочерний модуль, сохраняя его `pub(super)` без полной Cargo-сборки.

```powershell
$source = (Resolve-Path 'crates/yami-router/src/upload_staging.rs').Path.Replace('\', '/')
$scratch = Join-Path 'C:\Users\user\AppData\Local\Temp\opencode' ('next-upload-assembly-' + [guid]::NewGuid().ToString('N'))
$oldTemp = $env:TEMP
$oldTmp = $env:TMP
New-Item -ItemType Directory -Path $scratch -ErrorAction Stop | Out-Null
try {
    $env:TEMP = $scratch
    $env:TMP = $scratch
    $harness = Join-Path $scratch 'upload_staging_test.rs'
    $runner = Join-Path $scratch 'upload-staging-tests.exe'
    Set-Content -LiteralPath $harness -Encoding Ascii -ErrorAction Stop -Value @("#[path = `"$source`"]", 'mod upload_staging;')
    cargo fmt -p yami-router -- --check
    if ($LASTEXITCODE) { throw 'cargo fmt failed' }
    rustc --edition=2024 --test -D warnings $harness -o $runner
    if ($LASTEXITCODE) { throw 'rustc failed' }
    & $runner
    if ($LASTEXITCODE) { throw 'upload staging tests failed' }
    git diff --check
    if ($LASTEXITCODE) { throw 'git diff --check failed' }
} finally {
    $env:TEMP = $oldTemp
    $env:TMP = $oldTmp
    Remove-Item -LiteralPath $scratch -Recurse -Force -ErrorAction Stop
    Write-Output "Scratch removed: $(-not (Test-Path -LiteralPath $scratch))"
}
```

Прошли все 8 тестов, `cargo fmt --check` и `git diff --check`. Тесты проверяют границы длины и индекса, отклонение неверных частей без выдачи байтов, независимую сборку, отмену до и после `last`, сброс при разрыве и побайтную сборку документа больше 8 МиБ с разрезом внутри UTF-8. `Scratch removed: True`; Cargo target не создавался. Linux VM не использовалась.
