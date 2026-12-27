# Edit-then-render oracle check for M1 "The Cut", step-1 timeline semantics and
# slice-2 user effects.
#
# Performs split/trim/move, undo/redo, duplicate, ripple extract (+ undo/redo),
# a user timeline transition, a snap query and animated clip/track effects
# (brightness with keyframes, interpolation markers and an active range), then
# proves the project:
#   1. validates structurally,
#   2. re-imports into a fresh session and re-emits canonical-identical XML
#      (including the user transition and effect nodes),
#   3. renders through the installed Kdenlive melt, byte-identical to the
#      session working copy.
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File tools\oracle\run-edit-baseline.ps1

param(
    [string]$Widevideo = (Join-Path $PSScriptRoot '..\..\target\debug\widevideo.exe'),
    [string]$Fixture = (Join-Path $PSScriptRoot '..\..\tests\corpus\kdenlive-dataset\av.kdenlive'),
    [string]$OutDir = (Join-Path $PSScriptRoot '..\..\artifacts\oracle\edit-baseline')
)

$ErrorActionPreference = 'Stop'
$utf8 = New-Object System.Text.UTF8Encoding($false)

function Write-Utf8([string]$Path, [string]$Text) {
    $dir = Split-Path -Parent $Path
    if ($dir -and -not (Test-Path $dir)) { New-Item -ItemType Directory -Path $dir -Force | Out-Null }
    [IO.File]::WriteAllText($Path, $Text, $utf8)
}

function Invoke-Widevideo {
    param([string[]]$WidevideoArgs)
    $output = & $script:Widevideo @WidevideoArgs 2>&1
    $code = $LASTEXITCODE
    if ($code -ne 0) {
        throw "widevideo $($WidevideoArgs -join ' ') failed (exit $code): $($output -join [Environment]::NewLine)"
    }
    return ($output -join "`n")
}

function Invoke-WidevideoJson {
    param([string[]]$WidevideoArgs)
    $text = Invoke-Widevideo ($WidevideoArgs + @('--json'))
    return ($text | ConvertFrom-Json)
}

$Widevideo = [IO.Path]::GetFullPath($Widevideo)
$Fixture = [IO.Path]::GetFullPath($Fixture)
$OutDir = [IO.Path]::GetFullPath($OutDir)
$script:Widevideo = $Widevideo

if (-not (Test-Path $Widevideo)) { throw "widevideo binary not found: $Widevideo (run cargo build first)" }
if (-not (Test-Path $Fixture)) { throw "fixture not found: $Fixture" }
if (Test-Path $OutDir) { Remove-Item -Recurse -Force $OutDir }
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null

$session = Join-Path $OutDir 'session'
$reimport = Join-Path $OutDir 'reimport-session'
$cut = Join-Path $OutDir 'cut.kdenlive'
$reencoded = Join-Path $OutDir 'reencoded.kdenlive'
$renderCut = Join-Path $OutDir 'cut.mp4'
$renderWorking = Join-Path $OutDir 'working.mp4'
$summaryPath = Join-Path $OutDir 'summary.json'

# 1. Create a session and perform a multi-step edit: split, trim, move.
Invoke-WidevideoJson @('session', 'init', $Fixture, $session) | Out-Null
Invoke-WidevideoJson @('edit', $session, 'split', '--track', 'v1', '--clip', 'c2-2', '--at', '100', '--new-id', 'right', '--actor', 'oracle') | Out-Null
Invoke-WidevideoJson @('edit', $session, 'trim', '--track', 'a2', '--clip', 'c2', '--start', '5', '--duration', '20', '--source-in', '10', '--actor', 'oracle') | Out-Null
Invoke-WidevideoJson @('edit', $session, 'move', '--clip', 'right', '--track', 'v1', '--to-track', 'v2', '--start', '0', '--actor', 'oracle') | Out-Null

$status = Invoke-WidevideoJson @('session', 'status', $session)
if ($status.revision -ne 3) { throw "expected revision 3, got $($status.revision)" }
if ($status.duration_frames -ne 400) { throw "expected duration 400, got $($status.duration_frames)" }
$v1 = $status.tracks | Where-Object { $_.id -eq 'v1' }
$v2 = $status.tracks | Where-Object { $_.id -eq 'v2' }
$a2 = $status.tracks | Where-Object { $_.id -eq 'a2' }
if ($v1.clips.Count -ne 1 -or $v1.clips[0].id -ne 'c2-2' -or $v1.clips[0].duration -ne 100) { throw 'v1 should hold the 100-frame left half c2-2' }
if ($v2.clips.Count -ne 1 -or $v2.clips[0].id -ne 'right' -or $v2.clips[0].start -ne 0 -or $v2.clips[0].duration -ne 400) { throw 'v2 should hold the 400-frame right half at 0' }
if ($a2.clips.Count -ne 1 -or $a2.clips[0].start -ne 5 -or $a2.clips[0].duration -ne 20 -or $a2.clips[0].source_in -ne 10) { throw 'a2 trim did not land' }

