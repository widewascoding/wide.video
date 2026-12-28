# wide.video

A Kdenlive-compatible hybrid video editor for **humans and AI agents**, built as a
**Rust core** with a Qt 6 desktop shell to follow. The full plan is in
[docs/PLAN.md](docs/PLAN.md).

**Download (Windows x64):** the ready-to-run portable package is attached to the
[latest GitHub Release](https://github.com/widewascoding/wide.video/releases/latest)
(`widevideo-0.1.0-windows-x64.zip`, ~154 MB; checksum in `dist/SHA256SUMS.txt`).

**Product direction (2026-12-19):** see [docs/DIRECTION.md](docs/DIRECTION.md) —
an all-in-one, Final Cut Pro-inspired editor (replacing DaVinci Resolve and
After Effects) for cinematic short-form content; Kdenlive round-trip/render
compatibility is now a secondary (P2) format concern, not the product lens.

**Roadmaps:** we follow the **Main** roadmap (usable working prototype, M1–M8);
everything else is on the Future roadmap — see
[docs/ROADMAP.md](docs/ROADMAP.md).

**Status:** M1 "The Cut" is usable from the CLI, local IPC, MCP, and a first Qt 6
desktop shell slice (bin, project monitor, timeline). The first M2 slice adds
timeline markers and guide categories across the model, bridge, CLI, MCP and
shell. Step 1 of the next build adds timeline editing semantics (lift, ripple
extract/trim, insert/overwrite, duplicate, track reorder/state, typed timeline
transitions and core-owned snap points). Slice 2 adds user effects with
keyframes, and slice 3 adds the hybrid AI control plane: permission modes,
approvals, provenance, scoped tokens, a durable event log, predicted proposal
diffs, draft renders and contact sheets. Slice 4 expands the Qt shell into a
daily driver: zoom/scroll and snapping timeline, track M/H/L controls, lift/
extract/duplicate/insert/overwrite, marker and effect dialogs, history and
approvals docks with AI mode selection, stepped playback and a render dialog.
Slice 5 adds media services: bin source add/remove operations, FFprobe/FFmpeg
media helpers (probe, waveform peaks, silence, scene cuts, thumbnails), RPC and
MCP media tools, CLI commands, and bin import with audio waveforms in the shell.
Slice 6 adds durability and packaging: an OS-backed per-session write lock,
torn-journal tail recovery, rotating save backups, idempotent autosave
snapshots (also run by the shell and on window close), `session recover`,
log rotation for events, a bulk-edit performance guard and a portable Windows
ZIP package with a SHA-256 manifest. Slice 7 is the first Shell 2.0 pass: an
FCP-inspired dark/light visual system and layout (thumbnail Library, Source and
Project viewers, tabbed Inspector with Effects/History/Approvals/Snapshots, and
a bottom transport/timecode strip), an open-time recovery prompt summarising
`session.recovery` (Recover / Open Read-Only / Cancel), named snapshots with
restore-as-copy, marker drag-to-move along the ruler, a Project Settings dialog
backed by the new typed `set_profile` op, timecode entry, and a command palette
with rebindable keyboard shortcuts. Slice 8 adds proxies and real playback:
FFmpeg editing proxies under `<session>/proxies/` (with an index and a
proxy-first `preview.frame`/`preview.playback` path that swaps resources only
in a throw-away copy, never in the model, journal or exports), a real-time
preview player in the shell (short proxy-first preview clips played through
`ffplay`, falling back to stepped playback when no player is installed), a
persistent per-session render queue with worker process (`widevideo queue`), and
built-in export presets plus PNG image-sequence export. The slice 8 follow-up
adds a transport-strip audio meter fed from the rendered preview clip's stereo
peak/RMS levels, and Source viewer In/Out marks (`I` / `O` / `Shift+I` plus a
`<` / `>` frame stepper) that bound what Insert/Overwrite places on the
timeline. Queued render jobs are revision-pinned: enqueueing records the
project revision, writes an immutable `.kdenlive` snapshot
(`render-snapshot-*.kdenlive`) and pins the fully planned request and project
profile on the job, and the worker renders that snapshot from the pinned
plan/profile, so later timeline or profile edits never change an
already-queued export; legacy, snapshot-less or unpinned queue records are
refused explicitly instead of rendering a newer revision or re-planning
against live state. Approval-gated AI enqueues are pinned when the human
approves, not when the request is first made.

Slice 9 starts with native title clips: `kdenlivetitle` producers with an empty
`resource` and the title document embedded in `xmldata` (the representation
Kdenlive itself writes and the installed MLT 7.43.0 renders). Titles are typed
in the model (`Source.title`: text, font size in pixels, foreground colour),
added at the playhead and edited through `AddSource`/`AddClip` and
`UpdateTitle` operations, undoable/redoable, refused on locked tracks, and
survive save/reopen (Unicode included) through the bridge. The shell adds
Edit > Add Title at Playhead (`Ctrl+T`) and Edit > Edit Title (dialog with
text, size and colour picker); titles show as their own Library kind.

## What works right now

- `widevideo-core`: frame-accurate time types, project/track/clip/effect model, typed
  transactions, validation, dry-run proposals, undo/redo, and an atomic
  apply-or-rollback engine; timeline editing ops (lift, extract, ripple trim,
  insert/overwrite, duplicate, track reorder and mute/hide/lock, timeline
  transitions, user effects with keyframes) and the snap-point query live here
  too. Bin source operations `add_source`/`remove_source`/`restore_source`
  (removal is refused while any clip uses the source). Dry-run proposals include
  a predicted diff (clips added/removed/changed per track, duration delta,
  merged affected frame ranges, warnings). Native title sources (`kdenlivetitle`
  with an empty resource and typed `Title`: text, font size, `#rrggbb` colour)
  are validated here, and `update_title` edits them (refused on locked tracks or
  non-title sources). 34 unit tests.
- `widevideo-project`: order-preserving `.kdenlive` XML DOM with canonical-equality
  round trips, inspection, and a two-way bridge between the typed model and
  `.kdenlive` MLT XML (`import_kdenlive` / `sync_kdenlive`) that preserves
  unknown nodes and properties. Track mute/hide/lock state, user timeline
  transitions (Kdenlive compositions) and user clip/track effect filters with
  keyframes round-trip; internal `internal_added` transitions and filters stay
  DOM-only. Bin sources added or removed in the model sync to `<chain>`/
  `<producer>` nodes and `main_bin` entries, keeping producers still referenced
  by clips or playlists. Native titles (`title.rs`) build and parse Kdenlive's
  embedded title document (`xmldata`): a title source is written as a
  `kdenlivetitle` producer with an empty `resource`, `kdenlive:clip_type` 2 and
  a `main_bin` entry; edits rewrite only `xmldata` on the same producer and an
  untouched imported title is left byte-for-byte alone. 32 tests.
- `widevideo-host`: edit sessions (untouched `base.kdenlive`, append-only
  `journal.jsonl`, derived `working.kdenlive`), render/probe/compare
  orchestration, a transport-agnostic JSON-RPC dispatcher, loopback IPC server,
  and the MCP stdio adapter. Transactions accept an optional
  `idempotency_key`, so an agent can safely retry after a dropped response:
  the same key and payload returns the recorded commit without appending, while
  reusing a key for a different payload is an error. The hybrid control plane
  (`control.rs`, `events.rs`) adds caller identity/origin, permission modes,
  approval requests, scoped tokens and the durable event log; `media.rs` adds
  draft renders (temporary downscaled MLT profile), FFmpeg-tiled contact
  sheets, timeline analysis (waveform peaks, silence intervals, scene cuts) and
  thumbnail extraction. Slice 6 adds durability: `lock.rs` (exclusive OS file
  lock per session, process-wide authority registry, stale-owner reporting,
  `LockStatus`), torn-tail journal scanning/truncation, rotating save backups
  under `<session>/backups/`, idempotent autosave snapshots
  (`autosave.kdenlive` + `autosave.json`) and explicit `recover()`; event logs
  rotate to `events.1.jsonl` after 1000 entries and ignore a torn final line.
  Slice 7 adds `session.recovery` (pending repairs, autosave, backups,
  snapshots, lock), `snapshot.create|list|restore` (named immutable versions
  under `<session>/snapshots/`, restore creates an independent session copy)
  and the `set_profile` operation. Slice 8 adds `proxies.rs` (FFmpeg proxy
  build/reuse under `<session>/proxies/` with `index.json`, target-height
  policy, proxy-only resource swapping for preview projects) and `jobs.rs`
  (built-in render presets, crash-safe `<session>/render-queue.json` with
  enqueue/claim/finish/cancel and stale-running recovery), plus
  `preview.playback`, `media.proxy|proxies|proxy.delete`,
  `render.presets|enqueue|queue|run_next|cancel` RPCs and
  `RenderFormat::PngSequence`. Slice 9 title clips flow through the
  same `edit.apply` path (`add_source` + `add_clip`, then `update_title`) and
  render from the embedded `kdenlivetitle` producer. 54 tests.
- `widevideo` CLI:
  - `inspect`, `validate`, `roundtrip`, `xml-diff`;
  - `render`, `compare` — render through Kdenlive's pinned `melt` and compare
    outputs (metadata + video PSNR);
  - `session init|status|history|save|recover|autosave|lock|mode|policy|approvals|approve|reject|events|provenance|token-create|tokens|token-revoke`
    — start, inspect and materialise an edit session; `save` keeps up to five
    rotating backups of previous output files in `<session>/backups/`;
    `recover` repairs a session after an unclean shutdown (torn journal tail,
    leftover temp files, stale `working.kdenlive`) and archives any leftover
    autosave, `autosave` writes an idempotent crash-safety snapshot and `lock`
    shows the session lock state; set the AI mode
    (`suggest_only`, `co_edit`, `autonomous`), opt into prompt metadata,
    review/approve/reject approvals, poll events from a cursor, query
    provenance and manage scoped IPC tokens (secrets are only printed once at
    creation);
  - `edit <session> split|move|trim|ripple-trim|add-clip|remove-clip|lift|extract|insert|overwrite|duplicate|add-source|remove-source|reorder-track|set-track-state|add-transition|remove-transition|add-effect|update-effect|remove-effect|add-marker|update-marker|remove-marker|add-title|update-title|apply|propose|undo|redo|snap`
    — journaled, transactional edits (JSON transactions via `apply`/`propose`);
    `add-source` imports a media file into the bin (service, resource, optional
    length/caption) and `remove-source` drops it unless a clip still uses it;
    `lift` deletes leaving a gap, `extract` closes the gap by rippling later
    clips on that track, `ripple-trim` ripples after a trim, `insert`/`overwrite`
    follow Kdenlive's insert/overwrite semantics, `duplicate` copies a clip with
    fresh effect ids, and `add-transition`/`remove-transition` edit user
    timeline compositions. `add-effect`/`update-effect`/`remove-effect` edit
    user clip effects (`--clip`) or track effects (omit `--clip`): static
    `--param key=value` pairs, one animated parameter (`--keyframe-param level
    --keyframes "0=1;10~=2"`, interpolation markers `!` discrete, `~` smooth,
    etc.), `--disabled=false`, and a clip-relative `--range START:END`.
    `snap` lists the core's snap points (clip edges,
    markers, zone, optional playhead) and nearest snap;
    markers are Kdenlive's timeline guides (`pos`/`comment`/`type`/`duration`),
    including range markers (`--duration`) and guide categories
    (`--category`/`--color`); `add-title` adds a native title clip
    (`--id`, `--track`, `--frame`, `--text`, `--size`, `--color`, `--duration`)
    in one transaction with its bin source, and `update-title` changes any of
    `--text`/`--size`/`--color` on an existing title;
  - `media <session> probe|peaks|analyze|thumbnail (--source ID | --path FILE)`
    - FFprobe summary plus length at project fps; waveform peak buckets
    (0..1); silence intervals and scene cuts with tunable thresholds; and a
    still PNG thumbnail (session `thumbs/` by default, `--out` for an explicit
    path); `media <session> proxy --source ID [--height H] [--force]`,
    `media <session> proxies` (fresh/stale/missing status) and
    `media <session> proxy-delete --source ID` build/reuse, list and delete
    per-source editing proxies;
  - `queue <session> list|presets|add|run|cancel` - drive the persistent render
    queue from the CLI (`add` takes `--out`, `--preset-id` or explicit
    `--preset/--crf/--no-audio`, `--format mp4|png_sequence`, `--start`,
    `--frames`, `--label`; `run` processes queued jobs one at a time, routing
    through a running `widevideo serve` over IPC when one holds the session);
  - `rpc <session> <method>` — call the JSON-RPC dispatcher in-process;
  - `serve <session>` / `ipc-call <session> <method>` — local JSON-RPC 2.0 server
    on `127.0.0.1` with a token handshake and `server.json` discovery;
  - `mcp <session>` — MCP stdio adapter exposing 16 tools: `project_inspect`,
    `timeline_inspect`, `edit_propose`, `edit_apply`, `edit_undo`,
    `edit_redo`, `approval_list`, `events_list`, `provenance_list`,
    `render_start`, `render_draft`, `preview_contact_sheet`, `media_probe`,
    `media_peaks`, `media_analyze`, `media_thumbnail`. It acts as an AI
    caller: it can observe, edit, render and export inside the session
    directory (including media reads), but cannot approve its own requests or
    change mode/tokens.
