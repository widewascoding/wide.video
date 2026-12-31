# Phase 1 gate: the Qt shell opens a session against the Blood host.
#
# Creates a fresh session with the reference CLI, launches wide.video.exe with
# --session-dir and --widevideo pointing at the Blood build, and checks that the
# shell spawns the Blood `serve`, the discovery file names the Blood process,
# the shell stays alive, and stderr has no `wide.video:` error line.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools\blood\check-shell-open.ps1

param(
    [string]$Project = 'tests\corpus\kdenlive-dataset\av.kdenlive',
    [string]$SessionDir = '',
    [string]$ShellExe = 'wide.video.exe',
    [string]$BloodExe = 'build\blood\widevideo.exe',
    [string]$ReferenceExe = 'target\release\widevideo.exe',
    [int]$SettleMs = 3000,
    [int]$TimeoutSec = 30
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))

function Resolve-Root([string]$p) {
    if ([IO.Path]::IsPathRooted($p)) { return $p }
    return [IO.Path]::GetFullPath((Join-Path $root $p))
}

$project = Resolve-Root $Project
$shell = Resolve-Root $ShellExe
$blood = Resolve-Root $BloodExe
$reference = Resolve-Root $ReferenceExe
if (-not $SessionDir) {
    $SessionDir = Join-Path $root '.blood\scratch\shell-open-session'
} else {
    $SessionDir = Resolve-Root $SessionDir
}

foreach ($pair in @(
    @{ name = 'project'; path = $project },
    @{ name = 'shell'; path = $shell },
    @{ name = 'blood'; path = $blood },
    @{ name = 'reference'; path = $reference }
)) {
    if (-not (Test-Path -LiteralPath $pair.path)) {
        throw "$($pair.name) not found: $($pair.path)"
    }
}

$logs = Join-Path $root '.blood\scratch\shell-open'
New-Item -ItemType Directory -Force -Path $logs | Out-Null
$outLog = Join-Path $logs 'shell-stdout.txt'
$errLog = Join-Path $logs 'shell-stderr.txt'

if (Test-Path -LiteralPath $SessionDir) { Remove-Item -Recurse -Force -LiteralPath $SessionDir }
& $reference session init $project $SessionDir | Out-Null
if ($LASTEXITCODE -ne 0) { throw "session init failed ($LASTEXITCODE)" }
$discovery = Join-Path $SessionDir 'server.json'
Remove-Item -Force -ErrorAction SilentlyContinue $discovery

$shellArgs = @('--session-dir', $SessionDir, '--widevideo', $blood)
Remove-Item -Force -ErrorAction SilentlyContinue $outLog, $errLog

$oldPlatform = $env:QT_QPA_PLATFORM
$env:QT_QPA_PLATFORM = 'offscreen'
$shellProc = $null
$bloodPid = 0
$ok = $false
try {
    $shellProc = Start-Process -FilePath $shell -ArgumentList $shellArgs `
        -RedirectStandardOutput $outLog -RedirectStandardError $errLog `
        -PassThru -WindowStyle Hidden

    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while (-not (Test-Path -LiteralPath $discovery)) {
        if ($shellProc.HasExited) {
            $err = if (Test-Path $errLog) { Get-Content $errLog -Raw } else { '' }
            throw "shell exited early ($($shellProc.ExitCode)) before writing server.json: $err"
        }
        if ((Get-Date) -gt $deadline) {
            throw "timed out waiting for $discovery"
        }
        Start-Sleep -Milliseconds 50
    }
    $info = Get-Content -LiteralPath $discovery -Raw | ConvertFrom-Json
    $bloodPid = [int]$info.pid
    if ($info.format -ne 'widevideo-ipc/1') { throw "unexpected discovery format '$($info.format)'" }
    if ($info.host -ne '127.0.0.1') { throw "unexpected discovery host '$($info.host)'" }
    if (-not $info.token -or $info.token.Length -lt 32) { throw 'discovery token missing or short' }
    if ($bloodPid -le 0) { throw 'discovery pid is not set' }

    $procInfo = Get-CimInstance Win32_Process -Filter "ProcessId = $bloodPid"
    if (-not $procInfo) { throw "discovered pid $bloodPid is not running" }
    $expectedPath = [IO.Path]::GetFullPath($blood)
    $actualPath = [IO.Path]::GetFullPath($procInfo.ExecutablePath)
    if ($actualPath -ne $expectedPath) {
        throw "discovered pid $bloodPid runs '$actualPath', expected '$expectedPath' (the Blood build)"
    }
    Write-Output "discovered Blood host pid=$bloodPid port=$($info.port) path=$actualPath"

    Start-Sleep -Milliseconds $SettleMs

    if ($shellProc.HasExited) {
        $err = if (Test-Path $errLog) { Get-Content $errLog -Raw } else { '' }
        throw "shell exited after open ($($shellProc.ExitCode)): $err"
    }
    if (-not (Test-Path -LiteralPath $discovery)) { throw 'server.json disappeared while the shell is open' }
    $again = Get-Content -LiteralPath $discovery -Raw | ConvertFrom-Json
    if ([int]$again.pid -ne $bloodPid) { throw "server.json pid changed from $bloodPid to $($again.pid)" }

    $stderrText = if (Test-Path $errLog) { Get-Content -LiteralPath $errLog -Raw } else { '' }
    if ($null -eq $stderrText) { $stderrText = '' }
    $errorLines = @($stderrText -split "`r?`n" | Where-Object { $_ -match '^\s*wide\.video:' })
    if ($errorLines.Count -gt 0) {
        throw "shell reported host errors:`n$($errorLines -join "`n")"
    }

    $ok = $true
    Write-Output "shell-open: PASS (shell pid=$($shellProc.Id) host pid=$bloodPid session=$SessionDir)"
}
finally {
    if ($shellProc -and -not $shellProc.HasExited) { Stop-Process -Id $shellProc.Id -Force -ErrorAction SilentlyContinue }
    if ($bloodPid -gt 0) {
        $still = Get-Process -Id $bloodPid -ErrorAction SilentlyContinue
        if ($still) { Stop-Process -Id $bloodPid -Force -ErrorAction SilentlyContinue }
    }
    if ($null -eq $oldPlatform) { Remove-Item Env:QT_QPA_PLATFORM -ErrorAction SilentlyContinue }
    else { $env:QT_QPA_PLATFORM = $oldPlatform }
    Remove-Item -Force -ErrorAction SilentlyContinue $discovery
}
if (-not $ok) { exit 1 }