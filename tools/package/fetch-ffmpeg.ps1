# Download and unpack a redistributable FFmpeg 8.1 shared GPL build for the
# portable wide.video media runtime. Downloads go to the git-ignored artifacts
# folder and are never committed.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools\package\fetch-ffmpeg.ps1

param(
    [string]$Url = 'https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-n8.1-latest-win64-gpl-shared-8.1.zip'
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
$downloadDir = Join-Path $root 'artifacts\downloads'
$zipPath = Join-Path $downloadDir 'ffmpeg-n8.1-win64-gpl-shared.zip'
$extractDir = Join-Path $downloadDir 'ffmpeg-n8.1'
$expected = Join-Path $extractDir 'ffmpeg-n8.1-latest-win64-gpl-shared-8.1\bin\ffmpeg.exe'

if (-not (Test-Path -LiteralPath $expected)) {
    New-Item -ItemType Directory -Path $downloadDir -Force | Out-Null
    if (-not (Test-Path -LiteralPath $zipPath)) {
        Write-Output "downloading $Url"
        & curl.exe -L --fail --silent --show-error -o $zipPath $Url
        if ($LASTEXITCODE -ne 0) { throw "FFmpeg download failed ($LASTEXITCODE)" }
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::ExtractToDirectory($zipPath, $extractDir)
}

$ffmpeg = Join-Path (Split-Path $expected -Parent) 'ffmpeg.exe'
$tempOut = [IO.Path]::GetTempFileName()
$tempErr = [IO.Path]::GetTempFileName()
try {
    & $ffmpeg -hide_banner -L 2>&1 | Out-File -LiteralPath $tempOut -Encoding utf8
    $licenseText = Get-Content -LiteralPath $tempOut -Raw
} finally {
    Remove-Item -LiteralPath $tempOut, $tempErr -Force -ErrorAction SilentlyContinue
}
if ($licenseText -match 'nonfree parts compiled in') {
    throw 'downloaded FFmpeg build is marked nonfree and cannot be redistributed'
}
if ($licenseText -notmatch 'GNU General Public License') {
    throw 'downloaded FFmpeg build did not report a GPL license'
}
Write-Output "FFmpeg shared build ready at $(Split-Path $expected -Parent)"