# History is append-only: undo and redo also append entries, and the timeline returns to the edited state.
Invoke-WidevideoJson @('edit', $session, 'undo', '--actor', 'oracle') | Out-Null
Invoke-WidevideoJson @('edit', $session, 'redo', '--actor', 'oracle') | Out-Null
$status = Invoke-WidevideoJson @('session', 'status', $session)
if ($status.revision -ne 5 -or $status.journal_entries -ne 5) { throw "expected revision 5 with 5 journal entries, got $($status.revision)/$($status.journal_entries)" }
$v2 = $status.tracks | Where-Object { $_.id -eq 'v2' }
if ($v2.clips.Count -ne 1 -or $v2.clips[0].id -ne 'right') { throw 'redo did not restore the moved clip' }

# Timeline editing semantics: duplicate a clip onto another track, ripple-extract
# the leading clip (with undo/redo around it), and add a user timeline transition.
# v1 ends up with just the 400-frame copy shifted left from 120 to 20.
Invoke-WidevideoJson @('edit', $session, 'duplicate', '--track', 'v2', '--clip', 'right', '--new-id', 'right-copy', '--to-track', 'v1', '--start', '120', '--actor', 'oracle') | Out-Null
Invoke-WidevideoJson @('edit', $session, 'extract', '--track', 'v1', '--clip', 'c2-2', '--actor', 'oracle') | Out-Null
Invoke-WidevideoJson @('edit', $session, 'undo', '--actor', 'oracle') | Out-Null
Invoke-WidevideoJson @('edit', $session, 'redo', '--actor', 'oracle') | Out-Null
Invoke-WidevideoJson @('edit', $session, 'add-transition', '--id', 'dissolve', '--service', 'luma', '--from-track', 'v1', '--to-track', 'v2', '--param', 'kdenlive_id=luma', '--param', 'alpha_over=1', '--param', 'alpha=0.5', '--actor', 'oracle') | Out-Null
$status = Invoke-WidevideoJson @('session', 'status', $session)
if ($status.revision -ne 10 -or $status.journal_entries -ne 10) { throw "expected revision 10 with 10 journal entries, got $($status.revision)/$($status.journal_entries)" }
if ($status.duration_frames -ne 420) { throw "expected duration 420 after ripple extract, got $($status.duration_frames)" }
$v1 = $status.tracks | Where-Object { $_.id -eq 'v1' }
$v2 = $status.tracks | Where-Object { $_.id -eq 'v2' }
if ($v1.clips.Count -ne 1 -or $v1.clips[0].id -ne 'right-copy' -or $v1.clips[0].start -ne 20 -or $v1.clips[0].duration -ne 400) { throw 'ripple extract should leave right-copy on v1 at 20 with 400 frames' }
if ($v2.clips.Count -ne 1 -or $v2.clips[0].id -ne 'right') { throw 'v2 should still hold right' }

# Core-owned snap points are exposed through the edit command too.
$snap = Invoke-WidevideoJson @('edit', $session, 'snap', '--track', 'v1', '--near', '22', '--tolerance', '3')
if ($snap.nearest.kind -ne 'clip_start' -or $snap.nearest.frame -ne 20 -or $snap.nearest.clip_id -ne 'right-copy') { throw "snap query did not land on right-copy at 20: $($snap.nearest | ConvertTo-Json -Compress)" }

# Slice 2: user effects with keyframes. Add an animated brightness clip effect
# with an active range, update its shape, and add an animated track effect.
Invoke-WidevideoJson @('edit', $session, 'add-effect', '--track', 'v1', '--clip', 'right-copy', '--id', 'bright', '--service', 'brightness', '--param', 'start=1', '--keyframe-param', 'level', '--keyframes', '0=1;12=1.5;24=1~', '--range', '0:25', '--actor', 'oracle') | Out-Null
Invoke-WidevideoJson @('edit', $session, 'update-effect', '--track', 'v1', '--clip', 'right-copy', '--id', 'bright', '--keyframes', '0=1;10=0.5|;20=1', '--range', '5:30', '--actor', 'oracle') | Out-Null
Invoke-WidevideoJson @('edit', $session, 'add-effect', '--track', 'v1', '--id', 'track-bright', '--service', 'brightness', '--param', 'start=1', '--keyframe-param', 'level', '--keyframes', '0=1;50=1.2~', '--actor', 'oracle') | Out-Null
$status = Invoke-WidevideoJson @('session', 'status', $session)
if ($status.revision -ne 13 -or $status.journal_entries -ne 13) { throw "expected revision 13 with 13 journal entries, got $($status.revision)/$($status.journal_entries)" }
$v1 = $status.tracks | Where-Object { $_.id -eq 'v1' }
if ($v1.effects.Count -ne 1 -or $v1.effects[0].id -ne 'track-bright') { throw 'v1 should carry the track-bright effect' }
$rightCopy = $v1.clips | Where-Object { $_.id -eq 'right-copy' }
if ($rightCopy.effects.Count -ne 1 -or $rightCopy.effects[0].id -ne 'bright') { throw 'right-copy should carry the bright clip effect' }
if ($rightCopy.effects[0].keyframes.Count -ne 3) { throw 'bright should have three keyframes' }

