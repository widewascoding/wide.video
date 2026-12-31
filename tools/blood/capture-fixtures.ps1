# Capture the black-box contract fixtures from a reference widevideo binary.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools\blood\capture-fixtures.ps1
#   powershell -ExecutionPolicy Bypass -File tools\blood\capture-fixtures.ps1 -WideVideoExe target\release\widevideo.exe
#
# Golden files live under tests/contract/golden/. Paths that depend on the
# machine or temporary session directory are replaced with <ROOT> and
# <SESSION>. JSON-RPC payloads are stored as compact canonical JSON with
# sorted keys and path-normalized string values.

param(
    [string]$WideVideoExe = '',
    [string]$OutDir = ''
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..'))
if (-not $WideVideoExe) { $WideVideoExe = Join-Path $root 'target\release\widevideo.exe' }
if (-not [IO.Path]::IsPathRooted($WideVideoExe)) { $WideVideoExe = Join-Path $root $WideVideoExe }
$WideVideoExe = [IO.Path]::GetFullPath($WideVideoExe)
if (-not (Test-Path $WideVideoExe)) { throw "widevideo binary not found: $WideVideoExe" }
if (-not $OutDir) { $OutDir = Join-Path $root 'tests\contract\golden' }
if (-not [IO.Path]::IsPathRooted($OutDir)) { $OutDir = Join-Path $root $OutDir }
$OutDir = [IO.Path]::GetFullPath($OutDir)

$fixture = Join-Path $root 'tests\corpus\kdenlive-dataset\av.kdenlive'
if (-not (Test-Path $fixture)) { throw "fixture not found: $fixture" }

function Quote-Arg([string]$value) {
    if ($value.Length -eq 0) { return '""' }
    if ($value -notmatch '[\s"]') { return $value }
    $sb = New-Object System.Text.StringBuilder
    [void]$sb.Append('"')
    $backslashes = 0
    foreach ($ch in $value.ToCharArray()) {
        if ($ch -eq '\') {
            $backslashes++
        } elseif ($ch -eq '"') {
            [void]$sb.Append('\', $backslashes * 2 + 1)
            [void]$sb.Append('"')
            $backslashes = 0
        } else {
            if ($backslashes -gt 0) { [void]$sb.Append('\', $backslashes); $backslashes = 0 }
            [void]$sb.Append($ch)
        }
    }
    if ($backslashes -gt 0) { [void]$sb.Append('\', $backslashes * 2) }
    [void]$sb.Append('"')
    return $sb.ToString()
}

function Invoke-Captured([string[]]$Argv) {
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $WideVideoExe
    $psi.Arguments = ($Argv | ForEach-Object { Quote-Arg $_ }) -join ' '
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $psi
    [void]$proc.Start()
    $stdout = $proc.StandardOutput.ReadToEnd()
    $stderr = $proc.StandardError.ReadToEnd()
    $proc.WaitForExit()
    return [pscustomobject]@{
        ExitCode = $proc.ExitCode
        StdOut = $stdout
        StdErr = $stderr
    }
}

function ConvertTo-Lf([string]$text) {
    if ($null -eq $text) { return '' }
    return (($text -replace "`r`n", "`n") -replace "`r", "`n").TrimEnd("`n") + "`n"
}

function Normalize-Text([string]$text, [string]$sessionPath) {
    if ($null -eq $text) { return '' }
    $out = $text
    $out = $out.Replace($sessionPath, '<SESSION>')
    $out = $out.Replace($sessionPath.Replace('\', '/'), '<SESSION>')
    $out = $out.Replace($root, '<ROOT>')
    $out = $out.Replace($root.Replace('\', '/'), '<ROOT>')
    return ConvertTo-Lf $out
}

function Normalize-JsonValue($value, [string]$sessionPath) {
    if ($null -eq $value) { return $null }
    if ($value -is [string]) {
        $s = $value.Replace($sessionPath, '<SESSION>')
        $s = $s.Replace($sessionPath.Replace('\', '/'), '<SESSION>')
        $s = $s.Replace($root, '<ROOT>')
        $s = $s.Replace($root.Replace('\', '/'), '<ROOT>')
        return $s
    }
    if ($value -is [System.Management.Automation.PSCustomObject]) {
        $ordered = [ordered]@{}
        foreach ($prop in ($value.PSObject.Properties | Sort-Object Name)) {
            $ordered[$prop.Name] = Normalize-JsonValue $prop.Value $sessionPath
        }
        return $ordered
    }
    if ($value -is [System.Collections.IDictionary]) {
        $ordered = [ordered]@{}
        foreach ($key in ($value.Keys | Sort-Object)) {
            $ordered[$key] = Normalize-JsonValue $value[$key] $sessionPath
        }
        return $ordered
    }
    if ($value -is [System.Collections.IEnumerable] -and -not ($value -is [string])) {
        $list = @()
        foreach ($item in $value) { $list += ,(Normalize-JsonValue $item $sessionPath) }
        # Keep empty arrays as arrays: a bare `return $list` unrolls to nothing.
        return ,$list
    }
    return $value
}

function Write-Utf8([string]$path, [string]$text) {
    $dir = Split-Path $path -Parent
    if (-not (Test-Path $dir)) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
    $utf8 = New-Object System.Text.UTF8Encoding($false)
    [IO.File]::WriteAllText($path, $text, $utf8)
}

if (Test-Path $OutDir) { Remove-Item -Recurse -Force $OutDir }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

# Top-level CLI surface.
$version = Invoke-Captured @('--version')
if ($version.ExitCode -ne 0) { throw "--version failed: $($version.StdErr)" }
Write-Utf8 (Join-Path $OutDir 'cli\version.txt') (ConvertTo-Lf $version.StdOut)

$help = Invoke-Captured @('--help')
if ($help.ExitCode -ne 0) { throw "--help failed: $($help.StdErr)" }
Write-Utf8 (Join-Path $OutDir 'cli\help.txt') (ConvertTo-Lf $help.StdOut)

$subcommands = @()
$inCommands = $false
foreach ($line in (($help.StdOut -replace "`r`n", "`n") -split "`n")) {
    if ($line -match '^Commands:\s*$') { $inCommands = $true; continue }
    if ($inCommands) {
        if ($line -match '^\s{2}([a-z][a-z0-9-]*)\s') { $subcommands += $Matches[1]; continue }
        if ($line -match '^\s*$') { break }
    }
}
if ($subcommands.Count -eq 0) { throw 'no subcommands found in --help output' }

foreach ($sub in $subcommands) {
    if ($sub -eq 'help') { continue }
    $h = Invoke-Captured @($sub, '--help')
    if ($h.ExitCode -ne 0) { throw "$sub --help failed: $($h.StdErr)" }
    Write-Utf8 (Join-Path $OutDir "cli\help\$sub.txt") (ConvertTo-Lf $h.StdOut)
}

# Fresh session from the fixture project.
$sessionRoot = Join-Path ([IO.Path]::GetTempPath()) ("widevideo-contract-" + [Guid]::NewGuid().ToString('N'))
$session = Join-Path $sessionRoot 'session'
try {
    $init = Invoke-Captured @('session', 'init', $fixture, $session)
    if ($init.ExitCode -ne 0) { throw "session init failed: $($init.StdErr)" }
    Write-Utf8 (Join-Path $OutDir 'cli\session-init.txt') (Normalize-Text $init.StdOut $session)

    # In-process JSON-RPC surface (same dispatcher as IPC).
    $methods = @(
        'session.status',
        'project.inspect',
        'timeline.inspect',
        'events.list',
        'history.list',
        'snap.query',
        'session.context'
    )
    foreach ($method in $methods) {
        $r = Invoke-Captured @('rpc', $session, $method)
        if ($r.ExitCode -ne 0) { throw "rpc $method failed: $($r.StdErr)" }
        $parsed = $r.StdOut | ConvertFrom-Json
        $normalized = Normalize-JsonValue $parsed $session
        $json = $normalized | ConvertTo-Json -Depth 100 -Compress
        $json = $json.Replace('\u003c', '<').Replace('\u003e', '>').Replace('\u0026', '&')
        Write-Utf8 (Join-Path $OutDir ("rpc\" + $method + '.json')) ($json + "`n")
    }

    # Contract error envelope for an unknown method.
    $unknown = Invoke-Captured @('rpc', $session, 'no.such.method')
    $parsed = $unknown.StdOut | ConvertFrom-Json
    $normalized = Normalize-JsonValue $parsed $session
    $json = $normalized | ConvertTo-Json -Depth 100 -Compress
    $json = $json.Replace('\u003c', '<').Replace('\u003e', '>').Replace('\u0026', '&')
    Write-Utf8 (Join-Path $OutDir 'rpc\error-method-not-found.json') ($json + "`n")
    Write-Utf8 (Join-Path $OutDir 'rpc\error-method-not-found.exit') ("$($unknown.ExitCode)`n")
    Write-Utf8 (Join-Path $OutDir 'rpc\error-method-not-found.stderr.txt') (Normalize-Text $unknown.StdErr $session)
} finally {
    if (Test-Path $sessionRoot) { Remove-Item -Recurse -Force $sessionRoot }
}

$fileCount = (Get-ChildItem $OutDir -Recurse -File | Measure-Object).Count
Write-Output "contract fixtures captured: $fileCount files in $OutDir"