- Qt 6 shell (`widevideo-shell`, C++/Widgets in `shell/`): Shell 2.0
  FCP-inspired layout with a neutral graphite dark theme and a light theme
  (View > Dark Theme / Ctrl+Shift+T), a frameless custom title bar with
  close/minimize/zoom traffic lights, inline menus and an icon-only tool bar
  (`shell/src/titlebar.{h,cpp}`), a thumbnail Library with kind
  filter, search and source viewer, Project viewer, and a tabbed Inspector
  (Effects, History, Approvals, Snapshots + archived backups). The Library
  supports Import... (probe + bin source), insert/overwrite-at-playhead, and
  audio waveform peaks on audio clips; viewers show stills rendered through
  the host (`preview.frame` -> in-process MLT with a `melt` fallback). The
  zoomable/scrollable custom-painted
  timeline has playhead, clip selection, snapping to core snap points,
  drag-move/edge-trim with optimistic previews, marker drag along the ruler,
  split, lift/extract, duplicate, track add/remove and M/H/L chips, zone
  set/clear and stepped playback. A bottom strip holds transport, the
  `HH:MM:SS:FF` timecode entry, snapping, AI mode, theme and render. Opening a
  session that needs repair shows a recovery prompt (summary of torn journal,
  stale files/lock, autosave, backups and snapshots; Recover / Open Read-Only /
  Cancel). Named snapshots can be saved and restored as a new session copy.
  Project Settings edits resolution, frame rate, scan and colours through the
  undoable `set_profile` op. Edit > Command Palette (Ctrl+Shift+P) and
  Keyboard Shortcuts (Ctrl+Shift+,) expose every command with a rebindable
  scheme persisted in QSettings. It autosaves every 30 seconds while idle (a
  no-op when nothing changed) and again on window close, and drives the Rust
  host exclusively over the local JSON-RPC endpoint (`widevideo serve`).
  Slice 8 adds: proxy chips in the Library (filled when a proxy exists, outline
  when one can be built, amber STALE when the source changed since generation),
  per-source Build/Rebuild/Delete Proxy actions in the Library context menu,
  File > Generate Proxies for Library (also rebuilds stale proxies),
  Timeline > Use Proxies for Preview (persisted, default on); real-time playback of short
  proxy-first preview clips in the project viewer (rendered with
  `preview.playback`, played by `ffplay` located via `WIDEVIDEO_FFPLAY` /
  bundled `media/bin` / exe sibling / Kdenlive bin / PATH, with stepped-timer
  fallback); a Render
  Queue inspector tab (job list, counts, Cancel Job, background Run Queue
  worker) and a render dialog with export presets plus MP4 / PNG image-sequence
  format (the sequence pattern like `frame-%05d.png` is validated and audio is
  disabled for sequences). Slice 8 follow-up: a compact stereo audio meter
  (L/R bars with RMS body, peak tip and dBFS readout) sits in the transport
  strip and follows the rendered preview clip chunk by chunk
  (`preview.playback` now returns `audio_levels`), clearing on stop and during
  silent stepped playback; the Source viewer gets a control strip with frame
  stepping, Mark In, Mark Out and Clear, shows the source frame still via
  `media.thumbnail`, and Insert/Overwrite use the marked range
  (`source_in` + duration) instead of the whole clip. Queued render jobs show
  the revision they were enqueued against (`rev N`; legacy records show
  `rev n/a` and are refused explicitly when run without a snapshot);
  `render.enqueue`/`render.run_next` return `revision` and `snapshot` on each
  job, and render responses/events name the revision that was rendered.
  Later Slice 8 follow-up: `render.status` returns one queue job (by `id`) or
  the full queue with counts and `worker_pid`; queued renders report progress
  (`progress: {frames_done, frames_total, percent, updated_at}` on running
  jobs, parsed from melt's `progress=1` output and shown as `[running 42%]`
  in the shell queue list); and `render.cancel` now also cancels a running
  job: it only drops a `render-cancel-<id>.flag` marker (lock-free) and
  returns `status: "cancelling"`; the worker notices the marker while melt
  encodes, kills it, removes partial output and records the job `cancelled`
  with a `render.job_cancelled` event.
  Proxy freshness and per-source controls (Slice 8 follow-up): proxy records
  store the original's size and mtime, so `media.proxies` reports stale
  proxies (`proxy_stale`, `proxy_status: ready|stale|missing|none`, top-level
  `stale` count) when the source media changed; `media.proxy` rebuilds a stale
  proxy without `force`, and `media.proxy.delete` removes one source's proxy
  files and index record (orphaned heights included; originals are never
  touched), logging `media.proxy_deleted`. The CLI adds
  `media <session> proxy-delete --source ID` and `stale` rows in `media
  <session> proxies`; the Library shows an amber STALE chip and its context
  menu offers Build Proxy / Rebuild Proxy / Delete Proxy.
