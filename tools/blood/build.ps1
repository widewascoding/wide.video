# Build the Blood backend workspace with the project-local toolchain.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools\blood\build.ps1 [-Test] [-Entry widevideo.cli.main]

param(
    [string]$Entry = 'widevideo.cli.main',
    [string]$Out = '',
    [switch]$Test
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
. (Join-Path $PSScriptRoot 'env.ps1')

# Prerequisites: env.ps1 already verifies blood.exe, clang.exe and the SDK
# include tree; also confirm the import library directories and workspace.
$missing = @()
foreach ($dir in $script:BloodLib) {
    if (-not (Test-Path -LiteralPath $dir)) { $missing += $dir }
}
if ($missing.Count -gt 0) {
    throw "Missing SDK/CRT library directories: $($missing -join '; '). See docs/BLOOD.md."
}
$workspace = Join-Path $root 'workspace.blood'
if (-not (Test-Path $workspace)) {
    throw "Blood workspace not found at $workspace. See docs/BLOOD.md."
}
$manifest = Join-Path (Join-Path $root 'blood') (Join-Path 'widevideo-cli' 'package.blood')
if (-not (Test-Path $manifest)) {
    throw "Blood CLI package not found at $manifest. See docs/BLOOD.md."
}
$pinLine = Get-Content (Join-Path $root '.blood-version') |
    Where-Object { $_ -match '^version\s*=' } | Select-Object -First 1
$pin = ''
if ($pinLine) { $pin = ($pinLine -split '=', 2)[1].Trim() }
$ver = (& $script:BloodExe --version 2>&1 | Out-String).Trim()
if ($pin -and $ver -notmatch [regex]::Escape($pin)) {
    throw "Toolchain mismatch: .blood-version pins '$pin' but blood reports '$ver'. See docs/BLOOD.md."
}
if (-not $Out) { $Out = Join-Path $root 'build\blood\widevideo.exe' }
if (-not [IO.Path]::IsPathRooted($Out)) { $Out = Join-Path $root $Out }
$outDir = Split-Path $Out -Parent
if (-not (Test-Path $outDir)) { New-Item -ItemType Directory -Force -Path $outDir | Out-Null }

Push-Location $root
try {
    if ($Test) {
        & $script:BloodExe test
        if ($LASTEXITCODE -ne 0) { throw "blood test failed ($LASTEXITCODE)" }
    }
    & $script:BloodExe build $Entry -o $Out
    if ($LASTEXITCODE -ne 0) { throw "blood build $Entry failed ($LASTEXITCODE)" }
}
finally {
    Pop-Location
}
Write-Output "built: $Out"