# Build a portable Windows package of wide.video: release `widevideo.exe`, the
# deployed Qt 6 shell (`widevideo-shell.exe` + windeployqt DLLs/plugins), the
# bundled MLT/FFmpeg media runtime under `media\`, a README, a SHA-256 manifest
# and a ZIP.
#
# Prerequisites: run this from a checkout where `tools\shell\build.ps1` has
# already built the shell (it produces `build\shell\widevideo-shell.exe` with its
# Qt runtime) and the Rust toolchain is on PATH. The media runtime needs an
# installed Kdenlive (source for MLT) and the GPL FFmpeg shared build fetched by
# `tools\package\fetch-ffmpeg.ps1`. The edge WebView2 / d3d compiler
# redistributables are not required: the shell only uses Qt Widgets.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools\package\package.ps1 [-SkipBuild]
#       [-MediaSource <Kdenlive dir>] [-FfmpegSource <FFmpeg shared build dir>]
#
# Outputs (git-ignored):
#   artifacts\package\widevideo-<version>-windows-x64\        staged portable folder
#   artifacts\package\widevideo-<version>-windows-x64.zip     distributable archive

param(
    [switch]$SkipBuild,
    [string]$MediaSource = '',
    [string]$FfmpegSource = ''
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$shellDir = Join-Path $root 'build\shell'

if (-not $MediaSource) {
    if ($env:KDENLIVE_DIR) { $MediaSource = $env:KDENLIVE_DIR } else { $MediaSource = 'C:\Program Files\Kdenlive' }
}
if (-not (Test-Path -LiteralPath (Join-Path $MediaSource 'bin\melt.exe'))) {
    throw "Kdenlive/MLT source not found at '$MediaSource'; pass -MediaSource or set KDENLIVE_DIR"
}
if (-not $FfmpegSource) {
    $candidate = Join-Path $root 'artifacts\downloads\ffmpeg-n8.1\ffmpeg-n8.1-latest-win64-gpl-shared-8.1'
    if (Test-Path -LiteralPath (Join-Path $candidate 'bin\ffmpeg.exe')) {
        $FfmpegSource = $candidate
    } else {
        throw 'GPL FFmpeg shared build not found; run tools\package\fetch-ffmpeg.ps1 or pass -FfmpegSource'
    }
}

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
Copy-Item (Join-Path $PSScriptRoot 'THIRD-PARTY-NOTICES.txt') (Join-Path $stageDir 'THIRD-PARTY-NOTICES.txt') -Force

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

# Trimmed MLT + redistributable FFmpeg runtime under media\.
Write-Output 'bundling MLT/FFmpeg media runtime...'
& (Join-Path $PSScriptRoot 'bundle-media.ps1') -SourceRoot $MediaSource -FfmpegRoot $FfmpegSource -Destination (Join-Path $stageDir 'media') -NoticePath (Join-Path $PSScriptRoot 'THIRD-PARTY-NOTICES.txt')
if (-not (Test-Path -LiteralPath (Join-Path $stageDir 'media\bin\melt.exe'))) {
    throw 'media runtime bundling failed'
}

$required = @(
    'widevideo.exe',
    'widevideo-shell.exe',
    'README.md', 'LICENSE', 'THIRD-PARTY-NOTICES.txt',
    'Qt6Core.dll', 'Qt6Gui.dll', 'Qt6Network.dll', 'Qt6Svg.dll', 'Qt6Widgets.dll',
    'platforms\qwindows.dll',
    'media\bin\melt.exe', 'media\bin\ffmpeg.exe',
    'media\bin\ffprobe.exe', 'media\bin\ffplay.exe',
    'media\lib\mlt\libmltavformat.dll', 'media\lib\mlt\libmltqt6.dll',
    'media\share\mlt\profiles', 'media\share\mlt\qt6',
    'media\bin\platforms\qwindows.dll',
    'media\THIRD-PARTY-NOTICES.txt'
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

# Verify the bundled media runtime runs from the staged folder and that its
# FFmpeg is redistributable (not a --enable-nonfree build).
$mediaBin = Join-Path $stageDir 'media\bin'
$mediaOut = [IO.Path]::GetTempFileName()
$mediaErr = [IO.Path]::GetTempFileName()
$checkOut = Join-Path $packageRoot '_media-check.mp4'
try {
    $meltProc = Start-Process -FilePath (Join-Path $mediaBin 'melt.exe') -ArgumentList '-version' -WorkingDirectory $mediaBin -NoNewWindow -Wait -PassThru -RedirectStandardOutput $mediaOut -RedirectStandardError $mediaErr
    $meltVersion = "$(Get-Content -LiteralPath $mediaOut -Raw -ErrorAction SilentlyContinue)".Trim()
    if ($meltProc.ExitCode -ne 0 -or $meltVersion -notmatch 'melt') {
        throw "bundled melt -version failed (exit $($meltProc.ExitCode)): $meltVersion"
    }

    $ffmpegExe = Join-Path $mediaBin 'ffmpeg.exe'
    $ffProc = Start-Process -FilePath $ffmpegExe -ArgumentList '-version' -WorkingDirectory $mediaBin -NoNewWindow -Wait -PassThru -RedirectStandardOutput $mediaOut -RedirectStandardError $mediaErr
    $ffVersion = "$(Get-Content -LiteralPath $mediaOut -Raw -ErrorAction SilentlyContinue)".Trim()
    if ($ffProc.ExitCode -ne 0 -or $ffVersion -notmatch 'ffmpeg version') {
        throw "bundled ffmpeg -version failed (exit $($ffProc.ExitCode)): $ffVersion"
    }
    $ffLicenseProc = Start-Process -FilePath $ffmpegExe -ArgumentList '-hide_banner', '-L' -WorkingDirectory $mediaBin -NoNewWindow -Wait -PassThru -RedirectStandardOutput $mediaOut -RedirectStandardError $mediaErr
    $ffLicense = "$(Get-Content -LiteralPath $mediaOut -Raw -ErrorAction SilentlyContinue)" + [Environment]::NewLine + "$(Get-Content -LiteralPath $mediaErr -Raw -ErrorAction SilentlyContinue)"
    if ($ffLicense -match 'nonfree parts compiled in') {
        throw 'bundled FFmpeg is marked nonfree and cannot be redistributed'
    }

    if (Test-Path -LiteralPath $checkOut) { Remove-Item -LiteralPath $checkOut -Force }
    $renderProc = Start-Process -FilePath (Join-Path $mediaBin 'melt.exe') -ArgumentList @('color:red', 'out=2', '-consumer', "avformat:$checkOut", 'vcodec=libx264', 'preset=ultrafast', 'crf=30', 'real_time=-1', 'an=1') -WorkingDirectory $mediaBin -NoNewWindow -Wait -PassThru -RedirectStandardOutput $mediaOut -RedirectStandardError $mediaErr
    if ($renderProc.ExitCode -ne 0 -or -not (Test-Path -LiteralPath $checkOut) -or (Get-Item -LiteralPath $checkOut).Length -le 0) {
        throw "bundled melt smoke render failed (exit $($renderProc.ExitCode))"
    }
} finally {
    Remove-Item -LiteralPath $mediaOut, $mediaErr -Force -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $checkOut) { Remove-Item -LiteralPath $checkOut -Force -ErrorAction SilentlyContinue }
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
