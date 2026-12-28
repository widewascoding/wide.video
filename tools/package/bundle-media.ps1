# Bundle a self-contained media runtime for the portable wide.video package.
#
# Copies the trimmed MLT runtime (melt, core plugins and data) from an installed
# Kdenlive, together with the FFmpeg executables and shared libraries from a
# redistributable FFmpeg build, plus their complete DLL dependency closure.
# No objdump/dumpbin is required: PE import tables are read directly.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools\package\bundle-media.ps1
#       -SourceRoot 'C:\Program Files\Kdenlive'
#       -FfmpegRoot 'artifacts\downloads\ffmpeg-n8.1-win64-gpl-shared'
#       -Destination 'artifacts\package\widevideo-0.2.0-windows-x64\media'

param(
    [Parameter(Mandatory = $true)][string]$SourceRoot,
    [Parameter(Mandatory = $true)][string]$FfmpegRoot,
    [Parameter(Mandatory = $true)][string]$Destination,
    [string]$NoticePath = ''
)

$ErrorActionPreference = 'Stop'

# MLT plugins bundled in the portable media runtime. Heavy or hardware-specific
# plugins (OpenCV, Glaxnimate, LADSPA, OpenFX, DeckLink, Xine, RtAudio, SoX)
# stay out of the package; unsupported filters simply are not loaded.
$mltPlugins = @(
    'libmltavformat.dll',
    'libmltcore.dll',
    'libmltfrei0r.dll',
    'libmltkdenlive.dll',
    'libmltnormalize.dll',
    'libmltoldfilm.dll',
    'libmltplus.dll',
    'libmltplusgpl.dll',
    'libmltqt6.dll',
    'libmltresample.dll',
    'libmltsdl2.dll',
    'libmltspatialaudio.dll',
    'libmltvidstab.dll',
    'libmltxml.dll'
)

# Data directories under share\mlt that belong to the plugins above, plus the
# shared profiles/presets.
$mltShareDirs = @(
    'presets', 'profiles',
    'avformat', 'core', 'frei0r', 'kdenlive', 'normalize', 'oldfilm',
    'plus', 'plusgpl', 'qt6', 'resample', 'sdl2', 'spatialaudio',
    'vid.stab', 'xml'
)

function Get-PeImports {
    param([Parameter(Mandatory = $true)][string]$Path)

    $names = New-Object 'System.Collections.Generic.List[string]'
    $stream = [IO.File]::Open($Path, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::ReadWrite)
    $reader = New-Object IO.BinaryReader($stream)
    try {
        if ($stream.Length -lt 0x40) { return @() }
        $stream.Position = 0x3c
        $peOffset = $reader.ReadInt32()
        if ($peOffset -le 0 -or $peOffset + 24 -gt $stream.Length) { return @() }
        $stream.Position = $peOffset
        if ($reader.ReadUInt32() -ne 0x4550) { return @() }

        $stream.Position = $peOffset + 4
        $null = $reader.ReadUInt16()              # machine
        $sectionCount = $reader.ReadUInt16()
        $null = $reader.ReadUInt32()              # timestamp
        $null = $reader.ReadUInt32()              # symbol table
        $null = $reader.ReadUInt32()              # symbol count
        $optionalSize = $reader.ReadUInt16()
        $null = $reader.ReadUInt16()              # characteristics

        $optionalOffset = $peOffset + 24
        $stream.Position = $optionalOffset
        $magic = $reader.ReadUInt16()
        if ($magic -eq 0x20b) {
            $dataDirOffset = $optionalOffset + 112  # PE32+
        } elseif ($magic -eq 0x10b) {
            $dataDirOffset = $optionalOffset + 96   # PE32
        } else {
            return @()
        }
        # Data directory entry 1 is the import table.
        $stream.Position = $dataDirOffset + 8
        $importRva = $reader.ReadUInt32()
        $importSize = $reader.ReadUInt32()
        if ($importRva -eq 0) { return @() }

        $sections = @()
        $sectionOffset = $optionalOffset + $optionalSize
        for ($i = 0; $i -lt $sectionCount; $i++) {
            $stream.Position = $sectionOffset + ($i * 40) + 8
            $virtualSize = $reader.ReadUInt32()
            $virtualAddress = $reader.ReadUInt32()
            $rawSize = $reader.ReadUInt32()
            $rawPointer = $reader.ReadUInt32()
            $sections += [pscustomobject]@{
                VirtualAddress = $virtualAddress
                VirtualSize    = $virtualSize
                RawSize        = $rawSize
                RawPointer     = $rawPointer
            }
        }

        $toOffset = {
            param([uint32]$rva)
            foreach ($section in $sections) {
                $span = [Math]::Max($section.VirtualSize, $section.RawSize)
                if ($rva -ge $section.VirtualAddress -and $rva -lt ($section.VirtualAddress + $span)) {
                    return [int64]($section.RawPointer + ($rva - $section.VirtualAddress))
                }
            }
            return [int64]$rva
        }

        $descriptor = & $toOffset $importRva
        while ($descriptor + 20 -le $stream.Length) {
            $stream.Position = $descriptor
            $origFirstThunk = $reader.ReadUInt32()
            $null = $reader.ReadUInt32()          # timestamp
            $null = $reader.ReadUInt32()          # forwarder chain
            $nameRva = $reader.ReadUInt32()
            $firstThunk = $reader.ReadUInt32()
            if ($origFirstThunk -eq 0 -and $nameRva -eq 0 -and $firstThunk -eq 0) { break }
            if ($nameRva -eq 0) { break }
            $nameOffset = & $toOffset $nameRva
            if ($nameOffset -lt 0 -or $nameOffset -ge $stream.Length) { break }
            $stream.Position = $nameOffset
            $builder = New-Object System.Text.StringBuilder
            while ($stream.Position -lt $stream.Length) {
                $byte = $reader.ReadByte()
                if ($byte -eq 0) { break }
                [void]$builder.Append([char]$byte)
            }
            if ($builder.Length -gt 0) { $names.Add($builder.ToString()) }
            $descriptor += 20
        }
    } finally {
        $reader.Dispose()
        $stream.Dispose()
    }
    return $names.ToArray()
}

