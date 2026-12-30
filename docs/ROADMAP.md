# wide.video — Roadmaps

Split agreed 2026-12-21. We follow the **Main** roadmap; the **Future** roadmap
waits until Main is complete.

- **Main — usable working prototype.** Only what makes wide.video work as a
  usable prototype on Windows for editors: take real 4K60 footage through
  the full short-form workflow (import, proxies, multi-track edit,
  titles/captions, colour/motion/speed/audio, preview, MP4 export) without
  crashes or lost work, with an interface that responds well enough to edit
  with. No Linux release, installer/auto-update, CI/soak/parity gates,
  bundling or optional enhancements.
- **Future — everything else.** Editing depth and polish, style-copy
  enhancements, export/delivery extras, quality gates and release hardening,
  deferred product surface and still-image reverse-engineering work. Not
  worked on until Main is done.

Roadmap items are marked Main, Future or Closed.

## Main roadmap (usable prototype)

Everything here exists only to make the prototype usable. Ordered; finish each
before moving on.

- [x] **M1 — Real-footage usability pass on target hardware.** Run a real
  1–3 minute 4K60 project (50+ clips, 5–7 tracks) end to end and log every
  blocker: import, proxies, editing, titles/SRT, colour/motion/speed/audio,
  playback, MP4 export. (Private validation was completed locally; session files and details are omitted from the public repository.)
- [x] **M2 - Fix the blockers logged in M1.** Bugs and rough edges that stop
  or seriously slow the real workflow. (Done: batch proxy CLI, windowed
  proxy-swapped preview/playback/exports with timewarp support, stale-worker
  recovery + worker lock + snapshot cleanup, captions cwd paths; re-checked on a private local test session, and blocker (5) withdrawn; results and limits are summarized in `docs/STATUS.md`.)
- [x] **M3 - Target-hardware performance check.** On a representative real
  project, measure preview start (<100 ms), drag/trim feedback (<50 ms) and
  playback/audio latency; fix what is unusable and document the rest. (The
  formal 500-clip benchmark stays in Future.) (Done: `widevideo perf` CLI probe, async shell preview stills, playback chunks with prefetch, source viewer frames and visible-row library thumbnails with pending overlays and latest-wins cancellation. Measured on a private local test session; results and limits are summarized in `docs/STATUS.md`.)
- [x] **M4 — Box select / multi-select and batch clip operations.** Editing
  50+ clips one at a time is impractical. (Done: core `move_clips`, CLI,
  shell multi-select/marquee/group drag and batch lift/extract/duplicate,
  smoke coverage.)
- [x] **M5 — Track header drag-reorder.** Basic timeline control; tracks can
  already be added, removed and muted. (Done: drag a track header vertically
  to reorder within its kind; one `reorder_track` transaction, undoable;
  same-kind clamp, status message, smoke coverage.)
- [x] **M6 — Surface archived backups/autoscore files after recovery.** After
  a crash the user can find and reopen the archived copy. (Done: Snapshots tab
  lists archived backups/autosaves, selects the recovered one with a notice and
  reopens it via `Reopen Archived Copy` / double-click; host `restore_backup`
  and RPC `backup.restore`; CLI `session backups` and `session restore-backup`;
  smoke coverage; results and limits in `docs/STATUS.md`.)
- [x] **M7 - Project archive.** Collect the session and its media into one
  portable archive so a project can be backed up or moved. (Done: single-file
  `.widearchive` with CRC32-verified session files and bundled media; host
  `create_archive`/`restore_archive`; RPC `project.archive`/`project.restore`;
  CLI `session archive`/`session restore-archive`; File > Export/Restore
  Project Archive in the shell; smoke coverage; results and limits in
  `docs/STATUS.md`.)
- [x] **M8 - Animation re-timing on split/trim.** Splitting or trimming a clip
  with keyframed effects keeps the animation correctly timed instead of
  silently breaking it. (Done: typed keyframes and active ranges stay anchored
  to source time across split/trim/ripple/insert/overwrite/J-L cut; verbatim
  animation strings in `Effect.params` are re-timed generically; speed changes
  and speed-ramp segments re-time keyframes, ranges and verbatim animations to
  their new output time; exact-key evaluation fixed after a discrete key;
  results and limits in `docs/STATUS.md`.)

**Exit criteria:** the M1 pass is recorded and no usability blockers remain
open; tests, shell smoke and both oracle baselines are green; work is committed
locally and `docs/STATUS.md` is updated. The prototype is then declared usable
and work moves to the Future roadmap.

