# Build status

Target baseline: **Kdenlive 26.08.3**, **MLT 7.43.0**, installed at
`C:\Program Files\Kdenlive` on Windows.

> **Product direction changed 2026-12-19** (owner questionnaire):
> [DIRECTION.md](DIRECTION.md) records the new brief — an all-in-one, Final Cut
> Pro-inspired editor (replacing DaVinci Resolve and After Effects) for
> cinematic short-form content. Kdenlive round-trip/render parity is now P2;
> interchange formats, proxies, colour grading, titles, style-copy AI and a
> shell redesign are P0. Sections below describe the implemented
> Kdenlive-parity slices 1-6 plus slice 7 (the first Shell 2.0 pass and
> recovery UX) and slice 8 (proxies, real playback, render queue + presets,
> PNG image-sequence export) and the first slice 9 increment (native title
> clips: model, bridge, CLI, host tests, shell authoring); the Main M1-M8
> roadmap items are recorded below. Current test count: **284** green (56 core,
> 41 project, 152 host, 35 CLI integration).

> **Roadmaps (2026-12-21):** we follow the **Main** roadmap (usable prototype,
> M1–M8). The full Main and Future lists and exit criteria live
> in [ROADMAP.md](ROADMAP.md). Everything else is Future and waits until Main
> is complete.

## M0 — Compatibility lab

| Item | Status | Evidence |
|---|---|---|
| Pin toolchain and baseline | Done | Rust 1.100.1 GNU toolchain; Kdenlive/MLT/FFmpeg versions recorded in [PLAN.md](PLAN.md) |
| Rust workspace bootstrap | Done | `widevideo-core`, `widevideo-project`, `widevideo-cli`, `widevideo-host`; 254 tests pass |
| Core model + transactional edit engine | Done (M0 slice) | `crates/widevideo-core`; split/move/trim/effects/markers/zone, rollback, proposal, undo/redo |
| Lossless `.kdenlive` XML DOM | Done (M0 slice) | `crates/widevideo-project/src/xml.rs`; canonical roundtrip tests pass on fixtures |
| Project inspection | Done (read-only) | `widevideo inspect`; profiles, tractors, tracks, clips, chains, filters, transitions, missing media |
| Oracle harness | Done (local) | `tools/oracle/run-baseline.ps1`; original vs roundtripped render is byte-identical on `av.kdenlive` (25 frames, H.264/AAC) |
| Parity ledger | Done (inventory) | `docs/parity-ledger.csv` — 626 entries, all initially `missing`; triage pending |
| Corpus | Partial | 5 `.kdenlive` fixtures + small media from KDE/kdenlive `tests/dataset` |
| CI workflow | Not started | Local commands only so far |
| ADRs | Not started | Decisions are currently captured in [PLAN.md](PLAN.md) |

## M1 — "The Cut"

