# Build the Qt 6 desktop shell against the project-local Qt SDK under .qt/.
#
# Prerequisites: Qt 6 installed with `aqt install-qt windows desktop 6.10.3 win64_mingw -O .qt`
# and MinGW 13.1 with `aqt install-tool windows desktop tools_mingw1310 qt.tools.win64_mingw1310 -O .qt`.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools\shell\build.ps1 [-Debug]

param(
    [switch]$Debug,
    [switch]$SkipDeploy
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$qtRoot = Join-Path $root '.qt'
$qtPrefix = Join-Path $qtRoot '6.10.3\mingw_64'
$qtBin = Join-Path $qtPrefix 'bin'
$mingwBin = Join-Path $qtRoot 'Tools\mingw1310_64\bin'
$buildDir = Join-Path $root 'build\shell'

if (-not (Test-Path (Join-Path $qtBin 'qmake6.exe'))) {
    if (-not (Test-Path $qtBin)) {
        throw "Qt 6 not found at $qtPrefix. See the header of this script for the aqt install commands."
    }
}
if (-not (Test-Path (Join-Path $mingwBin 'g++.exe'))) {
    throw "Qt MinGW toolchain not found at $mingwBin. Run the aqt install-tool command in the script header."
}

$env:PATH = "$mingwBin;$qtBin;$env:PATH"
$cmake = (Get-Command cmake -ErrorAction Stop).Source
$ninja = (Get-Command ninja -ErrorAction SilentlyContinue)
if (-not $ninja) { throw 'ninja not found on PATH' }

$configArgs = @(
    '-S', $root,
    '-B', $buildDir,
    '-G', 'Ninja',
    "-DCMAKE_BUILD_TYPE=$(if ($Debug) { 'Debug' } else { 'Release' })",
    "-DCMAKE_PREFIX_PATH=$qtPrefix",
    "-DCMAKE_CXX_COMPILER=$(Join-Path $mingwBin 'g++.exe')",
    "-DCMAKE_MAKE_PROGRAM=$($ninja.Source)"
)

& $cmake @configArgs
if ($LASTEXITCODE -ne 0) { throw "cmake configure failed ($LASTEXITCODE)" }
& $cmake --build $buildDir
if ($LASTEXITCODE -ne 0) { throw "cmake build failed ($LASTEXITCODE)" }

$exe = Join-Path $root 'wide.video.exe'
if (-not $SkipDeploy) {
    $windeployqt = Join-Path $qtBin 'windeployqt.exe'
    # windeployqt prints harmless warnings (e.g. missing dxcompiler.dll) to stderr on
    # every normal run. With $ErrorActionPreference = 'Stop' PowerShell turns that
    # into a terminating error, so run it with the preference relaxed and decide by
    # exit code instead.
    $deployLog = Join-Path ([IO.Path]::GetTempPath()) "widevideo-windeployqt-$PID.log"
    $savedPreference = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    & $windeployqt --release --no-translations --no-system-d3d-compiler --no-opengl-sw --compiler-runtime $exe *> $deployLog
    $deployExit = $LASTEXITCODE
    $ErrorActionPreference = $savedPreference
    Get-Content $deployLog | ForEach-Object { Write-Output $_ }
    Remove-Item $deployLog -Force -ErrorAction SilentlyContinue
    if ($deployExit -ne 0) { throw "windeployqt failed ($deployExit)" }

    # The offscreen platform plugin is needed for the headless `--smoke` screenshot check.
    $platforms = Join-Path $root 'platforms'
    $offscreen = Join-Path $qtPrefix 'plugins\platforms\qoffscreen.dll'
    if ((Test-Path $offscreen) -and (Test-Path $platforms)) {
        Copy-Item $offscreen $platforms -Force
    }
}

Write-Output "built: $exe"
