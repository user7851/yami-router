param(
  [Parameter(Mandatory=$true)][string]$Source,
  [Parameter(Mandatory=$true)][string]$Scratch
)
$ErrorActionPreference = 'Stop'
$env:TEMP = Join-Path $Scratch 'tmp'
$env:TMP = $env:TEMP
$env:PIP_NO_CACHE_DIR = '1'
$env:GRPC_PYTHON_BUILD_WITH_CYTHON = '1'
$env:GRPC_PYTHON_BUILD_EXT_COMPILER_JOBS = '4'
New-Item -ItemType Directory -Force -Path $env:TEMP | Out-Null
Push-Location $Source
try {
  py -3.14 -I -m pip wheel -v --no-deps --build-constraint (Join-Path $Scratch 'build-constraints.txt') --wheel-dir (Join-Path $Scratch 'wheels') .
} finally {
  Pop-Location
}
