# Windows joined gate кандидата `6df0d93`: порядок запуска

Кандидат **`6df0d9386fe8e8268ef01aaed46740885e3eff5a`**. Подготовка в отдельном worktree `E:/yami-side-work/next-windows-runbook-6df0d93`. [Драйвер](tooling/run_next_windows_joined_gate.ps1) запускает проверки с распакованным release ZIP и установленным wheel; он не собирает артефакты.

## Условие запуска

Начинать сборку или живые проверки только после появления `E:/yami-side-work/next-bench-evidence/windows-351fa37-f00e4d0/windows-gate-release.json` либо явного сообщения координатора об освобождении Windows. Windows-агент создаёт файл после основной матрицы, девяти повторов и проверки обеих очисток. Не создавать этот файл самим и не опрашивать в цикле. `-CoordinatorConfirmed` предназначен для второго варианта. Linux VM не нужна.

## Артефакты кандидата

Если точные артефакты уже получены из доверенной сборки, использовать их вместе с её checkout SHA и хэшами. Имя и версия wheel сами по себе не доказывают происхождение. Выпущенный публичный ZIP предыдущей версии сюда не подходит. Если артефактов нет, следующие команды **после освобождения** собирают их из точного локального Git archive, без публикации. Запускать в PowerShell из worktree с MSVC x64, закреплённым Rust из `rust-toolchain.toml` и CPython 3.14. `$artifactDir` — новый принадлежащий проверке каталог вне benchmark scratch; он сохраняет ZIP, checksum, wheel и provenance до завершения проверки.

```powershell
$sha = '6df0d9386fe8e8268ef01aaed46740885e3eff5a'
$artifactDir = Join-Path $env:LOCALAPPDATA "Temp/opencode/next-windows-artifacts.$([guid]::NewGuid())"
$build = Join-Path $env:LOCALAPPDATA "Temp/opencode/next-windows-build.$([guid]::NewGuid())"
$zip = Join-Path $artifactDir 'yami-router-windows-x86_64.zip'
$ErrorActionPreference = 'Stop'
function Invoke-BuildStep([string] $exe, [string[]] $arguments) {
    & $exe @arguments
    if ($LASTEXITCODE -ne 0) { throw "$exe exited with status $LASTEXITCODE" }
}
New-Item -ItemType Directory -Path $artifactDir, $build | Out-Null
$saved = @{}
$pushed = $false
try {
    $settings = @{
        CARGO_TARGET_DIR = (Join-Path $build 'target'); CARGO_HOME = (Join-Path $build 'cargo')
        CARGO_BUILD_JOBS = '1'; RUSTFLAGS = '-C target-feature=+crt-static'
        PIP_CACHE_DIR = (Join-Path $build 'pip-cache'); TEMP = $build; TMP = $build
    }
    foreach ($name in $settings.Keys) {
        $saved[$name] = [Environment]::GetEnvironmentVariable($name)
        [Environment]::SetEnvironmentVariable($name, $settings[$name])
    }
    $sourceTar = Join-Path $build 'source.tar'
    $source = Join-Path $build 'source'
    New-Item -ItemType Directory -Path $source | Out-Null
    Invoke-BuildStep git @('archive', '--format=tar', '-o', $sourceTar, $sha)
    Invoke-BuildStep tar @('-xf', $sourceTar, '-C', $source)
    Push-Location $source
    $pushed = $true
    Invoke-BuildStep cargo @('build', '--release', '--locked', '-p', 'yami-router', '--target', 'x86_64-pc-windows-msvc')
    Invoke-BuildStep py @('-3.14', '-I', '-B', '-m', 'pip', 'wheel', '--no-deps', '--wheel-dir', $artifactDir, '.')
    $router = Join-Path $env:CARGO_TARGET_DIR 'x86_64-pc-windows-msvc/release/yami-router.exe'
    Compress-Archive -LiteralPath @($router, (Join-Path $source 'THIRD-PARTY-NOTICES.txt')) -DestinationPath $zip
    $archiveHash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    "$archiveHash  yami-router-windows-x86_64.zip" | Set-Content -LiteralPath "$zip.sha256" -Encoding ascii
    $wheel = (Get-Item (Join-Path $artifactDir 'yami-*.whl')).FullName
    @("Candidate: $sha"; Get-FileHash -Algorithm SHA256 -LiteralPath $sourceTar,$zip,$wheel,$router | Format-List | Out-String) |
        Set-Content -LiteralPath (Join-Path $artifactDir 'provenance.txt') -Encoding utf8
} finally {
    if ($pushed) { Pop-Location }
    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
    Remove-Item -LiteralPath $build -Recurse -Force
}
```

