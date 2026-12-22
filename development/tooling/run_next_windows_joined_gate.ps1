[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Archive,
    [Parameter(Mandatory)] [string] $Wheel,
    [Parameter(Mandatory)] [string] $Evidence,
    [string] $BenchmarkReleaseSignal = 'E:/yami-side-work/next-bench-evidence/windows-351fa37-f00e4d0/windows-gate-release.json',
    [switch] $CoordinatorConfirmed,
    [ValidatePattern('\A[0-9a-fA-F]{40}\z')]
    [string] $Candidate = '6df0d9386fe8e8268ef01aaed46740885e3eff5a',
    [string] $Python = 'py.exe',
    [string[]] $PythonArgs = @('-3.14')
)

$ErrorActionPreference = 'Stop'
if (-not $CoordinatorConfirmed) {
    if (-not (Test-Path -LiteralPath $BenchmarkReleaseSignal -PathType Leaf)) {
        throw 'Wait for the Windows release signal or explicit confirmation from the coordinator.'
    }
    $signal = Get-Content -LiteralPath $BenchmarkReleaseSignal -Raw | ConvertFrom-Json
    if ($null -eq $signal) { throw 'The Windows release signal is empty.' }
}
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) { throw 'This gate requires Windows.' }
$Archive = (Resolve-Path -LiteralPath $Archive).Path
$Wheel = (Resolve-Path -LiteralPath $Wheel).Path
$checksumPath = "$Archive.sha256"
$expected = [regex]::Match((Get-Content -LiteralPath $checksumPath -Raw), '\A([a-fA-F0-9]{64})  yami-router-windows-x86_64\.zip\s*\z')
$archiveHash = (Get-FileHash -LiteralPath $Archive -Algorithm SHA256).Hash
if (-not $expected.Success -or $archiveHash -ne $expected.Groups[1].Value) { throw 'Release archive checksum mismatch.' }
$tooling = $PSScriptRoot
$source = (Resolve-Path (Join-Path $tooling '../..')).Path
$scratchRoot = Join-Path $env:LOCALAPPDATA 'Temp/opencode'
$scratch = Join-Path $scratchRoot "next-windows-run.$([guid]::NewGuid())"
$transferTools = @('check_next_transfer_gate.py', 'test_check_next_transfer_gate.py',
    'generate_next_bench_corpus.py', 'run_next_bench.py', 'next_bench_memory.py', 'summarize_next_bench_metrics.py')
$smokes = @('smoke_router_next.py', 'smoke_reconnect_next.py', 'smoke_first_turn_next.py')

function Invoke-Checked([string] $Executable, [string[]] $CommandArgs) {
    & $Executable @CommandArgs
    if ($LASTEXITCODE -ne 0) { throw "$Executable exited with status $LASTEXITCODE ($($CommandArgs -join ' '))" }
}

function Invoke-LiveCheck([string] $Name, [string[]] $CommandArgs) {
    Write-Host "=== $Name ==="
    try {
        Invoke-Checked $installed $CommandArgs
        Write-Host "PASS: $Name"
    } catch {
        $failures.Add($Name)
        Write-Host "FAIL: $Name -- $_"
    }
}

$candidateInputs = @('python', 'development/protocol/router_link_next_golden.txt', '.github/workflows/windows-ci.yml')
$candidateInputs += @($transferTools | ForEach-Object { "development/tooling/$_" })
Invoke-Checked git (@('-C', $source, 'diff', '--quiet', $candidate, '--') + $candidateInputs)

