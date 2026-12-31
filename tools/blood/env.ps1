# Set the process environment for building Blood with the portable toolchain
# under .blood/. Dot-source from Windows PowerShell 5.1+:
#
#   . .\tools\blood\env.ps1
#
# The toolchain is deliberately project-local so no machine-wide install or
# administrator rights are required. See docs/BLOOD.md for layout and versions.

$script:BloodRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..\.blood'))
$script:BloodExe = Join-Path $script:BloodRoot 'toolchains\v0.0.28\bin\blood.exe'
$script:BloodLlvmBin = Join-Path $script:BloodRoot 'toolchains\llvm-23.1.7\bin'
$script:BloodClang = Join-Path $script:BloodLlvmBin 'clang.exe'

if (-not (Test-Path $script:BloodExe)) {
    throw "Blood 0.0.28 not found at $script:BloodExe. See docs/BLOOD.md."
}
if (-not (Test-Path $script:BloodClang)) {
    throw "LLVM 23.1.7 clang.exe not found at $script:BloodClang. See docs/BLOOD.md."
}

$script:BloodSdkRoot = Join-Path $script:BloodRoot 'toolchains\windows-sdk\c'
$script:BloodSdkInclude = Join-Path $script:BloodSdkRoot 'Include\10.0.28000.0'
if (-not (Test-Path (Join-Path $script:BloodSdkInclude 'ucrt'))) {
    throw "Windows SDK headers not found under $script:BloodSdkInclude. See docs/BLOOD.md."
}

$script:BloodInclude = @(
    (Join-Path $script:BloodSdkInclude 'ucrt'),
    (Join-Path $script:BloodSdkInclude 'shared'),
    (Join-Path $script:BloodSdkInclude 'um')
)
$script:BloodLib = @(
    (Join-Path $script:BloodSdkRoot 'ucrt\x64'),
    (Join-Path $script:BloodSdkRoot 'um\x64')
)

# The MSVC CRT import libraries come from the portable xwin cache.
$xwinRoot = Join-Path $script:BloodRoot 'toolchains\xwin'
if (Test-Path $xwinRoot) {
    $crtInclude = Get-ChildItem $xwinRoot -Recurse -Filter 'vcruntime.h' -File -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if ($crtInclude) { $script:BloodInclude += $crtInclude.DirectoryName }
    $crtLib = Get-ChildItem $xwinRoot -Recurse -Filter 'vcruntime.lib' -File -ErrorAction SilentlyContinue |
        Select-Object -First 1
    if ($crtLib) { $script:BloodLib += $crtLib.DirectoryName }
}

$env:PATH = "$(Split-Path $script:BloodExe);$script:BloodLlvmBin;$env:PATH"
$env:BLOOD_CC = $script:BloodClang
# Baseline x86-64 codegen: this build machine (Celeron N4020) has no AVX2.
if (-not $env:BLOOD_CPU) { $env:BLOOD_CPU = 'x86-64' }
$env:INCLUDE = ($script:BloodInclude | Select-Object -Unique) -join ';'
$env:LIB = ($script:BloodLib | Select-Object -Unique) -join ';'