# Build a portable Windows package of wide.video: release `widevideo.exe`, the
# deployed Qt 6 shell (`widevideo-shell.exe` + windeployqt DLLs/plugins), a README,
# a SHA-256 manifest and a ZIP.
#
# Prerequisites: run this from a checkout where `tools\shell\build.ps1` has
# already built the shell (it produces `build\shell\widevideo-shell.exe` with its
# Qt runtime) and the Rust toolchain is on PATH. The edge WebView2 / d3d
# compiler redistributables are not required: the shell only uses Qt Widgets.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools\package\package.ps1 [-SkipBuild]
#
# Outputs (git-ignored):
#   artifacts\package\widevideo-<version>-windows-x64\        staged portable folder
#   artifacts\package\widevideo-<version>-windows-x64.zip     distributable archive

param(
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$shellDir = Join-Path $root 'build\shell'

# Version comes from [workspace.package] in Cargo.toml.
$cargoToml = Get-Content (Join-Path $root 'Cargo.toml') -Raw
if ($cargoToml -notmatch '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
    throw 'could not read [workspace.package] version from Cargo.toml'
}
$version = $Matches[1]
$packageName = "widevideo-$version-windows-x64"
$packageRoot = Join-Path $root 'artifacts\package'
$stageDir = Join-Path $packageRoot $packageName
$zipPath = Join-Path $packageRoot "$packageName.zip"

if (-not $SkipBuild) {
    Write-Output "building release widevideo.exe ($version)..."
    Push-Location $root
    try {
        & cargo build --release -p widevideo-cli
        if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
}

$releaseExe = Join-Path $root 'target\release\widevideo.exe'
if (-not (Test-Path $releaseExe)) {
    throw "release widevideo.exe not found at $releaseExe (run without -SkipBuild?)"
}
$shellExe = Join-Path $shellDir 'widevideo-shell.exe'
if (-not (Test-Path $shellExe)) {
    throw "shell not built at $shellExe; run tools\shell\build.ps1 first"
}

# Staging is always from scratch so the manifest matches the archive exactly.
if (Test-Path $stageDir) { Remove-Item $stageDir -Recurse -Force }
New-Item -ItemType Directory -Path $stageDir -Force | Out-Null

Copy-Item $releaseExe (Join-Path $stageDir 'widevideo.exe') -Force
Copy-Item $shellExe (Join-Path $stageDir 'widevideo-shell.exe') -Force
Copy-Item (Join-Path $root 'README.md') (Join-Path $stageDir 'README.md') -Force
Copy-Item (Join-Path $root 'LICENSE') (Join-Path $stageDir 'LICENSE') -Force

# Qt runtime DLLs deployed next to the shell executable by windeployqt.
Get-ChildItem $shellDir -Filter '*.dll' -File | ForEach-Object {
    Copy-Item $_.FullName (Join-Path $stageDir $_.Name) -Force
}
# Qt plugins. Only the directories windeployqt deploys for this shell are
# copied (never CMake build files or the git-ignored local SDK).
$pluginDirs = @(
    'generic', 'iconengines', 'imageformats', 'networkinformation',
    'platforms', 'styles', 'tls'
)
foreach ($dir in $pluginDirs) {
    $source = Join-Path $shellDir $dir
    if (-not (Test-Path $source)) { continue }
    $target = Join-Path $stageDir $dir
    New-Item -ItemType Directory -Path $target -Force | Out-Null
    Get-ChildItem $source -Filter '*.dll' -File | ForEach-Object {
        Copy-Item $_.FullName (Join-Path $target $_.Name) -Force
    }
}

$required = @(
    'widevideo.exe',
    'widevideo-shell.exe',
    'README.md', 'LICENSE',
    'Qt6Core.dll', 'Qt6Gui.dll', 'Qt6Network.dll', 'Qt6Svg.dll', 'Qt6Widgets.dll',
    'platforms\qwindows.dll'
)
foreach ($rel in $required) {
    $path = Join-Path $stageDir $rel
    if (-not (Test-Path $path)) { throw "staged package is missing $rel" }
    if ((Get-Item $path).Length -le 0) { throw "staged file is empty: $rel" }
}

# Verify the staged binaries run from the staged folder (and, for the shell,
# resolve Qt from it): `--version` must succeed and print the expected version.
$stagedWide = Join-Path $stageDir 'widevideo.exe'
$wideVersion = & $stagedWide --version
if ($LASTEXITCODE -ne 0) { throw "staged widevideo.exe --version failed ($LASTEXITCODE)" }
if ("$wideVersion" -notmatch [regex]::Escape($version)) {
    throw "staged widevideo.exe reported '$wideVersion', expected version $version"
}

$stagedShell = Join-Path $stageDir 'widevideo-shell.exe'
$savedPlatform = $env:QT_QPA_PLATFORM
$env:QT_QPA_PLATFORM = 'offscreen'
$probeOut = [IO.Path]::GetTempFileName()
$probeErr = [IO.Path]::GetTempFileName()
try {
    # The shell is a GUI-subsystem executable; redirecting through
    # Start-Process is reliable where a direct pipeline capture can be empty.
    $shellProc = Start-Process -FilePath $stagedShell -ArgumentList '--version' `
        -NoNewWindow -Wait -PassThru `
        -RedirectStandardOutput $probeOut -RedirectStandardError $probeErr
    $shellExit = $shellProc.ExitCode
    $shellVersion = "$(Get-Content -LiteralPath $probeOut -Raw -ErrorAction SilentlyContinue)".Trim()
    $shellError = "$(Get-Content -LiteralPath $probeErr -Raw -ErrorAction SilentlyContinue)".Trim()
} finally {
    Remove-Item -LiteralPath $probeOut, $probeErr -Force -ErrorAction SilentlyContinue
    if ($null -eq $savedPlatform) {
        Remove-Item Env:\QT_QPA_PLATFORM -ErrorAction SilentlyContinue
    } else {
        $env:QT_QPA_PLATFORM = $savedPlatform
    }
}
if ($shellExit -ne 0) {
    throw "staged widevideo-shell.exe --version failed ($shellExit): $shellError"
}
if ("$shellVersion" -notmatch [regex]::Escape($version)) {
    throw "staged widevideo-shell.exe reported '$shellVersion', expected version $version"
}

# SHA-256 manifest + sums file for everything staged.
$files = Get-ChildItem $stageDir -Recurse -File | Sort-Object FullName
$entries = @()
$sumLines = @()
foreach ($file in $files) {
    $relative = $file.FullName.Substring($stageDir.Length + 1).Replace('\', '/')
    $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $file.FullName).Hash.ToLowerInvariant()
    $entries += [ordered]@{
        path   = $relative
        bytes  = $file.Length
        sha256 = $hash
    }
    $sumLines += "$hash  $relative"
}
$builtAt = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
$manifest = [ordered]@{
    name    = 'wide.video'
    package = $packageName
    version = $version
    built_at = $builtAt
    files   = $entries
}
$manifestJson = $manifest | ConvertTo-Json -Depth 6
[IO.File]::WriteAllText((Join-Path $stageDir 'MANIFEST.json'), $manifestJson + "`n", (New-Object System.Text.UTF8Encoding($false)))
[IO.File]::WriteAllText((Join-Path $stageDir 'SHA256SUMS.txt'), (($sumLines -join "`n") + "`n"), (New-Object System.Text.UTF8Encoding($false)))

# Fresh ZIP of the staged folder (top-level folder inside the archive).
if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
Compress-Archive -Path $stageDir -DestinationPath $zipPath -CompressionLevel Optimal
if (-not (Test-Path $zipPath)) { throw "ZIP was not created at $zipPath" }

$zipSize = (Get-Item $zipPath).Length
$stageSize = ($files | Measure-Object -Property Length -Sum).Sum
$totalFiles = $files.Count + 2
Write-Output ("packaged {0}: {1} files, {2:N0} bytes staged, {3:N0} bytes zipped" -f $packageName, $totalFiles, $stageSize, $zipSize)
Write-Output "  folder: $stageDir"
Write-Output "  zip:    $zipPath"
Write-Output "  widevideo $wideVersion | shell $shellVersion"