# Refuse a reused evidence path; only the transcript survives cleanup.
$Evidence = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Evidence)
$log = [IO.File]::Open($Evidence, 'CreateNew')
$log.Dispose()
$savedEnv = @{}
$locationPushed = $false
$transcribing = $false
New-Item -ItemType Directory -Path $scratch | Out-Null
try {
    Start-Transcript -LiteralPath $Evidence | Out-Null
    $transcribing = $true
    $unpacked = Join-Path $scratch 'release'
    $run = Join-Path $scratch 'run'
    $venv = Join-Path $scratch 'venv'
    $temp = Join-Path $scratch 'tmp'
    New-Item -ItemType Directory -Path $run, $temp | Out-Null
    $runEnv = @{
        TEMP = $temp; TMP = $temp; TMPDIR = $temp
        PIP_CACHE_DIR = (Join-Path $scratch 'pip-cache')
        PYTHONPATH = $null; PYTHONHOME = $null; PYTHONLEGACYWINDOWSSTDIO = $null
        PYTHONDONTWRITEBYTECODE = '1'; PYTHONUTF8 = '1'
    }
    foreach ($name in $runEnv.Keys) {
        $savedEnv[$name] = [Environment]::GetEnvironmentVariable($name)
        [Environment]::SetEnvironmentVariable($name, $runEnv[$name])
    }

    Write-Host "Expected artifact revision: $candidate (see provenance before running)"
    if ($CoordinatorConfirmed) { Write-Host 'Windows released by coordinator.' }
    else { Write-Host "Windows release signal: $BenchmarkReleaseSignal" }
    Invoke-Checked git @('-C', $source, 'rev-parse', 'HEAD')
    Write-Host "Archive SHA256: $archiveHash"
    Get-FileHash -LiteralPath $Wheel -Algorithm SHA256 | Format-List
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($Archive)
    try {
        if ((($zip.Entries.FullName | Sort-Object) -join ',') -cne 'THIRD-PARTY-NOTICES.txt,yami-router.exe') {
            throw 'Unexpected release archive contents.'
        }
    } finally { $zip.Dispose() }
    Expand-Archive -LiteralPath $Archive -DestinationPath $unpacked
    $router = Join-Path $unpacked 'yami-router.exe'
    Get-FileHash -LiteralPath $router -Algorithm SHA256 | Format-List
    Invoke-Checked $Python ($PythonArgs + @('-I', '-B', '-m', 'venv', $venv))
    $installed = Join-Path $venv 'Scripts/python.exe'
    Invoke-Checked $installed @('-I', '-B', '-m', 'pip', 'install', "${Wheel}[tools]", 'pytest')

    foreach ($script in ($smokes + @('smoke_next_common.py', 'smoke_next_boundary.py', 'smoke_next_demo.py'))) {
        Copy-Item -LiteralPath (Join-Path $source "python/$script") -Destination $run
    }
    Copy-Item -LiteralPath (Join-Path $source 'python/examples') -Destination $run -Recurse
    $testRoot = Join-Path $scratch 'python'
    $protocol = Join-Path $scratch 'development/protocol'
    New-Item -ItemType Directory -Path $testRoot, $protocol | Out-Null
    Copy-Item -LiteralPath (Join-Path $source 'python/tests'), (Join-Path $source 'python/examples') -Destination $testRoot -Recurse
    Copy-Item -LiteralPath (Join-Path $source 'development/protocol/router_link_next_golden.txt') -Destination $protocol
    $runTools = Join-Path $run 'tooling'
    New-Item -ItemType Directory -Path $runTools | Out-Null
    foreach ($script in ($transferTools + 'check_next_windows_console.py')) {
        Copy-Item -LiteralPath (Join-Path $tooling $script) -Destination $runTools
    }
    Push-Location $run
    $locationPushed = $true
    Invoke-Checked $installed @('-I', '-B', '-c', 'import pathlib,sys,mcp.shared.memory,yami.cli; assert pathlib.Path(yami.cli.__file__).is_relative_to(sys.prefix); print(sys.version, yami.cli.__file__)')
    Invoke-Checked $installed @('-I', '-B', '-m', 'pip', 'freeze')
    Write-Host 'PASS: Installed wheel and import'
    $failures = [Collections.Generic.List[string]]::new()
    $testList = Select-String -LiteralPath (Join-Path $source '.github/workflows/windows-ci.yml') -Pattern '^\s+(python/tests/\S+\.py)\s*$'
    $tests = @($testList | ForEach-Object { Join-Path $scratch $_.Matches[0].Groups[1].Value })
    if ($tests.Count -ne 11) { throw 'Review the candidate Windows CI test list.' }
    Invoke-LiveCheck 'Installed Python CI and transfer harness tests' (@('-B', '-m', 'pytest', '-q', '-p', 'no:cacheprovider', '--basetemp', (Join-Path $temp 'pytest')) + $tests + @('tooling/test_check_next_transfer_gate.py'))
    foreach ($smoke in $smokes) {
        Invoke-LiveCheck $smoke @('-B', $smoke, $router)
    }
    Invoke-LiveCheck 'Win32 Console' @('-I', '-B', '-X', 'utf8', 'tooling/check_next_windows_console.py', $router, 'examples/next-minimal.json', (Join-Path $scratch 'console'))

    $frames = 'tooling/check_next_transfer_gate.py'
    $corpus = Join-Path $scratch 'corpus'
    Invoke-LiveCheck 'Live protobuf frame limits' @('-B', $frames, $router, 'frames', '--scratch-parent', $scratch)
    Invoke-LiveCheck 'F corpus generation' @('-B', 'tooling/generate_next_bench_corpus.py', '--output-dir', $corpus)
    if ($failures.Contains('F corpus generation')) {
        Write-Host 'SKIP: F M / 65536 bytes; F L / 1048576 bytes (corpus generation failed)'
    } else {
        Get-FileHash -LiteralPath (Join-Path $corpus 'manifest.json') -Algorithm SHA256 | Format-List
        foreach ($profile in @('M', 'L')) {
            $partBytes = @{ M = '65536'; L = '1048576' }[$profile]
            Invoke-LiveCheck "F $profile / $partBytes bytes" @('-B', $frames, $router, 'f', '--scratch-parent', $scratch, '--corpus', $corpus, '--profile', $profile, '--part-bytes', $partBytes)
        }
    }
    if ($failures.Count) { throw "Windows live checks failed: $($failures -join ', ')" }
    Write-Host 'Windows focused joined checks passed; cleaning up.'
} finally {
    if ($locationPushed) { Pop-Location }
    foreach ($name in $savedEnv.Keys) { [Environment]::SetEnvironmentVariable($name, $savedEnv[$name]) }
    try {
        Remove-Item -LiteralPath $scratch -Recurse -Force
        if (Test-Path -LiteralPath $scratch) { throw "Cleanup incomplete: $scratch" }
        Write-Host "Scratch removed: $scratch"
    } finally {
        if ($transcribing) { Stop-Transcript | Out-Null }
    }
}