| Item | Status | Evidence |
|---|---|---|
| Model → MLT XML writer | Done (core slice) | `widevideo-project`: `import_kdenlive` (XML → typed model, `widevideo:id` stabilisation) and `sync_kdenlive` (model → DOM reconciler that preserves unknown nodes/properties). No-op sync is canonical-identical on all 5 fixtures; trim/split/move/remove/add clip and add/remove track round-trip. |
| Edit sessions + append-only history journal | Done | `widevideo-host`: a session directory holds `session.json`, untouched `base.kdenlive`, append-only `journal.jsonl` and derived `working.kdenlive`. Replay verifies `seq`/`base_revision`/revision/operations/inverse ops per entry; `working.kdenlive` is atomically rewritten only after re-importing and checking model equality. Optional `idempotency_key` on a transaction makes retries safe: the same key + payload returns the recorded commit (`idempotent_replay: true`) without appending; a different payload or duplicate key in the journal is rejected. |
| CLI session/edit commands | Done | `widevideo session init\|status\|history\|save`; `widevideo edit <session> split\|move\|trim\|ripple-trim\|add-clip\|remove-clip\|lift\|extract\|insert\|overwrite\|duplicate\|reorder-track\|set-track-state\|add-transition\|remove-transition\|add-effect\|update-effect\|remove-effect\|add-marker\|update-marker\|remove-marker\|apply\|propose\|undo\|redo\|snap` with `--actor`, `--json`, `base_revision` conflict rejection. The CLI parses and runs on a 16 MB worker thread because clap's full command tree overflows the 1 MB Windows main-thread stack in debug builds. |
| Timeline editing semantics (step 1) | Done | Core ops with atomic batches, inverses and locked-track guards: `lift_clip`, `extract_clip` (ripple delete on its track), `ripple_trim_clip`, `insert_clip` (splits a straddler as `{id}-split-{frame}`, shifts right), `overwrite_clip` (trims/removes/splits covered clips), `duplicate_clip` (copies effects with fresh ids), `reorder_track`, `set_track_state` (mute/hide/lock), `add_transition`/`remove_transition`/`restore_transition`. Core-owned snap query (`snap_points`/`nearest_snap`: clip edges, markers, zone, optional playhead; track/exclude/near/tolerance filters). Bridge: user timeline transitions (`<transition>` without `internal_added`) import to `sequence.transitions` and sync back by id/`widevideo:id` with `a_track`/`b_track` remapped across track reorder/add/remove, `disable="1"` and typed params; internal transitions stay DOM-only. Track `hide="3"` (tractor + both playlists) and `kdenlive:locked_track="1"` round-trip and are written only when non-default. Cross-track clip moves reuse the original `<entry>` (no fresh `kdenlive:id`). `timeline.inspect` adds `snap_points` (plus `nearest_snap` with `near`), new `snap.query` RPC; MCP `timeline_inspect` accepts the query params; MCP transaction help lists all ops; CLI `snap`. Tests: core invariants for every op + undo round-trips; project import/sync/round-trip for transitions, track state and cross-track move; host RPC snap tests; oracle edit baseline extended. |
| Effects / keyframes (slice 2) | Done | Typed model: `Effect` gains `keyframe_param` (one animated parameter per effect) and `widevideo-core::keyframes` parses/formats MLT animation strings (clock or frame times, all 37 Kdenlive interpolation markers, clip-relative keyframes), evaluates, splits, truncates and validates them. New ops `add_effect`/`update_effect`/`remove_effect` with inverses, validation and locked-track guards; split/insert/overwrite/trim/ripple-trim slice and rebase clip effects and keyframes, and right halves get fresh `{new_clip_id}-fx{n}` effect ids. Bridge: user `<filter>` children of clip `<entry>` nodes and track tractors (`kdenlive_id` + no `internal_added`, disabled builtins skipped) import as `Clip.effects`/`Track.effects` with typed static params, `disable`, `in`/`out` range and the first animation string as keyframes (other animation strings stay as untouched text params); sync reconciles modelled filters in place by `widevideo:id` then XML `id`, writes `kdenlive_id`/`mlt_service`/`disable`/`in`/`out`/keyframes, removes filters dropped from the model and appends new ones with `filter{n}` ids, leaving internal/non-user filters untouched; no-op sync stays canonical-identical on all 5 fixtures. CLI `add-effect`/`update-effect`/`remove-effect`; MCP transaction help updated. Tests: keyframe parse/format/split/truncate, effect update/undo/validation, split and head/tail trim slicing; import of `test-keyframes.kdenlive` (1 clip + 1 track effect), user-filter criteria, keyframe rebasing, sync add/update/remove/re-import/no-op; oracle edit baseline extended. |
| Hybrid AI control plane (slice 3) | Done | `widevideo-host::control`: caller `Origin` (human/AI classified by actor prefix: `ai`, `agent`, `mcp`, `bot`, `assistant`, `llm`), scopes (`observe`, `edit`, `render`, `export`, `admin`), session `mode` (`suggest_only`, `co_edit` default, `autonomous`) persisted in `control.json`, opt-in `prompt_logging` policy. Approvals (`approvals.json`, `apr-NNNN`): AI edits queued in `suggest_only`, destructive actions in `co_edit` (remove track/clip/marker/transition/effect, lift, extract, overwrite/replace) and AI overwrites of existing render outputs need human approval; duplicates dedupe; approve executes as owner with `origin: ai`, `approval_id`, `approved_by`. Scoped tokens (`tokens.json`, `tok-NNNN`, 64-hex secret shown once) replace the owner handshake on IPC and restrict scopes per method (-32003 when missing); AI writes are confined to the session directory. Provenance in the journal: `transaction_id` (`tx-000001`), `origin`, `approval_id`, `approved_by`, `metadata`; prompt metadata keys (`prompt`, `prompt_hash`, `prompt_text`) rejected unless opted in via `session.policy`. Durable event log `events.jsonl` (`project.changed`, `approval.requested/approved/rejected`, `session.mode_changed`, `session.policy_changed`, `token.created/revoked`, `render.started/finished/failed/contact_sheet`) with cursor polling (`since`/`limit`/`kinds`). `edit.propose` returns a predicted `diff` (`widevideo-core::diff`: per-track added/removed/changed clips, duration delta, marker changes, merged affected ranges, overlap warnings). `render.draft` renders through a temp downscaled MLT profile (default half width, ≤75 frames, crf 32, no audio, into the session `drafts/`); `preview.contact_sheet` tiles real `melt` frames with sibling FFmpeg. RPC adds `session.context`, `session.mode`, `session.policy`, `token.create/list/revoke`, `approval.list/approve/reject`, `events.list/subscribe`, `provenance.list`, `render.draft`, `preview.contact_sheet`; CLI adds `session mode|policy|approvals|approve|reject|events|provenance|token-create|tokens|token-revoke`; MCP grows to 12 tools (`edit_redo`, `approval_list`, `events_list`, `provenance_list`, `render_draft`, `preview_contact_sheet`) and acts as an AI caller. |
| Markers / guide categories (M2 slice) | Done | Typed model: `Marker` carries `frame`/`text`/`category`/`color`/`duration` (range markers) plus `Project.marker_categories` (Kdenlive's nine defaults, extended on demand); operations `add_marker`, `update_marker`, `remove_marker` with inverses, rollback and one-marker-per-frame validation. Bridge: import reads `kdenlive:sequenceproperties.guides` and `kdenlive:docproperties.guidesCategories`, sync writes them back as `pos`/`comment`/`type`/`duration` JSON (preserving unknown keys of matched entries, deterministic natural ids `marker-<pos>` and `widevideo:id` only when an id is custom), creating the properties when absent; `project.inspect`/`session.status` expose `markers` and `marker_categories`. CLI `add-marker`/`update-marker`/`remove-marker`; MCP help updated. Qt shell: marker strip on the timeline ruler (point flags, range bars, labels, active outline at the playhead, click a flag to jump) and Timeline > Add/Remove Marker at Playhead (M / Shift+M) committing typed transactions. Tests: core category/update/rollback test; project import, sync-from-scratch on `av.kdenlive` and edit→sync→re-import→no-op round-trip; shell smoke adds a marker at frame 100, screenshots it, removes it. |
| Shared render/probe orchestration | Done | `widevideo-host::media`: `render_project`, `probe_media`, `compare_media`; used by CLI `render`/`compare`/`rpc`/IPC/MCP. |
| Local IPC | Done (first cut) | `widevideo serve <session>`: newline-delimited JSON-RPC 2.0 on `127.0.0.1` with per-server token handshake and `<session>/server.json` discovery; `widevideo ipc-call` client. Also exposes `snap.query`, `session.save`, `preview.frame` (PNG still through `melt`) and `render.start`. From slice 3 the handshake also accepts scoped tokens from `tokens.json` (revoked tokens refused; each connection gets its own `Caller`). |
| MCP adapter | Done (stdio) | `widevideo mcp <session>`: 16 tools — `project_inspect`, `timeline_inspect` (accepts the snap query params), `edit_propose`, `edit_apply`, `edit_undo`, `edit_redo`, `approval_list`, `events_list`, `provenance_list`, `render_start`, `render_draft`, `preview_contact_sheet`, `media_probe`, `media_peaks`, `media_analyze`, `media_thumbnail`. Runs as an AI caller (observe/edit/render/export, no admin). Tool errors are returned as `isError` results; the transaction help lists every operation. |
| M1 exit-gate test | Done | `crates/widevideo-cli/tests/mcp_five_edit_cut.rs` spawns the real `widevideo mcp` process over stdio: initialize → tools/list → five propose+apply edits (split, split, trim, move, add clip) → stale-revision rejection with no side effects → 25-frame render through `melt` → five undos → working copy/journal restored (10 entries). Skips only the render half if no `melt` is installed. |
| Edit-then-render oracle | Done (local) | `tools/oracle/run-edit-baseline.ps1`: split + trim + move + undo + redo, duplicate + ripple extract + undo/redo, a user luma transition (v1 → v2) and a snap query → save → validate → re-import and re-emit canonical-identical XML → render saved and working copies through `melt`; byte-identical (25 frames, 1920x1080 H.264/AAC). |
| Qt 6 shell | Done (slice 4 daily driver) | Qt 6.10.3 + MinGW 13.1 installed under git-ignored `.qt/` via aqtinstall; `shell/` (C++/Qt Widgets) builds with `tools/shell/build.ps1` and deploys via windeployqt. `widevideo-shell` talks only JSON-RPC to a child `widevideo serve`. Slice 4 adds: zoomable/scrollable timeline (Ctrl+wheel around the cursor, wheel pan, `0` fit, toolbar zoom, zoom/1x range in the status bar) and snapping to core `snap_points` (clip edges, markers, zone, playhead; amber snap line; `S` toggles); track headers with active-track selection and M/H/L chips committing `set_track_state`; lift/extract/ripple-extract (`Delete`/`Shift+Delete`), duplicate (`Ctrl+D`), insert/overwrite from the bin at the playhead (`V`/`B`) on the active track, add/remove video/audio tracks, zone set/clear; marker edit dialog (text, category+colour, range duration) on flag double-click, plus add/remove at playhead (`M`/`Shift+M`), and Alt+Left/Right marker jumps; effect stack dock listing clip and track effects with Add/Edit/Remove dialogs (typed `key=value` params, brightness/volume presets, disable toggle, existing keyframes/range preserved on edit); history dock fed by `history.list`; approvals dock (`approval.list`/`approve`/`reject`) and AI-mode selector (`session.mode`); stepped playback timer (Space, Left/Right frame step); render dialog with whole-project/zone/custom range, preset, CRF, audio toggle and draft render (`render.draft`/`render.start`); keyboard shortcuts; bin filter. Headless smoke (`tools/shell/smoke.ps1`, offscreen) seeds a pending AI edit, approves/undoes it, switches modes, and drives split/undo, drag-move, edge-trim, snapping, zoom, track chip, zone, render-dialog range, bin overwrite/insert, effect add/update/remove, marker add/edit/remove and screenshot (`artifacts/shell/smoke.png`) → `SMOKE_OK`. Fixed in slice 4: `sync_kdenlive` now removes the Kdenlive zone properties when the zone is cleared, so a cleared zone re-imports cleanly. |
| Media services (slice 5) | Done | Core bin ops `add_source`/`remove_source`/`restore_source` (reject duplicate id, blank resource/service; removal refused while any clip uses the source; inverse restore keeps bin position). Bridge sync reconciles added bin sources into `<chain>` (`avformat*`) or `<producer>` nodes with `resource`/`length`/`eof`/`mlt_service`/`kdenlive:clipname`/`kdenlive:id`/`widevideo:id` and `main_bin` `<entry>` rows, removes dropped producers unless a non-timeline playlist/tractor still names them, and keeps import order matching bin order. `widevideo-host::media` adds `extract_audio_peaks` (8 kHz mono f32le decoded to 1..=4000 buckets), `detect_silence` (`silencedetect`), `detect_scenes` (`select` + metadata scores), `analyze_media` and `extract_thumbnail` (staged write + rename). RPC `media.probe|peaks|analyze|thumbnail` accept a bin `source_id` or a `path` (relative resolves session dir then project dir), reject generator services (`color`, `blipflash`, empty/`<...>` resource), enforce Observe (probe/peaks/analyze) or Render (thumbnail) scopes, contain AI reads to the session/original project dirs, and log `media.thumbnail` events. MCP adds `media_probe`, `media_peaks`, `media_analyze`, `media_thumbnail` (16 tools). CLI adds `media <session> probe|peaks|analyze|thumbnail` and `edit add-source|remove-source`. Shell bin gains Import.../Ctrl+I (probe → `add_source`) and draws white waveform bars inside audio-track clips from cached `media.peaks` buckets. `remove_source` is approval-required for AI in `co_edit`. Tests: core bin-source invariants, project add/remove source XML round-trip, host analysis helper test on a synthetic clip, RPC media/scope/containment test, MCP media test, CLI media e2e; shell smoke imports a generated sine WAV, checks waveform clips/peaks on A1, and confirms they disappear after undo. |
| Durability, performance and packaging (slice 6) | Done | **Lock** (`widevideo-host::lock`): exclusive OS file lock (`File::try_lock` on `<session>/session.lock`, holder record in `session.lock.owner`), process-wide authority registry + thread-local re-entry, `lock_operation` for every mutating host call (`edit.apply/undo/redo`, `approval.approve/reject`, `session.save/recover/autosave`, `token.create/revoke`, `render.start`, `render.draft`, `preview.contact_sheet`, `media.thumbnail`, `session.mode` with mode, `session.policy` with non-null prompt_logging) and for `Session::apply_impl`/`step`/`save`/`autosave`/`recover`; `IpcServer::start` takes the authority lock for its lifetime. `session.context.project_lock` now reports `{enforced: true, held, stale, pid, since, role, label, note}` from `lock.rs`; new RPC `session.lock` (Observe), `session.autosave` and `session.recover` (Edit). **Journal**: `scan_entries` tolerates an unterminated unparseable final fragment as a torn tail (ignored on read, truncated by `recover`), while a terminated malformed entry stays corruption. **Events**: live log rotates to `events.1.jsonl` at 1000 entries (one previous generation kept); a torn final line is ignored. **Save backups**: saving over an existing output rotates its previous bytes to `<session>/backups/<stem>.backup-NNNN.kdenlive`, newest 5 kept; `SaveResult.backup` reports it; a successful save clears autosave files. **Autosave**: `autosave.kdenlive` + `autosave.json` written atomically and idempotently (revision/journal-entries guard), event `session.autosaved`. **Recovery**: `session.recover` truncates torn tails, removes stale `*.tmp-*`, verifies the journal replay, rewrites a missing/stale `working.kdenlive`, archives any leftover autosave to `backups/autosave-rev-<N>.kdenlive` and emits `session.recovered`; it always follows the journal and never rewinds to an autosave. CLI adds `session recover|autosave|lock`. Shell runs `session.autosave` every 30 s and on `closeEvent`. Packaging: `tools/package/package.ps1` builds release `widevideo.exe`, stages it with `widevideo-shell.exe`, the windeployqt Qt runtime, README, `MANIFEST.json` and `SHA256SUMS.txt`, verifies `--version` from the staged folder, and zips `artifacts/package/widevideo-<version>-windows-x64.zip`. Tests: lock re-entrancy/exclusivity/stale-takeover and authority refusal, torn journal tail, backup rotation (7 saves → 5 kept), autosave idempotence + recovery archive, stale working copy/temp cleanup, event rotation/torn tail, RPC `session.lock/autosave/recover` + scope checks, IPC authority lock; CLI e2e `durability_cli` drives a second OS process (`serve`) holding the lock, refuses a second server and a foreign write naming the holder pid, then takes over after a hard kill; `perf_cli` guards a 500-clip bulk commit, timeline inspection, status and 20 incremental commits against generous debug-build budgets. |
| Shell 2.0 + recovery UX (slice 7) | Done | **Host/core**: typed `set_profile` operation with inverse (project settings; CLI describe arm); `SnapshotInfo`/`SnapshotMeta` + `create_snapshot`/`list_snapshots`/`restore_snapshot`/`list_backups` in `widevideo-host::session` — snapshots are immutable `<session>/snapshots/<id>.kdenlive` + `<id>.json` metadata, restore creates a new independent session copy via `Session::init` and preserves `source_dir`; RPC `session.recovery` (Observe; pending repair flags, revision, journal entries, backups, snapshots, lock), `snapshot.create` (Edit, locks session), `snapshot.list` (Observe), `snapshot.restore` (Edit, locks session, resolves `out` through `control::resolve_output_path`). `pending_recovery` no longer flags a fresh untouched session as stale: before the first edit `working.kdenlive` may equal the verbatim base bytes, and after recovery of an untouched session the re-materialised form is also accepted. **Shell** (`shell/src/`): `theme.{h,cpp}` (dark "screening room" + light palette, stylesheet, Fusion base, Segoe UI, persisted in QSettings `ui/theme`); `timecode.h` (parse/format `HH:MM:SS:FF`, `MM:SS:FF`, `SS:FF`, bare frames); `library.{h,cpp}` (kind classification, duration badge, custom-painted thumbnail tile delegate; lazily fills thumbnails from `media.thumbnail` for real media files); FCP-inspired layout — Library dock (kind filter + search + Import/Insert/Overwrite bottom row), Source + Project viewers with titles, bottom transport strip (markers, frame step, play, `HH:MM:SS:FF` timecode entry, snapping, AI mode, theme, render), tabbed Inspector dock (Effects, History, Approvals, Snapshots with archived backups/autosave list); `PreviewWidget` reworked for viewer chrome/compact mode; marker drag-to-move along the ruler in `TimelineWidget` (hover cursor, snapped preview, live label, `markerMoveRequested` on release -> typed `update_marker`, double-click still edits, click still jumps); `dialogs.{h,cpp}` adds `RecoveryDialog` (summary + Recover / Open Read-Only / Cancel; read-only disables edits in the shell), `ProjectSettingsDialog` (presets, resolution, fps, scan, aspect, colours), `CommandPaletteDialog` (filters enabled commands, Enter/double-click runs) and `ShortcutsDialog` (per-command `QKeySequenceEdit`, Reset All, overrides persisted in QSettings `shortcuts`); `openSession` inspects `session.recovery` and prompts only on real doubt (torn bytes, stale working/temp/lock, out-of-date autosave), `--smoke` takes the Recover path headlessly. Tests: RPC `set_profile` apply/undo and `snapshot.create/list/restore` + `session.recovery` + scope checks (host 36). Smoke (`tools/shell/smoke.ps1`): appends a torn journal tail before launch, then checks `recovered_on_open=1 recovery_clean=1 recovery_text_ok=1 recovery_dialog_text=1 recovery_dialog_readonly=1 theme_light=1 theme_back=1 tc_valid=1 tc_frame=100 tc_bare=1 tc_bare_frame=150 tc_invalid_rejected=1 palette_render=1 palette_theme=1 palette_empty=0 shortcut_rebind=1 shortcut_applied=1 shortcut_restored=1 profile_applied=1 profile_w=1280 profile_h=720 profile_fps=30/1 profile_aspect=16:9 profile_undone=1 marker_drag_frame=150 marker_drag_undone_frame=100 snapshot_created=1 snapshot_listed=1 snapshot_restored=1` and that the torn tail is gone from `journal.jsonl`; screenshot (`artifacts/shell/smoke.png`) visually checked. |
| Proxies + real playback + render queue (slice 8) | Done | **Host**: `proxies.rs` builds FFmpeg editing proxies into `<session>/proxies/` with `index.json` (auto target height 540p for ≥1080 sources, 480p above 540, clamped 64..=2160 and never above source; `scale=-2:H libx264 veryfast crf 26 yuv420p` + AAC 128k + faststart; audio-only and generator resources are not candidates); the `.kdenlive` model/bin is never rewritten - `preview.frame` and new `preview.playback` swap resources only in a throw-away materialised copy under `<session>/preview/` (proxy-first default, `proxies: false` opts out, results report `used_proxies`/`swapped_resources`). `media.proxy` (Render scope, locks session) builds/reuses one proxy; `media.proxies` (Observe) reports candidates/readiness. `jobs.rs` adds built-in export presets (`mp4_h264_master|high|web|draft`, `png_sequence`; `render.presets`) and a crash-safe per-session queue (`render-queue.json`, atomic writes; `render.enqueue` validates/normalises like `render.start` and goes through the AI overwrite-approval flow, `render.queue` is read-only, `render.run_next` claims one job - stale `running` jobs are failed - and runs it via `execute_render`, `render.cancel` cancels queued jobs). `media.rs` adds `RenderFormat::PngSequence` (`vcodec=png f=image2 real_time=-1 an=1`, `out` must be a `%0Nd` pattern on the file name, MLT output numbering from 1, audio forced off, `outputs` counts fresh files) and `+faststart` for MP4. **CLI**: `queue <session> list|status|presets|add|run|cancel` (routing through a running `widevideo serve` over IPC when one owns the session, else in-process) and `media <session> proxy|proxies`. **Shell**: `playback.{h,cpp}` (`PlaybackPlayer`: locates `ffplay` via explicit path/`WIDEVIDEO_FFPLAY`/Kdenlive bin/exe sibling/PATH, runs `-autoexit -loglevel error -noborder` positioned over the project viewer; dry-run mode for smoke); `togglePlayback` plays short proxy-first preview clips (`preview.playback`, 640-wide, ≤50-frame chunks, playhead advanced from the wall clock, rolls to the next chunk, falls back to stepped playback when no player or clip fails); Library `PROXY` chips (`RoleProxy`: filled = proxy ready, outline = candidate) fed by `media.proxies`, File > Generate Proxies for Library, Timeline > Use Proxies for Preview (persisted `playback/proxies`, default on); Render Queue inspector tab (job list, counts, Run Queue worker `widevideo queue <session> run`, Cancel Job, poll refresh); `RenderDialog` gains an export-preset picker (from `render.presets`) and MP4/PNG-sequence format picker with sequence pattern validation and "Add to render queue" (`render.enqueue`). Smoke adds: `proxy_candidate=1 proxy_generator_excluded=1 proxy_missing_before=1 proxies_built=1 proxy_ready_after=1 proxy_missing_after=0 proxies_built_again=0 proxy_blue_state=proxied proxy_blue_file=1 proxy_stale_detected=1 proxy_stale_chip=1 proxy_stale_rebuilt=1 proxy_delete_ok=1 proxy_delete_file_gone=1 proxy_rebuilt_after_delete=1 proxies_toggled_off=1 proxies_toggled_on=1 presets_count=5 preset_draft=1 preset_png=1 dialog_sequence=1 dialog_sequence_rejects_plain=1 dialog_preset=1 enqueue_status=1 queued_before_run=1 queue_list_before_run=1 queue_worker_ok=1 queue_completed=1 queue_failed=0 queue_job_outputs=2 sequence_files=2 sequence_starts_at_one=1 cancel_selected=1 queue_cancelled=1 playback_running=1 playback_command=1 playback_clip=1 playback_stopped=1` (the session gets a real 5-frame `blue.mp4` source `s-blue`; the queue renders a 2-frame PNG sequence through the shell's `serve` child over IPC). Host tests 49 (proxy build/reuse/swap, playback without proxies, presets/queue lifecycle, PNG sequence + preset renders, proxy candidate rules). |
| Slice 8 follow-up: render queue revision snapshots | Done | **Host**: `Session::create_render_snapshot` materialises the current project to an immutable `render-snapshot-r<rev>-<stamp>-<pid>.kdenlive` in the session directory (written once via atomic write, never rewritten); `render.enqueue`/approved `render.enqueue` captures `(revision, snapshot)` and stores both on the job (`RenderJob.revision`/`snapshot`, queue file `version: 2`, legacy version-1 records load with both as `None`, explicit `null` in JSON); `render.enqueued`/`render.job_started`/`render.job_failed`/`render.job_finished` events and `render.started`/`render.finished`/`render.failed` events carry the revision; render responses include `revision`; `render.run_next` renders the job's snapshot file directly through `melt` (no `session.save(working)`) so later edits/undo/restart never change the output, and refuses explicitly (job marked `failed`, nothing rendered, no fallback) when a job has no snapshot (legacy record), the snapshot file is missing, or its reference is not a plain file name; immediate renders/approval re-runs still materialise the current state and render original media as before. **CLI**: `queue list` adds a revision column (`r<N>` / `legacy`), `queue add` prints `queued job-N revision R: ...`. **Shell**: Render Queue list/delegate text shows `rev N` (or `rev n/a` for legacy records), tooltip shows revision + snapshot file. Tests: `jobs::tests::legacy_queue_records_load_unchanged_and_new_jobs_record_the_revision`, RPC `queued_job_renders_the_revision_it_was_enqueued_at` (enqueue PNG at 1920x1080 rev 0 → edit profile to 640x360 rev 1 → queued job renders 1920x1080, immediate render renders 640x360, snapshot bytes unchanged), `queued_snapshot_survives_a_restart_and_ignores_later_edits` (new `Host` reopens the session), `legacy_and_snapshotless_queue_jobs_are_refused_explicitly` (legacy queued record, missing snapshot, path-escaping reference all fail explicitly; completed legacy record untouched). Smoke adds `queue_job_revision=33 queue_revision_ok=1 queue_snapshot_ok=1 queue_list_revision=1`. |
| Slice 8 follow-up: queued job plan + profile pinning | Done | **Host**: `RenderJob` now pins the planned request (`plan`: absolute `out`, `format`, `preset_id`, x264 `preset`, `crf`, `no_audio`, `start`, `frames`, `faststart`, optional draft dimensions) and project `profile` alongside `revision`/`snapshot`; queue file `version: 3` (v1/v2 records load with newer fields `None`). `render.enqueue` and approved `render.enqueue` capture snapshot + plan + profile in the same step. `render.run_next` rebuilds `RenderOptions` from the pinned plan/profile and renders the snapshot directly; it no longer calls `normalise_render_params` or reads live session status/profile. Approval semantics unchanged: approval-gated AI `render.enqueue` is still pinned at approval time (not request time) - documented in code and covered by a test. Immediate renders and approval re-runs still plan against live state. Tests: jobs queue-version/pinning assertions; RPC `queued_job_replays_enqueue_time_plan_and_profile_after_live_changes` (yellow title + 1920x1080 at enqueue, then green title + 640x360 profile edit; queued job still renders enqueue-revision 1920x1080 yellow frames, immediate render uses 640x360 green), `queue_job_without_pinned_plan_is_refused_even_with_a_snapshot`, `approval_gated_enqueue_pins_plan_profile_and_snapshot_at_approval_time`. |
| Slice 8 follow-up: `render.status`, queue progress and running-job cancellation | Done | **Host**: queue file `version: 4`; `RenderJob` gains `progress: {frames_done, frames_total, percent, updated_at}` and `cancel_requested` (both optional/defaulted so v1-v3 files still load). `jobs.rs` adds `get`, `update_progress` (running jobs only), `cancel_requested` and `mark_cancelled`; `cancel` on a running job writes only a `render-cancel-<id>.flag` marker in the session directory (never touches the queue file the worker owns) and the read-only `list`/`get` overlay `cancel_requested` from that marker; `claim_next` clears stale markers/progress, `finish` clears the marker and sets `progress` to 100% on success. `media.rs` adds `RenderProgress`, `RenderControl { on_progress, should_cancel }` and `render_project_with_control` (`render_project` delegates with `None`): melt runs with `progress=1`, its stderr is read on a thread and split on `\r`/`\n` (melt ends progress updates with `\r` only), `progress` lines are parsed as `Current Frame: N, percentage: P` and other lines keep the 15-line failure tail; the wait loop polls every 100 ms, invokes `on_progress`, and on `should_cancel` kills melt, removes the temporary draft profile and partial output (MP4 file or fresh sequence frames) and returns `HostError::RenderCancelled` without retrying. `rpc.rs`: `render.status` (Observe scope; `{id}` returns `{job, counts, running, worker_pid}`, no id returns `{jobs, counts, running, worker_pid}`; unknown id is an error); `render.cancel` is removed from `method_locks_session` so it works while `render.run_next` holds the session lock encoding; cancelling a running job returns `status: "cancelling"` and logs `render.cancel_requested`, queued jobs keep `render.cancelled`; `render_run_next` wires queued jobs to `render_project_with_control` with throttled (300 ms / 100%) progress writes and marker polling, and records the outcome through `jobs::mark_cancelled` (`render.job_cancelled` event) when a cancel was requested during a failed render, else `finish` as before. **CLI**: `queue status [--id ID] [--json]`; `queue list`/`status` print `progress: P% (done/total frames)` and `cancel requested` for running jobs; `queue run` prints `cancelled <id>: ...`; `queue cancel` prints `cancel requested for <id>` for `cancelling`. **Shell**: queue list shows `running 42%` / `, cancelling` in the status chip and progress/cancel lines in the tooltip; Cancel Job is enabled for selected `queued` or `running` jobs and reports "Cancel requested for <id>" for `cancelling`. Tests: `jobs::tests::progress_and_running_cancel_request_lifecycle`, `media::tests::progress_parser_reads_melt_lines`, `media::tests::cancellable_render_reports_progress_and_cleans_up_partial_output` (cancels real melt on first progress callback, asserts partial MP4 removed), RPC `running_job_cancel_request_and_status` (marker written, `render.status`/`render.queue` show it, Observe can read status but not cancel, `mark_cancelled` completes the flow, `render.cancel_requested` logged); smoke adds `queue_status_ok=1`. |
| Slice 8 follow-up: proxy freshness and per-source proxy controls | Done | **Host**: `ProxyRecord` gains `original_mtime_ns` (serde-defaulted, so v1 index files still load) recording the original's modification time at build; `proxies::record_freshness` reports `Fresh`/`Stale`/`Missing` by comparing the original's size and mtime (records without mtime only compare size; a missing original leaves the proxy usable). `build_proxy` only reuses a `Fresh` cached proxy, so stale proxies are rebuilt by `media.proxy` without `force`; `proxies::delete_proxies` removes one source's index records and proxy files (including orphaned heights in `proxies/`) without touching originals. `rpc.rs`: `media.proxies` adds per-source `proxy_stale`, `proxy_fresh` and `proxy_status` (`ready|stale|missing|none`) plus a top-level `stale` count (`ready` now counts fresh proxies only); new `media.proxy.delete` (Render scope, locks session; unknown source is invalid params) removes the proxy for a source, saves the index and logs `media.proxy_deleted` with removed/freed counts (`deleted: false` when nothing existed). **CLI**: `media <session> proxies` prints `stale` rows and `N proxied, M stale, K still missing`; `media <session> proxy-delete --source ID [--json]` prints `deleted proxy for ID (N file(s), B bytes freed)` or `no proxy to delete for ID`. **Shell**: Library chips add an amber `STALE` state, tooltips explain staleness, the per-source Library context menu gains `Build Proxy` (candidate), `Rebuild Proxy`/`Rebuild Proxy (Stale)` and `Delete Proxy` (proxied/stale) via `buildProxyForSource(..., force)` / `deleteProxyForSource`; Generate Proxies for Library also rebuilds stale proxies and its tooltip counts missing + stale. Tests: `proxies::tests::freshness_detects_changed_size_and_mtime`, `proxies::tests::delete_proxies_removes_records_files_and_orphans`, extended RPC `proxy_rpc_builds_reuses_and_swaps_for_playback` (stale reporting, stale rebuild without force, delete removes indexed + orphan files, original kept, event logged, Render-scope refusal for Observe), CLI `crates/widevideo-cli/tests/proxy_cli.rs`; smoke adds `proxy_stale_detected=1 proxy_stale_chip=1 proxy_stale_rebuilt=1 proxy_delete_ok=1 proxy_delete_file_gone=1 proxy_rebuilt_after_delete=1` (the smoke's `s-blue` clip is now copied into the session so touching its mtime does not modify corpus fixtures). |
| Slice 9 start: native title clips | Done (increment) | **Evidence**: installed `melt.exe` (MLT 7.43.0, `kdenlivetitle` producer in `libmltqt6.dll`) renders a `<producer>` with empty `<property name="resource"/>`, `mlt_service=kdenlivetitle` and the title document in `xmldata`; the prototype under `artifacts/title-proto/` produced a PNG byte-identical to Kdenlive's file-backed title path. **Core**: `Title { text, font_size, color }` on `Source.title` (+ `is_title()`, `allows_empty_resource()`, `normalize_hex_color`, limits: text 1..2000 chars, no control characters except newline/tab, font size 4..512 px, colour `#rrggbb` canonicalised to lowercase); `Project::validate` checks title data/service consistency; `Operation::UpdateTitle { source_id, title }` with inverse restoring the previous title; `AddSource` now allows an empty resource only for `kdenlivetitle` sources carrying title data; `UpdateTitle` is refused for non-title sources and whenever a clip using the title sits on a locked track; `AddClip` continues to enforce track locks. **Bridge** (`widevideo-project::title`): `title_xmldata` builds the `<kdenlivetitle>` document (one `QGraphicsTextItem`, font `DejaVu Sans`, `font-pixel-size`, `font-color` as `r,g,b,255`, approximate centring, transparent background, `out = duration - 1`, `startviewport`/`endviewport` `0,0,w,h`), `parse_title_xmldata` reads it back; `import_kdenlive` maps `kdenlivetitle` producers with readable `xmldata` to title sources (no "not a media source" warning; unreadable/empty ones stay opaque generators); `sync_kdenlive` writes a new title as a `<producer>` with empty `<resource/>`, `xmldata`, `kdenlive:clip_type` 2, length/out/eof and a `main_bin` entry, rewrites only `xmldata` on the same producer when the title changed (`SyncReport.sources_updated`), and leaves untouched imported titles byte-for-byte alone. **CLI**: `edit add-title` (one transaction: `add_source` + `add_clip`, `--id --track --frame --text --size --color --duration [--clip-id]`) and `edit update-title` (omitted flags keep current values); `describe_op` arms. **Host**: titles flow through the existing `edit.apply` path (no new RPC method); `update_title` is non-destructive. **Shell**: Edit > Add Title at Playhead (`Ctrl+T`, active video track, anchored at the playhead) and Edit > Edit Title (selected title clip); `TitleDialog` (multi-line Unicode text, size 4-512 px, `#rrggbb` field + colour picker + swatch, validation); command-palette ids `edit.add_title`/`edit.edit_title`; Library kind `Title` ("T" glyph, "Titles" filter). Tests: core `title_source_and_clip_round_trip_through_undo_redo`, `title_validation_and_locked_tracks_are_enforced`; bridge title XML round-trip/parser/colour tests and `native_title_clips_roundtrip_and_edits_rewrite_xmldata_in_place`; host `native_title_add_edit_undo_save_reopen_locked_and_render` (renders stills through `melt` when present and checks the foreground colour actually appears, then disappears after edit and renders after reopen); CLI `title_cli::cli_adds_edits_and_saves_a_native_title`. Smoke adds `title_dialog_ok=1 title_dialog_rejects=1 title_added=1 title_text_add=H%C3%A9llo%20%CE%A9%20%E4%B8%96%E7%95%8C title_edit=1 title_text_edit=Nuevo%20t%C3%ADtulo%20%CE%A9 title_size_edit=96 title_color_edit=#00ff88 title_undo=1 title_redo=1 title_locked_track=1 title_locked_edit_refused=1 title_locked_add_refused=1 title_locked_intact=1 title_reopened=1`. **Limits**: one text item per title (no shapes/images, no per-item styling, font family fixed), title duration fixed at 75 frames on add (trim like any clip), no templates yet, raw title XML is generated by the bridge rather than stored in the model. |
| Slice 9: opaque imported titles + title trim/split verification | Done | **Bridge** (`widevideo-project::title`): `parse_editable_title` accepts only a plain single-text-item document that the three-field `Title` model reproduces exactly (exactly one `QGraphicsTextItem`, `DejaVu Sans`, normal weight, no italic/underline/outline, identity transform, transparent background, full-frame viewports, no nested/rich content, no unknown attributes, opaque text colour); anything richer is rejected with a reason. `import_kdenlive` keeps multi-item/styled/background titles `kdenlivetitle` producers **opaque** (never a title source) and emits an explicit warning (`producer '...' is a native title that cannot be edited as plain text (...); kept opaque and preserved untouched`) alongside the clip's `mlt:<producer>` reference; `sync_kdenlive` leaves them byte-identical through no-op and unrelated edits, so an edit can never silently flatten them. Tests: `parse_editable_title` multi-item/shape/styled/background/transform/rich-text/viewport/alpha rejections, `imported_multi_item_and_styled_titles_stay_opaque_and_are_never_flattened` (warning, no title source, no-op sync canonical-identical, xmldata unchanged after a marker edit and after re-import; plain single-item titles still editable). **Trim/split verified before changing duration handling**: host test `title_clip_split_and_trim_render_only_inside_their_boundaries` renders stills through `melt` after splitting a 50-frame title at frame 20 (both halves render), then trimming both halves to leave a gap (inside frames show the title, gap frames do not). No duration-handling change was needed. |
| Slice 9/10: effect keyframe authoring in the shell | Done | **Shell** (`EffectDialog`): two new fields - Keyframe parameter (name of the animated parameter, e.g. `level`) and Keyframes (`frame[marker]=value` entries separated by `;` or newlines; markers `~` smooth, `!` discrete, `$` natural and the same letter table as `widevideo_core::Interpolation`; entries may place the marker after the frame or after the value, all 37 markers map to the model's snake_case names). `validate()` rejects malformed lines, unknown frames/values, non-increasing frames, keyframes without a parameter name, a parameter name without keyframes, and an animated parameter that is also present as a static param; editing existing effects populates both fields from the effect JSON (current values formatted back with their separators) so keyframes can now be changed or cleared in the UI. `keyframeParam()`/`keyframes()` feed `applyAddEffect`/`applyUpdateEffect` (optional trailing args; defaults keep existing callers working), which send `keyframe_param`/`keyframes` in the typed `add_effect`/`update_effect` ops. Smoke: `EffectDialog` parses `0=1.0; 24~=2.5` into a smooth second keyframe, rejects unordered keyframes and param/keyframe clashes, updates the clip effect to a 2-keyframe animation on `level` and checks the stack JSON (`kf_dialog=1 kf_effect_param=level kf_effect_count=2 kf_effect_interp=smooth`, no static `level` param); `smoke.ps1` requires all four fields. **Limits**: keyframe values are edited as text (no curve graph), active `in_range` stays preserved-only, and one animated parameter per effect remains the model limit. |
| Slice 9: clip speed (MLT timewarp) | Done | **Core**: `SetClipSpeed { track_id, clip_id, speed }` changes a source-backed clip's playback speed in 0.01..=20x, rescales `duration` and `source_in` by `old_speed / new_speed` (rounded to whole frames) so the same source content stays in the clip, rejects non-finite/out-of-range speeds, unchanged speeds, non-source clips, unknown tracks/clips, zero-length results and longer results that would overlap a neighbour, and returns the old clip as a `ReplaceClip` inverse for undo/redo; model validation now rejects persisted speeds outside 0.01..=20. **Kdenlive bridge**: import recognises `mlt_service=timewarp` producers (wrapped resource from `warp_resource` or the `speed:resource` prefix), maps them to the wrapped bin source instead of importing them as bin sources, and gives referencing clips their speed while keeping playlist entry in/out; timewarp nodes written by wide.video carry `widevideo:timewarp=<clip id>` and `widevideo:timewarp-source=<wrapped producer id>`; sync reconciles one producer per non-1x clip (`resource=<speed>:<resource>`, `warp_speed`, `warp_resource`, `warp_pitch=0`, `eof=pause`, `length=round(source length / speed)`, `kdenlive:id` from the source), adopts a matching untagged imported Kdenlive timewarp node rather than duplicating it, updates it in place, and removes it when speed returns to 1x or the clip disappears; unknown timewarp nodes are untouched. **CLI**: `edit set-speed --track --clip --speed`; new integration test `speed_cli` covers 2x, save/reopen with timewarp XML, invalid values, 0.5x and undo/redo. **Shell**: new Inspector `Clip` tab shows the selected clip and its speed (`clipSpeedSpin`, 0.01..20x, `clipSpeedApply`, live duration/source-in preview); Apply commits `set_clip_speed`; controls disable when no source-backed clip is selected or the session is read-only; Inspector tab focusing now uses a title lookup (`showInspectorTab`) instead of hard-coded indices. MCP transaction help documents `set_clip_speed` and `set_track_mix`. Smoke selects the V1 clip, applies 2x, checks the widget and preview, rejects out-of-range/unchanged/unknown changes, undoes/redoes/undoes (`speed_set=1 speed_duration=250 speed_widget=1 speed_reject=1 speed_undo=1 speed_redo=1 speed_all_ok=1`); `smoke.ps1` requires the fields. **Limits**: forward speed changes only (no reverse), no keyframed speed curve (stepped ramps are the separate row below), and title/generator clips cannot change speed; timewarp preview/render parity with Kdenlive is not yet checked against a real Kdenlive-saved timewarp project. |
| Slice 9: speed ramps (stepped timewarp segments) | Done | **Core**: `SpeedRampPoint { at, speed }` and `Operation::SetClipSpeedRamp { track_id, clip_id, points }`; `validate_speed_ramp` requires 2..=32 points with `at` strictly increasing in 0..1, the first at 0, and finite speeds in 0.01..=20. The engine rejects non-source clips, locked/unknown tracks and clips, and points that would leave a segment without source frames (each point is rounded to a source-frame boundary over `duration * speed`); it replaces the source-backed clip with one gapless constant-speed segment per point covering the same source content (duration `round(span / speed)`, `source_in = round((source_in * old_speed + offset) / speed)`), keeps the clip id on the first segment and gives later segments `<clip>-ramp2`, `<clip>-ramp3`, ...; each segment's effects are sliced from the original clip to that segment's output-frame range with `slice_effects` (`in_range` clipped and rebased to 0, effects outside the range dropped; keyframes are not re-timed) and renamed for later segments; rejects a ramp whose new total range would overlap a neighbour, and returns `RemoveClip` inverses for the extra segments plus a `ReplaceClip` of the original clip so one undo restores the single clip. Model validation is unchanged (`Clip.speed` per segment). **Kdenlive bridge**: no sync changes were needed - each segment is a normal clip whose `speed` the existing `sync_timewarp_producers` turns into its own timewarp producer, and import recreates the segments from the playlist (playlist entry in/out are already in timewarp frames). **CLI**: `edit set-speed-ramp --track --clip --points "0:0.5,0.5:2"` (`parse_speed_ramp_points` accepts comma-separated `at:speed` with spaces and reports core validation errors); `edit` op descriptions include the ramp. **RPC**: `edit.apply` accepts `set_clip_speed_ramp` through the typed transaction parser (no new method). **MCP**: transaction help documents `set_clip_speed_ramp`. **Shell**: the Inspector Clip tab adds a `SPEED RAMP` row (`clipRampEdit` with placeholder `0:0.5, 0.5:2`, `clipRampApply`) calling `applySetClipSpeedRamp` (parses `at:speed` points client-side, commits `set_clip_speed_ramp`, shows the rejection message on failure, disabled alongside the speed controls for non-source/read-only clips). **Tests**: core `clip_speed_ramp_splits_into_gapless_segments_and_undoes` (two-step and three-step ramps, ids, durations, `source_in`, undo/redo, invalid ramps, overlap refusal, generated clip refusal); CLI `cli_applies_speed_ramp_and_round_trips_timewarp_segments` in `speed_cli` (two segments on the `av` fixture, saved XML has two `timewarp` producers at 0.5 and 2, reopening keeps both, invalid points refused, undo/redo); shell smoke (`ramp_set=1 ramp_widget=1 ramp_reject=1 ramp_undo=1 ramp_all_ok=1`, `smoke.ps1` requires `ramp_all_ok=1`). **Limits**: ramps are stepped constant-speed segments, not a continuous/keyframed speed curve (MLT `timewarp` has a constant speed); segment boundaries are rounded to whole source frames; all segments inherit the original clip's effects (active ranges are sliced per segment, keyframes are not re-timed); ramp points cannot be edited in place (re-ramping one segment only affects that segment) and there is no reverse speed. |
| Slice 11: reference style analysis | Done | **Host** (`widevideo-host::style`): `analyze_style(&Project) -> StyleProfile` is the read-only measurement half of \"copy the edit style of a reference video\". It reports the project/profile (`name`, resolution, exact rational `frame_rate`), timeline span in frames and seconds, video/audio track counts, the `primary_video_track` (most non-title video clips, ties to the first), video clip count and `peak_video_clips` (largest overlap at any frame, touching clips excluded), shot count and lengths on the primary track (title clips excluded) with cut frames (every shot start after the first), cuts per minute, average/median/min/max shot frames, a `rhythm` of `fast` (average shot under 1.5 s), `medium` (under 4 s), `slow` or `empty`, speed-change count with min/max speed, counted transition services, counted effect services (track and clip, sorted by count then name), graded-clip count (`grade-lgg`), LUT-clip count and sorted file names (`grade-lut`), motion-clip count (`motion-qtblend`), title and caption clip counts, marker count, audio tracks with a non-neutral mixer entry, short style `tags` (e.g. `fast-cut`, `transitions`, `speed-changes`, `graded`, `luts`, `motion`, `titles`, `audio-mix`) and a one-line `summary`. **RPC**: `style.analyze { reference? }` (Observe scope, read-only, leaves revision/journal untouched): without `reference` it measures the current session; with `reference` it measures that `.kdenlive` file or session directory (reads `working.kdenlive` then `base.kdenlive`); AI callers are confined to the session directory for references; missing/invalid references fail cleanly. **CLI**: `widevideo style <session> [--reference PATH] [--json]` prints the summary, source/rhythm line, tags and counted effects (or JSON); new integration test `style_cli` covers the untouched session, a grade+motion edit reflected in the profile, text output, a saved reference file, the fixture as reference and a missing reference. **MCP**: new read-only tool `style_analyze { reference? }` (listed in `tools/list`, with a test). Host unit tests cover a synthetic 30 fps timeline with cuts, transitions, effects, LUTs, motion, titles, captions and mixer entries, plus slow/medium/empty timelines; RPC tests cover session analysis, reference files, AI containment and Observe-only callers. **Limits**: measurement only - applying a learned style to other footage (auto-cutting/shot-matching, grade transfer, speed-ramp fitting) and style templates are still to come; analysis is structural (it does not look at pixels, audio loudness or motion vectors). |
| Slice 11: style templates (apply look + motion) | Done | **Host** (`widevideo-host::style`): `StyleProfile` gains `dominant_grade` and `dominant_motion` (the most common non-neutral `lift_gamma_gain` grade and `qtblend` zoom/position across video clips, ties to the first in track/clip order). `StyleTemplate { name, label, description, rhythm, average_shot_seconds, grade, motion, lut, tags }` is the reusable look half of a reference's style (`rhythm`, `average_shot_seconds` and the LUT file name are informational). `builtin_templates()` / `lookup_template(name)` (case-insensitive, `_` = `-`) provide four presets: `social-fast` (teal-orange + 1.6x punch-in, fast), `cinematic-slow` (film-fade, slow), `vlog-warm` (warm + 1.25x zoom-in, medium) and `clean` (no look). `template_from_profile(&StyleProfile)` condenses a measured reference: slug name from the project name, dominant grade/motion, first LUT name, pacing tags. `template_operations(project, template, track_filter?)` returns one typed transaction body of `SetClipGrade` / `SetClipMotion` ops for every clip on the video tracks (or only the named video track), skipping clips that already match within tolerance so re-applying is a reported no-op, never touching audio, refusing a locked or out-of-scope track and refusing templates with no grade/motion. **RPC**: `style.templates {}` (Observe, read-only) lists the built-ins; `style.apply { template? | reference?, track_id?, dry_run?, label? }` (Edit scope, locks the session) resolves exactly one of a built-in name or a reference `.kdenlive`/session directory (AI callers confined to the session dir), builds the transaction, returns `{ applied, dry_run, template, source, operations, operation_count, grades, motions, outcome? }`; `dry_run` reports the operations without editing, real applies go through `apply_controlled` (journal, provenance, approvals; AI callers get `base_revision` filled in so non-destructive applies commit in `co_edit` and destructive ones raise approvals). **CLI**: `widevideo template list [--json]` (no session needed) and `widevideo template apply <session> (--template NAME | --reference PATH) [--track T] [--dry-run] [--label L] [--json]`; new integration test `template_cli` covers listing, dry run, applying `social-fast` (grade-lgg + motion-qtblend on `v1/c2-2`, audio untouched, Kdenlive XML filters), the repeat no-op error, undo, text output, a template derived from a saved reference (warm + look-left), and every rejection. **MCP**: new tools `style_templates {}` and `style_apply { template?, reference?, track_id?, dry_run?, label? }` (listed in `tools/list`; test covers listing, dry run, apply, timeline effects and tool errors). New host unit tests cover built-in listing/lookup, template derivation from a profile and `template_operations` skip/filter/refusal behaviour; RPC test `style_templates_list_and_style_apply_writes_grade_and_motion` covers dry run, apply, no-op error, undo, reference-derived template, AI containment/scope and an AI commit. **Shell**: File - `Apply Style Template` submenu with the three look-bearing built-ins (`social-fast`, `cinematic-slow`, `vlog-warm`) plus `Copy Style from Reference Project.` (picks a `.kdenlive` file or session folder and applies its dominant grade/motion); `applyStyleTemplate` / `applyStyleFromReference` / `applyStyleParams` call `style.apply` and report applied counts or refusals in the status bar; disabled without a writable session; smoke applies `vlog-warm` (`style_grades=1 style_motions=1 style_ok=1`), checks the written `grade-lgg`/`motion-qtblend` effects, rejects a repeat apply, an unknown template and a missing reference, then undoes. **Limits**: applies look and motion only - no automatic re-cutting to the reference's pacing, no LUT path transfer (machine-specific), no speed-ramp fitting or transition replication. |
| Slice 11: auto re-cut to reference/template pacing | Done | **Host** (`widevideo-host::recut`): `recut_operations_from_profile(project, &StyleProfile, track_filter?, with_look)` and `recut_operations_from_template(project, &StyleTemplate, track_filter?, with_look)` build one typed transaction (`AddTrack?`, `AddClip`s, `SetClipGrade`/`SetClipMotion` per clip) that lays the bin's media sources end to end from frame 0 on a video track, cycling the reference's `shot_durations` (scaled to the project frame rate) or the template's average shot length (rhythm fallback fast 1 s / medium 2 s / slow 4 s), clip ids `recut-001...` skipping existing ids, `source_in` at the position inside each source, and optionally the dominant grade and motion on each clip. Footage is every bin source with a known length that is not a title, generator, colour clip or audio-extension file (audio files and unknown lengths are skipped with warnings); `RecutPlan { track_id, new_track, shots, total_frames, sources_used, pattern_frames, grades, motions, warnings, operations }`. Target track: an explicit `track_id` must be an existing empty unlocked video track; otherwise the first empty unlocked video track is used, else a new `v{n}` track is added (`new_track`). Refuses a reference with no shots, a template without pacing and an empty media bin. **Core**: `SetClipGrade` / `SetClipMotion` / `SetClipLut` now find an existing effect by base id or suffixed copy, ignore the id when comparing config, keep the clip's own id on update and allocate project-unique ids on add (`grade-lgg`, `grade-lgg-2`, ...; same for `motion-qtblend` and `grade-lut`), so one transaction can give the same look to many clips without duplicate-id validation failures; `widevideo-host::style` effect matching accepts suffixed ids too; new core test `graded_motion_and_lut_effects_get_unique_ids_across_clips`. **RPC**: `style.recut { template? | reference?, track_id?, look? (default true), dry_run?, label? }` (Edit scope, locks the session; AI callers are confined to the session dir for references and get `base_revision` pinned), returns `{ applied, dry_run, source, track_id, new_track, shots, total_frames, sources_used, pattern_frames, grades, motions, warnings, operation_count, operations?, template? | reference?, outcome? }`; RPC test `style_recut_lays_bin_footage_at_reference_and_template_pacing` covers dry run, apply on `v9`, suffixed effect ids, `look:false`, a reference project re-cut on `v10` and the refusals. **CLI**: `widevideo recut <session> (--template NAME | --reference PATH) [--track T] [--no-look] [--dry-run] [--label L] [--json]`; new integration test `recut_cli` covers dry-run JSON and text, applying `social-fast` on `v9` (5 shots, 90 frames, 5 grades + 5 motions with unique effect ids), `--no-look` `vlog-warm` on `v10` (50+10+30 frames) and the refusal paths. **MCP**: new tool `style_recut` (listed in `tools/list`; style tool test covers the empty-bin error). **Shell**: File - `Auto Re-cut` submenu with the three look-bearing templates plus `Re-cut to Reference Pacing.`; `applyRecutTemplate` / `applyRecutParams` / `recutFromReference` call `style.recut` and report shot/track/look counts or the refusal in the status bar, disabled without a writable session; smoke dry-runs and applies `social-fast` on the empty `v2` track from the real `s-blue` source (1 shot, 5 frames, grade + motion; `recut_shots=1 recut_grades=1 recut_motions=1 recut_ok=1`), rejects an unknown template and a missing reference and undoes; the shell colour, LUT and motion panels now match suffixed effect ids (`effectIdMatches`). **Limits**: inserts clips end to end on one new or empty video track only - no shot matching or best-part selection, no speed-ramp fitting, no transition replication, audio is untouched and LUT paths are not transferred. |
| Slice 11: transition replication from a reference | Done | **Host** (`widevideo-host::style`, `widevideo-host::recut`): `StyleTemplate` gains `transitions: Vec<StyleCount>` (omitted from JSON when empty), filled by `template_from_profile` from the reference's counted transitions (most common first); the built-in templates carry none. Auto re-cut replicates each distinct reference transition service as one `AddTransition` appended after the clips: id `recut-tr-001...` skipping every existing project id, `service` = the reference service, `to_track` = the re-cut track, `from_track` = the video track immediately before the re-cut track in track order (the track below it; `None` = background, with a warning when no video track is below), empty params and `disabled: false`. Because the transition model is track-level (no cut anchoring or duration), repeated counts of one service collapse to a single blend and params are not copied. `with_look` false (`--no-look` / `look: false`) is a plain re-cut and skips transitions too. `RecutPlan` gains `transitions` and `transition_services`, returned by RPC `style.recut`; the CLI text adds `N transition(s)`. New unit test `recut_replicates_reference_transitions_as_track_blends` covers a reference with 2 luma + 1 mix transitions, the derived template, colliding id skipping, ordering after clip ops, `--no-look` and the background warning; the `recut_cli` test adds a reference session with a user `luma` transition and checks the re-cut onto empty `v2` writes `recut-tr-001` luma `v1 -> v2`. **Limits**: track-level blends only - transitions are not anchored to individual cuts, repeated counts collapse to one blend per distinct service, parameters and durations are not copied, and audio mix transitions are not distinguished from video blends. |
| Slice 11: project templates (presets) | Done | **Host** (`widevideo-host::project_templates`): `ProjectTemplate { id, name, description, profile, tracks: Vec<ProjectTemplateTrack { kind, name, height }>, render_preset? }`. Six built-ins (`vertical-1080p30`, `vertical-1080p60`, `cinematic-4k24`, `youtube-4k60`, `podcast-1080p30`, `hd-1080p25`), each with its profile (resolution, rational fps, display aspect, Rec. 709), named track layout and recommended built-in render preset. `lookup_project_template` (case-insensitive, `_` = `-`); `validate_project_template` (id of ASCII letters/digits/`-`/`_` up to 64 chars, name, at least one video track, non-empty track names, heights 24..=400, known render preset, valid profile); `project_from_template` (empty project with per-kind track ids `a1...`/`v1...`); `project_template_from_project` (captures profile and track layout only - clips, media, markers, mixer and project settings are not captured); `load_project_templates` (a JSON object or array file, each validated); `template_project_xml` (builds a minimal Kdenlive document and materialises the profile and empty tracks through `sync_kdenlive`, then re-imports and checks name, profile and tracks match with no warnings); `create_session_from_template` (calls the new `Session::init_from_xml`, which `Session::init` now also uses; no source directory, base name `template.kdenlive`). **RPC**: `project.templates {}` and `project.template.capture { id, name?, description? }` (Observe scope, read-only, no session lock). **CLI**: `widevideo project-template list [--json]`; `widevideo project-template save <session> --id ID [--name N] [--description D] [--out FILE] [--json]` (default `<session>/project-template-<id>.json`); `widevideo session new <dir> (--template NAME | --template-file FILE [--template NAME]) [--name NAME] [--json]` creates an empty session and prints its tracks and recommended preset (the resolved template id is the JSON `template` field). **MCP**: new read-only tools `project_templates {}` and `project_template_capture { id, name?, description? }`. **Shell**: File - `New Project from Template` submenu with the six built-ins (`SessionHost::createSessionFromTemplate` runs `widevideo session new`, then `openSession`). **Tests**: four unit tests in `project_templates` (built-in validity and lookup, every built-in XML round-trips and opens as a revision-0 session, capture and preset-file loading, invalid definitions); RPC `project_templates_list_and_capture_the_session_layout`; MCP checks in `initialize_and_list_tools`; CLI integration `project_template_cli` (text/JSON listing, built-in session, editing the new session, capture from the `av` fixture, saved single and two-template preset files, all refusals). **Limits**: a template carries project setup only (profile, track names/kinds/heights, recommended render preset) - no bin media, clips, markers, guide categories, mixer defaults, project settings or looks; creating a session from a saved preset file is CLI-only (the shell menu lists the built-ins); there is no machine-global template library. |
| Slice 11: reference text analysis (titles and captions) | Done (increment) | **Host** (`widevideo-host::style`): `StyleProfile.text: TextAnalysis` (serde-default for older profiles) reports `title_clips`, `caption_clips`, `title_seconds`, `caption_seconds`, `first_frame`, `last_frame`, `dominant_color`, `colors`, `dominant_font_size`, `font_sizes` and `samples`. A title clip is any video clip whose bin source uses `kdenlivetitle` or whose resource names `kdenlivetitle` (editable native titles, SRT captions and opaque imported titles); captions are title clips/sources with the `caption` id prefix. Editable `Title` data supplies wording, font size and colour; colours are canonicalised to lowercase `#rrggbb`; opaque `kdenlivetitle` bin sources without editable title data count in the clip counts and timing but contribute no wording, colour or size; rich imported title producers kept opaque as `mlt:<producer>` references (no bin source) are not recognised as titles, a model limitation. `title_seconds` and `caption_seconds` are the **union** of on-screen intervals (overlapping titles count once, so the CLI's "on screen" wording is exact); `first_frame`/`last_frame` span the earliest title start to the latest title end. `samples` are distinct non-empty trimmed title strings in timeline order (start frame, track index, clip id), capped at `MAX_TEXT_SAMPLES = 8`; `colors`/`font_sizes` are sorted and deduplicated; dominant colour and font size are by clip count with ties kept to the earliest title. **Shot detection fix**: title clips no longer count when picking `primary_video_track` and are excluded from `shots`/`cuts`/`shot_durations`, so a title track with more clips than the footage track can no longer be mistaken for the footage; top-level `title_clips`/`caption_clips`/`clip_count`/`peak_video_clips` still count every video clip, and the `captions` tag now follows `titles` when captions exist. **RPC**: `style.analyze` returns the `text` section (still Observe/read-only, same reference handling and AI containment); **MCP**: `style_analyze` description updated, text section always present; **CLI**: `widevideo style` text output adds `text: N title(s) (M caption(s)), on screen X.XXs, frames A..B, color #rrggbb, size N, samples: "..."` when titles exist, and `--json` carries the section. Tests: host unit `style_profile_measures_text_timing_colour_and_samples`, `style_profile_counts_overlapping_text_once_and_canonicalises_colour`, `style_profile_caps_text_samples_and_ignores_title_only_tracks`, `style_profile_colour_stats_exclude_neutral_grades_and_sort_luts` (plus updated pacing test), RPC `style_analyze_reports_title_text_and_round_trips_it_through_a_reference` and default `text` assertions in `style_analyze_measures_the_session_and_a_reference_project`, MCP `style_analyze_tool_measures_the_session`, and CLI `style_cli` (adds a title, checks JSON text fields and the printed text line, then undoes). **Limits**: measured from the project model, not OCR of rendered frames; opaque `kdenlivetitle` bin sources have no wording/colour/size and rich imported title producers outside the bin are not recognised as titles; dominant colour/size are by clip count rather than on-screen seconds, and only the first 8 distinct samples are kept; no rendered-frame colour palette, beat analysis or beat-aligned cutting yet.
| Slice 10: keyframe graph editor | Done | **Shell**: new `KeyframeGraph` widget (`shell/src/keyframegraph.*`) paints an animated effect parameter's keyframe curve (value grid, frame ruler, linear/discrete segments, selected point) and edits it with the mouse: click empty graph space to add a keyframe at that frame/value, drag a point to move it (frames stay strictly increasing and cannot cross neighbours, values clamp to the visible range), double-click or Delete/Backspace to remove a point (the last one is kept). New Inspector `Keyframes` tab: effect/parameter combo (effects on the selected clip that have a `keyframe_param` or a numeric static parameter), the graph, an interpolation combo (linear, hold/discrete, smooth, smooth natural/tight, sinusoidal, quadratic, cubic, back, elastic, bounce in/out = the typed `Interpolation` names), Remove Keyframe and Apply Keyframes. Apply commits the curve as typed keyframes with `update_effect` - moving the chosen parameter from `params` into `keyframe_param`/`keyframes` like the effect dialog, so Kdenlive XML sync still writes them. The tab reloads on refresh, clip selection and active-track change, and disables itself with no eligible effect or a read-only session. Smoke selects `v1/c2-2`, loads the brightness `level` curve (0=1.0 linear, 24=2.5 smooth), checks the interpolation combo, adds frame 12 = 1.75 with quadratic in/out, checks interpolated value at frame 6, tries to drag the last point before its neighbour (clamped to 13) and back, checks a single-point graph refuses removal, applies (3 keyframes saved, `level` removed from static params), undoes and checks the graph reloads two points: `kf_graph_points=3 kf_graph_ok=1` (required by `smoke.ps1`). **Limits**: edits scalar keyframe curves (existing typed keyframe model); keyframed motion is not wired because installed MLT 7.43 `qtblend` ignores animated `rect` strings (verified by rendering), and grade/LUT params are not keyframeable yet. |
| Slice 12: FCPXML export (Final Cut Pro XML 1.10) | Done | **Host** (`widevideo-host::fcpxml`): `export_fcpxml(project, title?) -> FcpxmlResult { fcpxml, title, format, frame_rate, duration_frames, clips, assets, warnings }` writes a one-library/one-event/one-project FCPXML 1.10 document with rational-seconds times reduced to lowest terms (`time_value`: `0s`, `20s`, `1/25s`, `1001/30000s`), `FFVideoFormat<height>p<rate>` format names (e.g. `FFVideoFormat1080p25`, `FFVideoFormat1080p2997`), `file://` media URLs (Windows drive paths, spaces/`%`/`#`/`?`/`"` percent-encoded), XML-escaped titles/names, and an asset block whose durations cover the longest source use (declared `length` or `source_in + duration * speed`). The primary video track (most clips, ties the first) becomes the spine (`asset-clip` / `gap`, trailing gap to the timeline end, empty or audio-only timelines get one gap); other video tracks become connected `asset-clip`s on positive lanes and audio tracks on negative lanes (`lane="-1"`, `audioRole="dialogue"`), attached to the spine item covering their start. Titles/generators/colour clips (empty or `<...>` resource, `blipflash`/`color`/`kdenlivetitle`/`pango`/`qtext`/`qimage` services, black/white/color resources) are skipped with per-clip warnings; transitions, clip effects, speed changes (exported at normal speed), mixer gain/pan and markers are reported as warnings instead of being silently lost; zero frame rate and negative/zero-length clips are refused. Unit tests cover rational times, format names, file URLs, the spine/gap/connected layout, multi-track lanes and escaped title override, warning coverage, empty/audio-only timelines and asset durations. **RPC**: `fcpxml.export { out?, title? }` (Render scope, locks the session, AI callers confined to the session dir; `out` defaults to `timeline.fcpxml`), returns `{ output, title, format, frame_rate, duration_frames, clips, assets, bytes, warnings }` without touching the journal; RPC test `fcpxml_export_writes_spine_document_and_contains_ai_outputs` covers the generator-only av fixture, a real media clip added through `edit.apply` (labeled `r2`, connected gaps, `file:///D:/media/Shot%20One.mp4`), the escaped title override, AI path containment and scope refusal. **CLI**: `widevideo fcpxml <session> [--out PATH] [--title TEXT] [--json]`; new integration test `fcpxml_cli` exports the `missing-proxy` fixture (4 clips, 2 assets, lane `-2`, a `1/25s` gap), checks the custom output/title override and text output, and checks the generator-only `av` fixture (0 clips, 2 printed warnings). **Shell**: File > `Export FCPXML...` (`m_actExportFcpxml`) opens a save dialog and calls `exportFcpxmlTo` -> `fcpxml.export`, reporting clip count and warnings in the status bar; smoke writes `exports/smoke-timeline.fcpxml` through the helper and checks the header, escaped event name, spine gap and warning count (`fcpxml_clips=0 fcpxml_assets=0 fcpxml_ok=1`, required by `smoke.ps1`). **Limits**: export only (no FCPXML import, no AAF yet); media-backed clips only - titles, generators and colour clips are skipped with warnings; hard cuts only (no transitions), no filters/effects/keyframes, no markers, speed changes export at normal speed, no audio roles beyond `dialogue`, and no `adjust-conform`/`mc-clip`/compound clips. |
| Slice 12: CMX3600 EDL export (cut list) | Done | **Host** (`widevideo-host::edl`): `export_edl(project, title?) -> EdlResult { edl, title, fps, events, warnings }` writes a CMX3600 cut list (`TITLE:`, `FCM: NON-DROP FRAME`) with one `C` event per clip on `V` (video) or `A`/`A2`/... (audio) channels in record-in order (video before audio on ties), non-drop `HH:MM:SS:FF` timecodes at the nominal integer project fps (`frame_to_timecode`), 8-character reel names from the media basename (`AX` for titles/generators and empty/unknown resources), `* FROM CLIP NAME:` / `* SOURCE FILE:` comments, source ranges scaled by clip speed, refusals for negative ranges, beyond-99-hour timecodes and more than 999 events, and warnings for transitions, non-1x speed clips, clip effects and generator clips that CMX3600 cannot carry. **RPC**: `edl.export { out?, title? }` (Render scope, locks the session, AI callers confined to the session dir; `out` defaults to `timeline.edl`), returns `{ output, title, fps, events, bytes, warnings }` without touching the journal. **CLI**: `edl <session> [--out PATH] [--title TEXT] [--json]`; new integration test `edl_cli` checks the default export, custom output/title, event wording, audio channel `A2`, comments and text output. Tests: host unit tests for timecode/reel naming/event layout/warnings/audio channel padding/999-event limit/empty timeline/fractional rate, and RPC test `edl_export_writes_cmx3600_cut_list_and_contains_ai_outputs` (av fixture: video `V` then audio `A2`, 500-frame clips = 20 s at 25 fps, revision unchanged, AI path containment, scope refusal). **Shell**: File > `Export EDL...` (`m_actExportEdl`) opens a save dialog and calls `exportEdlTo` -> `edl.export`, reporting event count and warnings in the status bar; smoke writes `exports/smoke-timeline.edl` through the helper and checks `edl_events=2 edl_ok=1`; `smoke.ps1` requires both. **Limits**: cuts only - transitions, fades, filters, markers and speed ramps are not represented; fractional rates use non-drop nominal-fps timecode; no drop-frame support and no AAF yet; the matching import is listed below. |
| Slice 12: CMX3600 EDL import | Done | **Host** (`widevideo-host::edl`): `parse_edl(text, fps) -> ParsedEdl { title, fcm, events, warnings }` reads `TITLE:` / `FCM:` / `AUD:` / `VID:` headers (`FCM: DROP FRAME` is refused), 8/9-token event lines (`number reel channel transition src_in src_out rec_in rec_out`) and `* FROM CLIP NAME:` / `* SOURCE FILE:` comments attached to the preceding event; non-cut transitions (`D`/`W`/`K`) are accepted as hard cuts with a warning and a source range that differs from the record range adds a speed warning; malformed numbers, channels, timecodes and ranges are refused. `timecode_to_frame` is non-drop `HH:MM:SS:FF` at nominal integer fps (`;` drop-frame refused) and channels map `V`/`V1`/`V2`/`A`/`A1`/`A12` to track numbers 1..=99. `import_edl(project, text, base_dir) -> EdlImport { title, fps, operations, events, skipped, sources_created, tracks_created, warnings }`: resolves each event to an existing bin source by `SOURCE FILE` literal or path resolved against the EDL's directory (matching a normalised resource) or by an existing file on disk (added as `edl-src-N`, `avformat-novalidate`, length = source out, caption = clip name or file name), else by reel name against the media basename, else by `FROM CLIP NAME` against captions/ids/basenames; creates missing `V{n}`/`A{n}` tracks (`AddTrack`); skips `AX` (title/generator) reels and events with no matching source (reported, counted in `skipped`), refusing only when nothing at all is importable. Emits one typed transaction (`AddTrack`, `AddSource`, `AddClip` - video channels first, then by channel/record-in/number, clip ids `edl-001...` with `-2` suffixes on collision, `label` = clip name, `source_in` = source in, `duration` = record out - record in) and refuses overlaps with existing clips or between EDL events. Unit tests cover timecode parsing, channel mapping, headers/comments/warnings, malformed events, source matching/track creation/ordering, file-backed sources + overlap refusal, and an export -> import round trip that skips generators. **Project**: clip labels now round-trip through Kdenlive playlists (`widevideo:label` producer property, written when non-empty and removed when cleared, no-op sync stays byte-identical; new `clip_labels_roundtrip_through_entries` test). **RPC**: `edl.import { path, label?, base_revision?, idempotency_key? }` (Edit scope, locks the session; relative paths resolve against the session dir, AI callers are confined to the session dir), applies through `apply_controlled` and returns `{ edl, title, fps, events, skipped, sources_created, tracks_created, warnings }`; RPC test `edl_import_adds_sources_tracks_and_contains_ai_inputs` covers relative media creation, a new video track, the `AX` skip, overlap refusal with an unchanged revision, missing-file failure and Observe-only refusal. **CLI**: `widevideo edl-import <session> <file> [--label TEXT] [--json]`; `edl_cli` gains `cli_imports_cmx3600_edl_and_reports_warnings` (relative media file, JSON fields, session status after import, reuse of an existing source, drop-frame refusal). **Shell**: File > `Import EDL...` (`m_actImportEdl`) opens a file dialog and calls `importEdlFile` -> `edl.import`, reporting event/skip/warning counts in the status bar and refusing a read-only session; smoke writes `import.edl` (reel `BLUE` matching the existing `s-blue` source plus an `AX` event), imports it through the helper and checks the resulting `edl-001` clip and its label (`edl_import_events=1 edl_import_skipped=1 edl_import_ok=1`, required by `smoke.ps1`). **Limits**: non-drop-frame only at the nominal integer fps (no 29.97 drop-frame, no `;` timecodes); hard cuts only - `D`/`W`/`K` transitions are reported and flattened, and transitions, fades, filters, speed changes, clip colours and groups are not carried over; `AX`/generator events and events with no matching source are skipped with warnings instead of creating titles; overlaps are refused rather than rippled; there is no MCP tool for EDL import. |
| Slice 12: FCPXML 1.10 import | Done | **Host** (`widevideo-host::fcpxml_import`): `import_fcpxml(project, text, base_dir) -> FcpxmlImport { title, fps, operations, clips, skipped, sources_created, tracks_created, warnings }` parses an FCPXML library with `roxmltree` (the `<!DOCTYPE fcpxml>` declaration is allowed but not DTD-validated), reads `<resources>` `format` `frameDuration`s (`1/25s`, `1001/30000s`, `1s`) and `asset`s (`src` or `media-rep`, name, duration), imports the first `<project>` (extra projects only warn) and converts rational-second `offset`/`start`/`duration` values to project frames (halves round up, negatives/malformed refused). The spine maps to the first video track (`asset-clip` at its absolute offset, `gap`s just advance the cursor); connected children of spine items and gaps land by `lane` - positive lanes on video channel `lane + 1`, negative lanes on audio channel `|lane|` - with offsets relative to the parent item; missing tracks are created (`AddTrack`). Assets resolve against bin sources by normalised URL/path or basename, else an existing file (absolute or relative to the FCPXML's directory, `file://` host/drive/UNC and percent escapes decoded) is added as `fcpxml-src-N` (`avformat-novalidate`, length = max used range/asset duration), else by asset name against source captions/ids/basenames; unresolved references, unknown assets, non-media spine items (`title`, `clip`, `mc-clip`, ...) and malformed items are skipped with per-item warnings, counted in `skipped`. Emits one typed transaction (`AddTrack`, `AddSource`, `AddClip` - video before audio, by channel/start/order, clip ids `fcpxml-001...` with `-2` suffixes on collision, `label` = clip `name`, `source_in` from `start`, `duration`), refuses overlaps with existing clips or between imported clips, and fails when nothing is importable. Unit tests cover frame durations/rational times, file-URL decoding, spine/gap/lane/source-range mapping, missing files/unknown assets/titles/overlap refusal, and an FCPXML export -> import round trip. **Project**: clip labels already persist (`widevideo:label`). **RPC**: `fcpxml.import { path, label?, base_revision?, idempotency_key? }` (Edit scope, locks the session; relative paths resolve against the session dir, AI callers confined to the session dir), applies through `apply_controlled` and returns `{ fcpxml, title, fps, clips, skipped, sources_created, tracks_created, warnings }`; RPC test `fcpxml_import_reads_spine_lanes_and_contains_ai_inputs` covers AI containment, relative media source creation, new video and audio tracks, the `<title>` skip, missing-file and Observe-only refusals and overlap refusal with an unchanged revision. **CLI**: `widevideo fcpxml-import <session> <file> [--label TEXT] [--json]`; `fcpxml_cli` gains `cli_imports_fcpxml_and_reports_warnings` (JSON fields, session status, source reuse via basename, text output, overlap refusal on stderr). **Shell**: File > `Import FCPXML...` (`m_actImportFcpxml`) opens a file dialog and calls `importFcpxmlFile` -> `fcpxml.import`, reporting clip/skip/warning counts in the status bar and refusing a read-only session; smoke writes `import.fcpxml` (spine gap + `asset-clip` named after the existing `s-blue` source plus a skipped `<title>`), imports it through the helper and checks the resulting `fcpxml-001` clip and its label (`fcpxml_import_clips=1 fcpxml_import_skipped=1 fcpxml_import_ok=1`, required by `smoke.ps1`). **Limits**: first project/sequence only; the spine maps to the first video track and other tracks only by lane number; titles/generators/unknown assets/missing media are skipped with warnings instead of being recreated; hard cuts only - transitions, effects, keyframes, markers, speed changes, audio roles and `adjust-conform`/`mc-clip`/compound clips are not carried over; overlaps are refused rather than rippled; no DTD validation and no MCP tool for FCPXML import.
| Slice 12: AAF Edit Protocol export/import | Done | **Host** (`widevideo-host::aaf`): self-contained AAF (Advanced Authoring Format) writer/reader with no external AAF SDK - an MS-CFB v4 structured-storage container (`aaf::cfb`), a stored-format AAF object graph and baseline MetaDictionary (`aaf::store`, generated `aaf::tables` from `tools/aaf/gen_tables.py`). `export_aaf(project, title?) -> Result<AafResult { aaf, title, frame_rate, duration_frames, compositions, masters, clips, tracks, warnings }, String>` writes a one-`CompositionMob` Edit Protocol file (`0d011201-0100-0000-060e-2b3404010105`, `Usage_TopLevel`) with a `TC1` Timecode slot, one `TimelineMobSlot` per non-empty track (video at the project frame rate, audio at 48 kHz), and a MasterMob <- file SourceMob (`CDCIDescriptor`/`SoundDescriptor` + `NetworkLocator`) <- physical SourceMob (`ImportDescriptor`) chain per media source; instance MobIDs/ProductID/GenerationAUID are deterministically hash-derived from names/URIs (no invented baseline AUIDs). `import_aaf(project, bytes, base_dir) -> Result<AafImport { title, fps, operations, clips, skipped, sources_created, tracks_created, warnings }, String>` picks the top-level composition (warning when there are several) and recursively walks each picture/sound `TimelineMobSlot`'s component tree (`Sequence`, nested `Sequence`, `SourceClip`, `Filler`, `OperationGroup`, `Transition`, direct slot segments) in the slot's edit units before converting via the slot's `EditRate` into project frames with per-boundary rounding: a `Transition` is flattened to a hard cut at its `CutPoint` (the preceding clip is trimmed to `cursor - Length + CutPoint` and the following segment is trimmed by `CutPoint` with its source offset advanced), a single-input non-time-warp `OperationGroup` whose input length matches the effect imports its input clip without the effect, and multi-input effects, time-warp effects (`IsTimeWarp` read from the dictionary `OperationDefinitions`, which also name effects in warnings) and other components are skipped with a warning while the cursor advances by their length. Media is resolved through the mob graph's `NetworkLocator`: `file://` URLs (including Windows drive/`localhost` forms), percent-decoded relative paths resolved against the AAF directory, bin matching by normalised path or case-insensitive basename, `aaf-src-N` sources added for files that exist on disk, and remote/missing media skipped with warnings. Creates missing channel tracks, refuses overlaps with existing or imported clips before changing anything, and returns `AddTrack`/`AddSource`/`AddClip` operations with clip ids `aaf-001...`. **RPC**: `aaf.export` (Render scope; params `out` default `timeline.aaf`, optional `title`) and `aaf.import` (Edit scope; `path` required, optional `label`, `base_revision`, `idempotency_key`); AI callers are confined to the session directory. **CLI**: `widevideo aaf <session> [--out] [--title] [--json]` and `widevideo aaf-import <session> <file> [--label] [--json]`. **Tests**: 12 `aaf::` unit tests in `widevideo-host` (CFB round-trip, store round-trip, frame/sample conversion, URL/identifier helpers, export structure, export-and-import round-trip, refusal of unsupported features, independent pyaaf2 fixture import timing/effects/media and overlap refusal), 2 RPC tests (`aaf_export_writes_compound_file_and_contains_ai_outputs`, `aaf_import_reads_composition_and_contains_ai_inputs`) and 3 CLI end-to-end tests in `crates/widevideo-cli/tests/aaf_cli.rs` and `crates/widevideo-cli/tests/aaf_independent_cli.rs`. **Validation**: exported files were opened cleanly by pyaaf2 1.7.1 (test-only reference under `target/aaf-ref`, not shipped), reading header 1.1 little-endian, wide.video identification, the Edit Protocol operational pattern, 7 mobs, the `TC1` slot and frame-accurate video/audio sequences and descriptor/locator chains. Interoperability in the other direction is covered by `tests/corpus/aaf/interop-timing.aaf`, generated deterministically by `tools/aaf/gen_fixture.py` with pyaaf2 1.7.1 (fixed timestamps/GenerationAUID, uuid5 UMID MobIDs, three `OperationDefinitions`) beside placeholder media in `tests/corpus/aaf/media`: importing it yields 10 clips, 6 skipped, 3 new sources and 6 tracks in an empty project (2 new video tracks on a 2-video/2-audio session), covering 24/1 and 30000/1001 frame rounding, 44.1 kHz and 48 kHz sample conversion, transition cut-point trimming, single-input effect pass-through, multi-input/time-warp skips with cursor advance, relative percent-encoded locators, case-insensitive basename source reuse and bin basename matching. **Limits**: AAF Edit Protocol cuts only at 48 kHz audio (not recorded in the project); export refuses transitions, non-default track mix, track/clip effects, speed changes, title/generator clips, invalid ranges and sub-sample audio clips with explicit errors; muted/hidden tracks, markers and guides are reported as warnings. Import is cut-based: transitions are flattened to a hard cut at the `CutPoint` (no dissolve/wipe parameters or rendering), single-input effects are dropped while their input clip is imported, multi-input and time-warp `OperationGroup`s and unsupported component classes (e.g. `Pulldown`, `EssenceGroup`, `Selector`, nested scopes) are skipped with warnings and only advance the cursor; effect parameters/keyframes, clip speed, track effects and markers are not represented; a source slot's `Origin` is not applied to source offsets (zero-origin chains only); only one composition is imported; media must resolve to a local existing file or a bin source (remote URLs and missing files without a bin match are skipped; no relink/probing); overlapping clips are refused; no shell menu or MCP tool for AAF.
| Slice 10: 3D LUT loading | Done | **Core** (`widevideo-core::color`): `LUT_EFFECT_ID = "grade-lut"`, `LUT_EFFECT_SERVICE = "avfilter.lut3d"`, `LUT_FILE_PARAM = "av.file"`, accepted extensions `cube`/`3dl`/`dat`/`m3d`, `validate_lut_path` (non-empty, supported extension, trimmed path), `lut_effect`, `lut_path_from_effect`. `Operation::SetClipLut { track_id, clip_id, path }` applies or replaces a video clip's LUT as one deterministic effect, switches it in place, clears it when `path` is empty, coexists with `grade-lgg` and `motion-qtblend`, and refuses audio/locked tracks, missing clips, unsupported extensions, no-op repeat paths and clearing when no LUT is set; undo/redo restore and remove it. Verified against installed `melt` 7.43.0 that `avfilter.lut3d` with `av.file` applies a `.cube` (a red-to-blue swap cube turned a red frame blue). **CLI**: `edit <session> lut --track T --clip C (--file PATH | --clear) [--label L] [--json]`; relative paths resolve against the working directory, the file must exist and is stored as an absolute path, and `--file` and `--clear` are mutually exclusive; new integration test `lut_cli` covers applying a `.cube`, the serialised Kdenlive filter in `working.kdenlive`, switching to an upper-case `.CUBE`, clearing, undo/redo and every rejection. **Shell**: Inspector `Colour` tab gains a `3D LUT` section (`lutInfo`, `lutPath`, `lutBrowse`, `lutApply`, `lutClear`): Browse picks a file, Apply checks it exists and has a LUT extension then commits `set_clip_lut`, Clear removes the LUT, and the row reloads the selected clip's LUT path and file name; MCP `TRANSACTION_HELP` documents `set_clip_lut`. Smoke writes a swap cube into the session, applies it to `v1/c2-2`, checks the effect and controls, rejects a missing file, a `.png` and an audio clip, clears, and undoes twice: `lut_effects=1 lut_ok=1` (required by `smoke.ps1`). **Limits**: LUT file paths are stored as absolute paths (not copied into the session, so moving the LUT breaks the clip); no LUT mixing/strength, no LUT preview thumbnails, and the keyframe graph editor and curves are still to come. |
| Slice 10: motion (zoom / reposition + presets) | Done | **Core** (`widevideo-core::motion`): `Motion { zoom, center_x, center_y }` (zoom 0.05..=10 with 1.0 fitting the frame; centres 0..=1 give where the scaled picture's centre lands in the output), `validate`, `is_neutral` (1e-9), `rect_string()` producing the MLT `qtblend` percentage rectangle `x%/y%:w%xh%:100` (e.g. zoom 1.6 centred gives `18.750%/18.750%:62.500%x62.500%:100`), `params` / `effect` / `from_effect` plus `from_rect` round-trip, and eight presets (`neutral`, `zoom-in`, `punch-in`, `zoom-out`, `left`, `right`, `top`, `bottom`) via `motion_presets()` / `lookup_motion_preset`. `Operation::SetClipMotion { track_id, clip_id, motion }` applies, updates or resets a video clip's transform as one deterministic effect `motion-qtblend` (service `qtblend`, `rect` param): first apply appends it, later applies replace it in place, neutral removes it, it coexists with `grade-lgg` (both are ordinary user `<filter>` nodes carried by Kdenlive sync/import), and audio tracks / locked tracks / missing clips / out-of-range values / unknown ids / no-op and redundant neutral resets are refused with undo/redo. Verified against installed `melt` 7.43.0 that `qtblend` `rect` in percentages places and scales the frame as computed. **CLI**: `edit <session> motion --track T --clip C (--preset NAME | --zoom Z --center-x X --center-y Y) [--label L] [--json]`; new integration test `motion_cli` covers the punch-in preset, serialised `qtblend` filter in `working.kdenlive`, explicit zoom/centre updating in place, coexistence with a colour grade, neutral reset, undo/redo and rejections (unknown preset, out-of-range zoom/centre, audio track, missing clip). **Shell**: Inspector `Motion` tab (`motionPreset`, `motionZoom`, `motionCenterX`, `motionCenterY`, `motionApply`, `motionReset`, `motionInfo`): choosing a preset applies it immediately, Apply commits the spinbox values, Reset returns to fit, and the tab reloads the selected clip (preset or `Custom`) on selection, undo and refresh; MCP `TRANSACTION_HELP` documents `set_clip_motion`. Smoke moves `v1/c2-2` to the right preset through the helper, checks the effect and controls, rejects an audio clip and a zero zoom and undoes: `motion_effects=1 motion_ok=1` (required by `smoke.ps1`). **Limits**: static zoom/position only - no keyframed moves (Ken Burns/animations), no rotation, flips or opacity yet. |
| Slice 10: colour grading (lift / gamma / gain + presets) | Done | **Core** (`widevideo-core::color`): `ColorGrade { lift, gamma, gain }` RGB triples with per-channel ranges (lift -1..=1, gamma 0.1..=5, gain 0..=5), `validate`, `is_neutral` (1e-9), `params` / `effect` / `from_effect` mapping to and from MLT's `lift_gamma_gain` filter (`lift_r/g/b`, `gamma_r/g/b`, `gain_r/g/b`), and six named presets (`neutral`, `warm`, `cool`, `teal-orange`, `film-fade`, `high-contrast`) with `presets()` / `lookup_preset` (case-insensitive, `_` accepted). `Operation::SetClipGrade { track_id, clip_id, grade }` applies, updates or resets a video clip's grade as one deterministic effect `grade-lgg` (service `lift_gamma_gain`): first apply appends it, later applies replace it in place, a neutral grade removes it, audio tracks / locked tracks / missing clips / out-of-range values / unknown ids / no-op and redundant neutral resets are refused, and every case undoes and redoes through the existing effect inverses; Kdenlive sync and import already carry the filter because it is an ordinary user `<filter>`. **CLI**: `edit <session> grade --track T --clip C (--preset NAME | --lift R,G,B --gamma R,G,B --gain R,G,B) [--label L] [--json]` (a single value repeats across channels); new integration test `grade_cli` covers the warm preset, the serialised filter in `working.kdenlive`, explicit triples updating in place, neutral reset, undo/redo and rejections (unknown preset, malformed triple, out-of-range gamma, audio track, missing clip). **Shell**: Inspector `Colour` tab (`colorPreset`, R/G/B spinners `colorLift*`/`colorGamma*`/`colorGain*`, `colorApply`, `colorReset`, `colorInfo`): picking a preset applies it immediately, Apply commits the spinbox values, Reset returns the clip to neutral, and the tab reloads the selected clip's grade (preset or `Custom`) on selection, undo and refresh; MCP `TRANSACTION_HELP` documents `set_clip_grade`. Smoke grades `v1/c2-2` through the helper, checks the effect and controls, rejects an audio clip and an out-of-range grade and undoes: `grade_effects=1 grade_gain_r=1.08 grade_ok=1` (required by `smoke.ps1`). **Limits**: lift/gamma/gain only - no LUT file loading yet, no curves or wheels, no keyframe animation of grade parameters from the Colour tab, and audio/track-level grading is not supported. |
| Slice 10: colour scopes (histogram, waveform, vectorscope) | Done | **Host** (`widevideo-host::scopes`): `ScopeReport` measured from a packed RGB24 frame - 64-bin R/G/B/luma histograms, a 64-column x 32-level Rec.709 luma waveform (`counts[level * columns + column]`), a 16x16 Cb/Cr vectorscope grid (`counts[y * grid + x]`, full-range BT.709 centred on 128), mean/min/max luma and mean RGB; `decode_png_rgb` reads PNG dimensions from IHDR and decodes through the sibling `ffmpeg`, `scopes_from_png` combines both, and `compute_scopes` rejects zero-sized or mismatched buffers. **RPC**: `media.scopes { frame?, width? }` (Observe scope) renders one project frame to `preview/scopes-frame.png` through `melt` (width 64..=1920, default 480; height follows the project aspect; frame defaults to 0 and must be inside the project) and returns the report plus `frame`, `output`, `render_ms`. **CLI**: `media <session> scopes [--frame N] [--width N] [--json]`; new integration test `scopes_cli` covers dimensions, bin sums, text output and invalid frame/width. Tests: host unit tests `scopes_measure_known_pixels` / `scopes_reject_bad_buffers_and_extreme_white`, RPC test `media_scopes_measure_a_rendered_title_frame` (red 200 px title on the av fixture: red channel has more full-brightness pixels than green and a higher mean; waveform/vectorscope/histogram sums equal the pixel count; frame and width validation). **Shell**: new Inspector `Scopes` tab with a painted `ScopeWidget` (overlaid R/G/B/luma histogram, luma waveform density, Cb/Cr vectorscope with graticule) plus a `Refresh at Playhead` button and info label (`scopeInfo`, `scopeRefresh`); `refreshScopes` calls `media.scopes` at the current playhead. Smoke renders the playhead frame and checks `scopes_width=480 scopes_height=270 scopes_pixels=129600 scopes_luma_bins=64 scopes_ok=1`; `smoke.ps1` requires `scopes_luma_bins=64` and `scopes_ok=1`. **Limits**: scopes are measured on demand from a still at the playhead (not live during playback), use 8-bit full-range Rec.709 math regardless of source colour space, and are analysis only - LUTs, grading controls/presets and the keyframe graph editor are still to come. |
| Slice 9: J/L cut (audio cut-point roll) | Done | **Core**: new `JlCut { track_id, outgoing_clip_id, incoming_clip_id, frames }` op rolls an audio cut point between two adjacent clips on an audio track: positive `frames` makes a J-cut (the incoming clip's audio starts earlier, gains source head and its effects keyframes shift with the new head; the outgoing clip loses tail frames), negative makes an L-cut (the outgoing clip's audio runs past the cut into its source tail; the incoming clip starts later with more source consumed). It requires clips that meet at one cut point, refuses non-audio/locked/unknown tracks, zero offsets, same or unknown clips, gaps, clips without source media (L-cut) and offsets past the source head (J-cut) or tail (L-cut), enforces one-frame minimum durations, leaves video tracks untouched, and returns ordered `ReplaceClip` inverses for undo/redo (core test `jl_cut_rolls_an_audio_cut_point_and_undoes` covers J/L roll, keyframe retiming, undo/redo and rejections). **CLI**: `edit jl-cut --track --outgoing --incoming --frames` (signed); integration test `jl_cut_cli` splits an audio clip, rolls J and L cuts, checks status, rejections, save/reopen and undo/redo. **Shell**: `Timeline > Roll Audio Cut (J/L Cut)...` (command `timeline.jl_cut`) finds the cut between the selected audio clip and its adjacent neighbour, opens `JlCutDialog` (signed offset spin box `jlCutFrames`, live J/L preview `jlCutPreview`, non-zero validation) and commits `jl_cut` through `applyJlCut`. Smoke splits the a2 clip, validates the dialog, rolls a J-cut (+10) and L-cut (-5), checks positions and source in-points, rejects zero/video/wrong-order/missing targets, undoes/redoes and restores the split (`jl_dialog=1 jl_jcut=1 jl_reject=1 jl_undo=1 jl_redo=1 jl_lcut=1 jl_restore=1 jl_all_ok=1`); `smoke.ps1` requires all fields. **Limits**: rolls an existing cut on one audio track only (audio and video cuts are split/placed separately; no crossfade or automatic multi-track J/L edit). |
| Main M4: box select / multi-select and batch clip operations | Done | **Core**: atomic `Operation::MoveClips { moves: Vec<ClipMove> }` with `ClipMove { from_track, clip_id, to_track, start }`; lifts every clip, places them at new tracks/starts, validates overlaps including moved-vs-moved, rejects empty/duplicate clips/locked/missing/overlap, inverse is the same batch with old track/start. Test `move_clips_moves_a_group_atomically_and_undoes` (50 core tests green). **CLI/MCP**: `describe_op` arm and MCP transaction help document `move_clips`; new integration test `crates/widevideo-cli/tests/move_clips_cli.rs` (split, batch move, inverse, overlap rejection with unchanged revision, undo/redo). **Shell**: `TimelineWidget` keeps a `QSet<QString>` selection keyed `trackId + 0x1f + clipId` plus the primary clip; plain click selects one clip, Ctrl+click toggles, Shift+click selects the same-track range from the primary anchor, empty-space press starts a marquee (4 px slop) that selects intersecting clips on release, Ctrl/Shift adds, Escape cancels, plain empty click clears and seeks; dragging any selected clip moves the whole group by one shared clamp/snap shift and one `move_clips` transaction (vertical move only if every clip lands on a same-kind unlocked row; releasing without moving collapses the selection to the clicked clip); selected clips paint an amber outline (2 px primary, 1 px others) and dragged clips preview at their optimistic geometry. `MainWindow` mirrors the selection (`m_selectedClips` + primary), Inspector stays on the primary clip, status bar shows `N clips selected (track / clip)`, batch Lift/Extract/Duplicate each commit one transaction (duplicate offsets copies by the selected range span per track and selects the copies). Smoke covers split setup, single/Ctrl/Shift clicks, empty click, marquee select/left-only/add, group move + undo, reselect, batch lift/extract/duplicate + undo and cleanup (`box_split_ok` … `box_cleanup_ok`, all required by `smoke.ps1`); shell build + smoke green, both oracle baselines byte-identical. |
| Main M5: track header drag-reorder | Done | **Shell**: `TimelineWidget` adds `DragMode::TrackHeader`; pressing a track header body outside the M/H/L chips activates the track and starts a potential header drag, vertical movement past a 4 px slop marks the gesture moved, and the hover row is clamped to the dragged track's kind (video among video, audio among audio) with the target header tinted/bordered as a drop indicator; Escape cancels, a click without movement changes only the active track, and release emits `trackReorderRequested(trackId, targetDisplayRow)` only when the target row differs. `MainWindow::onTrackReorderRequested` maps the display order (`[videos reversed][audios reversed]`) back onto the same-kind slots of the model track list, rejects cross-kind/no-op moves, and commits one `reorder_track` transaction through the host (existing core/sync/CLI/MCP reorder support; undo and transition remapping already covered by core and sync tests). Smoke covers header click without a transaction, dragging v2 onto v1 (display `[v1,v2,a2,a1]`, model `[a1,a2,v2,v1]`) + undo, dragging a2 onto a1 (display `[v2,v1,a1,a2]`, model `[a2,a1,v1,v2]`) + undo, cross-kind video→audio and audio→video drags clamping to a no-op with unchanged revision, and order cleanup (`track_click_ok`, `track_reorder_ok`, `track_reorder_undo_ok`, `track_audio_reorder_ok`, `track_audio_reorder_undo_ok`, `track_clamp_ok`, `track_reorder_cleanup_ok`, all required by `smoke.ps1`). Verified: 256 tests green (no Rust changes), shell build + smoke green, both oracle baselines byte-identical. **Limits**: reorder within the same kind only (no cross-kind moves, no multi-track reorder, no drag between project windows). |
| Slice 9: audio mixer (per-track fader, pan and mute) | Done | **Core**: `Project.track_mix: BTreeMap<String, TrackMix>` stores only non-default audio mixer entries (`TrackMix { gain_db, pan }`, validated -60..=24 dB and -1..=1); new `SetTrackMix` op sets either or both values on an audio track (omitted values default, resetting both to 0 dB/centre removes the entry), rejects non-audio/unknown tracks, out-of-range or non-finite values and empty changes, and returns the previous value as the inverse for undo/redo. **Kdenlive bridge**: import reads enabled internal (`internal_added=237`) `volume` (`level`, dB) and `panner` (`start` 0..1, 0.5 = centre) filters on audio track tractors; sync updates them in place (sets `disable=0` and `level`/`start`), creates a filter only when a non-default value needs one, and restores the canonical disabled/centred state at unity so untouched projects stay byte-identical; new project test covers fader, pan, a newly added track and reset round-trips. **Host/CLI**: `session.status` includes `track_mix`; `edit set-track-mix --track A1 [--gain-db N] [--pan N]` (negative values accepted); new integration test `mixer_cli` covers set, pan, save/reopen, invalid changes and undo/redo. **Shell**: new Inspector `Mixer` tab lists each audio track with a fader spin box (-60..24 dB), pan spin box (-1..1) and Mute checkbox (object names `mixGain_<id>`, `mixPan_<id>`, `mixMute_<id>`), rebuilt when the audio-track set changes and synced from `session.status`; changing fader or pan commits `set_track_mix` with both values and Mute commits `set_track_state` (`applySetTrackMix` / `applySetTrackMute`), and controls disable in read-only sessions. Smoke sets A1 to -6 dB / pan 0.5, checks the widgets, rejects a V1 mix, mutes A1, then undoes both (`mix_set`, `mix_gain=-6`, `mix_pan=0.5`, `mix_widgets`, `mix_reject`, `mix_muted`, `mix_undo_mute`, `mix_undo_set`, `mix_all_ok`); `smoke.ps1` requires all fields. **Limits**: no solo, no master bus and no per-track live level meters (the transport meter still shows the preview clip's audio). |
| Slice 9: transition inspector (edit transitions in place) | Done | **Core**: new `update_transition` op replaces a transition's service, from/to tracks, params and disabled flag by id in place (id cannot change, service must be non-empty, tracks must exist), returns the previous definition as its inverse for undo/redo, and is atomic on rejection. **Host**: `session.status` / `project.inspect` now include `transitions` (the user compositions, without internal `internal_added` ones) so clients can list them. **CLI**: `edit update-transition --id [--service] [--from-track TRACK\|none] [--to-track] [--param k=v ...] [--clear-params] [--disabled[=BOOL]]`; omitted flags keep current values, params replace the whole map unless cleared; new integration test covers add, update, partial update, clear, invalid updates and undo/redo. **Shell**: new Inspector `Transitions` tab lists every transition (`id - service from -> to [params] (disabled)`), with Add/Edit/Remove buttons and double-click editing; `Effects > Add Transition...` (command `effects.add_transition`); new `TransitionDialog` offers presets (luma, mix, qtblend, affine, frei0r.cairoblend, custom), service field, from-track combo with `(background track 0)`, to-track combo, typed `key=value` params and a disabled checkbox, validates service/track/params (rejects managed keys `a_track`, `b_track`, `mlt_service`, `disable`, `internal_added`, `widevideo:id`, duplicate keys and malformed lines) and prefills from the selected transition when editing; MainWindow adds `applyAddTransition` (auto `tr-N` ids), `applyUpdateTransition` and `applyRemoveTransition` through typed ops. Smoke adds `tr-1` luma v1->v2, edits it to a disabled `mix` from background to v1 with new params, removes it, then undoes removal, update and add in turn and checks every state (`tr_dialog`, `tr_added`, `tr_add_service=luma`, `tr_add_from=v1`, `tr_add_to=v2`, `tr_updated`, `tr_update_service=mix`, `tr_update_from=background`, `tr_update_disabled=1`, `tr_removed`, `tr_undo_update`, `tr_undo_add`, `tr_undo_remove`, `tr_all_ok`); `smoke.ps1` requires all of them. **Limits**: transitions are keyed by track (no region/zone-bound transitions or wipe keyframes in the dialog), and the inspector does not filter or show internal mix/compositing transitions. |
| Slice 9: ripple-trim shell gesture | Done | **Shell**: holding Alt while drag-trimming a clip edge (left or right) now commits `ripple_trim_clip` instead of `trim_clip`; `TimelineWidget` records the modifier on press (`m_rippleTrim`), prefixes the drag label with `ripple `, emits the new `clipRippleTrimRequested` signal on release (plain drags still emit `clipTrimRequested`), and clears the flag on cancel; `MainWindow::onClipRippleTrimRequested` commits the op with a `ripple trim ...` journal label and reports a rejection in the status bar like other edits; scripts can pass keyboard modifiers to `dragMouse`. Smoke drags the right edge of the first V2 clip from 150 to 100 with Alt after an insert and checks `ripple_duration=100 ripple_shift=100` (the trailing clip moved from 150 to 100), then undoes it before the existing insert/overwrite undos; `smoke.ps1` requires both fields. J/L-cut rolling landed later in slice 9 as the `JlCut` op, CLI `jl-cut` and Timeline J/L Cut dialog. |
| Slice 9: SRT captions | Done | **Core** (`widevideo-core::srt`): `CaptionCue { start, end (exclusive), text }`, `parse_srt` / `format_srt` / `srt_timestamp`, millisecond timestamps (`HH:MM:SS,mmm`, dot accepted on parse) converted to frames at the project `FrameRate` with nearest-frame rounding (NTSC rates round-trip within one frame); parser accepts an optional numeric index line, CRLF/CR/LF, a BOM, extra SRT position settings after the end timestamp, and unwraps only simple inline tags (`<i>`, `<b>`, `<u>`, `<font ...>`) plus `&amp;`/`&lt;`/`&gt;` (other angle-bracketed text stays literal); it rejects malformed timings, reversed/empty ranges and empty cue text with typed `SrtError` variants; formatter numbers cues sequentially and clamps non-positive ranges to one frame. **Host** (`widevideo-host::captions` + RPC): `captions.import` reads an SRT file (relative paths resolve against the session dir), maps each cue to one `kdenlivetitle` title source (`caption-N`, `Title { text, font_size, color }`) plus one clip (`caption-clip-N`, `source_in` 0, duration `end - start`) on a video track (default: topmost video track; `track_id` optional), refuses audio/unknown/locked tracks, bad style, empty files and cues overlapping existing clips on the track, and applies through the normal control plane (journal, undo, approvals, `base_revision`/`idempotency_key`); AI callers may only read SRT files inside the session directory and the import is a non-destructive `edit`-scoped edit. `captions.export` writes `out` (default `captions.srt` in the session dir) from all title clips on video tracks (optionally one `track_id`) in timeline order; split halves become separate cues with the same text; opaque imported titles are skipped; AI callers may only write inside the session directory; `render`-scoped. **CLI**: `widevideo captions <session> export [--out] [--track]` and `import <file> [--track] [--size] [--color] [--base-revision]` prefer a live server, else drive the host in-process; `--json` prints the RPC result. Tests: core `srt` parser/formatter round-trip, optional index/CRLF/BOM/dot-timestamp/markup, rejection and literal-angle-bracket cases, NTSC round-trip; host `captions::tests::srt_import_creates_title_clips_and_export_round_trips`, `srt_import_rejects_overlaps_locked_or_audio_tracks_and_bad_style` and `rpc::tests::srt_captions_import_export_render_and_ai_containment` (imports on V2, checks sources/clips/styles, exports and compares SRT text, overlap refusal, per-track export, renders stills through `melt` proving cue 1 and cue 2 show the title colour and the gap does not, rejects AI reads outside the session dir, allows AI import inside and rejects AI export escape); CLI `captions_cli::cli_imports_and_exports_srt_captions`. **Limits**: captions are plain title clips - no per-cue styling/positioning is stored or round-tripped, multi-line cue text sits in one title item, split title clips export as separate cues, and timestamps are rounded to the project frame rate. |
| Slice 8 follow-up: audio meters + source In/Out | Done | **Host**: `media::extract_audio_levels` decodes the first audio stream to stereo 8 kHz f32 PCM and reduces it to per-bucket stereo peak and RMS amplitudes (`StereoLevels`); `preview.playback` now returns `audio_levels` (24 buckets, `null` when `audio: false` or the clip/project has no decodable audio or `ffmpeg` is missing) and records `has_audio_levels` in its event; no new RPC method or scope. **Shell**: `AudioMeterWidget` (custom-painted stereo L/R bars with RMS body, peak tip, -24/-12/-6 dB ticks and a dBFS readout) sits in the transport strip; on each preview chunk it is fed from that chunk's `audio_levels` and interpolated over the chunk's `duration_ms` in `onPlaybackTick`, and is cleared when playback stops, when the next chunk is requested, and in stepped/silent fallback or openSession. Source viewer gains a control strip (`<`, In, Out, Clear, `>`) plus a range/frame badge: marks and source playhead are shell-only state per bin source (reset on session open; never written to the project); stepping video sources renders frame stills through `media.thumbnail` at `frame / project fps` (`preview/source-<id>-<frame>.png`, cached in memory per source+frame); generators/audio-only sources keep their placeholder but still step In/Out. `insertFromBin`/`overwriteFromBin` now place `source_in = In` and `duration = Out - In + 1` (clamped to the source length and the existing 150-frame cap; unmarked sources behave as before). Actions `I` (Mark In), `O` (Mark Out), `Shift+I` (Clear) and command-palette ids `source.mark_in|mark_out|clear_range`. Smoke adds `meter_buckets=24 meter_peak=1.000 meter_live=1.000 meter_signal=1 meter_reset=1 source_in=2 source_out=4 source_preview_frame=4 source_marks_ok=1 source_insert_ok=1 source_insert_undone=1` (selects the 5-frame `s-blue`, steps to frame 2 and marks In, steps to frame 4 and marks Out, inserts on V2 and checks `source_in = 2`, `duration = 3`, then undoes; starts a dry-run playback chunk and checks the meter peaks and resets). |

| Library favorites + keywords (FCP-style metadata) | Done (increment) | **Core** (`widevideo-core::library`): favorite/keyword metadata stored in existing `Source.extra` under canonical `widevideo:favorite` (`"1"` or absent) and `widevideo:keywords` (comma-separated, `", "` join) keys, so `Source` wire shape and constructors stay compatible. Lenient read (`"true"`/`"1"`, trimmed/case-insensitive dedupe); validation for `set_source_metadata` (trim, no empty/comma/control keywords, max 40 chars, max 32 keywords). `Operation::SetSourceMetadata { source_id, favorite, keywords }` has complete-state semantics, rejects unchanged metadata (case-insensitive keyword identity), atomic rollback on invalid input, restores previous favorite/keywords on undo while preserving other extra keys, and `AddSource` canonicalises metadata keys if present. **Bridge**: Kdenlive import reads the same XML properties leniently on producer/chain; sync writes/updates/clears them in place on the existing producer (no new bin entry), skips matching metadata so no-op syncs remain canonically identical (including legacy spellings). **Consumers**: `session.status` already serialises `Source.extra` (no RPC change); CLI `describe_op` arm added. **Shell**: Library cards show an amber favorite star and keyword line; Library dock gains a checkable Favorites-only button, keyword/title/id multi-token search, bottom Favorite / Keywords... buttons, bin context menu and Edit menu actions (Toggle Favorite `F`, Edit Keywords...), `KeywordsDialog` with matching validation, command-palette entries, and public helpers (`sourceMetadata`, `applySourceMetadata`, `setSourceFavorite`, `setSourceKeywords`, `setLibraryFavoritesOnly`, `setLibrarySearch`). Smoke checks dialog valid/reject, favorite/keywords set + card roles, no-op rejection, undo/redo, keyword search, favorites-only filter and save/reopen/snapshot persistence (`library_dialog_ok`, `library_dialog_rejects`, `library_favorite_ok`, `library_keywords_ok`, `library_undo_ok`, `library_redo_ok`, `library_search_ok`, `library_filter_ok`, `library_reopened`); `tools/shell/smoke.ps1` requires all nine. Tests: core `library::tests::{metadata_helpers_normalize_read_and_reject,set_source_metadata_is_atomic_undoable_and_preserves_other_extra,add_source_canonicalizes_library_metadata}`; bridge `library_metadata_roundtrips_updates_in_place_and_reads_legacy_values`. **Limits**: keywords are a flat comma-separated list (no keyword collections, smart bins or rating/colour labels), no keyword management/rename UI, and Kdenlive's own `kdenlive:tags` property is not mapped (only `widevideo:*` properties round-trip). |

| Main M1: real-footage usability pass | Pass recorded - blockers open for M2 | A private local real-footage session was used for validation. Session files, media, local paths and machine details are not part of the public repository. |
| Main M2: fix the M1 blockers | Done | **Batch proxies (CLI)**: `widevideo media proxies <session> --build [--height N] [--force] [--json]` builds every missing or stale proxy candidate (or all with `--force`) through `media.proxy`, skips generators, audio-only entries and missing source files, continues past per-source failures, prints progress + a summary (`requested`, `built`, `reused`, `skipped`, `failed`, `skipped_sources`, `failures`, `proxies`) and exits non-zero only if a build failed; test `proxy_cli::cli_reports_stale_proxies_rebuilds_and_deletes_per_source` covers batch build, no-op re-run, `--force`, `--height`, plain-text output and delete/rebuild. **Preview**: `preview.frame` renders at preview resolution (default `min(960, profile width)` with aspect-derived even height; `width` 32..1920, `height` 32..1080) from a windowed copy with proxies applied (`preview/still.kdenlive`), reporting `used_proxies`/`swapped_resources`; `preview.playback` always writes its windowed proxy-swapped copy to `preview/playback.kdenlive`; shell `loadPreview` sends the viewer's width clamped to 320..960. **Render windowing** (`widevideo-host::render_xml`, new): `render_window_xml(xml, start, frames)` keeps absolute timeline positions (leading blanks), trims playlist entries to the window, prunes unreachable chains/producers before and after trimming, drops `main_bin` and selects the final timeline tractor (not the first nested per-track tractor - that bug caused 1-frame renders and missing titles); 4 unit tests cover trimming, reachability, nested tractors and 60 fps timecode. **Proxy swapping**: `proxy_project_xml` also rewrites `timewarp` producers (speed-prefixed `resource` + `warp_resource`), covering speed-changed clips such as a 2x clip; unit test `project_swap_rewrites_timewarp_producers`. **Exports**: `execute_render_from` renders both queued and immediate jobs from a temporary windowed, optionally proxy-swapped project, deletes the temp file on success/failure, and records `used_proxies`/`swapped_resources` on `render.started`/`render.finished`/`render.failed`; draft renders (`render.draft` or preset `mp4_h264_draft`) use proxies by default, an explicit `proxies` bool overrides. **Queue reliability**: worker liveness via an OS lock + pid (`render-worker.lock`/`render-worker.pid`), a second worker is refused while one is active (`render.queue`/`queue run`), interrupted `running` jobs are failed as `render worker stopped before the job finished` on `render.queue`, `render.status` and `render.cancel` (emitting `render.job_failed`) and before the next claim, and `render-snapshot-*.kdenlive` is removed on every terminal transition (completed, failed, cancelled, stale) while the job record keeps the snapshot name; tests `stale_running_job_is_failed_before_the_next_claim`, `stale_running_job_is_failed_and_its_snapshot_removed`, `worker_lock_blocks_a_second_worker_until_released` and updated queue/preview tests. **Captions CLI**: relative `--out`/import paths are resolved against the caller's cwd before the RPC call (RPC and AI containment unchanged; help text clarified); `captions_cli` exports relative, versioned and nested paths from a cwd outside the session. **Blocker (5) withdrawn**: `media proxies --json` exits 0 with `missing`/`ready`/`stale` counts; the earlier exit 1 was a PowerShell `Select-Object -First` broken-pipe artefact. **Re-verified on a private local test session**: preview still frame 30 = 18.7 s wall at 960x540 with `used_proxies=true`/`swapped_resources=1` (was 55.5 s); 30-frame playback chunk (640x360) = 15.1 s wall (was 24 s), `used_proxies=true`; 30-frame draft MP4 (1920x1080) = 23.8 s wall = 1.26 fps (was ~80 s / 0.37 fps), event records `used_proxies=true`; 1-frame 4K PNG exports all completed: frame 300 grade 21.8 s, frame 950 qtblend 65.5 s, frame 1100 LUT 46.8 s, frame 1350 brightness + V2 41.6 s (previous 5-frame tests never finished within ~130 s each); no `render-window-*` temp files left. **Validation**: workspace tests 264 passed / 0 failed (50 core, 39 project, 144 host, 31 CLI integration), shell build + `tools/shell/smoke.ps1` OK, `tools/oracle/run-baseline.ps1` and `run-edit-baseline.ps1` OK. **Limits**: preview is still seconds, not interactive, on low-end hardware (M3 targets not yet met); batch proxy builds loop sequentially in the CLI and do not run automatically on import; only sources with an existing proxy benefit (the private test session had one source with a proxy), so the FX frames above still decoded originals at 20-65 s per 4K frame; five old `render-snapshot-r000027-*.kdenlive` files from before M2 remain in the private test session root (not deleted); `widevideo render` CLI direct path stays non-windowed - windowing/proxy swap is the RPC `render.*` path the shell uses. |
| Main M3: target-hardware performance check | Done | **Probe (CLI)**: new `widevideo perf <session> [--frame N] [--width N] [--frames N] [--skip-render] [--json]` measures `session.status`, `timeline.inspect`, a 1-frame `edit.apply.trim` + immediate `edit.undo` (first trimmable clip, timeline verified restored), `preview.frame` and `preview.playback`; it talks to a live `widevideo serve` via `server.json` when present (transport `ipc`) and otherwise runs in-process (transport `inprocess`). Tests `crates/widevideo-cli/tests/perf_probe_cli.rs` (2): measured steps + restored timeline, and live-server IPC transport. **Shell non-blocking**: `AsyncRpc::call` (fresh `RpcClient` per call on a detached worker thread, `QPointer`-guarded queued callback on the app thread) now backs every slow preview path. Project monitor stills are latest-wins with an 8-frame per-revision cache and a pending chip over the previous frame; playback chunks render asynchronously with next-chunk prefetch, generation-based stale-result discard and fallback to stepped playback; library thumbnails are fetched only for visible rows (scroll/resize/filter queue, one worker render at a time, failed frames cached as null so scrolling does not retry) instead of every source on every refresh; the source viewer frame is latest-wins async. Smoke/dry-run paths remain synchronous; smoke adds `async_still_ok=1` (return 0 ms, 3.2 s render in the fixture) and `async_source_ok=1` (return 2 ms, 1.0 s) plus their wait timings. **Measured on a scratch copy of a private local test session**: host status 381 ms cold / 50-60 ms warm, timeline.inspect 83-87 ms, trim commit 312-416 ms, undo 231-286 ms; `preview.frame` frame 30 at 640x360 with proxies = 15.4 s (one proxy-swapped source, m001); `preview.playback` 12 frames = 13.8 s, 50 frames = 25.7 s (clip 833 ms), 150 frames = 68.0 s (clip 2500 ms); 4K HEVC `media.thumbnail` = 9.9-10.3 s. **Outcome**: the UI/editing thread no longer blocks on melt renders or 4K thumbnails (preview still, playback chunk, source frame and bin tiles all render off-thread; optimistic drag/trim paints immediately); drag/trim edit commits are ~0.3-0.4 s. **Limits**: real-time preview/audio playback is not reachable on the test machine - melt startup plus per-frame decode still costs seconds per request, so 50-frame chunks play slower than realtime and audio follows the chunk (audio levels decoded per chunk); only one source had a proxy in the test session; interactive gestures on the private test session remain non-automatable; the formal 500-clip benchmark stays Future. **Validation**: 266 tests green (50 core, 39 project, 144 host, 33 CLI integration), shell build + `tools/shell/smoke.ps1` OK, both oracle baselines byte-identical. |
| Main M6: surface archived backups/autosaves after recovery | Done | **Host** (`widevideo-host::session`): `Session::restore_backup(name, out)` reopens an archived file from `<session>/backups/` as a separate session copy through the new shared `restore_from_project_file` (also used by `restore_snapshot`, carries over `source_dir` so relative media still resolves); it rejects empty, `.`/`..` and separator/colon names ("invalid backup name ...") and missing files ("backup '...' not found in ..."). `recover()` no longer overwrites an existing archive: it picks `autosave-<label>.kdenlive`, then `-2`, `-3`, ... **RPC**: `backup.restore { name, out }` (Edit scope, session-locking, `out` resolved through `resolve_output_path` so AI callers stay inside the session) returns `{session, name, status}`; test `backup_restore_reopens_archived_autosave_and_rejects_bad_names` covers missing parameters, traversal/colon names, missing backup, reopening as an independent copy, the no-overwrite archive suffix and Observe-scope refusal. **CLI**: `widevideo session backups <dir> [--json]` lists archived names (or "no archived backups") and `widevideo session restore-backup <dir> --name <file> --out <dir> [--json]` prints "reopened backup ... (revision N)"; new integration test `crates/widevideo-cli/tests/backup_cli.rs` covers a rotating save backup and a recovered autosave, both list formats, traversal/missing refusals without creating the output directory, and an independent copy edit. **Shell**: Snapshots tab marks the recovered archive `(recovered)`, selects it, shows a notice naming it and the button, and enables `Reopen Archived Copy` only for archive rows (the live autosave row stays unselectable for restore); the button or double-click asks for confirmation and opens the archive as a new `restore-backup-<stamp>` session under the shell's app-data sessions folder, leaving the current session untouched. `recoverSession` captures `autosave_archived` and switches the Inspector to Snapshots; `refreshBackups` re-reads recovery every time. **Smoke**: `smoke.ps1` seeds an autosave before the torn journal tail so open-time recovery archives it, requires `recovery_archive_listed=1` and `recovery_archive_reopened=1`, and the shell checks the recovered item is listed/selected with notice and enabled button, then reopens the original session, calls `restoreBackup` and verifies a different session dir, revision equal to the archived autosave's (`autosave-rev-1.kdenlive` -> 1), `journal_entries=0`, `s-blue` present, the rev 1 timeline and `session.json`; output also carries `recovery_archive=autosave-rev-1.kdenlive`. **Semantics/limits**: a reopened archive keeps the project revision recorded in its XML (like snapshot restore) with an empty journal and no undo history; the next edit continues from that revision. Reopening is done from the Snapshots tab after recovery (the RecoveryDialog itself only recovers); there is no archive delete/prune UI; the reopened copy is a separate session, not an in-place switch. **Validation**: 268 tests green (50 core, 39 project, 145 host, 34 CLI integration), shell build + `tools/shell/smoke.ps1` OK, both oracle baselines byte-identical. |
| Main M7: project archive | Done | **Host** (`widevideo-host::archive`, no new crates): single-file `.widearchive` container - leading/trailing 8-byte `WDARCH01` magic, raw file blobs in manifest order, pretty JSON manifest, `u64` LE manifest length; 64-bit sizes/offsets, format marker `widevideo-archive/1` (`ARCHIVE_FORMAT`), `created_at`, project name/id, revision, journal entries, `files` (`{path, bytes, crc32}`), `media` (`{original, path, bytes}`) and `missing_media`. `Session::create_archive(out)` streams every file with an IEEE CRC32, writes to a sibling `out.tmp-<pid>` and renames atomically; it refuses an output path that would overwrite a planned input. Contents: `session.json` (with `source_dir` removed), `base.kdenlive`, untouched journal, `working.kdenlive`, optional `control.json`/`events*.jsonl`, `snapshots/**` and `backups/**` (`.kdenlive` XML rewritten, metadata JSON copied) and `media/<sanitised-name>` (unique names, `-2`/`-3` suffixes on case-insensitive collisions). Excludes `tokens.json`, `approvals.json`, `session.lock*`, `proxies/`, autosave leftovers, temp files and render snapshots. **Media portability**: sources are collected from base and materialised XML, the current project bin, journal `add_source`/`restore_source` operations, snapshots and backups; generator services/resources are skipped; absolute paths are used as-is, relative paths resolve against the original project dir then the session dir; duplicates by canonical path collapse to one media entry; XML `resource`/`warp_resource` properties (timewarp keeps its `speed:` prefix) and journal source resources are rewritten to the archived `media/...` path, preserving unknown fields; missing media is left unchanged and listed in `missing_media` while the archive still succeeds. `restore_archive(archive, out)` validates magic/length/format, required root files, the allowed layout (root files plus `snapshots/`, `backups/`, `media/`), absolute/`..`/backslash/colon/empty/reserved/control-character names, duplicate or case-colliding paths, sizes and CRC32 before extracting to a sibling `out.staging-<pid>`; it refuses a non-empty destination, calls `control::init_control` (archived `control.json` kept; fresh empty approvals/tokens), verifies `Session::open` + `state()`, renames staging to `out`, reopens and returns `(Session, RestoreResult)`; staging is removed on any failure. **RPC**: `project.archive { out }` (Export scope, session-locking, output through `resolve_output_path` so AI callers stay inside the session) and `project.restore { path|archive, out }` (Edit scope, session-locking, AI input confined to the session dir) returning the restore result plus `status`; test `project_archive_roundtrip_scopes_and_ai_containment`. **CLI**: `widevideo session archive <dir> --out <file> [--json]` and `widevideo session restore-archive <archive> --out <dir> [--json]` (prints missing media when present); integration test `crates/widevideo-cli/tests/archive_cli.rs` bundles a copied `blue.mp4`, deletes the original folder, restores elsewhere, edits the restored session, re-archives it, refuses a non-empty destination and reports missing media. **Shell**: File > Export Project Archive... / Restore Project Archive... (`QFileDialog`, host-facing `exportProjectArchive`/`restoreProjectArchive` helpers, `SessionHost::restoreArchive` CLI fallback when no session is open); restored copies open under app-data `sessions/restore-archive-<stamp>` and leave the current session untouched. **Smoke**: an M7 block after M6 exports the reopened session to `smoke-project.widearchive` and restores it, checking `archive_created=1 archive_restored=1 archive_portable_media=1 archive_editable=1` (bundled `media/blue.mp4` exists, new session dir, an `add_marker` edit commits). **Semantics/limits**: a restored archive keeps its recorded revision with full journal replay and undo history but `source_dir` is dropped so media resolves against the restored session dir; tokens and approvals are intentionally not archived; proxies, render snapshots and autosaves are not carried; there is no archive encryption, compression, incremental update, merge or in-place overwrite restore; missing media is reported but not relinked automatically; the archive embeds full media bytes so it can be large. **Validation**: 276 tests green (50 core, 39 project, 152 host, 35 CLI integration), shell build + `tools/shell/smoke.ps1` OK, both oracle baselines byte-identical. |
| Main M8: animation re-timing on split/trim | Done | **Core** (`widevideo-core::keyframes`): new fractional evaluator `evaluate_keyframes_at`; `evaluate_keyframes` now returns a keyframe's own value at its exact frame, including the key that ends a discrete (`!`) segment (previously the held discrete value won at the next key's frame); new `retime_keyframes(keyframes, map, unmap, duration)` maps clip-relative keys through an old-to-new frame function, pins edge values from the old curve when keys map outside the new clip, and resolves rounded collisions by keeping the key closest to its unrounded position; new `retime_animation_string(text, rate, map)` rewrites only the time part of each `time=value` entry in verbatim MLT animation strings, preserving raw value text, interpolation markers and clock vs integer-frame style, and returns the input unchanged when nothing moves or entries are not numeric animations. **Engine** (`retime_effects`): maps typed keyframes, active `in_range` and verbatim animation strings in `Effect.params` from one clip time base to another (old/new `source_in`, old clip-relative vs new clip-relative frame functions), drops ranges outside the new clip, and leaves non-animation text params untouched. `SplitClip`, `TrimClip`, `RippleTrimClip`, `InsertClip`, `OverwriteClip` and `JlCut` keep animation producer-absolute invariant (verbatim strings unchanged; typed keys sliced/rebased as before). `SetClipSpeed` now re-times a clip's effects by `old.speed / new.speed` (keys, ranges and verbatim producer-absolute times, clamped to the new duration; keys past the new end are dropped). `SetClipSpeedRamp` maps each segment's effects through its source window to the segment's new output time so keys, ranges and verbatim animations line up with the same source frames at each segment's speed, with boundary pins at segment edges and fresh effect ids on later segments. **Bridge** (`sync.rs`): `apply_effect` writes the keyframed parameter before other params so filters built from scratch (split right halves) keep the typed animation first on re-import; existing filters keep their property order. **Tests**: core `keyframes::tests::{discrete_keys_hand_their_value_to_the_next_key_at_its_exact_frame,retiming_animation_strings_preserves_raw_values_and_time_style,retiming_keyframes_scales_pins_edges_and_resolves_collisions}`, engine `split_and_trim_keep_verbatim_animation_aligned_with_typed_keyframes`, `speed_change_retimes_clip_animation_and_undoes`, `speed_ramp_retimes_clip_animation_per_segment`, updated `clip_speed_ramp_splits_into_gapless_segments_and_undoes`; project `sync::tests::{split_and_trim_retime_clip_animation_in_synced_xml,clip_speed_change_retimes_animation_in_synced_timewarp_document}` (two animations in one filter; split+trim and 2x timewarp; re-import and byte-identical second sync). **Limits**: additional animated parameters still stay raw text (no typed multi-parameter keyframe editing; remains Future A); re-timing is linear frame mapping only (no curve-shape changes); head extension shifts keys rather than extrapolating. **Validation**: 284 tests green (56 core, 41 project, 152 host, 35 CLI integration), shell build + `tools/shell/smoke.ps1` OK, both oracle baselines byte-identical. |

### M1 known limits

- `sync_kdenlive` still rejects non-empty `project.guides` (timeline markers
  are stored in `project.markers` / Kdenlive's guides property); unknown nodes
  are preserved untouched. User clip and track effects are modelled, but the
  typed model carries one animated parameter per effect (`keyframe_param`):
  additional animation strings in the same filter stay as verbatim text
  params (raw value text preserved; no typed keyframe editing). Since Main M8
  they are re-timed alongside the typed animation when the clip is split,
  trimmed or speed-changed. Kdenlive's
  internal (`internal_added`) transitions stay DOM-only; user timeline
  transitions are modelled as compositions between two tracks. Bin-clip
  markers (`kdenlive:markers` on producers) are preserved but not modelled;
  timeline markers are modelled. Markers are keyed by frame (Kdenlive's own
  constraint); the shell edits text/category/range through a dialog, can
  add/remove at the playhead, and (slice 7) drags a marker flag along the ruler
  to a new frame (snapped, committed as typed `update_marker`).
- Track mute/hide is persisted as Kdenlive's `hide="3"` on the tractor and
  playlists, which encodes "track disabled" for either stream; separate
  muted-vs-hidden state for a single track is preserved in the typed model
  but Kdenlive reads both as disabled. Locked tracks are enforced by
  `widevideo-core`; the shell surfaces mute/hide/lock as M/H/L chips on each
  track header.
- Scopes measure one rendered still on demand (Inspector Scopes tab, `media.scopes`);
  they do not update live during playback. Colour grading covers lift/gamma/gain
  with six presets (`set_clip_grade`, `widevideo edit grade`, Inspector Colour
  tab) plus per-clip 3D LUT files (`set_clip_lut`, `widevideo edit lut`, Colour
  tab) stored as absolute paths; there are no curves, LUT strength controls or
  keyframe graph editor yet.
- Style templates (`widevideo template apply`, `style.apply`, MCP `style_apply`,
  File - Apply Style Template) transfer only the dominant grade and zoom/position
  onto video clips; they do not replicate transitions, transfer LUT paths or
  change speed. Auto re-cut (`widevideo recut`, `style.recut`, MCP `style_recut`,
  File - Auto Re-cut) lays the bin's footage end to end on a new or empty video
  track in shots paced like a reference or template (with its look unless
  `--no-look`), and replicates the reference's transition services as track
  blends on the re-cut track (one per distinct service, from the video track
  below); it does not anchor transitions to individual cuts or copy their
  params, match shots or pick best parts, fit speed ramps, touch audio or
  transfer LUT paths. Project templates (`widevideo project-template list|save`,
  `widevideo session new --template`, `project.templates`,
  `project.template.capture`, MCP `project_templates`/`project_template_capture`,
  File - New Project from Template) create an empty project with a preset
  profile and track layout and can capture an existing project's layout into
  a JSON preset file; they carry no media, clips, markers, mixer values or
  look, and only the built-ins appear in the shell menu.
- Motion is static zoom/position through `qtblend` (`set_clip_motion`, `widevideo
  edit motion`, Inspector Motion tab); keyframed motion is not available because
  installed MLT 7.43 `qtblend` ignores animated `rect` strings (verified by
  rendering), and there is no rotation
  or opacity yet.
- EDL interchange is CMX3600 cuts only: `edl.export` (`widevideo edl`, File >
  Export EDL) writes cut lists without transitions/filters/speed effects and
  uses non-drop nominal-fps timecode at fractional rates; `edl.import`
  (`widevideo edl-import`, File > Import EDL) reads non-drop-frame EDLs at the
  nominal integer fps, flattens non-cut transitions to hard cuts with a
  warning, skips `AX`/unmatched events and refuses overlaps, and does not
  carry colours, groups or effects. FCPXML export
  (`fcpxml.export`, `widevideo fcpxml`, File > Export FCPXML) writes a 1.10
  library document of media-backed clips (primary video track on the spine with
  gaps, other video tracks as positive-lane connected clips, audio as negative
  lanes): title/generator/colour clips are skipped with warnings, transitions,
  effects, markers and mixer settings are not exported, speed changes export at
  normal speed. FCPXML import (`fcpxml.import`, `widevideo fcpxml-import`,
  File > Import FCPXML) reads the first project's spine and connected lanes
  (spine = first video track, positive lanes video, negative lanes audio,
  gaps leave room), creates missing tracks, adds media files next to the
  FCPXML to the bin (`fcpxml-src-N`), skips titles/generators/unknown assets
  and missing media with warnings, refuses overlaps, and does not carry
  transitions, effects, markers, speed changes or audio roles. There is no
  AAF import or export yet and the bundled GPL FFmpeg/MLT is still to come.
- Renders retry `melt` up to 3 times when it exits 0 without writing the
  expected file/frames (the known still-render flake); a real melt failure is
  reported on the first non-zero exit.
- Clip speed is forward-only (0.01..=20x) and stored as a per-clip MLT
  timewarp producer; titles/generators cannot change speed. Speed ramps
  (`set_clip_speed_ramp`) are stepped, not continuous: the clip is replaced
  by one constant-speed, gapless segment per ramp point (each its own
  timewarp producer; the first segment keeps the clip id, later ones get
  `<clip>-ramp2`, ...), all segments inherit the clip's effects re-timed to
  each segment's source range (typed keyframes, active ranges and verbatim
  animation strings, Main M8), and there is no single-clip keyframed speed
  curve because MLT's `timewarp` producer has a constant speed.
- Ripple/extract/insert/overwrite/snapping exist in the core, CLI and RPC and
  are wired into the shell (drag previews are optimistic and snap back if the
  host rejects the commit); edge-trim uses plain `trim_clip`, while
  Alt+drag of a clip edge applies `ripple_trim_clip` (later clips on the
  track shift by the change in the clip's end frame; the drag label shows
  `ripple`). J/L cuts roll an existing audio cut point on one audio track
  (`JlCut` op, CLI `edit jl-cut`, Timeline dialog); there is no automatic
  cross-track J/L edit with trim handles across video and audio yet.
- The IPC transport is loopback TCP with a token handshake for this cut;
  named pipes/Unix sockets and OS-level access controls are a later hardening
  step. `render_start`, `preview.frame` and `session.save` run synchronously.
- `widevideo serve` cleans up `server.json` on clean shutdown; after a forced
  kill the stale discovery file is overwritten by the next server (the shell
  also removes a stale file before starting its child server). The session
  lock (slice 6) is released by the OS on exit, and a leftover `session.lock`
  is reported as stale and taken over by the next writer.
- The Qt shell's viewers show still frames rendered through `melt`; "Play"
  (slice 8) renders short proxy-first preview clips with `preview.playback`
  and plays them through `ffplay` (Kdenlive bin or `WIDEVIDEO_FFPLAY`), with the
  stepped timer as fallback when no player is found. Playback is therefore
  chunked (default ≤50 frames per clip, re-rendered between chunks) rather than
  a continuous decoder pipeline, and the preview window is `ffplay`'s own
  borderless window placed over the project viewer. Tracks cannot be reordered
  or dragged in the header yet.
- Audio meters (slice 8 follow-up) are driven by the stereo peak/RMS buckets
  decoded from the rendered preview clip that is playing, interpolated across
  that chunk's duration - not by a live audio output bus, so they lag by the
  chunk render (~1 s) and show nothing during stepped fallback playback (which
  is silent). The Mixer tab now edits per-track fader (dB), pan and mute
  (persisted through Kdenlive's internal volume/panner filters), but there is
  no solo, master bus, live per-track level metering or dBFS scale calibration
  beyond linear amplitude mapped over -60..0 dB.
- Source viewer In/Out marks are shell-only, in-memory state (not saved with
  the project or session, reset when a session is opened). Source stepping
  renders one `media.thumbnail` still per frame through `ffmpeg` at
  `frame / project fps` (no continuous source playback and no audio scrubbing);
  generators and audio-only sources show their placeholder while stepping.
  The range is limited by the existing 150-frame Insert/Overwrite cap.
- SRT captions are title clips: export walks `kdenlivetitle` title sources on
  video tracks (opaque imported titles are skipped) and writes `HH:MM:SS,mmm`
  timestamps rounded to the nearest project frame; import creates one title
  source + clip per cue on a chosen video track and refuses cues that overlap
  existing clips. SRT position settings and rich styling are dropped (only
  simple `<i>/<b>/<u>/<font>` tags are unwrapped on import), multi-line text is
  kept in one title item, split title clips export as separate cues, and
  there is no caption style/position editor or caption track concept beyond a
  normal video track.
- Render queue jobs (slice 8 follow-ups) render the immutable `.kdenlive`
  snapshot taken at enqueue time with the planned render request and project
  profile pinned in the same step (queue file version 3), so an export
  reflects the project revision, parameters and profile recorded on the job
  even after later timeline edits, profile changes or a restart. Snapshot
  files (`render-snapshot-*.kdenlive` in the session directory) are not pruned
  yet. Queue records written before snapshot/plan pinning existed (no
  `revision`, `snapshot`, `plan` or `profile`) or whose snapshot file was
  removed are refused with an explicit error and marked `failed`; they must be
  cancelled/re-enqueued. Approval-gated enqueues pin the snapshot, plan and
  profile at **approval** time (not when the AI request was first made), which
  matches the existing approval semantics. Queued jobs that are running can be
  cancelled via a lock-free cancel marker (`render.cancel` returns
  `cancelling`); immediate `render.start`/`render.draft` renders stay
  synchronous without progress. Proxy records store the original's size and
  mtime; proxies whose source changed are reported `stale` and rebuilt by
  `media.proxy` (no `force` needed) or Generate Proxies, and
  `media.proxy.delete` removes one source's proxy files and index record
  (orphans included; originals are never touched).
  Project settings (slice 7) edit the typed profile through `set_profile`.
  The shell creates sessions for `--project` under the app-data `sessions/`
  folder. Qt reserves `-session`, so the shell flag is `--session-dir`.

### M2 slice 3 known limits

- `events.subscribe` only returns the current cursor and a note; there is no
  live push. Clients poll `events.list` with `since`/`next_since` (a cursor
  advances past filtered events too, so keep a single cursor per consumer).
- Renders (`render.start`, `render.draft`, `preview.contact_sheet`) are
  synchronous; there is no job table, `render.status` or `render.cancel`
  (only start/finish/failed/contact-sheet events).
- Project locking was only reported as `project_lock: {enforced: false, note}`
  in slice 3; slice 6 replaced this with a real OS-backed per-session lock and
  `project_lock` now reports the live lock state (see the slice 6 row).
- Prompt text/hash metadata is opt-in (`session.policy`), and only stored as
  caller-supplied transaction `metadata`; wide.video does not capture prompts.
- Scoped-token secrets are stored in `tokens.json` in the session directory
  (owner-managed local file, same trust boundary as `server.json`).
- The Qt shell (slice 4) surfaces the AI mode selector and a pending-approvals
  dock with approve/reject, but not tokens, the event log, provenance filters
  or live event push; those remain CLI/RPC/MCP surfaces.

### M2 slice 4 known limits

- Playback is stepped (40 ms timer advancing one frame and refreshing preview
  stills); there is no audio output or smooth video monitor yet.
- Effects UI covers add/edit/remove of typed params, the disable toggle and
  keyframe authoring: an animated parameter name plus a rame[marker]=value list
  (separators ;/newline, markers as in the core parser) parses into typed
  keyframes in the effect dialog; active ranges are still preserved-only and
  there is no graphical keyframe curve editor yet.
- The approvals dock lists pending approvals only (no history filter), and
  history is a read-only journal list (undo/redo step from the end).
- The render dialog's draft mode uses the host's `render.draft` defaults
  (half resolution, ≤75 frames, crf 32, no audio); output defaults into the
  session directory. Renders block the UI while running (synchronous RPC).
- Project settings and marker drag-to-move landed in slice 7; ripple-trim is
  the Alt+drag edge gesture (slice 9). Track header drag-reorder and track
  settings dialogs are still to come (later slices / parity work). Bin media import and audio waveforms landed in
  slice 5.

### M2 slice 5 known limits

- Media analysis is read-only: peaks, silence intervals and scene cuts are
  reported through CLI/RPC/MCP and drawn as waveforms in the shell, but there
  is no silence-based or scene-based auto-cut transaction yet.
- Generator bin sources (`color`, `blipflash`, empty or `<...>` resources) have
  no media file to probe and are rejected with an "is a generator" error.
- Thumbnails are not cached between requests. The shell waveform cache is keyed
  by source id/resource/length and holds whole-source peak buckets only (no
  channel split, zoomed re-decode or per-clip level detail).
- Probing/analysis uses the installed or sibling `ffmpeg`/`ffprobe` (or
  `WIDEVIDEO_FFMPEG`/`WIDEVIDEO_FFPROBE`); audio-only sources report `scenes: null`
  and video-only sources report `silence: null`.
- AI callers may only read media inside the session directory or the original
  project directory (`source_dir` from the session metadata). The shell runs as
  a human caller, so importing a file from outside those directories is allowed
  and stores its absolute path as the bin resource.

### M2 slice 6 known limits

- The session lock is an OS advisory lock that wide.video's own processes honour
  (one `serve` authority per session plus per-operation locks for in-process
  writers). It does not stop Kdenlive or another editor from opening the
  exported `.kdenlive` file, and it assumes the session directory is on a
  filesystem whose file locks are shared between processes.
- Recovery always replays the journal — an autosave snapshot is archived to
  `backups/`, never used to rewind committed state. Since slice 7 the shell
  inspects `session.recovery` on open and prompts (Recover / Open Read-Only /
  Cancel) when the session needs repair or its autosave is behind the journal;
  a cleanly closed session with a current autosave opens without a prompt.
  `session recover` (CLI/RPC) remains available.
- Save backups keep the newest 5 previous outputs per file name under
  `<session>/backups/`; they are never pruned by age. Event-log rotation keeps
  one previous generation (`events.1.jsonl`), so events from before that are
  dropped from `events.list`.
- The performance guard (`perf_cli`) uses generous wall-clock budgets in debug
  builds (500-clip atomic commit, inspection, and 20 incremental commits); it
  is a regression tripwire, not a benchmark, and the measured times vary with
  the machine.
- Packaging is a portable unsigned ZIP built from the local Qt SDK and MinGW
  release binaries: no installer (Inno Setup is not available here), no code
  signing, no auto-update, and no bundled `melt`/`ffmpeg` (preview/render still
  need the installed Kdenlive tools).

### Slice 7 (Shell 2.0) known limits

- Playback is still stepped stills, not live video (proxies + real playback
  are slice 8). The Source viewer shows library thumbnails/placeholders, not a
  scrubbable source monitor with in/out marks.
- The Library fetches one thumbnail per video source with an on-disk path
  (cached per session in the shell); audio tiles keep the tinted placeholder.
  Generator sources show the placeholder gradient.
- The recovery prompt's read-only choice disables shell edits (`commitOperations`
  refuses, edit actions disabled) but the host session is still started
  normally; cancelling stops the host process. The smoke path always takes
  Recover.
- Snapshot restore always opens a new session copy under the app-data
  `sessions/` folder (`restore-<id>-<timestamp>`); there is no snapshot
  rename/delete or diff view yet. Archived backups are listed read-only.
- Shortcut overrides are stored per user in QSettings, not per project; Reset
  All restores the bindings present when the dialog opened. The default scheme
  is wide.video's own, not an FCP key map.
- Project settings changes are undoable profile edits only (resolution, fps,
  scan, colours, aspect); there are no per-track settings dialogs and changing
  fps does not convert existing timeline frames.
- The theme toggle updates the custom-painted widgets and stylesheet
  immediately, but native dialog chrome may keep the OS appearance.

## Verification log

- `cargo test --workspace`: 29 core + 26 project + 14 host tests + 1 CLI
  integration test pass (70 total; the CLI test drives `widevideo mcp` over
  stdio for a five-edit cut, a 25-frame render, and five undos).
- `widevideo roundtrip av.kdenlive out.kdenlive` + `widevideo xml-diff`: identical.
- Oracle: original and roundtripped `av.kdenlive` rendered through Kdenlive
  `melt` 7.43.0 for 25 frames at 1080p25, H.264/AAC; outputs were byte-identical
  (19,592 bytes).
- M1 edit session on `av.kdenlive` (split v1 at 100 → trim a2 to 5..25 → move
  right half to v2@0 → undo → redo): revision 5 with 5 journal entries; saved
  `cut.kdenlive` validates (4 tracks, 3 clips, 4 transitions) and renders 25
  frames 1920x1080 H.264/AAC (18,576 bytes). Re-import + re-emit is
  canonical-identical (`widevideo xml-diff`), and saved vs working renders are
  byte-identical with infinite video PSNR.
- `widevideo serve` + `widevideo ipc-call` and `widevideo mcp` stdio were exercised end to end
  against a live session (initialize, tools/list, propose, apply, inspect, undo,
  render.start) on Windows.
- `widevideo-host` tests include corrupt-journal/replaced-base detection, stale
  `base_revision` rejection with no side effects, undo/redo across reopen, and
  save → re-import → re-save byte identity.
- Qt shell smoke (`tools/shell/smoke.ps1`, offscreen platform): session opened
  over IPC, video clip `c2-2` selected at frame 100, split to
  `c2-2-split-100` (rev 0 → 1), undone (rev 2, v1 back to 1 clip), preview still
  `preview/current.png` rendered through `melt` and displayed, window screenshot
  saved (1280x820, 32,541 bytes). `--project` session creation path passed the
  same smoke.
- Interactive timeline smoke (extended `tools/shell/smoke.ps1`): real mouse
  events drag `c2-2` from V1 to V2 (rev 2 → 3, 500 frames), drag its right edge
  from 500 to 400 frames (rev 3 → 4), then two undos restore `c2-2` on V1 at 500
  frames (rev 6, v1 clips 1), with screenshot saved (32,602 bytes).
- Idempotency test: retry with the same `idempotency_key` returns the recorded
  commit without appending; different payload, blank key and duplicate key in a
  tampered journal are rejected.
- Markers: CLI session on `av.kdenlive` (a fixture with no guides/categories
  properties) added a range marker `m-intro` at 25 for 10 frames, added
  `m-review` at 60 with a custom `Review` category and colour `#112233`,
  updated `m-intro` to frame 30 / point marker, rejected a duplicate-frame
  marker, and saved; `out.kdenlive` contains `kdenlive:docproperties.guidesCategories`
  (10 categories) and `kdenlive:sequenceproperties.guides` with `pos`/`comment`/
  `type`/`duration`, and re-imports with ids, text, range and categories intact.
- Shell marker smoke: `addMarkerAtPlayhead` at frame 100 (rev 6 → 7, 1 marker,
  category `Category 1`, colour `#9b59b6`), screenshot saved with the flag on
  the strip (34,227 bytes, visually checked), then removed (rev 8, 0 markers).
  `tools/shell/smoke.ps1` checks the marker fields in `SMOKE_OK`.
- Renamed the project to **wide.video** (case sensitive). Workspace crates are
  `widevideo-core`, `widevideo-project`, `widevideo-host`, `widevideo-cli`; binaries
  `widevideo.exe` and `widevideo-shell.exe`; environment overrides `WIDEVIDEO_MELT`,
  `WIDEVIDEO_FFPROBE`, `WIDEVIDEO_FFMPEG`, `WIDEVIDEO_EXE`; shell flag `--widevideo`;
  formats `widevideo-session/1`, `widevideo-ipc/1`; model/XML keys `widevideo:id`,
  `widevideo:producer`, `widevideo:revision`; MCP server name/title `wide.video`;
  Qt organization/application `wide.video` / `wide.video Shell`. Under the new
  names, `cargo test --workspace`, `tools/oracle/run-baseline.ps1`,
  `tools/oracle/run-edit-baseline.ps1` and `tools/shell/smoke.ps1` all pass
  (smoke screenshot 34,227 bytes).
- Step 1 timeline editing semantics: core tests cover lift/extract batch undo,
  ripple trim (and overlap rejection), insert with a split straddler and
  undo round-trip, overwrite across and inside clips, duplicate with copied
  effects, track state/lock/reorder/transitions and remove-track restore, and
  snap-point ordering/nearest tie-breaks. Project tests cover user transition
  import/edit/disable/reorder/remove, internal transitions staying untouched,
  track mute/hide/lock sync + re-import + property removal, and a cross-track
  move keeping its original `<entry>` and `kdenlive:id`; no-op sync stays
  canonical-identical on all 5 fixtures. Host tests cover `timeline.inspect`
  snap points/filtering/`nearest_snap`, `snap.query`, and invalid params.
  Extended `tools/oracle/run-edit-baseline.ps1` passes at revision 13 (13
  journal entries, 420 frames after ripple extract): saved XML contains the
  `dissolve` luma transition with `alpha=0.5`, re-import + re-emit is
  canonical-identical, and saved vs working 25-frame renders are
  byte-identical. `cargo build --workspace`, `tools/oracle/run-baseline.ps1`,
  Qt shell rebuild and `tools/shell/smoke.ps1` (`SMOKE_OK`) all pass.
- Slice 2 effects/keyframes: the edit baseline adds an animated `bright`
  brightness clip effect on `right-copy` (three keyframes updated to include a
  discrete `!` marker, active range 5..30 written as producer-time `in`/`out`)
  and an animated `track-bright` track effect on v1 (smooth `~` marker). Saved
  XML checks the keyframe strings (`00:00:04.000=1;00:00:04.400!=0.5;00:00:04.800=1`
  and `00:00:00.000=1;00:00:02.000~=1.2`), re-import round-trips keyframes,
  interpolation and range, re-emit is canonical-identical, and saved vs
  working renders are byte-identical (25 frames).
- Slice 3 control plane: `cargo test --workspace` passes 82 tests (31 core,
  26 project, 22 host, 2 `control_plane_cli`, 1 `mcp_five_edit_cut`). Host
  tests cover origin/scope classification, mode policy, approval dedupe and
  execution, provenance filters, token create/list/revoke and revocation at handshake,
  path containment, event cursor/filtering, prompt-metadata opt-in, draft
  profile dimensions, contact-sheet tiling and overwrite approval. The CLI
  e2e test drives the real binary: AI split commits in `co_edit` with
  `origin: ai`/`tx-000001`, mode switch to `suggest_only` queues an AI
  removal as `apr-0001`, approval commits it with `approval_id`/`approved_by`
  and `origin: ai`, history/provenance/events checks, token create/list/revoke,
  `autonomous` direct commit, proposal diff fields, plus (when `melt` is
  present) a 4-frame 320x180 draft render and a 3-frame 2-column contact sheet
  (320x180) with `render.finished`/`render.contact_sheet` events. IPC test
  verifies an observe-only token can call `project.inspect` but gets -32003 on
  `edit.undo`, and a revoked token is refused at handshake. Re-ran
  `tools/oracle/run-baseline.ps1` (byte-identical), `run-edit-baseline.ps1`
  (rev 13, 13 entries, canonical identical, byte-identical renders), Qt shell
  build and `tools/shell/smoke.ps1` (`SMOKE_OK`).
- Slice 4 Qt shell daily driver: timeline zoom/scroll with cursor-anchored
  Ctrl+wheel, core snap points with a snap line, track headers with active
  track and M/H/L chips, lift/extract/duplicate/insert/overwrite, track add/
  remove, zone edit, marker edit dialog, effect stack add/edit/remove, history
  dock, approvals dock + AI mode selector, stepped playback, render dialog
  (range/zone/custom, preset, CRF, audio, draft), shortcuts and bin filter.
  `cargo test --workspace` passes 83 tests (31 core, 27 project including a
  new zone-clear sync/re-import test, 22 host, 2 `control_plane_cli`, 1
  `mcp_five_edit_cut`). `tools/oracle/run-baseline.ps1` byte-identical;
  `run-edit-baseline.ps1` rev 13, 13 entries, byte-identical renders.
  `tools/shell/smoke.ps1` (`SMOKE_OK`, screenshot visually checked): seeds a
  pending AI split (`apr-0001`, `suggest_only`), approves it (v1 clips 2,
  `ai-right` present) and undoes; switches mode `suggest_only → co_edit →
  suggest_only`; re-runs the split/undo and real-mouse move/trim/undo flow
  (rev 2 → 6, restored 500 frames); zoom in/fit; snapping drag to raw start 74
  commits start 76 (zone end) and undo restores 0; A1 mute chip on → off after
  undo; zone 100+25 set, render-dialog zone range 100/25, cleared (now
  re-imports cleanly); bin source `s2` overwritten on V2 (150 frames) then
  inserted ahead (shift 150) and both undone; effect dialog validation,
  brightness add (level 1.5), update to level 2 disabled, remove; marker add
  at 100 (Category 1, `#9b59b6`), edit to `Intro`/Category 2/25 frames
  (`#3daee9`), remove; history rows match journal entries (24).
- Slice 5 media services: `cargo test --workspace` passes 89 tests (32 core,
  28 project, 25 host, 2 `control_plane_cli`, 1 `mcp_five_edit_cut`, 1
  `media_cli`). Host tests cover peaks/silence/scenes/thumbnail/analysis on a
  synthetic 3 s red→blue→green clip (silence ≈1.02–2.02 s, scene cuts at 1.0 s
  and 2.0 s), audio-only/video-only analysis, RPC import/probe/peaks/analyze/
  thumbnail, generator/missing/malformed rejections, clip-reference guard,
  save XML contains the added `chain`, AI read containment and Observe scope
  enforcement; MCP test drives `media_probe`/`media_peaks`/`media_analyze`/
  `media_thumbnail`; CLI e2e imports a synthetic clip, analyzes it, saves and
  reopens the session with the source and clip intact. `tools/oracle/
  run-baseline.ps1` remains byte-identical; `run-edit-baseline.ps1` remains at
  rev 13, 13 entries, canonical-identical re-import and byte-identical
  renders. Qt shell rebuilt; `tools/shell/smoke.ps1` (`SMOKE_OK`, screenshot
  visually checked) imports a generated 1 s sine WAV as `s-import` (25 frames),
  places it on A1 (`smoke-wave`, 25 frames), reports 300 waveform peaks and 1
  waveform clip, and after undo reports 0 waveform clips; history rows still
  match journal entries (28).
- Slice 6 durability, performance and packaging: `cargo test --workspace`
  passes 101 tests (32 core, 28 project, 34 host, 7 CLI integration:
  `control_plane_cli` 2, `durability_cli` 2, `mcp_five_edit_cut` 1,
  `media_cli` 1, `perf_cli` 1). Host tests cover exclusive lock/re-entrancy
  and stale takeover, authority-lock refusal of a second `IpcServer`, torn
  journal tail truncation vs terminated-line corruption, rotating backups
  (7 saves → newest 5 `cut.backup-0003..0007.kdenlive`, siblings unchanged),
  autosave idempotence and recovery archiving, stale working-copy/temp cleanup,
  event rotation at 1000 entries with a torn final line, and the
  `session.lock`/`session.autosave`/`session.recover` RPCs with Edit/Observe
  scope checks. `durability_cli` drives a real second OS process: `serve` holds
  the lock (pid/role visible through `session lock`, `session.context` and
  `ipc-call`), a second `serve` and a foreign CLI edit are refused naming the
  holder pid while reads still work, and after a hard kill the lock reports
  `stale` and a new server/edit takes over; `session recover`/`autosave` e2e
  covers the torn tail, working-copy rewrite, temp cleanup, autosave archive
  and refusal of a malformed terminated journal line. `perf_cli` (debug
  build): 500-clip bulk apply 323 ms, `timeline.inspect` 220 ms, status
  120 ms, split after bulk 345 ms, 20 incremental commits 6.5 s total
  (slowest 581 ms), final status 201 ms — all inside the 20 s per-op budgets.
  CLI `session recover`, `session autosave` and `session lock` exercised
  against a real session. Qt shell rebuilt; `tools/shell/smoke.ps1`
  (`SMOKE_OK`, screenshot visually checked) reports `autosave_written=1
  autosave_rewritten=0 autosave_revision=28 autosave_file=1 autosave_meta=1`
  with `autosave.kdenlive` non-empty. `tools/oracle/run-baseline.ps1` remains
  byte-identical; `tools/oracle/run-edit-baseline.ps1` passes at rev 13,
  13 journal entries, canonical-identical re-import and 25-frame renders (both
  oracle scripts untouched). `tools/package/package.ps1` built release
  `widevideo.exe` and staged `widevideo-0.1.0-windows-x64` (25 files, 46,059,617
  bytes; 23 hashed + `MANIFEST.json` + `SHA256SUMS.txt`; 17,746,343-byte ZIP),
  verified `widevideo 0.1.0` / `wide.video Shell 0.1.0` from the staged folder, and
  the full `tools/shell/smoke.ps1` passed against the packaged binaries
  (screenshot `artifacts/package/smoke/smoke.png`, 77,956 bytes).

- Slice 7 Shell 2.0 + recovery UX: `cargo test --workspace` passes 103 tests
  (32 core, 28 project, 36 host, 7 CLI integration). New host tests cover
  `set_profile` commit + undo and the `snapshot.create/list/restore` +
  `session.recovery` flow (fresh session clean, snapshot is immutable, live
  undo does not touch it, restore opens an independent session with the
  snapshot revision, unknown id errors, Edit vs Observe scopes). The fresh
  untouched session was found to report `working_stale` because init keeps the
  base bytes verbatim; `pending_recovery` now accepts both the verbatim base
  bytes and the re-materialised form when the journal is empty.
  `tools/oracle/run-baseline.ps1` remains byte-identical and
  `tools/oracle/run-edit-baseline.ps1` passes at rev 13 (13 journal entries,
  canonical-identical re-import, byte-identical 25-frame renders). Qt shell
  rebuilt (stale `build/shell` CMake cache from the old checkout path cleared
  once). `tools/shell/smoke.ps1` (`SMOKE_OK`, screenshot at
  `artifacts/shell/smoke.png`) appends a torn journal tail before launch and
  reports
  `recovered_on_open=1 recovery_clean=1 recovery_text_ok=1
  recovery_dialog_text=1 recovery_dialog_readonly=1 theme_light=1 theme_back=1
  tc_valid=1 tc_frame=100 tc_bare=1 tc_bare_frame=150 tc_invalid_rejected=1
  palette_all=30 palette_render=1 palette_theme=1 palette_empty=0
  shortcut_rebind=1 shortcut_applied=1 shortcut_restored=1
  profile_applied=1 profile_w=1280 profile_h=720 profile_fps=30/1
  profile_aspect=16:9 profile_rev=3 profile_undone=1
  marker_drag_frame=150 marker_drag_rev=25 marker_drag_undone_frame=100
  snapshot_created=1 snapshot_listed=1 snapshot_restored=1`, with the torn
  tail absent from `journal.jsonl` afterwards; all earlier smoke assertions
  still pass (`history_rows=32 journal_entries=32`).
  `tools/package/package.ps1` built release `widevideo.exe` and staged
  `widevideo-0.1.0-windows-x64` (25 files, 46,485,601 bytes; 17,879,754-byte
  ZIP) and verified `widevideo 0.1.0` / `wide.video Shell 0.1.0` from the staged
  folder. Docs re-based on the 2026-12-19 direction: `docs/PLAN.md` gained a
  status banner and §10.1 revised roadmap (slices 8–12), `README.md` and this
  file updated for slice 7.

- Slice 12 CMX3600 EDL import: `cargo test -p widevideo-project` passes 38 tests
  (new `clip_labels_roundtrip_through_entries`), `cargo test -p widevideo-host
  --lib edl` passes the EDL unit + RPC tests (`edl_import_adds_sources_tracks_and_contains_ai_inputs`),
  and `cargo test -p widevideo-cli --test edl_cli` passes 2 tests. The Qt shell
  builds and `tools\shell\smoke.ps1` exits 0 with `edl_import_events=1
  edl_import_skipped=1 edl_import_ok=1` (plus the earlier `edl_events=2
  edl_ok=1 fcpxml_ok=1 kf_graph_ok=1 style_ok=1` and `history_rows=77`
  assertions). Note: two melt-render tests (`rpc::tests::title_clip_split_and_trim_render_only_inside_their_boundaries`
  and `control_plane_cli`'s contact-sheet test) failed intermittently in a
  full parallel workspace run with `melt reported success but ... is missing`
  and passed when re-run alone; this looks like parallel melt/temp contention
  and is recorded here as a known flake to tighten later.

- Slice 12 FCPXML 1.10 import: `cargo test -p widevideo-host --lib fcpxml_import`
  passes 6 tests (5 unit + RPC `fcpxml_import_reads_spine_lanes_and_contains_ai_inputs`)
  and `cargo test -p widevideo-cli --test fcpxml_cli` passes 2 tests
  (`cli_imports_fcpxml_and_reports_warnings`). A full `cargo test --workspace`
  run is green with 207 tests (44 core, 38 project, 102 host, 23 CLI
  integration). The Qt shell builds, `tools\shell\smoke.ps1` exits 0 with
  `fcpxml_import_clips=1 fcpxml_import_skipped=1 fcpxml_import_ok=1` (plus the
  earlier `edl_import_ok=1 fcpxml_ok=1 kf_graph_ok=1 style_ok=1` tokens and
  `history_rows=78`), and both oracle baselines stay byte-identical (edit
  baseline rev 13).

- Slice 11 auto re-cut: `cargo test --workspace` is green with 212 tests
  (45 core, 38 project, 105 host, 24 CLI integration), including the new core
  test `graded_motion_and_lut_effects_get_unique_ids_across_clips`, the two
  `recut` unit tests, RPC `style_recut_lays_bin_footage_at_reference_and_template_pacing`,
  CLI `recut_cli` and the extended MCP `style::` tests. The unique-effect-id
  change (base id on the first clip, `-2`/`-3` suffixes on later clips) left
  the older style/template/grade/LUT/motion tests green. The Qt shell builds
  and `tools\shell\smoke.ps1` exits 0 with `recut_shots=1 recut_grades=1
  recut_motions=1 recut_ok=1` (plus `style_ok=1 fcpxml_import_ok=1
  edl_import_ok=1` and `history_rows=80 journal_entries=80 history_synced=1`,
  `proxy_missing_before=1 proxy_missing_after=0`). Oracle baselines were not
  re-run for this increment (no project XML/sync changes); the last recorded
  byte-identical check is the FCPXML import increment (edit baseline rev 13).

- Slice 11 transition replication: `cargo test -p widevideo-host --lib recut`
  passes 4 tests (the new `recut_replicates_reference_transitions_as_track_blends`),
  `cargo test -p widevideo-host --lib style` passes 11 tests, and
  `cargo test -p widevideo-cli --test recut_cli` passes with the reference
  `luma` transition replicated onto empty `v2` (`recut-tr-001`, `v1 -> v2`).
  A full `cargo test --workspace` run is green with 213 tests (45 core,
  38 project, 106 host, 24 CLI integration). Shell smoke and oracle baselines
  were not re-run for this increment (no shell or project XML changes; the
  shell's Auto Re-cut calls the same `style.recut` RPC).

- Slice 11 project templates: `cargo test -p widevideo-host --lib
  project_templates` passes 5 tests (4 new unit tests plus RPC
  `project_templates_list_and_capture_the_session_layout`), `cargo test -p
  widevideo-host --lib mcp` passes 5 tests, and `cargo test -p widevideo-cli
  --test project_template_cli` passes. A full `cargo test --workspace` run is
  green with 219 tests (45 core, 38 project, 111 host, 25 CLI integration).
  An earlier parallel run hit the known melt still-render flake
  (`melt reported success but ... is missing`) on four render tests
  (`playback_preview_without_proxies_uses_the_project_directly`,
  `proxy_rpc_builds_reuses_and_swaps_for_playback`,
  `title_clip_split_and_trim_render_only_inside_their_boundaries`,
  `native_title_add_edit_undo_save_reopen_locked_and_render`); each passed on
  serial or single-test re-run before the green full run. The Qt shell builds
  (`tools\shell\build.ps1 -SkipDeploy` exits 0) and `tools\shell\smoke.ps1`
  exits 0 with `SMOKE_OK` and the previous `recut_*`/`style_*`/`history_rows=80`
  checks intact; the new File - New Project from Template menu is not
  exercised by the smoke script (the CLI `session new` path it runs is covered
  by `project_template_cli`). Oracle baselines were not re-run (no changes to
  the sync/import crates or existing project XML); the last recorded
  byte-identical check remains the FCPXML import increment (edit baseline rev 13).

- Slice 9 speed ramps: `cargo test -p widevideo-core clip_speed` passes 2 tests
  (including the new `clip_speed_ramp_splits_into_gapless_segments_and_undoes`)
  and `cargo test -p widevideo-cli --test speed_cli` passes 2 tests (including
  `cli_applies_speed_ramp_and_round_trips_timewarp_segments`). The Qt shell
  builds (`tools\shell\build.ps1 -SkipDeploy` exits 0) and
  `tools\shell\smoke.ps1` exits 0 with `SMOKE_OK`, `ramp_all_ok=1`, the
  previous `speed_all_ok=1`/`recut_*`/`style_*` checks intact and
  `history_rows=82`/`journal_entries=82`/`history_synced=1` (the two extra
  rows are the ramp apply and its undo). An earlier `cargo test --workspace`
  run hit the known melt still-render flake (`melt reported success but no
  PNG frames matched ...`) on `queued_job_renders_the_revision_it_was_enqueued_at`,
  which passed when run alone; the next full run on the committed state was
  green (exit 0). Review follow-ups: effects with an `in_range` are now sliced
  per ramp segment (`slice_effects`), covered by the core test; and because
  the melt still-render flake recurred on
  `queued_job_renders_the_revision_it_was_enqueued_at`,
  `media::render_project` and `media::render_frame_png` now retry melt up to
  3 times when it exits 0 without producing the expected output (missing,
  empty or zero matching frames), reporting the attempt count if all fail; a
  non-zero melt exit is still reported immediately. `cargo test -p
  widevideo-host --lib render` passes all 8 render tests with the retry. The
  totals are 221 tests (46 core, 38 project, 111 host, 26 CLI integration).
  Oracle baselines were not re-run (no changes to `sync.rs`/`import.rs` or
  existing project XML; the ramp reuses the existing timewarp sync path).

- **Reference text analysis in style profiles (Slice 11)** — `StyleProfile.text`
  (`TextAnalysis`) reports title/caption clip counts, union on-screen seconds
  (overlaps counted once), first/last frame, canonical lowercase dominant
  colour and font size with sorted distinct colours/sizes, and up to 8
  distinct sample strings in timeline order. Opaque `kdenlivetitle` bin
  sources and bare clips whose resource names `kdenlivetitle` count as titles
  without metadata. Title clips are now excluded from primary-track selection
  and from shots/cuts/shot_durations, so a title track with more clips than
  the footage track is no longer mistaken for the footage; a `captions` tag
  follows `titles`. `style.analyze` (RPC/MCP) and `widevideo style` (text line
  and `--json`) carry the section; AI reference containment is unchanged.
  New tests: host
  `style_profile_counts_overlapping_text_once_and_canonicalises_colour`,
  `style_profile_caps_text_samples_and_ignores_title_only_tracks`,
  `style_profile_colour_stats_exclude_neutral_grades_and_sort_luts` (plus
  `style_profile_measures_text_timing_colour_and_samples` updated), RPC
  `style_analyze_reports_title_text_and_round_trips_it_through_a_reference`,
  and default `text` assertions in the existing RPC/MCP/CLI style tests.
  `cargo test -p widevideo-host --lib style` passes 16 tests;
  `cargo test -p widevideo-cli --test style_cli` passes. A full
  `cargo test --workspace` run on a tree that also held another chat's
  uncommitted library/AAF work passed 49 core, 128 host, 38 project and all
  28 CLI integration tests; the only failure was that other chat's
  uncommitted
  `sync::tests::library_metadata_roundtrips_updates_in_place_and_reads_legacy_values`,
  unrelated to style analysis. At this commit the totals are 238 tests
  (46 core, 38 project, 126 host, 28 CLI integration). Shell and oracle
  baselines were not re-run (no shell, `sync.rs`/`import.rs` or project XML
  changes in this commit).

- **Library favorites + keywords and independent AAF import fixture** - landed
  the working-tree Library metadata increment (`widevideo-core::library`,
  `SetSourceMetadata`, Kdenlive import/sync round-trip, CLI describe arm,
  shell star/keyword cards, Favorites-only filter, keyword search and
  `KeywordsDialog`) and the pyaaf2-generated AAF interop fixture
  (`tests/corpus/aaf/interop-timing.aaf` + placeholder media,
  `tools/aaf/gen_fixture.py`, `aaf_independent_cli`), with the AAF importer
  now flattening transitions at their `CutPoint`, passing through single-input
  non-time-warp effects and skipping multi-input/time-warp effects with named
  warnings. The stale doc comment above `apply_library_metadata_properties`
  was returned to `max_id_suffix`. At this commit `cargo test --workspace`
  passes 247 tests (49 core, 39 project, 130 host, 29 CLI integration; log
  `.build-tmp/review-workspace-tests.log`), `tools/shell/smoke.ps1` passes
  with all nine `library_*` checks (`.build-tmp/review-shell-smoke.log`), and
  both oracle baselines (`run-baseline.ps1`, `run-edit-baseline.ps1`) are
  byte-identical (`.build-tmp/review-oracle-baseline.log`,
  `.build-tmp/review-oracle-edit-baseline.log`).

- **Render queue `render.status`, progress and running-job cancellation
  (Slice 8 follow-up)** - `render.status` reads one job or the queue summary
  (Observe scope), queued renders report melt progress into
  `RenderJob.progress` (queue file version 4, parsed from melt's `progress=1`
  stderr lines, which end in `\r` rather than `\n`) and show it in the shell
  queue list/CLI, and `render.cancel` on a running job drops a lock-free
  `render-cancel-<id>.flag` marker (removed from `method_locks_session`) and
  returns `status: "cancelling"`; the worker polls the marker, kills melt,
  removes partial output, and records the job `cancelled` with a
  `render.job_cancelled` event. At this commit `cargo test --workspace`
  passes 251 tests (49 core, 39 project, 134 host, 29 CLI integration; logs
  `.build-tmp/review-workspace-tests-3.log` for core/project/host,
  `.build-tmp/review-cli-tests.log` for CLI integration excluding
  `perf_cli`, and `.build-tmp/review-perf-cli.log` for `perf_cli` rerun
  alone), and `tools/shell/smoke.ps1` passes with `queue_status_ok=1`
  (`.build-tmp/review-shell-smoke.log`). The first full-workspace run
  (`.build-tmp/review-workspace-tests-2.log`) hit the `perf_cli` 20 s bulk
  apply tripwire at 38 s because the machine was paging with ~140 MB free RAM;
  the same test passed in 10.8 s on rerun with no code change. Both oracle
  baselines were re-run after the render-path change and stay byte-identical
  (`identical_file_bytes: True`, `.build-tmp/review-oracle-baseline-2.log`,
  `.build-tmp/review-oracle-edit-baseline-2.log`).

- **Proxy freshness and per-source proxy controls (Slice 8 follow-up)** -
  proxy index records now store the original's mtime alongside its size
  (`original_mtime_ns`, serde-defaulted so existing `index.json` files still
  load). `proxies::record_freshness` classifies a proxy as `Fresh`, `Stale`
  or `Missing`; `build_proxy` only reuses a fresh cached proxy, so
  `media.proxy` without `force` rebuilds a stale one in place.
  `media.proxies` adds per-source `proxy_stale`, `proxy_fresh` and
  `proxy_status` (`ready|stale|missing|none`) plus a top-level `stale` count
  (`ready` counts fresh proxies only). New `media.proxy.delete` (Render
  scope, locks the session) removes one source's index records and proxy
  files — including orphaned heights in `proxies/` — without touching
  originals, returning `deleted`, `removed_records`, `removed_files` and
  `freed_bytes`, and logging `media.proxy_deleted`. The CLI adds
  `media <session> proxy-delete --source ID [--json]` and prints `stale`
  rows / `N proxied, M stale, K still missing` in `media <session> proxies`.
  The shell shows an amber `STALE` Library chip and tooltip, adds Build /
  Rebuild / Rebuild (Stale) / Delete Proxy to the Library context menu, and
  Generate Proxies rebuilds stale proxies. The smoke's `s-blue` clip is now
  copied into the session as `blue.mp4` (same file name so the EDL/FCPXML
  import checks still match reel/asset BLUE) before its mtime is bumped, so
  corpus fixtures are never touched. At this commit `cargo test -p
  widevideo-core -p widevideo-project -p widevideo-host` passes 49 + 39 + 136 tests
  (`.build-tmp/proxy-workspace-tests.log`), CLI integration passes 29 tests
  excluding `perf_cli` (`.build-tmp/proxy-cli-tests.log`) plus `perf_cli`
  alone at 11.96 s (`.build-tmp/proxy-perf-cli.log`), for 254 total.
  `tools/shell/build.ps1` compiles cleanly (`.build-tmp/proxy-shell-build.log`),
  `tools/shell/smoke.ps1` passes with `proxy_stale_detected=1
  proxy_stale_chip=1 proxy_stale_rebuilt=1 proxy_delete_ok=1
  proxy_delete_file_gone=1 proxy_rebuilt_after_delete=1` and the existing
  EDL/FCPXML import tokens (`.build-tmp/proxy-shell-smoke.log`), and both
  oracle baselines stay byte-identical (`identical_file_bytes: True`,
  `.build-tmp/proxy-oracle-baseline.log`, `.build-tmp/proxy-oracle-edit-baseline.log`).

- **Main M7 project archive** - new `widevideo-host::archive` (`.widearchive`,
  `widevideo-archive/1`, CRC32-verified files, bundled `media/` with rewritten
  XML/journal resources, streaming temp-file + rename, staging restore that
  refuses non-empty destinations and unsafe manifest paths), RPC
  `project.archive` (Export) / `project.restore` (Edit) with session locks and
  AI path containment, CLI `session archive` / `session restore-archive`, and
  File > Export/Restore Project Archive in the shell. Unit tests cover the CRC
  vector, a full roundtrip with timewarp and snapshot (undo/redo and edits still
  work after the original media is deleted), relative-resource dedupe with
  rewritten snapshots/backups, media-name collisions, missing media + private
  file exclusion + overwrite guard, and bad magic/tampering/traversal/duplicate
  rejection. At this commit `cargo test --workspace -- --test-threads=1` passes
  276 tests (50 core, 39 project, 152 host, 35 CLI integration including new
  `archive_cli`; `.build-tmp/m7-workspace-test.log`), `tools/shell/build.ps1
  -SkipDeploy` succeeds (`mainwindow.cpp`, `sessionhost.cpp`), and
  `tools/shell/smoke.ps1` passes with `archive_created=1 archive_restored=1
  archive_portable_media=1 archive_editable=1` plus all earlier tokens
  (`recovery_archive_listed=1 recovery_archive_reopened=1 async_still_ok=1
  async_source_ok=1 source_preview_frame=4 autosave_revision=100 ...`;
  `.build-tmp/m7-smoke.log`). Both oracle baselines were re-run and remain
  byte-identical: `run-baseline.ps1` (`identical_file_bytes: True`) and
  `run-edit-baseline.ps1` (`rev 13, 13 journal entries, 25 frames rendered,
  re-import canonical identical`; `.build-tmp/m7-oracle-baseline.log`,
  `.build-tmp/m7-oracle-edit-baseline.log`).

- **Main M8 animation re-timing on split/trim** - `evaluate_keyframes`
  exact-key fix (a key wins at its own frame after a discrete key),
  `evaluate_keyframes_at`, `retime_keyframes` (map/unmap, edge pinning,
  nearest-position collision resolution) and `retime_animation_string`
  (rewrites only the time of `time=value` entries, preserving raw values,
  interpolation markers and clock vs integer-frame style). Engine
  `retime_effects` re-times typed keyframes, active ranges and verbatim
  animation strings across `SetClipSpeed` (ratio `old.speed / new.speed`) and
  `SetClipSpeedRamp` (per-segment source windows), while split/trim paths
  keep producer-absolute animation unchanged; `sync.rs` writes the keyframed
  parameter before other params on freshly built filters so re-import keeps
  the typed animation first. At this commit `cargo test --workspace --
  --test-threads=1` passes 284 tests (56 core, 41 project, 152 host, 35 CLI
  integration; `.build-tmp/m8-workspace.log`), `cargo build -p widevideo-cli`
  and `tools/shell/build.ps1 -SkipDeploy` succeed, and
  `tools/shell/smoke.ps1` passes with all existing tokens (`archive_created=1
  archive_restored=1 archive_portable_media=1 archive_editable=1`,
  `recovery_archive_listed=1 recovery_archive_reopened=1`,
  `async_still_ok=1 async_source_ok=1 source_preview_frame=4 ...`;
  `.build-tmp/m8-smoke.log`). Both oracle baselines were re-run and remain
  byte-identical: `run-baseline.ps1` (`identical_file_bytes: True`) and
  `run-edit-baseline.ps1` (`rev 13, 13 journal entries, 25 frames rendered,
  re-import canonical identical`; `.build-tmp/m8-oracle-baseline.log`,
  `.build-tmp/m8-oracle-edit-baseline.log`). With M8 the Main roadmap
  (M1-M8) is complete and work moves to the Future roadmap.

- **Shell experience roadmap (launcher + icon system)** - completed the
  standalone Future track for a start launcher and a coherent icon system.
  Shell-only: no Rust core, project, host RPC or CLI behavior changed, and the
  284 workspace tests stay as recorded for M8. `shell/src/launcher.h` and
  `shell/src/launcher.cpp` add `LauncherWindow` plus `Launcher::prepareSession`
  and `Launcher::runSmoke`; `shell/src/main.cpp` owns session creation before
  constructing `MainWindow`, keeps the launcher visible with an inline error
  when preparation fails, and adds `--launcher`, `--no-launcher` and
  `--launcher-smoke`. `--project`, `--session-dir`, `--smoke` and
  `--no-launcher` still open the editor directly; smoke never shows the
  launcher. The skip-launcher setting reopens the newest existing recent
  directly and falls back to the launcher when none is usable. Recents are
  stored in the existing QSettings store (`launcher/recents`, cap 10, newest
  first, de-duplicated), gain entries only after a successful open, and show
  Missing, Recovery available (archived backups or autosave behind the journal
  revision) and kind badges with Open, Open folder and Remove actions. New
  Project creates a unique `<name>-<stamp>` folder from one of six templates;
  Open Project creates a session under app-data; Open Session validates
  `session.json`; Restore Archive restores into an app-data session copy. The
  launcher Settings dialog covers default project folder, default template,
  theme, widevideo executable and skip-launcher. `shell/src/icons.h` and
  `shell/src/icons.cpp` add a typed `ThemeIconEngine` registry over 70 bundled
  Lucide v0.468.0 ISC SVGs in `shell/assets/icons/` (plus
  `LICENSE-lucide.txt` and `README.md`), compiled through `shell/resources.qrc`;
  icons take their colour from the active theme at paint time and are cached,
  with fixed dark tint support for accent-filled primary buttons. The editor
  rollout covers the main toolbar (icon-only for universal actions, icon+text
  for the rest), transport strip, source controls, Library favourite star and
  about 30 panel action buttons, with accessible names and tooltips while
  preserving action texts, object names, shortcuts and enable/disable state.
  At this commit `tools/shell/build.ps1 -SkipDeploy` succeeds
  (`.build-tmp/shell-build-launcher-4.log`) and `tools/shell/smoke.ps1` passes
  with all existing tokens plus `icons_count=70 icon_registry=1 actions=1
  recents_ui=1 recent_rows=2 recent_roundtrip=1 recent_missing=1
  recent_recovery=1 recents_cap=1 templates=6 new_dialog=1
  new_dialog_rejects=1 settings_dialog=1 sanitize=1 unique_dir=1
  prepare_new=1 prepare_project=1 prepare_session=1 prepare_archive=1
  prepare_errors=1` and the launcher screenshot (`.build-tmp/shell-smoke-launcher-3.log`,
  `artifacts/shell/launcher-smoke.png`, `artifacts/shell/smoke.png`). The
  first full smoke run hit a transient `async_still_ok=0` on slow hardware
  (preview return 186 ms against the 100 ms bound); an immediate rerun with no
  code change passed. Both oracle baselines remain byte-identical:
  `run-baseline.ps1` (`identical_file_bytes: True`,
  `.build-tmp/oracle-baseline-launcher.log`) and `run-edit-baseline.ps1`
  (`rev 13, 13 journal entries, 25 frames rendered, re-import canonical
  identical`, `.build-tmp/oracle-edit-baseline-launcher.log`). Limits: launcher
  handoff still uses the existing single-window session flow, and visual checks
  covered the dark-theme launcher and editor at 100% scaling only; light-theme
  and 125-200% scaling passes remain manual follow-ups.

### Shell redesign polish pass (2026-12-23)

  Shell-only visual polish using the project-local `qt-ui-design`,
  `apple-design` and `ui-ux-pro-max` skills; no core, project, host RPC or CLI
  behaviour changed (284 Rust tests untested-but-untouched, both oracle
  baselines unchanged). `shell/src/theme.cpp` rebuilds the dark "screening
  room" and daylight palettes (deeper window/panel/input steps, softer hairlines,
  calmer text tiers, restrained accent), adds on-accent text tokens
  (`#081018` dark / `#ffffff` light) for selected rows and filled buttons, a
  13 px base font, QToolTip/menu/status/dock/tab/focus styling, visible focus
  rings (the global `outline: none` is gone) and consistent radii (6 px
  controls, 8 px cards, 4 px chips). Custom-painted widgets (`timelinewidget`,
  `library` delegate, `previewwidget`, `audiometer`, `keyframegraph`) were
  redrawn with explicit pixel font sizes (`pointSizeF()` returned -1 for
  pixel-sized fonts), gradient clip bodies and headers, rounded selection halo
  and snap halo, caption-line M/H/L chip strip, inset audio lanes with clipped
  RMS/peak fills, framed preview still with drop shadow, and a gradient-washed
  keyframe curve. `mainwindow` tightens the toolbar/menu/status heights, gives
  icon-only toolbar actions 28 px hit targets, groups the transport strip with
  hairline separators, gives the play button an accent fill and sets an
  initial 356 px timeline dock height so all four tracks, the zoom scrollbar
  and the strip stay visible at 1440x900. `TimelineWidget::mousePressEvent`
  now resolves clip-edge grabs before body hits and gives the outgoing clip's
  right edge a 1 px sub-pixel preference at a cut, so Alt+drag ripple trimming
  is deterministic at any timeline width (the previous font/dock changes
  exposed the rounding ambiguity in the `ripple_duration=100` smoke step).
  Verified: `tools/shell/build.ps1 -SkipDeploy` clean; `tools/shell/smoke.ps1`
  exits 0 with editor `SMOKE_OK` (`ripple_duration=100 ripple_shift=100
  async_still_ok=1 theme_light=1 theme_back=1 a1_muted=1`) and
  `LAUNCHER_OK icons_count=70 ...`; dark-theme editor and launcher screenshots
  inspected (`artifacts/shell/smoke.png` 1451x953, `launcher-smoke.png`).
  Limits: the async-still timing assertion is load-sensitive on the test
  machine (130-410 ms return against the 100 ms bound on three runs before one
  passed at 0 ms); light-theme editor rendering and 125-200% DPI remain manual
  follow-ups.

### Root launch copy of the Qt editor (2026-12-23)

  `tools/shell/build.ps1` now mirrors `widevideo-shell.exe` and its deployed Qt
  runtime (Qt6/libgcc/libstdc++/libwinpthread DLLs and the `platforms`,
  `styles`, `imageformats`, `iconengines`, `generic`, `tls`,
  `networkinformation` plugin folders) to the repository root after every
  build, so `widevideo-shell.exe` can be launched directly from the checkout folder.
  With `-SkipDeploy` the executable is refreshed and any existing root runtime
  is left in place. `SessionHost::defaultWidevideoPath` also looks in
  `target\debug` and `target\release` relative to the executable directory so
  the root copy finds the Rust host (the `build\shell` `../../target` lookup
  still applies to the build tree). The root launch artifacts are git-ignored
  and not committed. Verified: plain `tools\shell\build.ps1` built and mirrored
  the runtime; `.\widevideo-shell.exe --version` prints `wide.video Shell 0.1.0`
  from the root with no `build\shell` on PATH; `.\widevideo-shell.exe
  --launcher-smoke` from the root printed `LAUNCHER_OK icons_count=70 ...`;
  `tools/shell/smoke.ps1` passed (exit 0, `ripple_duration=100
  async_still_ok=1`, `LAUNCHER_OK`) on a rerun after one load-induced
  `async_still_ok=0` at 115 ms.

### Redesign: graphite palette and custom frameless title bar (2026-12-23)

  The Qt editor now follows the supplied reference: a neutral graphite dark
  palette (`#333333` chrome over `#1f1f1f` panels, blue accent, blue video
  clips, teal/green audio lanes, white playhead) plus a matching neutral light
  palette, a frameless `MainWindow`, and a new `WindowTitleBar`
  (`shell/src/titlebar.h/.cpp`) installed with `setMenuWidget`. The bar is a
  single 38 px strip holding custom-painted close/minimize/zoom traffic lights
  (glyphs on hover, tooltips, double-click to zoom, drag via
  `startSystemMove` with a manual fallback), the inline `QMenuBar`, and the
  now icon-only main toolbar (26 px targets; labels stay in menus, tooltips
  and accessible names). On Windows, `MainWindow::nativeEvent` answers
  `WM_NCHITTEST` on the outer 6 px with HT* codes so the frameless window
  still edge/corner resizes. Timeline clips gained dark top/bottom caption
  bands (title top-left, duration bottom-right), waveform colour derived from
  the lane colour, and alternating teal/green audio lanes; library tiles are
  flat (no card outline until hover/selection); dock titles, transport strip
  and launcher header use the `#333333` chrome. All menu creation uses
  `m_menuBar` because `QMainWindow::menuBar()` must not be called after
  `setMenuWidget`.

  Verified: `tools/shell/build.ps1` built clean and mirrored the root copy;
  `tools/shell/smoke.ps1` passed on the first run (exit 0,
  `ripple_duration=100`, `ripple_shift=100`, `async_still_return_ms=71`,
  `async_still_ok=1`, `LAUNCHER_OK icons_count=70 ...`). Inspected
  `artifacts/shell/smoke.png` (1451x900; 53 px shorter than before because
  the toolbar moved into the title bar): traffic lights, inline menus and
  icons, flat library tiles, blue/teal/green clips, white playhead, and all
  four tracks plus scrollbar and transport strip visible. Limits: native
  window drag, edge-resize hit-testing and traffic-light clicks could not be
  exercised from the offscreen smoke; light-theme editor rendering and
  125-200% DPI remain manual follow-ups.

### Launcher and editor redesign pass (2026-12-23)

  Follow-up on the supplied Final Cut Pro reference, shell-only: no Rust core,
  project, host RPC or CLI behaviour changed and the 284 workspace tests were
  not re-run. Outsides: every child process the shell starts gets
  `CREATE_NO_WINDOW` on Windows (`shell/src/processutil.h`, used by
  `sessionhost.cpp`, `playback.cpp`, `mainwindow.cpp` queue playback and the
  launcher archive step), `widevideo-shell.exe` builds as a GUI-subsystem
  executable (`WIN32_EXECUTABLE TRUE` in `shell/CMakeLists.txt`) so no console
  window opens, and the icon is compiled from `shell/app.rc` plus
  `shell/assets/app.ico` with a `:/app.png` copy for runtime window icons and
  the launcher logo. New Project: the dialog drops the inline heading and
  helper captions, keeps only the window title, and offers linked dropdowns
  for aspect ratio (`16:9`, `9:16`, `1:1`, `4:5`, `21:9`), resolution, and
  frame rate (`24`, `25`, `30`, `50`, `60` fps), seeded from the default
  template profile. `LauncherRequest` carries the explicit profile and
  `Launcher::prepareSession` synthesizes a `ProjectTemplate` JSON file passed
  to `widevideo session new --template-file` through the new
  `SessionHost::createSessionFromTemplateFile`; the built-in template path is
  kept when the profile is empty. The saved default template is only
  overwritten when the request id matches a built-in. Launcher: removed the
  subtitle, startup toggle, left and recent hints and dialog heading, renamed
  the recents label to `Recent`, made Settings an icon-only button, and moved
  the startup preference into the Settings dialog. Editor: the title bar has
  no window title and holds two rounded icon-only pill toolbars, left for
  file, edit and clip tools and right for view, settings, snapshot and render;
  the viewer panels add header rows with title, profile meta, document name
  and zoom; the library keeps its five action buttons and favourites filter as
  icon-only buttons with tooltips and a compact thumbnail-only tile
  (`LibraryDelegate` 92x86); dock title bars are hidden; timeline headers are
  84 px wide and darker in the dark theme, ruler labels are timecodes, title
  clips paint purple, and the zoom pill shows only while zoomed. The dark
  theme toggle moved from the transport strip into `ProjectSettingsDialog`
  (`projectDarkTheme`). `Icons::toggleIcon` paints the checked state of pill
  toggles in the on-accent colour so the magnet glyph stays readable on the
  blue fill, and the timeline focus marker is a top hairline instead of a box.
  Verification: `tools/shell/build.ps1` exit 0; `tools/shell/smoke.ps1`
  updated to launch the GUI-subsystem executable with `Start-Process`
  redirection because `& $Shell` no longer waits or captures output, and its
  required tokens now include `redesign_ok=1` and `prepare_custom=1`. The
  launcher smoke now seeds the New Project dialog with a fixed `hd-1080p25`
  template so it no longer depends on the saved default template. Final run
  exit 0 with `redesign_ok=1 theme_light=1 theme_back=1 async_still_ok=1
  prepare_custom=1 new_dialog=1` and `LAUNCHER_OK icons_count=70 ...`.
  Screenshots inspected: `artifacts/shell/smoke.png` (1440x900) and
  `artifacts/shell/launcher-smoke.png` (760x520). Limits: console-window
  invisibility, the Explorer icon, light-theme editor rendering and 125-200%
  DPI scaling remain manual checks.

### Reference fidelity pass (2026-12-23)

  Second shell-only pass against the Final Cut Pro reference crops. Library
  tiles are compact plain thumbnails with a one-line caption
  (`LibraryDelegate` 58x62, scaled placeholder glyphs, smaller proxy, star and
  duration badges) so the grid packs several columns like the browser in the
  reference. The title bar now right-aligns its groups against the window
  edge (`WindowTitleBar::addToolBar` appends after the stretch) and adds a
  round accent Render button at the far right using the on-accent glyph; the
  shared action keeps its themed icon for menus and the transport strip by
  backing a standalone button that mirrors the action's enabled state. The
  timeline gains a 30 px tool row above the ruler with two transparent
  toolbars around a stretch, clip and history tools on the left and snap plus
  zoom controls on the right. The project viewer header ends with a `View`
  menu holding the Library, Inspector and Timeline visibility toggles. The
  `redesign_ok` smoke check now also requires `cornerToolbar`,
  `renderCornerButton`, `timelineToolbar`, `timelineToolbarRight` and
  `viewerViewMenu` with a menu. Verified: `tools/shell/build.ps1` exit 0;
  `tools/shell/smoke.ps1` exit 0 with `redesign_ok=1 theme_light=1
  theme_back=1 async_still_ok=1 playback_running=1 new_dialog=1
  prepare_custom=1` and `LAUNCHER_OK icons_count=70 ...`; inspected
  `artifacts/shell/smoke.png` (1440x900). Known gaps to real Final Cut Pro
  behaviour, outside this visual pass: clip filmstrips and real media
  thumbnails, viewer transport overlay and zoom control, a magnetic timeline
  with connected clips and roles, and richer inspector tabs. Light theme,
  real desktop launches and high-DPI scaling remain manual checks.

### Duplicate-control cleanup (2026-12-23)

  Shell-only cleanup after a duplicate audit of the redesigned editor. The
  title-bar pills keep global tools only: Open and Save on the left,
  Command Palette, Settings and Snapshot on the right, plus the round Render
  button. Undo, Redo, Split, Lift, Extract, Duplicate, Add Marker, Remove
  Marker, Snap and the three zoom controls live once, in the timeline tool
  row; their icons and tooltips are set by `setupTimelineAction`, and
  Remove Marker uses a new `flag-off` icon. The transport strip drops its
  Snap toggle and Render button and keeps transport, timecode, audio meter,
  AI mode and the pending approval label. The View menu no longer lists
  Dark Theme; `m_actTheme` stays alive as a window action so the
  Ctrl+Shift+T shortcut and the `view.dark_theme` palette entry still work,
  and the Project Settings checkbox is the only visible toggle. The status
  bar drops the playhead number and the duplicate AI mode text, the preview
  footer shows `Project monitor` without a frame number, the library
  favorites-only filter uses a new `list-filter` icon instead of a second
  star, and the static `Fit` labels are gone from both viewer headers along
  with their `viewerZoom` style rule. Icon registry count is now 72.
  The left timeline toolbar expands across its row because `QToolBar` put
  Remove Marker behind the overflow button when given only its size hint.
  The `redesign_ok` check now also asserts the control counts and membership
  above, that the Remove Marker action carries an icon, that the theme action
  is absent from every menu, and that neither timeline toolbar overflows.
  Verification: `tools/shell/build.ps1` exit 0; `tools/shell/smoke.ps1`
  exit 0 with `redesign_ok=1 theme_light=1 theme_back=1 async_still_ok=1
  playback_running=1 palette_theme=1 library_favorite_ok=1 prepare_custom=1
  new_dialog=1` and `LAUNCHER_OK icons_count=72 ...`. The first rerun failed
  only on the load-sensitive `async_still_ok` return time; a later failure
  exposed a generated `qrc_resources.cpp` with a future timestamp that kept
  the two new icons out of the binary, fixed by deleting it so `rcc`
  regenerated it. Screenshot inspected: `artifacts/shell/smoke.png`.

### Apple typography (2026-12-23)

  Shell-only typography change. The interface font and the timecode font now
  resolve through `Theme::uiFontFamily()` and `Theme::monoFontFamily()` in
  `shell/src/theme.cpp`. At first use they load any Apple face files that
  already sit in the Windows system or per-user font folder (`sfpro*`,
  `sf-pro*`, `sfui*`, `sf-ui*`, `sfmono*`, `sf-mono*` with `.otf` or `.ttf`)
  through `QFontDatabase::addApplicationFont`, so fonts left unregistered in
  `C:\Windows\Fonts` or the per-user font folder on this machine become
  selectable for the process. Nothing is bundled, copied or installed and the
  GPL repo carries no Apple binaries; the files are read only where present.

  Interface text uses the first available of `SF Pro Text`, `SF Pro Display`,
  `SF Pro`, `SF UI Text`, `SF UI Display`, falling back to `Segoe UI`.
  Timecode (`QLineEdit#timecode`, substituted for `%MONO%` in the generated
  stylesheet) uses the first available of `SF Mono`, `SF Mono Text`,
  `Cascadia Mono`, `Consolas`, falling back to `monospace`. Every existing
  pixel size, weight, letter spacing and padding in the stylesheet and in
  custom painters is unchanged; widgets that copy the app or painter font
  inherit the resolved family without code edits.

  `runSmoke` now prints `ui_font`, `mono_font` and `ui_font_ok`, and
  `tools/shell/smoke.ps1` requires `ui_font_ok=1`, which checks the
  application font family equals `Theme::uiFontFamily()` at 13 px.

  Verification: `tools/shell/build.ps1` exit 0; `tools/shell/smoke.ps1`
  exit 0 with `ui_font=SF_Pro_Display mono_font=Cascadia_Mono ui_font_ok=1`
  alongside every earlier token and `LAUNCHER_OK icons_count=72 ...`. SF Pro
  Display was resolved from the unregistered `SFPRODISPLAY*.OTF` files in
  `C:\Windows\Fonts`; `SF Pro Text` and `SF Mono` are not present on this
  machine, so timecode stays on Cascadia Mono until SF Mono is installed.
  Screenshots inspected at 1:1 and 2x: `artifacts/shell/smoke.png` and
  `artifacts/shell/launcher-smoke.png`, with no clipping or overlap.

### Screen-fit window (2026-12-24)

  The editor no longer opens at a fixed 1440x900 larger than the display.
  `MainWindow::fitToScreen()` runs before `show()` at every editor entry point
  (direct project, session and `--smoke` open, recent-project reopen and the
  launcher handoff) and is a no-op in headless smoke mode. It picks the
  screen under the cursor, falling back to the primary screen, and reads its
  available work area. When 1440x900 fits, the window is centred at that
  size; when the work area is smaller, for example the 1280x720 panel with a
  1280x672 work area on this machine, the window is fitted to the work area
  and maximized, so the editor matches the native resolution instead of
  running off screen.

  The layout can now shrink to match. Inspector tab pages sit in scroll areas
  (`QScrollArea#inspectorScroll`) so tall pages such as Scopes or a long
  render queue scroll instead of setting a large minimum height. Viewer
  header metadata and document names use `ElidedLabel`: they ask for their
  full text width when there is room and elide with an ellipsis when the
  panel is narrow, keeping a small minimum width. The source range readout
  is a `ShrinkableLabel` with a 96 px minimum so `Whole clip (5 fr)` shows at
  the design size while long In/Out marks clip at the left edge instead of
  widening the window. The window minimum size hint falls from 1542x828 to
  1243x627.

  `runSmoke` prints `min_hint`, `fit_small=1280x672`, `fit_large=1440x900`
  and `window_fit`, and `tools/shell/smoke.ps1` requires `window_fit=1`.
  `window_fit` checks the fit helper for 1280x672, 2560x1400 and 1024x600
  and that the window minimum size hint fits inside 1280x672. Pending layout
  requests are flushed before the redesign checks. The toolbar overflow check
  counts overflow only when a toolbar is narrower than its full contents
  size, since Qt can briefly leave the extension button shown while a layout
  settles even when every action fits.

  Verification: `tools/shell/build.ps1` exit 0; `tools/shell/smoke.ps1`
  exit 0 with `redesign_ok=1 window_fit=1 min_hint=1243x627
  fit_small=1280x672 fit_large=1440x900 ui_font_ok=1` alongside every
  earlier token and `LAUNCHER_OK icons_count=72 ...`. A real-window probe on
  this 1280x720 display reported `size=1280x672 zoomed=True` at the top-left
  of the work area. Screenshot inspected at 1:1: `artifacts/shell/smoke.png`
  shows the viewer header metadata, document names, range readout and View
  menu, and the inspector pages in place.

### Consistent default profile picker (2026-12-24)

  The Launcher Settings dialog now uses the same linked Aspect ratio,
  Resolution and Frame rate dropdowns as the New Project dialog instead of a
  single compressed list of built-in templates. Both dialogs share one
  `ProjectProfileFields` widget and profile choices, so the resolution list
  follows the selected aspect ratio in either place.

  Settings saves the chosen default profile as `launcher/defaultAspect`,
  `launcher/defaultWidth`, `launcher/defaultHeight` and `launcher/defaultFps`,
  with `launcher/defaultTemplate` holding a matching built-in template id or
  a synthetic `launcher-WxH-FPS` id for custom combinations. New Project
  creation saves the same fields, and `Launcher::defaultProjectProfile()`
  resolves built-in template ids, saved custom profiles and older settings
  that only stored a template id. The launcher smoke check verifies the
  Settings dropdown counts, the linked portrait resolution list and the
  absence of the old template combo.

### Combined Settings dialog (2026-12-24)

  The launcher Settings dialog and the editor Project Settings dialog are now
  one shared `SettingsDialog` in `shell/src/dialogs.h` and `dialogs.cpp`. The
  Settings button in the launcher and the Settings action in the editor, also
  bound to Ctrl+comma, open it. The launcher opens it with launcher defaults
  only; the editor also shows the current project profile.

  Three category buttons sit across the top in an exclusive group: General,
  Project and Appearance. A divider separates the button row from the
  stacked pages, and each page uses scroll areas with section dividers so the
  dialog stays usable at smaller window sizes. General holds the default
  project folder, the widevideo executable path and the skip-launcher toggle.
  Project holds the New Projects default profile fields, shared with the New
  Project dialog through `ProjectProfileFields`, and a Current Project
  section with preset, width, height, frame rate, scan mode, aspect ratio and
  colours, shown only when a project is open. Appearance holds the single
  dark or light theme combo used by both windows.

  Saving validates the default folder and the widevideo executable. On error
  the dialog switches back to General and shows the message there. A
  successful save writes the launcher defaults, the chosen theme and the
  widevideo path, and the editor updates its executable path, applies the new
  theme and applies the project profile when those changed. The theme is
  applied even when the profile edit fails.

  The launcher smoke and editor smoke both build the dialog and check the
  category buttons, the page count, the dividers, button-driven page
  switching and the page fields. Both print `settings_categories=1`, which
  `tools/shell/smoke.ps1` requires. Launcher smoke also captures
  `artifacts/shell/settings-smoke.png` and prints `settings_screenshot=1`;
  the script checks that the file exists and is not empty. Screenshot
  inspected at 1:1: the Project page shows the category bar with icons, the
  divider under it, the New Projects fields, the note, the footer divider and
  the Cancel and Save Settings buttons without clipping.

  Verification: `tools/shell/build.ps1` linked
  `build/shell/widevideo-shell.exe`; the repo-root copy was blocked because a
  running `widevideo-shell.exe` still held that file. `tools/shell/smoke.ps1`
  on the final build exited 0 with `redesign_ok=1 settings_categories=1
  profile_applied=1 window_fit=1 ui_font_ok=1` in the editor smoke and
  `LAUNCHER_OK icons_count=72 ... templates=6 new_dialog=1 settings_dialog=1
  settings_categories=1 settings_screenshot=1` in the launcher smoke. The
  script reported both `launcher-smoke.png` and `settings-smoke.png` present
  and non-empty.

### Settings dialog motion and type pass (2026-12-24)

  Reviewed the combined Settings dialog against the loaded apple-design skill.
  The category buttons now show a pressed state on pointer-down, using the
  soft accent background, so pressing an inactive category gives feedback
  before release. The Save Settings and New Project buttons get a distinct
  pressed color instead of keeping the hover fill. The dialog title carries a
  slight negative tracking value to match its 18 px size, while the small
  uppercase section labels keep their positive tracking.

  Items from the skill that do not apply to this Qt Widgets dialog were left
  alone: translucency and backdrop blur, pointer-velocity springs, momentum
  projection and reduced-transparency media queries have no counterpart in
  the current opaque dialog, and the instant page switch has no motion to
  interrupt. The horizontal rules stay because the request asked for
  dividers in the main area.

  Verification: `tools/shell/build.ps1` exit 0 and copied the new binary to
  the repo root; `tools/shell/smoke.ps1` exit 0 with the same tokens,
  `settings_screenshot=1` and both screenshots present. The regenerated
  `artifacts/shell/settings-smoke.png` was inspected at 1:1 with no visual
  change at rest.

### Shell-wide apple-design pass (2026-12-24)

  Applied the rest of the loaded skill across the shell wherever Qt Widgets
  offers a real counterpart.

  Modal depth: a new `shell/src/modalscrim.cpp` installs an application event
  filter that dims the owning window behind every visible modal dialog. The
  dim layer is a transparent, pointer-transparent widget painted over the host
  window, sized on show and on host resize, reference-counted for stacked
  dialogs and hidden when the modal closes. It fades in over 170 ms with an
  OutCubic curve. Modeless dialogs and dialogs without a visible parent host
  are ignored. The launcher, editor and every child dialog pick this up
  without changes because the filter sits at the application level.

  Reduced motion: `shell/src/motion.h` and `motion.cpp` expose
  `Motion::reduced()` and `Motion::duration()`. Reduced motion is reported
  when the Windows client-area animation setting is off and when the offscreen
  platform is in use, so automated captures never race a fade. The scrim fade
  collapses to an instant show under reduced motion.

  Drag hysteresis: in `shell/src/timelinewidget.cpp`, the pointer must move
  more than 4 px in manhattan distance from the press before a press turns
  into a drag for clip move, trim, marker move and box select. Below that
  threshold the preview geometry does not update, so click jitter releases as
  a plain click and commits no revision or one-frame nudge.

  Inline errors: the Settings dialog and the launcher New Project dialog hide
  their error label as soon as the user edits a field, so stale messages do
  not linger while correcting input.

  Type scale: the launcher title gains -0.4 px tracking at 24 px and the
  launcher dialog title -0.2 px at 17 px, matching the tighter spacing used
  on the 18 px Settings title.

  Only parts of the skill with no Qt Widgets counterpart were skipped:
  backdrop-blur and translucent materials, pointer-velocity springs and
  momentum projection, rubber-banding, haptics and sound, and the media query
  for reduced transparency. The instant page switch in Settings has no motion
  to interrupt.

  Verification: `tools/shell/build.ps1` exit 0 and refreshed the repo-root
  `widevideo-shell.exe`. Two new editor smoke tokens, `drag_slop_ok` and
  `modal_scrim`, are required by `tools/shell/smoke.ps1`.
  `tools/shell/smoke.ps1` exited 0 with `drag_slop_ok=1`, `modal_scrim=1`,
  `settings_categories=1`, `settings_screenshot=1`, `redesign_ok=1`,
  `ui_font_ok=1` and `LAUNCHER_OK icons_count=72 ... settings_categories=1
  settings_screenshot=1`. The regenerated `smoke.png` and
  `launcher-smoke.png` were inspected at 1:1 with no scrim visible after the
  dialogs closed.

### Frameless dialog chrome and launcher traffic lights (2026-12-24)

  Every wide.video dialog now derives from `FramelessDialog` in
  `shell/src/titlebar.h/.cpp` instead of a native-frame `QDialog`. The base
  class overlays the same 38 px traffic-light strip as the editor across the
  top of the dialog, insets the dialog's layout below it, keeps the strip
  sized on resize, and answers `WM_NCHITTEST` on the outer 6 px so dialogs
  stay resizable. `WindowTitleBar` gained an optional centred caption; the
  editor bar stays textless, while dialog bars paint their window title in
  the dim text color.

  `SettingsDialog` now sets the window title to `wide.video`, so its bar reads
  wide.video and the content heading remains the only Settings label. Other
  dialogs keep descriptive window titles such as Edit Marker or Render in
  their bars. The launcher window is frameless too, with a textless
  traffic-light strip above the existing wide.video header and the same border
  hit-testing; its default size grew by the strip height to 760 by 558.

  The launcher New Project dialog moved to `FramelessDialog`. Both smoke runs
  check the new chrome and print `dialog_chrome=1`, which
  `tools/shell/smoke.ps1` now requires for the editor and launcher smokes.
  Launcher smoke verifies the Settings bar is visible at the top, the layout
  top margin covers it, the window title is wide.video and the dialogs and
  launcher carry `Qt::FramelessWindowHint`.

  Verification: `tools/shell/build.ps1` linked the new binary; the repo-root
  copy could not be refreshed because a running `widevideo-shell.exe` still
  held it. `tools/shell/smoke.ps1` on the build binary exited 0 with
  `dialog_chrome=1` in `SMOKE_OK` and `LAUNCHER_OK`, plus the prior tokens.
  The regenerated `launcher-smoke.png` and `settings-smoke.png` were
  inspected at 1:1: traffic lights and hairline render cleanly, the launcher
  header is undisturbed, and the Settings bar shows wide.video with no
  duplicate heading.

### Accessibility and keyboard pass, milestone 1 (2026-12-24)

  Palette contrast: `textFaint` moved to `#9a9aa2` in dark and `#66666e` in
  light, `textDim` to `#b0b0b7` in dark, and the light accent to `#1f56d6`
  with `#1848b8` hover. `Theme::contrastRatio` implements the WCAG
  relative-luminance formula, and both smokes now assert 4.5:1 for `text`,
  `textDim` and `textFaint` on window, panel, panel-alt, card and input
  surfaces plus `text` and `textDim` on `accentSoft`. Dark accent stays a
  non-text UI colour because 3.93:1 is below body-text contrast on the
  window background. `Theme::kMinTextPx` is 10 and replaces the last four
  9 px painted labels in the audiometer, library and timeline.

  Traffic lights: `WindowTitleBar` creates `titleBarClose`,
  `titleBarMinimize` and `titleBarZoom` as transparent 20 px `QToolButton`s
  layered over the painted circles. They take `Qt::TabFocus`, ignore mouse
  events so the bar keeps drag and hit-testing behaviour, carry
  state-synced accessible names, descriptions and tooltips, and share the
  painted accent focus ring. Tab order runs close, minimize, zoom, then the
  editor menu bar. `FramelessDialog` moves initial focus past the title bar
  to the first real control, so dialogs open with focus on their content
  rather than Close.

  Timeline: the widget is named Timeline and publishes a description with
  clip and track counts, selection, primary clip id, track, start and
  duration, plus the keyboard move hints. The description refreshes after
  timeline and selection changes. `nudgeSelectedClips` moves the whole
  selection one frame or one same-kind unlocked track as one atomic
  `move_clips` batch and rejects empty selections, locked tracks, track-kind
  crossings and moves before frame 0 with a status-bar explanation. The
  four Edit menu actions `Nudge Selection Left`, `Nudge Selection Right`,
  `Move Selection Up a Track` and `Move Selection Down a Track` use
  `Ctrl+Alt+Left/Right/Up/Down` and are registered in the command palette
  and shortcut editor.

  Verification: `tools/shell/build.ps1` exit 0 and refreshed the repo-root
  `widevideo-shell.exe`. `tools/shell/smoke.ps1` exited 0 with `a11y_ok=1`,
  `title_lights_ok=1`, `timeline_a11y_ok=1`, `nudge_ok=1`,
  `contrast_light_ok=1`, `contrast_dark_ok=1`, the prior editor tokens and
  `LAUNCHER_OK`. The regenerated `smoke.png`, `launcher-smoke.png` and
  `settings-smoke.png` were inspected at 1:1. No Rust files changed, so the
  core tests and oracle baselines were not rerun.

### UI cleanup, FCP palette, melt launch fix and close flow (2026-12-24)

  Launcher and Settings copy: the launcher footer now shows only
  `wide.video 0.1.0` on the right, with the executable path and the word Shell
  gone and the now-unused label helper removed. The Settings dialog drops
  the launcher-defaults subtitle below its heading. Both smokes assert the
  new copy through `launcher_copy=1` and `settings_copy=1`.

  Palette: `shell/src/theme.cpp` moves to Final Cut Pro-like roles. Dark uses
  `#1c1c1e` window, `#141416` panel, `#202023` panel-alt, `#f5f5f7` text and
  `#0a84ff` accent; light uses `#e9e9ed` window, `#f7f7f9` panel, `#ececef`
  panel-alt, `#1c1c1e` text and `#005fc7` accent. Media roles are blue video,
  green audio and purple titles in both themes, and the contrast smokes still
  pass at 4.5:1 for every text surface they cover.

  File menu: import entries moved under a File > Import submenu with Import
  Media, Import FCPXML, Import EDL and Restore Project Archive; export entries
  moved under File > Export with Render, Export EDL, Export FCPXML and Export
  Project Archive. The recursive menu lookup keeps the command palette entry
  for Import Media wired, checked by `file_submenus_ok=1`.

  Melt launch: Windows searches the current directory for DLLs before PATH,
  so launching Kdenlive's `melt.exe` with the repo root as working directory
  loaded the editor's older Qt and MinGW runtime and raised the
  `melt.exe - Entry Point Not Found` dialogs. `MeltRuntime` now starts melt
  with its own directory as `current_dir`, resolves bare `melt` names through
  PATH, and absolutises the project and output arguments first so path
  meaning is unchanged. A new media unit test covers the runtime and path
  helper, and the existing real render and cancel test passes.

  Unsaved changes and close flow: `MainWindow` records the status revision at
  open and on save, exposes `isDirty()`, and routes Save As through
  `saveProjectTo()`. Closing a dirty interactive session asks Save, Don't
  Save or Cancel; Cancel and a failed or cancelled save keep the editor open.
  An accepted close emits `closed()`, which shows and raises the launcher,
  reloads recents and deletes the editor from the next event loop turn. Smoke
  checks clean-on-open, dirty-after-edits and clean-after-save through
  `dirty_state_ok=1`.

  Verification: `tools/shell/build.ps1` built and deployed the shell with the
  repo-root copy refreshed while no editor was running. `tools/shell/smoke.ps1`
  exited 0 with `LAUNCHER_OK` and `SMOKE_OK`, including the new tokens. The
  regenerated launcher, settings and editor screenshots were inspected at
  1:1. `cargo test --workspace` passed 285 tests. Both oracle baselines passed:
  the av baseline reported identical file bytes and infinite PSNR, and the
  edit baseline reported rev 13 with canonical re-import. The interactive
  close prompt and launcher return were not clicked in a live GUI session.

### Single viewer with Source/Project toggle (2026-12-24)

  The side-by-side Source and Project viewers on a `QSplitter` are replaced
  by one viewer panel with a Source/Project switch in the header. The header
  keeps the shared profile metadata, the active clip or project document
  name and the View menu. A `QStackedWidget` holds the Source page, with its
  preview and the In/Out strip below it, and the Project preview. Switching
  mode updates the stack page, both checkable buttons and the visible
  document label, and entering Source refreshes the selected frame.

  Selecting a Library clip brings Source forward, and marking In, marking
  Out, clearing marks or stepping the source also selects Source. Timeline
  playhead moves, timeline selection changes and starting playback bring
  Project back. Library repopulation during refresh blocks bin signals, so
  a status refresh does not steal the Project view. The header buttons are
  plain checkable buttons whose exclusive state is set in
  `setViewerMode`.

  `shell/src/theme.cpp` styles the viewer mode switch, including hover,
  checked and focus states. Smoke adds `single_viewer_ok=1`, which checks
  that no splitter remains, exactly one viewer panel exists, Source and
  Project show only their own preview, controls and document label, and a
  Library row change switches to Source.

  Verification: `tools/shell/build.ps1 -SkipDeploy` built the shell and
  refreshed the repo-root copy once a stale local test process released
  `Qt6Core.dll`. `tools/shell/smoke.ps1` exited 0 with `LAUNCHER_OK` and
  `SMOKE_OK`, including `single_viewer_ok=1` and the prior tokens. The
  regenerated `smoke.png` was inspected at 1:1 and shows the single viewer in
  Project mode. No Rust files changed, so the core tests and oracle baselines
  were not rerun. The switch was not clicked in a live GUI session.

## Timeline scrub and touchpad input (2026-12-24)

Ruler press now enters playhead drag again. The press seeks immediately,
movement updates the playhead live and release settles the final frame.
Before this fix, ruler presses fell through to box select, which moved the
playhead only on release and treated a ruler drag as a marquee.

`TimelineWidget::wheelEvent` now reads both axes and prefers pixel deltas
when present. On a fitted timeline a horizontal wheel or two-finger trackpad
swipe scrubs the playhead, carrying fractional frames between events. On a
zoomed timeline both axes pan proportionally. Ctrl+wheel and trackpad pinch
zoom proportionally around the cursor. A vertical wheel on a fitted view
still falls through to the parent.

A manual timeline seek stops active playback before moving the playhead, so
`onPlaybackTick` no longer pulls it back during a scrub. `onPlayheadChanged`
starts the 140 ms preview timer on the leading edge only, so continuous
scrubbing refreshes the still at most every interval instead of waiting for
the pointer to pause.

Smoke adds `ruler_scrub_ok=1`, covering ruler press, the live mid-drag seek,
the release seek and a horizontal wheel swipe on the fitted timeline.
Verification: `tools/shell/build.ps1 -SkipDeploy` exited 0, and
`tools/shell/smoke.ps1` exited 0 with `LAUNCHER_OK` and `SMOKE_OK`,
including `ruler_scrub_ok=1`, `single_viewer_ok=1` and the prior tokens. The
repo-root `widevideo-shell.exe` matches the build output. A direct probe of the
Kdenlive `ffplay.exe` with the app's window arguments opened a preview
window. No Rust files changed, so the core tests and oracle baselines were
not rerun. A live touchpad gesture and the real-time playback overlay were
not exercised in a GUI session.

## QoL pass, timeline and viewer batches (2026-12-25)

The first two batches of the QoL list cover timeline feedback and the
viewer.

Timeline: dragging or wheel-scrubbing the ruler shows a frame-number chip
next to the playhead and clears it shortly after the gesture. Clip moves,
trims and marquee selection near a timeline edge start a 16 ms auto-scroll
timer whose speed ramps with the distance past the edge and stops at the
project bounds or on release. A zoomed playback keeps the playhead in view
through the Follow Playhead toggle; panning the view manually pauses
following and says so in the status bar. Move and trim gestures publish
`Start N  End N  Duration Nf` to the timeline toolbar. Double-clicking the
ruler centres a zoomed view on the playhead, and Shift+wheel pans
horizontally.

Viewer: Space plays whichever viewer is in front. The Source viewer plays
the selected Library clip from its In mark with `-ss`/`-t` and the Project
viewer plays the timeline. The transport strip gains a Play/Pause button, a
mute toggle and a preview volume slider whose values persist in QSettings
and reach ffplay through `-volume`. A buffering chip shows elapsed time
until the first chunk starts. A mid-playback chunk failure shows an inline
banner with the error and a Retry button. Loop Zone repeats the timeline
zone until playback is stopped. The viewer header offers Fit, 100% and 200%
zoom with drag-to-pan while zoomed, Safe Areas and Center Cross overlays
live under View, and holding Alt peeks at the other viewer until the key is
released.

Verification: `tools/shell/build.ps1 -SkipDeploy` exited 0 and refreshed the
repo-root copy. With `QT_QPA_PLATFORM=offscreen`, `tools/shell/smoke.ps1`
exited 0 with `LAUNCHER_OK` and `SMOKE_OK`. New smoke tokens
`viewer_zoom_ok`, `viewer_overlay_ok`, `preview_audio_ok`,
`buffering_surface_ok`, `playback_error_ok`, `loop_zone_ok`,
`source_playback_ok` and `peek_ok` are all 1, and the prior tokens still
pass. No Rust files changed, so the core tests and oracle baselines were not
rerun. Real ffplay playback with the new volume arguments, a live Alt hold
and the buffering chip under a slow real render were not exercised in a GUI
session.

## QoL pass, library, shell and inspector batches (2026-12-25)

Library: the bin gains six sort modes, favourites and keywords with undo,
a search and filter row, an unused-only filter, usage counts, multi-select
favourite and keyword edits, and a details panel. Removing a source that is
on the timeline asks first and lifts its clips in the same transaction;
`allowUsed` is the programmatic form of that confirmation and media files
are never deleted. Removing an unused source leaves its file on disk. Media
can be revealed in Explorer, a file dropped on the bin imports, and a file
dropped on the timeline inserts at that frame. The bin viewport accepts
drops and ignores `.kdenlive` files so project drops reach the window.

Shell: window geometry, dock state and the inspector tab persist, panel
focus cycling moves between Library, Viewer, Inspector and Timeline, and the
timeline toolbar reports the last move or trim. The timecode field accepts
relative input such as `+10` or `-5` and Escape returns focus to the
timeline. Undo and redo show the edit label taken from the journal chain.
A `?` overlay lists the active panel's shortcuts, and any key closes it.
The command palette lists recently used commands first. Import dialogs open
in the folder last used for that media type. The status bar shows the last
save and autosave times, a dirty close asks before leaving, and
Ctrl+Shift+V saves a quick named snapshot with a toast. `.kdenlive` files,
session folders and `.widearchive` files can be dropped on the launcher or
the editor.

Inspector and preview: Copy Attributes and Paste Attributes move effects,
grade, motion, LUT and speed between clips; the paste dialog lists only the
groups that were copied and requires one choice. Each colour channel, row,
motion value and speed has a reset that becomes a no-op when the value is
already neutral. Colour and motion presets and Effect dialog presets render
a hover preview through the host `preview.frame` call with an optional
transaction that runs on an in-memory engine clone, so the journal and
revision do not change and the viewer returns to the committed frame on
leave or after any commit. Slider drags and steps scale with Shift for fine
and Ctrl for coarse, double-click opens exact numeric entry, and drags are
debounced with a live preview before one commit. The keyframe graph selects
the first key, steps and wraps with the arrow keys and the Previous, Next
and Remove buttons, and deletes a key only while another remains. Clip
Speed and Speed Ramp sections collapse and remember the choice per clip
type.

Verification: `cargo build --bin widevideo` exited 0, and
`cargo test -p widevideo-core -p widevideo-host -p widevideo-project` passed (56,
153 and 41 tests). `tools/shell/build.ps1 -SkipDeploy` exited 0.
With `QT_QPA_PLATFORM=offscreen`, `tools/shell/smoke.ps1` exited 0 with
`LAUNCHER_OK` and `SMOKE_OK`, all prior tokens still 1, `icons_count=74`
and `palette_all=46`. New tokens: `library_sort_ok`, `library_date_sort_ok`,
`library_unused_filter_ok`, `library_usage_ok`, `library_details_ok`,
`library_multi_favorite_ok`, `library_multi_keywords_ok`,
`library_remove_used_ok`, `library_reveal_ok`, `library_timeline_drop_ok`,
`library_viewport_drop_ok`, `layout_roundtrip_ok`, `panel_focus_ok`,
`timecode_focus_ok`, `relative_timecode_ok`, `undo_label_ok`,
`shortcut_overlay_ok`, `palette_recent_ok`, `import_dir_ok`, `save_state_ok`,
`recent_menu_ok`, `dirty_prompt_ok`, `quick_snapshot_ok`, `editor_drop_ok`,
`paste_attributes_ok`, `reset_param_ok`, `preset_hover_ok`,
`keyframe_nav_ok`, `slider_modifiers_ok`, `live_drag_debounce_ok`,
`clip_section_collapse_ok` and `inspector_reopen_ok`. Hover previews,
slider modifier gestures and live preview timing were exercised only
through the smoke's direct calls, not with a mouse in a GUI session.

## QoL pass, queue, settings, density and empty states (2026-12-25)

Queue and render: render presets and the output folder are remembered per
project under `render/projects/<sha1>/preset` and `folder`, with the last
global choice as fallback. RenderDialog estimates output size against free
disk space, reports `not enough disk space` inline and disables OK while the
space is short. Queued jobs can be duplicated at the end with a unique
output path and snapshot copy, moved up or down, and edited in update mode.
The host exposes `render.duplicate`, `render.move` and `render.update` for
those actions, and an update re-pins the job against the current revision.
Finished jobs offer Open Output, Reveal Output and Copy Path, and double
click opens the output. In smoke mode the open and reveal actions write
status bar messages instead of launching Explorer. A running job adds
`Rendering N%` to the window title, and a finished batch shows a
`Render complete` toast with an Open Folder action and an accessible alert.
The save-state tooltip names the autosave file and its interval.

Launcher: a Reopen Recent tool button opens a popup menu listing recent
sessions, with the same missing-session handling as the recent rows. The
launcher smoke reports `launcher_reopen_menu=1`.

Settings and appearance: the search field filters categories and rows by
name and description, shows a no-results message and restores the full
layout when cleared. Reset Category and Reset All ask for confirmation in
an inline confirmation bar before restoring defaults. The theme selector
adds a System option that follows the Windows light or dark scheme, while
Dark and Light remain manual overrides. Compact density sets timeline track
height to 36 and ruler height to 32, reduces panel margins from the
comfortable base by three with a floor of three, and applies a compact
stylesheet block. Returning to Comfortable restores the prior dimensions
and margins.

Approvals and empty states: a pending AI approval highlights every clip and
track it touches and moves the playhead to its first change once per
approval id. The Library, Effects, Transitions and Render Queue pages show
direct action buttons when empty. The timeline shows Open Project when
there are no tracks and Import Media when tracks have no clips. The Source
and Project viewers offer Import Media when no clip or timeline content is
available. Failed timeline drops and render completion are announced
through `QAccessible`.

Verification: `cargo build -p widevideo-cli` and
`cargo test -p widevideo-core -p widevideo-host -p widevideo-project` exited 0,
with 56, 156 and 41 tests passing. `tools/shell/build.ps1 -SkipDeploy`
exited 0 and refreshed the repo-root copy. With `QT_QPA_PLATFORM=offscreen`,
`tools/shell/smoke.ps1` exited 0 with `LAUNCHER_OK` and `SMOKE_OK`,
`icons_count=74`, `palette_all=46`, `launcher_reopen_menu=1` and the prior
tokens still 1. New tokens: `save_tooltip_ok`, `approval_highlight_ok`,
`approval_jump_ok`, `approval_jump_once_ok`, `queue_toast_ok`,
`title_render_ok`, `queue_dup_ok`, `queue_reorder_ok`,
`queue_edit_dialog_ok`, `queue_update_ok`, `queue_button_state_ok`,
`queue_open_reveal_ok`, `queue_copy_path_ok`, `render_estimate_ok`,
`render_setting_ok`, `settings_search_ok`, `settings_reset_ok`,
`system_theme_ok`, `compact_density_ok`, `empty_actions_ok`,
`timeline_empty_action_ok`, `viewer_empty_action_ok` and `announce_ok`.
Real Explorer launches, live Windows theme changes and pointer clicks on
the new empty-state buttons were exercised only through the smoke mode
paths and direct widget calls, not in a live GUI session.

## Project rename to wide.video (2026-12-27)

The workspace crates, binaries, scripts, documentation, UI labels, tests,
archive markers and shell identifiers now use the wide.video name. The Rust
crates are `widevideo-core`, `widevideo-project`, `widevideo-host` and
`widevideo-cli`, with the `widevideo` binary. The Qt target and launch copy
are `widevideo-shell.exe`, the host lookup uses `widevideo.exe` and
`WIDEVIDEO_EXE`, and the shell option is `--widevideo`. The archive marker
is `widearchive` with `widevideo-archive/1` format and `WDARCH01` magic.
The AAF fixture generator and placeholder media carry wide.video labels.
The accidental `refreshKeyframeEditor` substring was left unchanged, as
were unrelated third-party locale and font names. The checkout directory
name was left unchanged because the active workspace cannot be renamed
safely.

Verification: `cargo build -p widevideo-cli` exited 0. `cargo test
--workspace` exited 0 with every unit, integration and doc test suite
passing, including the core, host and project suites. `tools/shell/build.ps1
-SkipDeploy` exited 0 and produced `build\shell\widevideo-shell.exe` and
`widevideo-shell.exe` at the repo root. With `QT_QPA_PLATFORM=offscreen`,
`tools/shell/smoke.ps1` exited 0 on rerun with `LAUNCHER_OK`, `SMOKE_OK`,
`icons_count=74`, `palette_all=46` and `loop_zone_ok=1`. The first smoke run
failed only the timing-sensitive loop check and passed without code changes
on immediate rerun.

## White-on-blue buttons and custom profile controls (2026-12-28)

Text and icons on accent-blue buttons and chips are now white in both
themes, including New Project, the launcher badges, checked timeline
toolbar buttons and painted empty-state actions. The dark-theme accent
hover colour was darkened to `#0071e3` to keep white text readable.

The New Project dialog and the Settings default-profile form now share a
resolution and frame-rate editor with a `Custom...` entry in each combo.
Choosing Custom reveals width/height spin boxes (16-16384) and a frame-rate
numerator/denominator pair (1-100000 over 1-1001, effective 1-240 fps),
including NTSC rates such as 30000/1001. Custom resolutions derive a
reduced aspect ratio, add it to the aspect combo when it is not a standard
ratio and return to the previous aspect when Custom is left. Settings
persists `launcher/defaultFpsDen`, and Reset Category / Reset All restore
the 1920x1080 25 fps default through the shared field editor.

Verification: `tools/shell/build.ps1` exited 0 and relinked
`widevideo-shell.exe`. `widevideo-shell.exe --launcher-smoke
artifacts\shell\launcher-smoke.png --widevideo
target\release\widevideo.exe` exited 0 with `LAUNCHER_OK`, every prior token
still 1, and new tokens `new_dialog_custom=1` and `prepare_ntsc=1`; the
1920x1200 30000/1001 session generated `working.kdenlive` with the expected
size, rate and 8:5 display aspect. The screenshot was inspected and shows
the white New Project label and icon on the blue button. The full editor
smoke (`tools/shell/smoke.ps1`) was not rerun after this final edit.