$sourceRootFull = [IO.Path]::GetFullPath($SourceRoot)
$ffmpegRootFull = [IO.Path]::GetFullPath($FfmpegRoot)
$mltBin = Join-Path $sourceRootFull 'bin'
$mltLib = Join-Path $sourceRootFull 'lib\mlt'
$freiDir = Join-Path $sourceRootFull 'lib\frei0r-1'
$mltShare = Join-Path $sourceRootFull 'share\mlt'
$ffmpegBin = Join-Path $ffmpegRootFull 'bin'
if (-not (Test-Path -LiteralPath (Join-Path $ffmpegBin 'ffmpeg.exe'))) {
    # Allow passing the bin directory itself.
    if (Test-Path -LiteralPath (Join-Path $ffmpegRootFull 'ffmpeg.exe')) {
        $ffmpegBin = $ffmpegRootFull
    } else {
        throw "FFmpeg bin directory not found under $FfmpegRoot"
    }
}

$requiredSource = @(
    (Join-Path $mltBin 'melt.exe'),
    (Join-Path $mltBin 'libmlt-7.dll'),
    (Join-Path $mltBin 'libmlt++-7.dll'),
    (Join-Path $ffmpegBin 'ffmpeg.exe'),
    (Join-Path $ffmpegBin 'ffprobe.exe'),
    (Join-Path $ffmpegBin 'ffplay.exe'),
    $mltShare
)
foreach ($path in $requiredSource) {
    if (-not (Test-Path -LiteralPath $path)) { throw "media source is missing $path" }
}
foreach ($plugin in $mltPlugins) {
    if (-not (Test-Path -LiteralPath (Join-Path $mltLib $plugin))) {
        throw "MLT plugin not found: $plugin under $mltLib"
    }
}

# Which DLLs can satisfy imports, and where each one comes from.
$ffmpegDlls = @{}
Get-ChildItem -LiteralPath $ffmpegBin -Filter '*.dll' -File | ForEach-Object {
    $ffmpegDlls[$_.Name.ToLowerInvariant()] = $_.FullName
}
$mltDlls = @{}
Get-ChildItem -LiteralPath $mltBin -Filter '*.dll' -File | ForEach-Object {
    $mltDlls[$_.Name.ToLowerInvariant()] = $_.FullName
}

$seen = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::OrdinalIgnoreCase)
$queue = New-Object 'System.Collections.Generic.Queue[string]'

function Add-ClosureRoot {
    param([string]$Path)
    $full = [IO.Path]::GetFullPath($Path)
    if (-not (Test-Path -LiteralPath $full)) { throw "media dependency not found: $full" }
    if ($seen.Add($full)) { $queue.Enqueue($full) }
}

Add-ClosureRoot (Join-Path $mltBin 'melt.exe')
Add-ClosureRoot (Join-Path $mltBin 'libmlt-7.dll')
Add-ClosureRoot (Join-Path $mltBin 'libmlt++-7.dll')
foreach ($exe in @('ffmpeg.exe', 'ffprobe.exe', 'ffplay.exe')) {
    Add-ClosureRoot (Join-Path $ffmpegBin $exe)
}
foreach ($plugin in $mltPlugins) {
    Add-ClosureRoot (Join-Path $mltLib $plugin)
}
if (Test-Path -LiteralPath $freiDir) {
    Get-ChildItem -LiteralPath $freiDir -Filter '*.dll' -File | ForEach-Object { Add-ClosureRoot $_.FullName }
}