- RPC methods: `session.status`/`project.inspect`/`timeline.inspect` (the
  latter adds core-computed `snap_points` and accepts the snap query params),
  `snap.query`, `history.list`, `provenance.list`, `events.list`,
  `events.subscribe` (returns the current cursor; poll `events.list` with
  `since`), `approval.list|approve|reject`,
  `edit.propose|apply|undo|redo`, `session.save`, `session.context`,
  `session.lock`, `session.autosave`, `session.recover`, `session.recovery`,
  `snapshot.create|list|restore`,
  `session.mode`, `session.policy`, `token.create|list|revoke`,
  `preview.frame`, `preview.playback`, `preview.contact_sheet`, `render.start`,
  `render.draft`, `render.presets`, `render.enqueue`, `render.queue`,
  `render.status`, `render.run_next`, `render.cancel`,
  `media.probe|peaks|analyze|thumbnail`, `media.proxy|proxies|proxy.delete`.
  Methods require scopes: observe (inspect/history/events/approvals,
  `session.lock`/`session.recovery`/`snapshot.list`, media
  probe/peaks/analyze, `render.presets`/`render.queue`/`render.status`/`media.proxies`),
  edit (edit.undo/redo/apply, `session.autosave`/`session.recover`,
  `snapshot.create`/`snapshot.restore`), render
  (preview/preview.playback/render.draft,
  media.thumbnail/media.proxy/media.proxy.delete, `render.cancel`), export
  (`render.start`/`render.enqueue`/`render.run_next`/`session.save`) and admin
  (approve/reject, mode/policy changes, token management).
