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

$exe = Join-Path $buildDir 'widevideo-shell.exe'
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
    $platforms = Join-Path $buildDir 'platforms'
    $offscreen = Join-Path $qtPrefix 'plugins\platforms\qoffscreen.dll'
    if ((Test-Path $offscreen) -and (Test-Path $platforms)) {
        Copy-Item $offscreen $platforms -Force
    }
}

# Mirror the runnable editor to the project root so widevideo-shell.exe can be
# launched directly from there without opening a subfolder. Only files present
# in the build tree are copied, so `-SkipDeploy` still refreshes the executable
# and leaves an existing root runtime in place.
$rootExe = Join-Path $root 'widevideo-shell.exe'
Copy-Item $exe $rootExe -Force
$runtimeFiles = @(
    'Qt6Core.dll', 'Qt6Gui.dll', 'Qt6Network.dll', 'Qt6Svg.dll', 'Qt6Widgets.dll',
    'libgcc_s_seh-1.dll', 'libstdc++-6.dll', 'libwinpthread-1.dll'
)
foreach ($name in $runtimeFiles) {
    $src = Join-Path $buildDir $name
    if (Test-Path $src) { Copy-Item $src (Join-Path $root $name) -Force }
}
$pluginDirs = @('platforms', 'styles', 'imageformats', 'iconengines', 'generic', 'tls', 'networkinformation')
foreach ($dir in $pluginDirs) {
    $src = Join-Path $buildDir $dir
    if (Test-Path $src) {
        $dst = Join-Path $root $dir
        if (Test-Path $dst) { Remove-Item $dst -Recurse -Force }
        Copy-Item $src $dst -Recurse -Force
    }
}

Write-Output "built: $exe"
Write-Output "launch copy: $rootExe"