## Проверка установленного wheel и ZIP

```powershell
$wheel = (Get-Item (Join-Path $artifactDir 'yami-*.whl')).FullName
& .\development\tooling\run_next_windows_joined_gate.ps1 `
    -Archive $zip -Wheel $wheel -Evidence (Join-Path $artifactDir 'joined-gate.txt')
```

Драйвер проверяет SHA-256 и состав ZIP, разворачивает свежий venv, ставит wheel с `[tools]` и `pytest`, подтверждает импорт `yami` из venv. Записывает SHA исходников tooling, хэши артефактов, Python и `pip freeze`. Далее запускает 11 файлов Python CI и регрессию harness, три smoke (`smoke_router_next.py`, `smoke_reconnect_next.py`, `smoke_first_turn_next.py`), интерактивный `yami.cli` в отдельной Win32 Console (`первая`, точное Echo, `Ctrl+C`, `router.stop`), live `frames` и F M / 64 KiB, L / 1 MiB. Независимые живые случаи продолжаются после ошибки, итоговый статус при этом остаётся неуспешным. В отчёте сверять отдельно каждый случай и строку `Scratch removed`. Драйвер удаляет только собственный подкаталог; transcript сохраняется даже при ошибке. Для повтора использовать новый путь `-Evidence`.

Live `frames` и два случая F повторяют три Linux preflight запуска после исправления JSON. Полная матрица размеров, slow reader, scalar и latency в этот порядок не входят. На read-барьере проверяется наблюдаемый порядок кадров с учётом возможной буферизации gRPC. Критерий и ограничения — в [отчёте harness](IMPLEMENTATION-NEXT-TRANSFER-GATE-RESULT.md).

## GitHub CI до переключения `main`

На проверке публичный `main` — `c1ef066c8442cc37433ebe200d18e90e1d1a5bf0`. `git ls-remote` не показал ref кандидата, публичный `GET /repos/user7851/yami-router/commits/6df0d9386fe8e8268ef01aaed46740885e3eff5a` вернул HTTP 422. Оба standalone workflow активны; на существующем `main` у них есть `workflow_dispatch`, у кандидата дополнительно есть `pull_request` в `main`. В обоих checkout закреплён на SHA самого action, `persist-credentials: false`, override `ref` и input для отдельного checkout SHA отсутствуют. Доступ на запись в Actions и настройки защиты ветки не подтверждались (анонимный запрос permissions вернул HTTP 401).

После **отдельного разрешения на публикацию candidate ref** можно вручную запустить standalone workflows на ветке, закреплённой ровно на `6df0d93`. Команды ниже — для этого будущего запуска; `main` и теги ему не нужны:

```powershell
$ref = 'next-candidate-6df0d93' # Уже опубликованная ветка, проверенная на точный SHA
git ls-remote origin "refs/heads/$ref"
gh workflow run windows-ci.yml --repo user7851/yami-router --ref $ref
gh workflow run linux-ci.yml --repo user7851/yami-router --ref $ref
gh run list --repo user7851/yami-router --branch $ref --event workflow_dispatch `
    --json databaseId,workflowName,headSha,event,status,conclusion,url
# Установить $runId в databaseId каждого найденного прогона и проверить checkout:
gh run view $runId --repo user7851/yami-router --log
```

Принять только два успешных прогона с `headSha` и SHA в checkout-логе, равными `6df0d9386fe8e8268ef01aaed46740885e3eff5a`. PR в `main` годится для проверки merge-кандидата; default checkout для `pull_request` может взять synthetic merge SHA. `release.yml` работает по `v*` и включает публикацию; его не запускать для этого preflight. Standalone CI не заменяет live frames/F, настоящий console check или проверку release ZIP.

## Выполнено при подготовке

Без сборки и установки: PowerShell parse драйвера и блоков команд, блокировка на тестовом отсутствующем сигнале до разрешения путей артефактов, разрешение всех 11 путей тестов Windows CI, Python 3.11 AST и Unicode probe драйвера, `--help` всех трёх smoke. Регрессия raw `StateWrite`: **4 passed**; publisher с моками: **13 passed**. Проверены публичные Git refs, GitHub API и три workflow по исходникам. Повторный `actionlint` не выполнен: локальный бинарник отсутствовал. Сигнал Windows не опрашивался; запуск и сборка не проводились, Linux VM и benchmark scratch не использовались, удалённых изменений не было.