- Oracle harnesses: `tools/oracle/run-baseline.ps1` (render parity) and
  `tools/oracle/run-edit-baseline.ps1` (edit → save → re-import → render).
  `crates/widevideo-cli/tests/mcp_five_edit_cut.rs` drives a real `widevideo mcp` process
  over stdio for a five-edit cut, a render and a full undo batch.
- Parity ledger: `tools/parity/generate-ledger.ps1` generated
  [docs/parity-ledger.csv](docs/parity-ledger.csv) with **626** entries from the
  installed Kdenlive 26.08.3 resources.

## Quick start (Windows)

```powershell
cargo test --workspace
cargo build -p widevideo-cli
target\debug\widevideo.exe inspect tests\corpus\kdenlive-dataset\av.kdenlive
.\tools\oracle\run-baseline.ps1
.\tools\oracle\run-edit-baseline.ps1
.\tools\parity\generate-ledger.ps1
```

### Editing a project from the CLI

```powershell
$widevideo   = "target\debug\widevideo.exe"
$sess   = "artifacts\sessions\demo"
& $widevideo session init tests\corpus\kdenlive-dataset\av.kdenlive $sess
& $widevideo session status $sess
& $widevideo edit $sess split --track v1 --clip c2-2 --at 100 --new-id right --actor human
& $widevideo edit $sess trim  --track a2 --clip c2 --start 5 --duration 20 --source-in 10
& $widevideo edit $sess move  --clip right --track v1 --to-track v2 --start 0
& $widevideo edit $sess duplicate --track v2 --clip right --new-id copy --to-track v1 --start 120
& $widevideo edit $sess extract --track v1 --clip c2-2          # ripple delete, copy shifts to 20
& $widevideo edit $sess ripple-trim --track v1 --clip copy --duration 300
& $widevideo edit $sess set-track-state --track a1 --muted --locked
& $widevideo edit $sess add-transition --id dissolve --service luma --from-track v1 --to-track v2 --param alpha=0.5
& $widevideo edit $sess add-effect --track v1 --clip copy --id fade-in --service brightness --param start=1 --keyframe-param level --keyframes "0=0;12~=1"
& $widevideo edit $sess update-effect --track v1 --id fade-in --clip copy --keyframes "0=0;24~=1" --range 0:25
& $widevideo edit $sess add-effect --track v1 --id soft --service brightness --param start=1 --keyframe-param level --keyframes "0=1;50~=1.2"
& $widevideo edit $sess snap --track v1 --near 22 --tolerance 3
& $widevideo edit $sess add-marker --id chapter-1 --frame 25 --text "Chapter 1" --duration 10 --actor human
& $widevideo edit $sess update-marker --id chapter-1 --frame 30 --text "Chapter 1 starts"
& $widevideo edit $sess undo
& $widevideo edit $sess redo
& $widevideo session history $sess
& $widevideo media $sess probe --path tests\corpus\kdenlive-dataset\yellow.mp4
& $widevideo media $sess analyze --path tests\corpus\kdenlive-dataset\yellow.mp4
& $widevideo edit $sess add-source --id yellow --resource (Resolve-Path tests\corpus\kdenlive-dataset\yellow.mp4).Path --length 5 --caption Yellow
& $widevideo session save $sess --out artifacts\sessions\demo\cut.kdenlive
& $widevideo validate artifacts\sessions\demo\cut.kdenlive
```

