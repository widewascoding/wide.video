param(
    [string]$Project = (Join-Path $PSScriptRoot '..\..\tests\corpus\kdenlive-dataset\av.kdenlive'),
    [string]$OutDir = (Join-Path $PSScriptRoot '..\..\artifacts\oracle\av'),
    [int]$Frames = 25,
    [string]$Widevideo = (Join-Path $PSScriptRoot '..\..\target\debug\widevideo.exe')
)

$ErrorActionPreference = 'Stop'

# Windows PowerShell 5.1 writes a BOM with Set-Content -Encoding UTF8 and
# UTF-16 with Tee-Object. JSON artifacts should be plain UTF-8 without a BOM.
function Write-Utf8NoBom {
    param([string]$Path, [string]$Text)
    [System.IO.File]::WriteAllText($Path, $Text, (New-Object System.Text.UTF8Encoding($false)))
}

if (-not (Test-Path $Widevideo)) {
    throw "widevideo binary not found: $Widevideo. Run 'cargo build -p widevideo-cli' first."
}
$Project = (Resolve-Path $Project).Path
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$inspectJson = Join-Path $OutDir 'inspect.json'
$roundtrip = Join-Path $OutDir 'roundtrip.kdenlive'
$reference = Join-Path $OutDir 'reference.mp4'
$candidate = Join-Path $OutDir 'roundtrip.mp4'
$renderJson = Join-Path $OutDir 'render.json'
$compareJson = Join-Path $OutDir 'compare.json'

Write-Host "[1/5] validate + inspect"
& $Widevideo validate $Project
if ($LASTEXITCODE -ne 0) { throw "validate failed" }
$inspect = & $Widevideo inspect $Project --json
if ($LASTEXITCODE -ne 0) { throw "inspect failed" }
Write-Utf8NoBom $inspectJson ($inspect -join "`n")
$null = $inspect | ConvertFrom-Json

Write-Host "[2/5] roundtrip XML"
& $Widevideo roundtrip $Project $roundtrip
if ($LASTEXITCODE -ne 0) { throw "roundtrip failed" }

Write-Host "[3/5] oracle render of original ($Frames frames via Kdenlive melt)"
$render = & $Widevideo render $Project --out $reference --frames $Frames --json
if ($LASTEXITCODE -ne 0) { throw "oracle render failed" }
Write-Utf8NoBom $renderJson ($render -join "`n")
$null = $render | ConvertFrom-Json

Write-Host "[4/5] render of roundtripped project"
& $Widevideo render $roundtrip --out $candidate --frames $Frames
if ($LASTEXITCODE -ne 0) { throw "roundtrip render failed" }

Write-Host "[5/5] compare metadata + video PSNR"
$compare = & $Widevideo compare $reference $candidate --json
if ($LASTEXITCODE -ne 0) { throw "compare failed" }
Write-Utf8NoBom $compareJson ($compare -join "`n")
$report = $compare | ConvertFrom-Json
$report | Select-Object duration_delta_s, resolution_match, frame_rate_match, video_frames_match, video_psnr_db, video_psnr_infinite, identical_file_bytes | Format-List

if (-not ($report.resolution_match -and $report.frame_rate_match -and $report.video_frames_match)) {
    throw "oracle baseline mismatch: see $compareJson"
}

Write-Host "oracle baseline ok: $OutDir"
