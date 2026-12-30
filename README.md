# wide.video

A Kdenlive-compatible video editor built on a **Rust core** with a Qt 6 desktop
shell. The full plan is in
[docs/PLAN.md](docs/PLAN.md).

**Download (Windows x64):** the ready-to-run portable package is attached to the
[latest GitHub Release](https://github.com/widewascoding/wide.video/releases/latest)
(`widevideo-0.2.0-windows-x64.zip`, ~154 MB; checksum in `dist/SHA256SUMS.txt`).

## What works right now

- **Editing core** — frame-accurate timeline model with clips, tracks, transitions, effects and keyframes, markers, titles, undo/redo, snapping and atomic transactions.
- **Kdenlive compatibility** — imports and round-trips `.kdenlive` XML with unknown data preserved; renders and compares through Kdenlive's `melt`.
- **Sessions and durability** — journaled edit sessions, autosave, crash recovery, rotating backups, write locks, named snapshots, scoped IPC tokens and event logs.
- **Media and rendering** — FFmpeg probe, waveform/scene/silence analysis, thumbnails, editing proxies, persistent render queue, MP4 and PNG-sequence export, preview frames and proxy-first playback.
- **CLI and RPC** — full command-line control plus a local JSON-RPC server with scoped methods.
- **Qt 6 editor (`wide.video.exe`)** — launcher, thumbnail Library with search/import, Source and Project viewers, timeline editing, Inspector (Effects, History, Snapshots, Render Queue), audio meter, proxies, real-time playback, render dialog, command palette, dark/light themes and recovery prompts.
- **QA tooling** — Kdenlive render/edit oracle baselines and the parity ledger.

## Advanced usage

### Quick start (Windows)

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
For external clients, run `widevideo serve <session>`. Clients inspect the
session, propose a transaction, then apply it with the current `base_revision`;
stale or invalid transactions are rejected without side effects.

### Scoped tokens, events and previews

Every edit commits directly and is journaled with a `transaction_id`
(`tx-000001`) and caller-supplied `metadata`. Relative output paths resolve
inside the session directory.

```powershell
& $widevideo session events $sess --kind project.changed
& $widevideo session token-create $sess --actor viewer --scopes observe,render
& $widevideo rpc $sess render.draft --params '{"out":"drafts/check.mp4","frames":25,"width":480}'
& $widevideo rpc $sess preview.contact_sheet --params '{"frames":[0,12,24],"columns":2,"tile_width":160,"out":"sheets/check.png"}'
```

Scoped tokens created with `token.create` authenticate IPC connections with
only their actor and scopes (the `server.json` discovery token remains the
full-access owner). Events are appended to `<session>/events.jsonl`
(`project.changed`, `session.autosaved`, `session.recovered`,
`token.created|revoked`, `render.started|progress|finished|failed|cancelled|contact_sheet`);
once the live log reaches 1000 entries it rotates to `events.1.jsonl` (one
previous generation is kept) and a torn final line is ignored. Poll events with
`events.list` using `since`/`next_since`. Direct renders emit throttled
`render.progress` events (queued jobs report progress through `render.queue`),
and `render.cancel` without an `id` stops the direct render that is encoding;
the render dialog uses both to stay open with a live progress bar and a
working Cancel button. `render.draft` renders through a temporary downscaled
MLT profile and `preview.contact_sheet` tiles real `melt` frames with
FFmpeg.

### Durability, recovery and locking

A session is single-writer. `widevideo serve` takes an exclusive OS file lock on
`<session>/session.lock` (with the holder recorded in `session.lock.owner`) for
its lifetime; every mutating operation (`edit.apply/undo/redo`,
`session.save/autosave/recover`, tokens, renders, thumbnails) also takes that
lock for the duration of the write. A second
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

A prebuilt portable bundle is built to `dist/widevideo-0.2.0-windows-x64.zip`
(checksum in `dist/SHA256SUMS.txt`) and published as an asset on the
[latest GitHub Release](https://github.com/widewascoding/wide.video/releases/latest).
The archive is roughly 150 MB because it bundles the MLT/FFmpeg media runtime,
which exceeds GitHub's 100 MB per-file limit for tracked files, so `dist/*.zip`
is git-ignored and belongs on the release rather than in a commit. To rebuild it
from source:

```powershell
.\tools\shell\build.ps1                # once: builds/deploys wide.video.exe in the project root
.\tools\package\fetch-ffmpeg.ps1        # once: downloads the GPL shared FFmpeg 8.1 build
.\tools\package\package.ps1             # builds release widevideo.exe, stages, hashes and zips
```

`tools\package\package.ps1` builds `target\release\widevideo.exe`, then stages
`widevideo.exe`, `wide.video.exe`, the windeployqt Qt 6 runtime (DLLs plus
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
`wide.video.exe --project <file.kdenlive>` (it finds the sibling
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
.\wide.video.exe --project tests\corpus\kdenlive-dataset\av.kdenlive
.\wide.video.exe --session-dir artifacts\sessions\demo
```

`--session-dir` is used instead of `--session` because Qt reserves `-session`
for its own session-management option. The shell needs `widevideo.exe` (`--widevideo`,
`WIDEVIDEO_EXE`, a nearby `target\debug\widevideo.exe`, or `PATH`); it starts
`widevideo serve <session>` as a child process and talks JSON-RPC to it.
`tools\shell\build.ps1` builds and deploys `wide.video.exe` and its Qt runtime
(DLLs and plugin folders) directly into the repository root, so
`.\wide.video.exe` launches the editor from the root folder after a deploy
build.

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
docks hold the effect stack, the project history, snapshots and the render
queue. `Ctrl+Return` opens the render dialog.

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
crates/widevideo-host/       edit sessions/journal, render orchestration, JSON-RPC, IPC
crates/widevideo-cli/        `widevideo` binary
shell/                  Qt 6 desktop shell (`wide.video.exe`)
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
  but not keyframes, and lacks track reorder/drag, marker drag-to-move and
  separate ripple-trim gestures.
- Media analysis is read-only: peaks, silence and scene cuts are reported by
  the CLI/RPC and drawn as waveforms in the shell, but there is no
  silence- or scene-based auto-cut transaction yet. Thumbnails are not cached
  between requests. Generator bin sources (`color`, `blipflash`, `<producer>`)
  have no file to probe and are rejected. Relative media paths resolve inside
  the session directory or the original project directory.

See [docs/STATUS.md](docs/STATUS.md) for the milestone checklist.

## License

GPL-3.0-or-later. Kdenlive is GPL-3.0; the fixtures under
`tests/corpus/kdenlive-dataset` come from KDE/kdenlive and retain that license.
The portable package bundles third-party MLT, Kdenlive MLT modules, Qt and
FFmpeg binaries under their own licenses; see `media/THIRD-PARTY-NOTICES.txt`
and `media/licenses/` in the extracted package.