Every step is appended to `journal.jsonl`; `working.kdenlive` is rewritten
atomically only after replaying the journal and checking the re-imported model.
For agent access, run `widevideo serve <session>` (or `widevideo mcp <session>` for MCP
stdio). Agents inspect the session, `edit_propose` a transaction, then
`edit_apply` it with the current `base_revision`; stale or invalid transactions
are rejected without side effects.

### Hybrid AI control plane

Actors that look like AI clients (`agent*`, `mcp*`, `bot*`, `assistant*`,
`llm*`) are treated as AI; everything else is human. AI edits must carry
`base_revision`. Three session modes decide whether an AI edit commits or is
queued for a human approval:

- `co_edit` (default): non-destructive AI edits commit and are attributed as
  `origin: ai`; deletions/removals/overwrites (remove track/clip/marker/
  transition/effect, lift, extract, overwrite/replace) and overwriting an
  existing export need approval.
- `suggest_only`: every AI edit is queued; AI undo/redo is blocked.
- `autonomous`: AI edits commit directly (still journaled and undoable).

Journal entries record `transaction_id` (`tx-000001`), `origin`,
`approval_id`/`approved_by` when approved, plus caller-supplied `metadata`.
Prompt text/hash metadata (`prompt`, `prompt_hash`, `prompt_text`) is rejected
unless the owner opts in with `widevideo session policy <session> --prompt-logging on`.

