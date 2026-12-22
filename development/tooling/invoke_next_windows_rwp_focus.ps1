param([Parameter(Mandatory)] [string] $OutputDirectory, [switch] $LocalizeSeparate74, [switch] $WriterProbe,
    [ValidateSet('forward','reverse')] [string] $DecodePair)
$ErrorActionPreference = 'Stop'
if (Get-CimInstance Win32_Process | Where-Object {
    $_.Name -match '^(cargo|rustc|yami-router)\.exe$' -or
    ($_.Name -match '^(python.*|py)\.exe$' -and $_.CommandLine -match 'run_windows_matrix|run_next_bench|diagnostic_runner|run_next_windows_rwp_focus')
}) { throw 'Windows not idle' }

function Run([string] $Program, [string[]] $Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE) { throw "$Program exited with status $LASTEXITCODE" }
}

$tooling = $PSScriptRoot
if ($DecodePair -and -not $WriterProbe) { throw 'DecodePair requires WriterProbe' }
$expected = if ($DecodePair) { '18e93e4' } elseif ($WriterProbe) { '00986c1' } else { '45d8c36' }
$commit = git rev-parse --verify "$expected^{commit}"
if ($LASTEXITCODE -or (git rev-parse HEAD) -ne $commit) { throw "Expected exact $expected worktree" }
if ($WriterProbe -and $LocalizeSeparate74) { throw 'Choose one diagnostic mode' }
$evidence = 'E:/yami-side-work/next-bench-evidence'
$matrix = Join-Path $evidence 'windows-351fa37-f00e4d0'
$artifacts = Join-Path $evidence 'windows-gate-d15d5e1'
$historical = "$matrix/matrix/manifest.json"
$fixture = "$evidence/windows-rwp-shared-queue/wake-handoff-rwp-fresh/baseline/manifest.json"
$prior = Get-Content -Raw -LiteralPath $fixture | ConvertFrom-Json
$matrixPlan = Get-Content -Raw -LiteralPath $historical | ConvertFrom-Json
if ($prior.corpus_manifest_sha256 -ne $matrixPlan.corpus_manifest_sha256) { throw 'Historical corpus hash mismatch' }
$provenance = Get-Content -Raw -LiteralPath "$artifacts/provenance.json" | ConvertFrom-Json
$wheel = (Get-Item -LiteralPath "$artifacts/yami-0.1.1-py3-none-any.whl").FullName
$hash = (Get-FileHash -LiteralPath $wheel).Hash
if ($hash -ne $prior.wheel_sha256 -or $hash -ne ($provenance.files | Where-Object file -eq 'yami-0.1.1-py3-none-any.whl').sha256) {
    throw 'Wheel hash mismatch'
}
Run git.exe @('diff','--quiet',$provenance.candidate,$commit,'--','python','pyproject.toml',
    'development/tooling/run_next_bench.py','development/tooling/generate_next_bench_corpus.py',
    'development/tooling/summarize_next_bench_metrics.py','development/tooling/next_bench_memory.py')

$out = (New-Item -ItemType Directory -Path $OutputDirectory).FullName
$scratch = "E:/yami-side-work/next-rwp-focus.$([guid]::NewGuid())"
New-Item -ItemType Directory -Path $scratch | Out-Null
try {
    $env:TEMP = $env:TMP = $scratch
    $env:PIP_CACHE_DIR = "$scratch/pip-cache"
    $env:CARGO_TARGET_DIR = "$scratch/target"
    $env:PYTHONPATH = $null
    $env:PYTHONHOME = $null
    $env:PYTHONDONTWRITEBYTECODE = '1'
    $commit | Set-Content "$out/source.txt"
    rustc -Vv | Set-Content "$out/rustc.txt"
    Copy-Item -LiteralPath "$artifacts/provenance.json" -Destination "$out/wheel-provenance.json"
    $source = "$scratch/source"
    $archive = "$scratch/source.tar"
    New-Item -ItemType Directory -Path $source | Out-Null
    Run git.exe @('archive','--format=tar',"--output=$archive",$commit)
    (Get-FileHash -LiteralPath $archive).Hash.ToLowerInvariant() | Set-Content "$out/source-tar-sha256.txt"
    Run tar.exe @('-xf',$archive,'-C',$source)
    $cargoManifest = "$source/Cargo.toml"
    Push-Location $source
    try {
        cmd.exe /d /c 'cargo test --locked --release -p yami-router --lib next_connect -- --test-threads=1 2>&1' |
            Set-Content -Encoding utf8 "$out/next-connect.txt"
        $testExit = $LASTEXITCODE
        Get-Content "$out/next-connect.txt" | Select-String '^test next_connect::|^test result:'
        if ($testExit) { throw 'Exact next_connect tests failed; see next-connect.txt' }
    } finally { Pop-Location }
    Run cargo.exe @('build','--locked','--release','--manifest-path',$cargoManifest,'-p','yami-router','--bin','yami-router')
    $router = "$env:CARGO_TARGET_DIR/release/yami-router.exe"

    Run py.exe @('-3.14','-I','-B','-m','venv',"$scratch/venv")
    $python = "$scratch/venv/Scripts/python.exe"
    Run $python @('-I','-B','-m','pip','install',$wheel,"grpcio==$($prior.grpcio)","protobuf==$($prior.protobuf)")
    $corpus = "$scratch/corpus"
    Run $python @('-I','-B',"$source/development/tooling/generate_next_bench_corpus.py",'--output-dir',$corpus)
    if ((Get-FileHash -LiteralPath "$corpus/manifest.json").Hash -ne $prior.corpus_manifest_sha256) { throw 'Corpus hash mismatch' }
    $runnerName = if ($WriterProbe) { 'run_next_windows_writer_probe.py' } else { 'run_next_windows_rwp_focus.py' }
    $runner = "$tooling/$runnerName"
    Copy-Item -LiteralPath $runner,"$matrix/run_windows_matrix.py" -Destination $scratch
    Get-FileHash -LiteralPath $PSCommandPath,$runner,"$matrix/run_windows_matrix.py",$historical,$fixture |
        ForEach-Object { '{0}  {1}' -f $_.Hash.ToLowerInvariant(),$_.Path } |
        Set-Content -Encoding ascii "$out/runner-sha256.txt"
    if ($LocalizeSeparate74 -or $WriterProbe) { Copy-Item -LiteralPath $PSCommandPath,$runner -Destination $out }
    $arguments = @('-B',"$scratch/$runnerName",'--tooling',"$source/development/tooling",
        '--router',$router,'--wheel',$wheel,'--corpus',$corpus,'--out',$out,'--historical',$historical,'--fixture',$fixture,'--commit',$commit)
    if ($LocalizeSeparate74) { $arguments += '--localize-separate-74' }
    if ($DecodePair) { $arguments += @('--decode-pair',$DecodePair) }
    Run $python $arguments
} finally {
    Remove-Item -LiteralPath $scratch -Recurse -Force
    if (Test-Path -LiteralPath $scratch) { throw 'Scratch cleanup failed' }
    "Scratch removed: $scratch" | Set-Content "$out/cleanup.txt"
}
