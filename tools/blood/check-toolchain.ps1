# Verify the project-local Blood toolchain with a throwaway hello package.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools\blood\check-toolchain.ps1
#
# Prints BLOOD_TOOLCHAIN_OK on success.

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
. (Join-Path $PSScriptRoot 'env.ps1')

$bloodVersion = (& $script:BloodExe --version 2>&1 | Out-String).Trim()
if ($bloodVersion -notmatch '^blood 0\.0\.28\b') {
    throw "expected Blood 0.0.28, got: $bloodVersion"
}
$clangVersion = (& $script:BloodClang --version 2>&1 | Select-Object -First 1 | Out-String).Trim()
if ($clangVersion -notmatch 'clang version 23\.1\.7\b') {
    throw "expected clang 23.1.7, got: $clangVersion"
}

$scratchRoot = Join-Path $script:BloodRoot 'scratch'
$pkg = Join-Path $scratchRoot 'toolchain_check'
if (Test-Path $pkg) { Remove-Item -Recurse -Force $pkg }
New-Item -ItemType Directory -Force -Path $scratchRoot | Out-Null
Push-Location $scratchRoot
try {
    & $script:BloodExe new toolchain_check | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "blood new failed ($LASTEXITCODE)" }
    Push-Location $pkg
    try {
        & $script:BloodExe test
        if ($LASTEXITCODE -ne 0) { throw "blood test failed ($LASTEXITCODE)" }
        & $script:BloodExe build toolchain_check.main -o toolchain_check.exe
        if ($LASTEXITCODE -ne 0) { throw "blood build failed ($LASTEXITCODE)" }
        $output = (& .\toolchain_check.exe 2>&1 | Out-String).Trim()
        if ($LASTEXITCODE -ne 0) { throw "toolchain_check.exe exited $LASTEXITCODE" }
        if ($output -ne 'hello from toolchain_check') {
            throw "unexpected toolchain_check.exe output: $output"
        }
    }
    finally {
        Pop-Location
    }
}
finally {
    Pop-Location
}

Write-Output "blood: $bloodVersion"
Write-Output "clang: $clangVersion"
Write-Output 'BLOOD_TOOLCHAIN_OK'