```powershell
& $widevideo session mode $sess --set suggest-only
& $widevideo edit $sess --actor agent:claude remove-clip --track v1 --clip right   # queued
& $widevideo session approvals $sess --status pending
& $widevideo session approve $sess apr-0001 --actor human:editor --note "approved"
& $widevideo session provenance $sess --origin ai
& $widevideo session events $sess --kind project.changed
& $widevideo session token-create $sess --actor agent:viewer --scopes observe,render
& $widevideo rpc $sess render.draft --params '{\"out\":\"drafts\/check.mp4\",\"frames\":25,\"width\":480}'
& $widevideo rpc $sess preview.contact_sheet --params '{\"frames\":[0,12,24],\"columns\":2,\"tile_width\":160,\"out\":\"sheets\/check.png\"}'
```

Scoped tokens created with `token.create` authenticate IPC connections with
only their actor/origin/scopes (the `server.json` discovery token remains the
full-access owner). AI callers may only write inside the session directory.
Events are appended to `<session>/events.jsonl` (`project.changed`,
`approval.requested|approved|rejected`, `session.mode_changed`,
`session.policy_changed`, `session.autosaved`, `session.recovered`,
`token.created|revoked`, `render.started|finished|
failed|contact_sheet`); once the live log reaches 1000 entries it rotates to
`events.1.jsonl` (one previous generation is kept) and a torn final line is
ignored. Poll events with `events.list` using `since`/`next_since`.
`render.draft` renders through a temporary downscaled MLT profile and
`preview.contact_sheet` tiles real `melt` frames with FFmpeg.

### Durability, recovery and locking

A session is single-writer. `widevideo serve` takes an exclusive OS file lock on
`<session>/session.lock` (with the holder recorded in `session.lock.owner`) for
its lifetime; every mutating operation (`edit.apply/undo/redo`, approvals,
`session.save/autosave/recover`, mode/policy changes, tokens, renders,
thumbnails) also takes that lock for the duration of the write. A second
process that tries to write — or a second `widevideo serve` for the same session
— is refused with an error naming the holder's pid and role. Read-only calls
still work. The lock is re-entrant for the process that owns it (IPC request
threads, and an in-process `Host`). After a hard kill the OS releases the lock,
the leftover lock file is reported as `stale` and the next writer takes over.
`session.context.project_lock` reports the real state:
`{enforced, held, stale, pid, since, role, label, note}`.

```powershell
& $widevideo session lock $sess --json        # enforced/held/stale + holder
& $widevideo session autosave $sess --json    # idempotent snapshot; written=false if unchanged
& $widevideo session recover $sess --json     # repair after an unclean shutdown
```

- **Journal**: replay tolerates an unterminated, unparseable final line (a torn
  append) by ignoring it; `session recover` truncates it. A malformed
  *terminated* entry is real corruption and is refused.
- **Save backups**: `session save --out <file>` writes the previous contents of
  an existing output file to `<session>/backups/<stem>.backup-NNNN.kdenlive`
  (newest 5 kept) before replacing it; the backup path is returned as `backup`.
  A successful save also clears the autosave snapshot.
- **Autosave**: `session.autosave` atomically writes `autosave.kdenlive` plus
  `autosave.json` when the revision or journal length changed, emits
  `session.autosaved` and is otherwise a no-op. It is a crash-safety snapshot,
  not a replacement for saving.
- **Recovery**: `session recover` replays the journal (refusing if the replay
  is broken), rewrites `working.kdenlive` when it is missing or stale, removes
  leftover `*.tmp-*` files from interrupted atomic writes, truncates a torn
  journal tail, archives any leftover autosave to
  `backups/autosave-rev-<N>.kdenlive` and emits `session.recovered`. Recovery
  always follows the journal and never rewinds to an older autosave.
- **Events**: the log rotates to `events.1.jsonl` at 1000 entries; one previous
  generation is kept.

### Packaging (Windows, portable)

