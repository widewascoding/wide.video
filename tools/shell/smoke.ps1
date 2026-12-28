# Headless smoke check for the Qt 6 shell.
#
# Creates a fresh session from av.kdenlive and seeds one pending AI approval (an
# agent split queued in suggest_only mode), then runs `widevideo-shell --smoke`
# with the offscreen platform. The scripted window approves that queued edit
# and unwinds it, exercises the AI-mode selector, selects a video clip at frame
# 100, splits it via the Rust host, undoes, drags the clip from V1 to V2 with
# real mouse events, trims its right edge from 500 to 400 frames, undoes both
# drags, checks zoom, drag snapping and a track header chip, sets and clears a
# zone (also checked through the render dialog), inserts/overwrites from the
# bin and undoes, adds and edits an effect, adds and edits a marker, imports a
# generated 1 s sine WAV into the bin, places it on A1 to check the waveform and
# undoes, drags the marker flag along the ruler and undoes, saves a window
# screenshot, then removes the marker and effect again, and checks that autosave
# writes once and is a no-op when nothing changed.
# Slice 9 title checks: adds a native title on V2 at the playhead through the
# title dialog's values (Unicode text, font size, colour), edits it, undoes
# and redoes, verifies a locked track refuses add/edit, and checks the title
# survives save/reopen in the restored snapshot copy.
# Shell 2.0 checks: an autosave is seeded and a torn journal tail is appended
# before launch so the open-time recovery prompt path runs headlessly
# (Recover) and archives the autosave under backups/; the smoke then checks the
# recovery summary and dialog, that the archived copy is listed and selected
# with a notice, theme toggle, timecode entry, command palette, shortcut
# rebinding (restored afterwards), project settings with undo, marker
# drag-to-move, and snapshot create / list / restore-as-copy. At the end it
# reopens the archived autosave as a new session copy (Main M6), then exports
# the session and its media to a portable .widearchive and restores it as a new
# self-contained, editable session copy (Main M7).
# Prints the SMOKE_OK line and writes artifacts\shell\smoke.png.

param(
    [string]$Widevideo = (Join-Path $PSScriptRoot '..\..\target\debug\widevideo.exe'),
    [string]$Shell = (Join-Path $PSScriptRoot '..\..\build\shell\widevideo-shell.exe'),
    [string]$Fixture = (Join-Path $PSScriptRoot '..\..\tests\corpus\kdenlive-dataset\av.kdenlive'),
    [string]$OutDir = (Join-Path $PSScriptRoot '..\..\artifacts\shell')
)

$ErrorActionPreference = 'Stop'
$Widevideo = [IO.Path]::GetFullPath($Widevideo)
$Shell = [IO.Path]::GetFullPath($Shell)
$Fixture = [IO.Path]::GetFullPath($Fixture)
$OutDir = [IO.Path]::GetFullPath($OutDir)
if (-not (Test-Path $Widevideo)) { throw "widevideo binary not found: $Widevideo (run cargo build first)" }
if (-not (Test-Path $Shell)) { throw "shell binary not found: $Shell (run tools\shell\build.ps1 first)" }
New-Item -ItemType Directory -Path $OutDir -Force | Out-Null