**Main status (2026-12-23): complete.** M1-M8 are done, tests, shell smoke and
both oracle baselines are green, and the prototype is declared usable; the
Future roadmap below is the next work.

**Notes**

- Multi-select (M4) and project archive (M7) were explicitly added to Main by
  the owner on 2026-12-21.
- M8 covers re-timing only; multiple animated parameters per effect remains
  Future A.

## Future roadmap

Not worked on until Main is complete. These items make the prototype richer,
distributable or release-hardened, but are not required for it to be usable.

### Shell experience (completed 2026-12-23)

- [x] **Launcher + icon system** (standalone Future track). Start launcher with
  New Project (six templates), Open Project, Open Session, Restore Archive,
  recents with Missing/Recovery badges, settings and skip-on-startup; 70 Lucide
  icons behind a theme-aware registry rolled out across the toolbar, transport,
  source controls, Library favourite and panel actions. Shell-only; details and
  validation evidence are in `docs/STATUS.md`.

### A. Editing depth and polish

- [ ] Groups / nested tracks; undo history jump-to-state
- [ ] Keyframe editing on the timeline (the Inspector KeyframeGraph already
  exists)
- [ ] Multiple animated parameters per effect
- [x] **Non-blocking render dialog with progress from `events.list`.** The
  render dialog stays open in progress mode while `render.start`/`render.draft`
  run on a separate RPC connection; throttled `render.progress` events
  (queued:false) feed the bar, Cancel requests direct cancellation
  (`render.cancel` with no id), and failures reset the dialog for a retry.
  Details and validation evidence are in `docs/STATUS.md`.
- [ ] Intuitive user manual / in-app help
- [ ] Thumbnail cache between requests
- [ ] Live push for `events.subscribe`
- [ ] Bin-clip markers (`kdenlive:markers`) modelled
- [ ] `project.guides` support in `sync_kdenlive`
- [ ] Audio sample comparison in `compare`

### B. Style-copy enhancements (Slice 11 remainder)

- [ ] Beat/onset analysis + beat-aligned cutting
- [ ] Rendered-frame colour palette
- [ ] Speed-ramp fitting
- [ ] LUT transfer

### C. Export and delivery (Slice 12 remainder)

- [ ] Audio-only export
- [ ] Bundled pinned FFmpeg/MLT (+ bundle/packaging decision)

### D. Quality gates and release hardening

- [ ] 80% of P1 workflows gate
- [ ] 8-hour edit/render soak harness
- [ ] Crash tests: kill during save/render/gesture (10+ per project)
- [ ] Real-hardware latency numbers for 500-clip timelines
- [ ] Property-based model tests
- [ ] Parity-ledger triage + cross-editor (FCP / Resolve / AE) checklist
- [ ] Scripted manual parity checklist for UI feel
- [ ] CI workflow (blocking before releases)

### E. Deferred product surface

- [ ] Live video/audio monitor preview beyond proxies
- [ ] Real-time simultaneous editing
- [ ] Installer + auto-update
- [ ] Linux release + licensing audit/parity report
- [ ] macOS (out of scope)

### F. Still-image reversal

- [ ] Still-image adapter (blocked on real samples, worker and licensing
  decisions)

## Tasks board cleanup (2026-12-21)

The local task board was seeded from two planning lists, so some items
appeared twice. Cleanup for the split:

- **Closed as already delivered:** EDL/FCPXML/AAF/SRT export list, reusable
  project templates/presets, style template model + apply, async render job
  table + queue.
- **Closed as decided:** code signing (not needed for local use); "Decide bundle
  details / FFmpeg build" merged into the bundle row.
- **Merged into one canonical Future row each and flagged `Closed` + Done
  with a merge note (not trashed):** Slice 11 follow-up, Slice 12 umbrella,
  Slice 12 bundle, Slice 8 umbrella, user manual, reference-video analysis,
  CI workflow, real-time collaboration, installer/auto-update, live monitor
  preview, thumbnail cache, 8-hour soak, the 80% P1 + soak + crash umbrella,
  the parity-ledger + cross-editor umbrella, Linux + licensing, and the Slice 9
  audio latency row (merged into M3).
- **Closed as out of scope:** macOS release.

Merged duplicate rows stay on the board as `Roadmap = Closed` until the owner
confirms they can be trashed.