# 2. Save and validate.
$saved = Invoke-WidevideoJson @('session', 'save', $session, '--out', $cut)
$validation = Invoke-WidevideoJson @('validate', $cut)
if (-not $validation.valid) { throw "saved project did not validate: $($validation.warnings -join '; ')" }

# 3. Re-import the saved project and re-emit canonical XML.
$reimportStatus = Invoke-WidevideoJson @('session', 'init', $cut, $reimport)
if ($reimportStatus.revision -ne 13 -or $reimportStatus.duration_frames -ne 420) { throw "re-imported session has unexpected status (rev $($reimportStatus.revision), $($reimportStatus.duration_frames) frames)" }
$cutXml = [IO.File]::ReadAllText($cut)
if ($cutXml -notmatch 'widevideo:id">dissolve<') { throw 'saved project is missing the user transition node' }
if ($cutXml -notmatch '<property name="alpha">0\.5</property>') { throw 'saved project lost the transition parameter' }
if ($cutXml -notmatch 'widevideo:id">bright<') { throw 'saved project is missing the clip effect node' }
if ($cutXml -notmatch 'widevideo:id">track-bright<') { throw 'saved project is missing the track effect node' }
if ($cutXml -notmatch '<property name="level">00:00:04\.000=1;00:00:04\.400!=0\.5;00:00:04\.800=1</property>') { throw 'saved project lost the clip effect keyframes or discrete marker' }
if ($cutXml -notmatch '<property name="level">00:00:00\.000=1;00:00:02\.000~=1\.2</property>') { throw 'saved project lost the track effect keyframes or smooth marker' }
$reimportedV1 = (Invoke-WidevideoJson @('session', 'status', $reimport)).tracks | Where-Object { $_.id -eq 'v1' }
$reimportedCopy = $reimportedV1.clips | Where-Object { $_.id -eq 'right-copy' }
if ($reimportedCopy.effects[0].in_range.start -ne 5 -or $reimportedCopy.effects[0].in_range.duration -ne 25) { throw 're-imported clip effect range did not round-trip' }
if ($reimportedCopy.effects[0].keyframes[1].interpolation -ne 'discrete' -or $reimportedCopy.effects[0].keyframes[2].interpolation -ne 'linear') { throw 're-imported clip effect interpolation did not round-trip' }
if ($reimportedV1.effects[0].keyframes[1].interpolation -ne 'smooth') { throw 're-imported track effect smooth interpolation did not round-trip' }
Invoke-WidevideoJson @('session', 'save', $reimport, '--out', $reencoded) | Out-Null
Invoke-Widevideo @('xml-diff', $cut, $reencoded) | Out-Null

# 4. Render the saved project and the session working copy through Kdenlive's melt.
$renderA = Invoke-WidevideoJson @('render', $cut, '--out', $renderCut, '--start', '0', '--frames', '25', '--preset', 'ultrafast', '--crf', '28')
$renderB = Invoke-WidevideoJson @('render', (Join-Path $session 'working.kdenlive'), '--out', $renderWorking, '--start', '0', '--frames', '25', '--preset', 'ultrafast', '--crf', '28')
if ($renderA.profile_summary.video.nb_frames -ne 25) { throw "expected 25 rendered frames, got $($renderA.profile_summary.video.nb_frames)" }
$compare = Invoke-WidevideoJson @('compare', $renderCut, $renderWorking)
if (-not $compare.identical_file_bytes -or -not $compare.video_psnr_infinite) { throw 'saved and working renders are not identical' }

$summary = [ordered]@{
    checked_at = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    fixture = $Fixture
    widevideo = $Widevideo
    melt = $renderA.melt
    session_revision = $status.revision
    journal_entries = $status.journal_entries
    duration_frames = $status.duration_frames
    saved_bytes = $saved.bytes
    validation_tracks = $validation.counts.timeline_tracks
    validation_clips = $validation.counts.timeline_clips
    reimport_canonical_identical = $true
    timeline_transition = 'dissolve (luma v1 -> v2)'
    effects = 'bright (clip, 3 keyframes, range 5..30) + track-bright (track, 2 keyframes)'
    snap_nearest_frame = $snap.nearest.frame
    render_frames = $renderA.profile_summary.video.nb_frames
    render_codec = $renderA.profile_summary.video.codec
    render_resolution = "$($renderA.profile_summary.video.width)x$($renderA.profile_summary.video.height)"
    render_duration_s = $renderA.profile_summary.duration
    render_bytes = $renderA.output_bytes
    saved_vs_working_identical = $compare.identical_file_bytes
    video_psnr_infinite = $compare.video_psnr_infinite
    ok = $true
}
Write-Utf8 $summaryPath (($summary | ConvertTo-Json -Depth 6) + "`n")
Write-Output "edit-baseline OK: rev $($status.revision), $($status.journal_entries) journal entries, $($renderA.profile_summary.video.nb_frames) frames rendered, re-import canonical identical"
Write-Output "summary: $summaryPath"