# The shell is a GUI-subsystem executable on Windows, so `& $Shell` returns
# immediately without capturing its output. Start-Process with redirected temp
# files waits for exit and collects stdout/stderr reliably.
function Invoke-ShellCapture {
    param([string[]]$ShellArgs)
    $tmpOut = [IO.Path]::GetTempFileName()
    $tmpErr = [IO.Path]::GetTempFileName()
    try {
        $quoted = $ShellArgs | ForEach-Object { '"' + ($_ -replace '"', '\"') + '"' }
        $proc = Start-Process -FilePath $Shell -ArgumentList $quoted -PassThru -Wait -NoNewWindow `
            -RedirectStandardOutput $tmpOut -RedirectStandardError $tmpErr
        $lines = @()
        if ((Get-Item $tmpOut).Length -gt 0) { $lines += @(Get-Content -Path $tmpOut -Encoding UTF8) }
        if ((Get-Item $tmpErr).Length -gt 0) { $lines += @(Get-Content -Path $tmpErr -Encoding UTF8) }
        return [pscustomobject]@{ Lines = $lines; Code = $proc.ExitCode }
    } finally {
        Remove-Item -Force -ErrorAction SilentlyContinue $tmpOut, $tmpErr
    }
}

$session = Join-Path $OutDir 'smoke-session'
if (Test-Path $session) { Remove-Item -Recurse -Force $session }
& $Widevideo session init $Fixture $session | Out-Null
if ($LASTEXITCODE -ne 0) { throw "session init failed ($LASTEXITCODE)" }
# Add a real, file-backed 5-frame clip to the bin so the shell can build an
# editing proxy for it (the fixture's own source s2 is a generator). The clip
# is copied into the session because the shell smoke later touches its mtime
# to exercise proxy staleness. This happens before the approval is seeded so
# the queued split's base revision stays current.
$blueSource = Join-Path (Split-Path $Fixture -Parent) 'blue.mp4'
if (-not (Test-Path $blueSource)) { throw "corpus clip missing: $blueSource" }
# Keep the file name (blue.mp4): the EDL/FCPXML import smoke checks match a
# reel/asset named BLUE/blue.mp4 against this source.
$blue = Join-Path $session 'blue.mp4'
Copy-Item -Path $blueSource -Destination $blue -Force
& $Widevideo edit $session add-source --id s-blue --resource $blue --length 5 | Out-Null
if ($LASTEXITCODE -ne 0) { throw "add-source failed ($LASTEXITCODE)" }
# Seed one pending approval: in suggest_only mode an AI actor's split is queued
# instead of committed, so the shell's Approvals dock has something to approve.
& $Widevideo session mode $session --set suggest_only | Out-Null
if ($LASTEXITCODE -ne 0) { throw "session mode failed ($LASTEXITCODE)" }
& $Widevideo edit $session --actor agent:demo split --track v1 --clip c2-2 --at 250 --new-id ai-right | Out-Null
if ($LASTEXITCODE -ne 0) { throw "seed AI edit failed ($LASTEXITCODE)" }

# Write a 1 s 440 Hz mono 16-bit WAV into the session for the shell's media
# import + waveform smoke step (8 kHz keeps the file small and decodes fast).
$wav = Join-Path $session 'import.wav'
$rate = 8000
$dataLen = $rate * 2
$stream = [IO.File]::Create($wav)
$writer = New-Object IO.BinaryWriter($stream)
try {
    $writer.Write([Text.Encoding]::ASCII.GetBytes('RIFF'))
    $writer.Write([int](36 + $dataLen))
    $writer.Write([Text.Encoding]::ASCII.GetBytes('WAVEfmt '))
    $writer.Write([int]16)
    $writer.Write([int16]1)
    $writer.Write([int16]1)
    $writer.Write([int]$rate)
    $writer.Write([int]($rate * 2))
    $writer.Write([int16]2)
    $writer.Write([int16]16)
    $writer.Write([Text.Encoding]::ASCII.GetBytes('data'))
    $writer.Write([int]$dataLen)
    for ($i = 0; $i -lt $rate; $i++) {
        $sample = [int16]([Math]::Sin(2 * [Math]::PI * 440 * $i / $rate) * 12000)
        $writer.Write($sample)
    }
} finally {
    $writer.Dispose()
    $stream.Dispose()
}

# Write an autosave before the simulated crash so recovery archives it under
# backups/ and the shell can list and reopen that archived copy (Main M6).
& $Widevideo session autosave $session | Out-Null
if ($LASTEXITCODE -ne 0) { throw "autosave seed failed ($LASTEXITCODE)" }

# Simulate an interrupted write: append a torn JSON fragment to the journal.
# Opening the session must detect it (session.recovery pending) and take the
# Recover path (headless --smoke never blocks on the prompt).
$journal = Join-Path $session 'journal.jsonl'
[IO.File]::AppendAllText($journal, '{"torn":')

$png = Join-Path $OutDir 'smoke.png'
$env:QT_QPA_PLATFORM = 'offscreen'
$env:QT_QPA_FONTDIR = Join-Path $env:WINDIR 'Fonts'
$result = Invoke-ShellCapture @('--session-dir', $session, '--widevideo', $Widevideo, '--smoke', $png)
$output = $result.Lines
$code = $result.Code
$output | ForEach-Object { Write-Output $_ }
if ($code -ne 0) { throw "shell smoke failed (exit $code)" }
$line = ($output | Where-Object { "$_".StartsWith('SMOKE_OK') } | Select-Object -First 1)
if (-not $line) { throw 'shell smoke did not print SMOKE_OK' }
if ("$line" -notmatch 'markers_after_add=1') { throw "marker was not added: $line" }
if ("$line" -notmatch 'marker_frame=100') { throw "marker not at the playhead: $line" }
if ("$line" -notmatch 'marker_category=Category 1') { throw "marker category not resolved: $line" }
if ("$line" -notmatch 'markers_after_remove=0') { throw "marker was not removed: $line" }
$required = @(
    'pending_before_approve=1',
    'approval_id=apr-',
    'pending_after_approve=0',
    'approved_v1_clips=2',
    'ai_clip_present=1',
    'v1_clips_after_approve_undo=1',
    'mode_initial=suggest_only',
    'mode_co_edit=co_edit',
    'mode_suggest=suggest_only',
    'box_split_ok=1',
    'single_click_ok=1',
    'ctrl_add_ok=1',
    'ctrl_remove_ok=1',
    'shift_range_ok=1',
    'empty_click_ok=1',
    'box_select_ok=1',
    'box_left_only_ok=1',
    'box_add_ok=1',
    'group_move_ok=1',
    'group_move_undo_ok=1',
    'reselect_ok=1',
    'batch_lift_ok=1',
    'batch_lift_undo_ok=1',
    'batch_extract_ok=1',
    'batch_extract_undo_ok=1',
    'batch_dup_ok=1',
    'batch_dup_undo_ok=1',
    'box_cleanup_ok=1',
    'drag_slop_ok=1',
    'ruler_scrub_ok=1',
    'track_click_ok=1',
    'track_reorder_ok=1',
    'track_reorder_undo_ok=1',
    'track_audio_reorder_ok=1',
    'track_audio_reorder_undo_ok=1',
    'track_clamp_ok=1',
    'track_reorder_cleanup_ok=1',
    'zoom_ok=1',
    'snap_start=76',
    'snap_after_undo=0',
    'a1_muted=1',
    'a1_muted_after_undo=0',
    'zone_start=100',
    'zone_frames=25',
    'zone_range_start=100',
    'zone_range_frames=25',
    'zone_cleared=1',
    'bin_source=s2',
    'overwrite_clips=1',
    'overwrite_duration=150',
    'insert_clips=2',
    'insert_shift=150',
    'ripple_duration=100',
    'ripple_shift=100',
    'v2_clips_after_undo=0',
    'dialog_ok=1',
    'effect_count=1',
    'effect_service=brightness',
    'effect_level=1.5',
    'effect_disabled=1',
    'effect_level_edit=2',
    'kf_dialog=1',
    'kf_effect_param=level',
    'kf_effect_count=2',
    'kf_effect_interp=smooth',
    'tr_dialog=1',
    'tr_added=1',
    'tr_add_service=luma',
    'tr_add_from=v1',
    'tr_add_to=v2',
    'tr_updated=1',
    'tr_update_service=mix',
    'tr_update_from=background',
    'tr_update_disabled=1',
    'tr_removed=1',
    'tr_undo_update=1',
    'tr_undo_add=1',
    'tr_undo_remove=1',
    'tr_all_ok=1',
    'mix_set=1',
    'mix_gain=-6',
    'mix_pan=0.5',
    'mix_widgets=1',
    'mix_reject=1',
    'mix_muted=1',
    'mix_undo_mute=1',
    'mix_undo_set=1',
    'mix_all_ok=1',
    'speed_set=1',
    'speed_duration=',
    'speed_widget=1',
    'speed_reject=1',
    'speed_undo=1',
    'speed_redo=1',
    'speed_all_ok=1',
    'ramp_all_ok=1',
    'jl_dialog=1',
    'jl_jcut=1',
    'jl_reject=1',
    'jl_undo=1',
    'jl_redo=1',
    'jl_lcut=1',
    'jl_restore=1',
    'jl_all_ok=1',
    'scopes_luma_bins=64',
    'scopes_ok=1',
    'grade_effects=1',
    'grade_gain_r=1.08',
    'grade_ok=1',
    'lut_effects=1',
    'lut_ok=1',
    'motion_effects=1',
    'motion_ok=1',
    'style_grades=1',
    'style_motions=1',
    'style_ok=1',
    'recut_shots=1',
    'recut_grades=1',
    'recut_motions=1',
    'recut_ok=1',
    'kf_graph_points=3',
    'kf_graph_ok=1',
    'edl_events=2',
    'edl_ok=1',
    'fcpxml_clips=0',
    'fcpxml_assets=0',
    'fcpxml_ok=1',
    'edl_import_events=1',
    'edl_import_skipped=1',
    'edl_import_ok=1', 'fcpxml_import_clips=1', 'fcpxml_import_skipped=1', 'fcpxml_import_ok=1',
    'markers_after_edit=1',
    'edited_text=Intro',
    'edited_category=Category 2',
    'edited_duration=25',
    'edited_color=#',
    'import_id=s-import',
    'import_length=25',
    'waveform_clips=1',
    'waveform_clips_after_undo=0',
    'effects_after_remove=0',
    'history_synced=1',
    'autosave_written=1',
    'autosave_rewritten=0',
    'autosave_file=1',
    'autosave_meta=1',
    'recovered_on_open=1',
    'recovery_clean=1',
    'recovery_text_ok=1',
    'recovery_dialog_text=1',
    'recovery_dialog_readonly=1',
    'recovery_archive_listed=1',
    'recovery_archive_reopened=1',
    'archive_created=1',
    'archive_restored=1',
    'archive_portable_media=1',
    'archive_editable=1',
    'redesign_ok=1',
    'theme_light=1',
    'theme_back=1',
    'tc_valid=1',
    'tc_frame=100',
    'tc_bare=1',
    'tc_bare_frame=150',
    'tc_invalid_rejected=1',
    'palette_render=1',
    'palette_theme=1',
    'palette_empty=0',
    'shortcut_rebind=1',
    'shortcut_applied=1',
    'shortcut_restored=1',
    'profile_applied=1',
    'profile_w=1280',
    'profile_h=720',
    'profile_fps=30/1',
    'profile_aspect=16:9',
    'profile_undone=1',
    'settings_categories=1',
    'modal_scrim=1',
    'dialog_chrome=1',
    'a11y_ok=1',
    'editor_focus_ok=1',
    'mnemonics_ok=1',
    'zone_shortcut_ok=1',
    'contrast_light_ok=1',
    'contrast_dark_ok=1',
    'file_submenus_ok=1',
    'dirty_state_ok=1',
    'single_viewer_ok=1',
    'ui_font_ok=1',
    'window_fit=1',
    'marker_drag_frame=150',
    'marker_drag_undone_frame=100',
    'snapshot_created=1',
    'snapshot_listed=1',
    'snapshot_restored=1',
    'title_dialog_ok=1',
    'title_dialog_rejects=1',
    'title_added=1',
    'title_text_add=H%C3%A9llo%20%CE%A9%20%E4%B8%96%E7%95%8C',
    'title_edit=1',
    'title_text_edit=Nuevo%20t%C3%ADtulo%20%CE%A9',
    'title_size_edit=96',
    'title_color_edit=#00ff88',
    'title_undo=1',
    'title_redo=1',
    'title_locked_track=1',
    'title_locked_edit_refused=1',
    'title_locked_add_refused=1',
    'title_locked_intact=1',
    'title_reopened=1',
    'proxy_candidate=1',
    'proxy_generator_excluded=1',
    'proxy_missing_before=1',
    'proxies_built=1',
    'proxy_ready_after=1',
    'proxy_missing_after=0',
    'proxies_built_again=0',
    'proxy_blue_state=proxied',
    'proxy_blue_file=1',
    'proxy_stale_detected=1',
    'proxy_stale_chip=1',
    'proxy_stale_rebuilt=1',
    'proxy_delete_ok=1',
    'proxy_delete_file_gone=1',
    'proxy_rebuilt_after_delete=1',
    'proxies_toggled_off=1',
    'proxies_toggled_on=1',
    'presets_count=5',
    'preset_draft=1',
    'preset_png=1',
    'dialog_sequence=1',
    'dialog_sequence_rejects_plain=1',
    'dialog_preset=1',
    'enqueue_status=1',
    'queued_before_run=1',
    'queue_list_before_run=1',
    'queue_worker_ok=1',
    'queue_completed=1',
    'queue_failed=0',
    'queue_job_outputs=2',
    'queue_revision_ok=1',
    'queue_snapshot_ok=1',
    'queue_list_revision=1',
    'sequence_files=2',
    'sequence_starts_at_one=1',
    'cancel_selected=1',
    'queue_cancelled=1',
    'queue_status_ok=1',
    'async_still_ok=1',
    'async_source_ok=1',
    'playback_running=1',
    'playback_command=1',
    'playback_clip=1',
    'playback_stopped=1',
    'viewer_zoom_ok=1',
    'viewer_overlay_ok=1',
    'preview_audio_ok=1',
    'buffering_surface_ok=1',
    'playback_error_ok=1',
    'loop_zone_ok=1',
    'source_playback_ok=1',
    'peek_ok=1',
    'meter_signal=1',
    'meter_reset=1',
    'source_in=2',
    'source_out=4',
    'source_preview_frame=4',
    'source_marks_ok=1',
    'source_insert_ok=1',
    'source_insert_undone=1',
    'library_dialog_ok=1',
    'library_dialog_rejects=1',
    'library_favorite_ok=1',
    'library_keywords_ok=1',
    'library_undo_ok=1',
    'library_redo_ok=1',
    'library_search_ok=1',
    'library_filter_ok=1',
    'library_reopened=1',
    'library_sort_ok=1',
    'library_date_sort_ok=1',
    'library_unused_filter_ok=1',
    'library_usage_ok=1',
    'library_details_ok=1',
    'library_multi_favorite_ok=1',
    'library_multi_keywords_ok=1',
    'library_remove_used_ok=1',
    'library_reveal_ok=1',
    'library_timeline_drop_ok=1',
    'library_viewport_drop_ok=1',
    'layout_roundtrip_ok=1',
    'panel_focus_ok=1',
    'timecode_focus_ok=1',
    'relative_timecode_ok=1',
    'undo_label_ok=1',
    'shortcut_overlay_ok=1',
    'palette_recent_ok=1',
    'import_dir_ok=1',
    'save_state_ok=1',
    'recent_menu_ok=1',
    'dirty_prompt_ok=1',
    'quick_snapshot_ok=1',
    'editor_drop_ok=1',
    'paste_attributes_ok=1',
    'reset_param_ok=1',
    'preset_hover_ok=1',
    'keyframe_nav_ok=1',
    'slider_modifiers_ok=1',
    'live_drag_debounce_ok=1',
    'clip_section_collapse_ok=1',
    'inspector_reopen_ok=1',
    'save_tooltip_ok=1',
    'approval_highlight_ok=1',
    'approval_jump_ok=1',
    'approval_jump_once_ok=1',
    'queue_toast_ok=1',
    'title_render_ok=1',
    'queue_dup_ok=1',
    'queue_reorder_ok=1',
    'queue_edit_dialog_ok=1',
    'queue_update_ok=1',
    'queue_button_state_ok=1',
    'queue_open_reveal_ok=1',
    'queue_copy_path_ok=1',
    'render_estimate_ok=1',
    'render_setting_ok=1',
    'settings_search_ok=1',
    'settings_reset_ok=1',
    'system_theme_ok=1',
    'compact_density_ok=1',
    'empty_actions_ok=1',
    'timeline_empty_action_ok=1',
    'viewer_empty_action_ok=1',
    'announce_ok=1'
)
foreach ($needle in $required) {
    if ("$line".IndexOf($needle) -lt 0) { throw "smoke assertion failed ($needle): $line" }
}
if ("$line" -notmatch 'snap_points=[1-9]') { throw "snap points missing: $line" }
if ("$line" -notmatch 'waveform_peaks=[1-9]') { throw "waveform peaks missing: $line" }
if ("$line" -notmatch 'autosave_revision=[1-9]') { throw "autosave revision missing: $line" }
if ("$line" -notmatch 'palette_all=[1-9]') { throw "command palette is empty: $line" }
if ("$line" -notmatch 'profile_rev=[1-9]') { throw "profile edit revision missing: $line" }
if ("$line" -notmatch 'marker_drag_rev=[1-9]') { throw "marker drag revision missing: $line" }
if ("$line" -notmatch 'snapshot_id=\S+') { throw "snapshot id missing: $line" }
if ("$line" -notmatch 'meter_buckets=[1-9]') { throw "audio meter buckets missing: $line" }
if ("$line" -notmatch 'queue_job_revision=[1-9]') { throw "queue revision missing: $line" }
$journalText = [IO.File]::ReadAllText($journal)
if ($journalText.Contains('{"torn":')) { throw "torn journal tail was not repaired: $journal" }
$autosave = Join-Path $session 'autosave.kdenlive'
if (-not (Test-Path $autosave)) { throw "autosave snapshot missing: $autosave" }
if ((Get-Item $autosave).Length -le 0) { throw "autosave snapshot is empty: $autosave" }
if (-not (Test-Path $png)) { throw "screenshot missing: $png" }

# Launcher + icon system smoke (Shell experience roadmap): runs headless on
# the start window, checks launcher widgets, dialogs, recents round-trip /
# missing / recovery / cap behaviour, icon registry rendering and saves
# artifacts\shell\launcher-smoke.png. It never opens the editor or a session.
$launcherPng = Join-Path $OutDir 'launcher-smoke.png'
if (Test-Path $launcherPng) { Remove-Item -Force $launcherPng }
$result = Invoke-ShellCapture @('--launcher-smoke', $launcherPng, '--widevideo', $Widevideo)
$launcherOutput = $result.Lines
$launcherCode = $result.Code
$launcherOutput | ForEach-Object { Write-Output $_ }
if ($launcherCode -ne 0) { throw "launcher smoke failed (exit $launcherCode)" }
$launcherLine = ($launcherOutput | Where-Object { "$_".StartsWith('LAUNCHER_OK') } | Select-Object -First 1)
if (-not $launcherLine) { throw 'launcher smoke did not print LAUNCHER_OK' }
$launcherRequired = @(
    'actions=1',
    'recents_ui=1',
    'recent_rows=2',
    'recent_roundtrip=1',
    'recent_missing=1',
    'recent_recovery=1',
    'recents_cap=1',
    'templates=6',
    'new_dialog=1',
    'new_dialog_rejects=1',
    'new_dialog_custom=1',
    'launcher_copy=1',
    'settings_copy=1',
    'settings_dialog=1',
    'settings_categories=1',
    'launcher_reopen_menu=1',
    'open_last_toggle=1',
    'launcher_drop=1',
    'settings_screenshot=1',
    'dialog_chrome=1',
    'sanitize=1',
    'unique_dir=1',
    'prepare_new=1',
    'prepare_project=1',
    'prepare_session=1',
    'prepare_archive=1',
    'prepare_errors=1',
    'prepare_custom=1',
    'prepare_ntsc=1'
)
foreach ($needle in $launcherRequired) {
    if ("$launcherLine".IndexOf($needle) -lt 0) { throw "launcher smoke assertion failed ($needle): $launcherLine" }
}
if ("$launcherLine" -notmatch 'icon_registry=1') { throw "icon registry check failed: $launcherLine" }
if ("$launcherLine" -notmatch 'icons_count=[6-9][0-9]') { throw "icon count too small: $launcherLine" }
if ("$launcherLine" -notmatch 'screenshot=\S+') { throw "launcher screenshot token missing: $launcherLine" }
if (-not (Test-Path $launcherPng)) { throw "launcher screenshot missing: $launcherPng" }
if ((Get-Item $launcherPng).Length -le 0) { throw "launcher screenshot is empty: $launcherPng" }
$settingsPng = Join-Path $OutDir 'settings-smoke.png'
if (-not (Test-Path $settingsPng)) { throw "settings screenshot missing: $settingsPng" }
if ((Get-Item $settingsPng).Length -le 0) { throw "settings screenshot is empty: $settingsPng" }
Write-Output "shell launcher smoke OK: $launcherPng ($((Get-Item $launcherPng).Length) bytes), $settingsPng ($((Get-Item $settingsPng).Length) bytes)"