while ($queue.Count -gt 0) {
    $current = $queue.Dequeue()
    foreach ($dep in (Get-PeImports $current)) {
        $key = $dep.ToLowerInvariant()
        $resolved = $null
        if ($ffmpegDlls.ContainsKey($key)) {
            $resolved = $ffmpegDlls[$key]
        } elseif ($mltDlls.ContainsKey($key)) {
            $resolved = $mltDlls[$key]
        }
        if ($null -ne $resolved) {
            $full = [IO.Path]::GetFullPath($resolved)
            if ($seen.Add($full)) { $queue.Enqueue($full) }
        }
    }
}

if (Test-Path -LiteralPath $Destination) { Remove-Item -LiteralPath $Destination -Recurse -Force }
New-Item -ItemType Directory -Path (Join-Path $Destination 'bin') -Force | Out-Null

$binDirTarget = Join-Path $Destination 'bin'
$libDirTarget = Join-Path $Destination 'lib\mlt'
$freiDirTarget = Join-Path $Destination 'lib\frei0r-1'
$copied = 0
foreach ($file in $seen) {
    $item = Get-Item -LiteralPath $file
    $parent = $item.DirectoryName.TrimEnd('\')
    if ($parent -ieq $mltLib.TrimEnd('\')) {
        New-Item -ItemType Directory -Path $libDirTarget -Force | Out-Null
        Copy-Item -LiteralPath $item.FullName -Destination (Join-Path $libDirTarget $item.Name) -Force
    } elseif ($parent -ieq $freiDir.TrimEnd('\')) {
        New-Item -ItemType Directory -Path $freiDirTarget -Force | Out-Null
        Copy-Item -LiteralPath $item.FullName -Destination (Join-Path $freiDirTarget $item.Name) -Force
    } else {
        Copy-Item -LiteralPath $item.FullName -Destination (Join-Path $binDirTarget $item.Name) -Force
    }
    $copied++
}

# Qt platform/image plugins needed by MLT's Qt module (kdenlivetitle, qimage,
# qtblend). They must sit next to melt.exe's Qt DLLs, not at the package root,
# because melt runs with its own Qt 6 runtime in media/bin.
foreach ($qtPluginDir in @('platforms', 'imageformats')) {
    $from = Join-Path $mltBin $qtPluginDir
    if (-not (Test-Path -LiteralPath $from)) { continue }
    $to = Join-Path $binDirTarget $qtPluginDir
    New-Item -ItemType Directory -Path $to -Force | Out-Null
    Copy-Item -Path (Join-Path $from '*') -Destination $to -Recurse -Force
}

$shareTarget = Join-Path $Destination 'share\mlt'
foreach ($dir in $mltShareDirs) {
    $from = Join-Path $mltShare $dir
    if (-not (Test-Path -LiteralPath $from)) { continue }
    $to = Join-Path $shareTarget $dir
    New-Item -ItemType Directory -Path $to -Force | Out-Null
    Copy-Item -Path (Join-Path $from '*') -Destination $to -Recurse -Force
}
# FFmpeg preset files from the Kdenlive install, when present.
$ffmpegShare = Join-Path $sourceRootFull 'share\ffmpeg'
if (Test-Path -LiteralPath $ffmpegShare) {
    Copy-Item -LiteralPath $ffmpegShare -Destination (Join-Path $Destination 'share\ffmpeg') -Recurse -Force
}

if ($NoticePath -and (Test-Path -LiteralPath $NoticePath)) {
    Copy-Item -LiteralPath $NoticePath -Destination (Join-Path $Destination 'THIRD-PARTY-NOTICES.txt') -Force
}
# Copy license files shipped with the FFmpeg build and the standard license
# texts kept in tools\package\licenses.
$licenseDir = Join-Path $Destination 'licenses'
$bundledLicenseDir = Join-Path $PSScriptRoot 'licenses'
if (Test-Path -LiteralPath $bundledLicenseDir) {
    New-Item -ItemType Directory -Path $licenseDir -Force | Out-Null
    Get-ChildItem -LiteralPath $bundledLicenseDir -File | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $licenseDir $_.Name) -Force
    }
}
foreach ($name in @('LICENSE', 'LICENSE.txt', 'COPYING.GPLv3', 'COPYING.LGPLv2.1')) {
    $candidate = Join-Path $ffmpegRootFull $name
    if (Test-Path -LiteralPath $candidate) {
        New-Item -ItemType Directory -Path $licenseDir -Force | Out-Null
        Copy-Item -LiteralPath $candidate -Destination (Join-Path $licenseDir ("FFmpeg-" + $name)) -Force
    }
}

$files = Get-ChildItem -LiteralPath $Destination -Recurse -File
$bytes = ($files | Measure-Object -Property Length -Sum).Sum
Write-Output ("bundled media runtime: {0} files, {1:N1} MB in {2}" -f $files.Count, ($bytes / 1MB), $Destination)