A prebuilt portable bundle is built to `dist/widevideo-0.1.0-windows-x64.zip`
(checksum in `dist/SHA256SUMS.txt`) and published as an asset on the
[latest GitHub Release](https://github.com/widewascoding/wide.video/releases/latest).
The archive is roughly 150 MB because it bundles the MLT/FFmpeg media runtime,
which exceeds GitHub's 100 MB per-file limit for tracked files, so `dist/*.zip`
is git-ignored and belongs on the release rather than in a commit. To rebuild it
from source:

```powershell
.\tools\shell\build.ps1                # once: builds/deploys the Qt shell into build\shell
.\tools\package\fetch-ffmpeg.ps1        # once: downloads the GPL shared FFmpeg 8.1 build
.\tools\package\package.ps1             # builds release widevideo.exe, stages, hashes and zips
```

`tools\package\package.ps1` builds `target\release\widevideo.exe`, then stages
`widevideo.exe`, `widevideo-shell.exe`, the windeployqt Qt 6 runtime (DLLs plus
`platforms`, `styles`, `imageformats`, `iconengines`, `generic`, `tls`,
`networkinformation`), the bundled media runtime under `media\`, `README.md`,
`LICENSE`, `THIRD-PARTY-NOTICES.txt`, `MANIFEST.json` and `SHA256SUMS.txt` into
`artifacts\package\widevideo-<version>-windows-x64\`. The media runtime carries
MLT (`melt.exe`, the core MLT plugins and data) from an installed Kdenlive and
FFmpeg (`ffmpeg.exe`, `ffprobe.exe`, `ffplay.exe` and shared libraries) from the
redistributable GPL shared build fetched by `fetch-ffmpeg.ps1`; Kdenlive's own
`--enable-nonfree` FFmpeg binaries are never packaged. Pass `-MediaSource` or
`-FfmpegSource` to use different local folders (or set `KDENLIVE_DIR` for
Kdenlive). The script verifies `melt`, `ffmpeg`, the FFmpeg license status and a
tiny melt render from the staged folder, runs each staged wide.video binary
with `--version`, and writes `artifacts\package\widevideo-<version>-windows-x64.zip`
(copy it to `dist\` and record its SHA-256 in `dist\SHA256SUMS.txt`).
There is no installer or code signing yet; extract the ZIP and run
`widevideo-shell.exe --project <file.kdenlive>` (it finds the sibling
`widevideo.exe` and the bundled `media\bin` tools; `WIDEVIDEO_MELT`,
`WIDEVIDEO_FFMPEG`, `WIDEVIDEO_FFPROBE` and `WIDEVIDEO_FFPLAY` still override
them; `WIDEVIDEO_NATIVE_MLT=0` forces `melt` subprocess rendering for stills).

### Desktop shell (Qt 6)

A Qt 6.10.3 SDK for MinGW plus the matching MinGW 13.1 toolchain live in the
git-ignored `.qt/` folder of this checkout (installed with `aqtinstall`; see the
header of `tools/shell/build.ps1` for the exact commands). Build and run:

```powershell
.\tools\shell\build.ps1
.\tools\shell\smoke.ps1          # headless smoke test + screenshot
build\shell\widevideo-shell.exe --project tests\corpus\kdenlive-dataset\av.kdenlive
build\shell\widevideo-shell.exe --session-dir artifacts\sessions\demo
```

`--session-dir` is used instead of `--session` because Qt reserves `-session`
for its own session-management option. The shell needs `widevideo.exe` (`--widevideo`,
`WIDEVIDEO_EXE`, a nearby `target\debug\widevideo.exe`, or `PATH`); it starts
`widevideo serve <session>` as a child process and talks JSON-RPC to it.
`tools\shell\build.ps1` also mirrors `widevideo-shell.exe` and its deployed Qt
runtime (DLLs and plugin folders) to the repository root, so
`.\widevideo-shell.exe` launches the editor directly from the root folder after a
deploy build.

Shell workflow at a glance: drag clips between same-kind tracks and drag clip
edges to trim (`Esc` cancels a drag); Ctrl+wheel zooms the timeline around the
cursor, wheel scrolls, `0` fits, `S` toggles snapping. `Ctrl+K` splits,
`Delete`/`Shift+Delete` lift/extract, `Ctrl+D` duplicates, `V`/`B`
insert/overwrite the selected bin source on the active track, `I`/`O` mark
Source In/Out at the source viewer's current frame and `Shift+I` clears them,
`M`/`Shift+M`
add/remove markers at the playhead (double-click a marker flag to edit its
text, category and range), `Space` toggles stepped playback, `Alt+Left/Right`
jump between markers, `Ctrl+I` imports a media file into the bin,
`Ctrl+T` adds a native title clip at the playhead on the active video track
(Edit > Add Title at Playhead) and Edit > Edit Title changes the text, font
size and foreground colour of the selected title clip (one text item on a
transparent background; titles appear in the Library under their own kind),
and `Ctrl+Z`/`Ctrl+Shift+Z` undo/redo. The right-hand
docks hold the effect stack, the project history, and pending AI approvals
with the AI-mode selector in the toolbar. `Ctrl+Return` opens the render
dialog.

The oracle harness locates the installed Kdenlive `melt.exe` and its sibling
`ffprobe`/`ffmpeg`. Override with `--melt`, `--ffprobe`, `--ffmpeg`, or the
`WIDEVIDEO_MELT`, `WIDEVIDEO_FFPROBE`, `WIDEVIDEO_FFMPEG` environment variables.

### Toolchain note

This machine uses `stable-x86_64-pc-windows-gnu` with a MinGW toolchain whose
install path contains a space, which breaks GCC's linker invocation. The local,
git-ignored `.cargo/config.toml` points Cargo at Rust's bundled `rust-lld`:

```toml
[target.x86_64-pc-windows-gnu]
linker = "<rustup-home>/.rustup/toolchains/stable-x86_64-pc-windows-gnu/lib/rustlib/x86_64-pc-windows-gnu/bin/rust-lld.exe"
rustflags = ["-C", "linker-flavor=ld.lld"]
```

A portable setup is to install MinGW/MSVC and Rust in a space-free path instead.

## Workspace

```text
crates/widevideo-core/       model, time, operations, transactions, undo
crates/widevideo-project/    .kdenlive XML DOM, inspection, round-trip, model <-> XML bridge
crates/widevideo-host/       edit sessions/journal, render orchestration, JSON-RPC, IPC, MCP
crates/widevideo-cli/        `widevideo` binary
shell/                  Qt 6 desktop shell (`widevideo-shell`)
tools/oracle/           melt baseline + edit-then-render oracle harnesses
tools/shell/            Qt shell build + headless smoke scripts
tools/package/          portable Windows package (release binary + Qt shell + bundled media runtime + manifest)
tools/parity/           ledger generator for installed Kdenlive resources
tests/corpus/           small Kdenlive fixtures from KDE/kdenlive (GPL-3.0)
docs/                   plan, status, parity ledger, ADRs
.qt/                    git-ignored local Qt 6 SDK + MinGW toolchain (not committed)
```

## Current limits

- Stills (project monitor previews, scope frames and contact-sheet tiles) are
  rendered in-process through the bundled MLT runtime when `melt` sits in the
  portable layout (`media\bin` beside `media\lib\mlt` and `media\share\mlt`),
  falling back to spawning `melt` on any failure. Projects that use the bundled
  Qt-module services (titles, Qt transitions/filters) always take the `melt`
  path because those services need melt's Qt application context;
  `WIDEVIDEO_NATIVE_MLT=0` forces the subprocess path. Video/sequence renders and playback preview
  encoding still go through `melt` (or an explicit override). The bundled
  runtime trims optional MLT plugins (OpenCV, Glaxnimate, LADSPA, OpenFX,
  DeckLink, Xine, RtAudio, SoX); projects that need those filters still require
  a full MLT install.
- The model ↔ XML bridge covers tracks (including mute/hide/lock), clips,
  splits/trims/moves/ripple/insert/overwrite/duplicate, zone, user timeline
  transitions, and user clip/track effects with their static parameters,
  `in`/`out` range, disabled flag and keyframes. Effects carry one animated
  parameter each (`keyframe_param`); any further animation strings in the same
  filter are preserved as verbatim text parameters and are not re-timed when a
  clip is split or trimmed. Internal (`internal_added`) and non-user filters
  stay DOM-only. Timeline markers with guide categories are
  modelled and written as Kdenlive's `kdenlive:sequenceproperties.guides` and
  `kdenlive:docproperties.guidesCategories` JSON; bin-clip markers on producers
  are preserved but not modelled; `project.guides` is reserved and not written.
- `compare` covers video PSNR and container/stream metadata; audio sample
  comparison is still to come.
- Local IPC is loopback TCP with a token handshake (named pipes and OS ACLs are
  a later hardening step); `render_start` and the shell's preview/monitor calls
  are synchronous.
- The session lock is an OS advisory file lock that wide.video's own processes
  honour; it cannot stop Kdenlive or another editor from opening the exported
  `.kdenlive` file. Recovery is explicit (`session recover`; the shell does not
  prompt to recover a dirty session yet) and autosave is a snapshot, not an
  automatic restore path. Save-backup rotation covers the previous 5 saves per
  output file. Event rotation keeps one previous log file, so older events are
  dropped once two generations exist. Packaging produces an unsigned portable
  ZIP (no installer, no code signing, no auto-update) with the MLT/FFmpeg media
  runtime bundled for preview and render.
- The Qt shell plays back by stepping the playhead and refreshing still frames
  through the host (no live video/audio playback), edits static effect params
  but not keyframes, lists pending approvals only, and lacks track
  reorder/drag, marker drag-to-move and separate ripple-trim gestures.
- Media analysis is read-only: peaks, silence and scene cuts are reported by
  the CLI/RPC/MCP and drawn as waveforms in the shell, but there is no
  silence- or scene-based auto-cut transaction yet. Thumbnails are not cached
  between requests. Generator bin sources (`color`, `blipflash`, `<producer>`)
  have no file to probe and are rejected. AI callers may only read media inside
  the session directory or the original project directory.

See [docs/STATUS.md](docs/STATUS.md) for the milestone checklist.

## License

GPL-3.0-or-later. Kdenlive is GPL-3.0; the fixtures under
`tests/corpus/kdenlive-dataset` come from KDE/kdenlive and retain that license.
The portable package bundles third-party MLT, Kdenlive MLT modules, Qt and
FFmpeg binaries under their own licenses; see `media/THIRD-PARTY-NOTICES.txt`
and `media/licenses/` in the extracted package.
