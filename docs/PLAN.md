# wide.video — Kdenlive-compatible hybrid video editor

**Working name:** wide.video (`widevideo`)
**Parity target:** Kdenlive **26.08.3** on Windows, with MLT **7.43.0**  
**Primary users:** human editors and AI agents operating the same project  
**Status:** M0/M1 and slices 1–7 implemented (see [STATUS.md](STATUS.md))

> **Re-based 2026-12-19.** The owner questionnaire changed the product
> direction: wide.video is now an all-in-one, **Final Cut Pro-inspired** editor
> (replacing DaVinci Resolve and After Effects) for cinematic short-form
> content, with AI style-copy, proxies-first playback, colour/effects and
> interchange formats as P0. The confirmed brief lives in
> [DIRECTION.md](DIRECTION.md). Kdenlive round-trip/render parity is demoted to
> P2 — kept working, not expanded. The Kdenlive-lab sections below remain as
> engineering reference (architecture, core rules, verification harness); the
> milestone table in §10 is superseded by the revised roadmap in §10.1.

---

## 1. Decision summary

Build wide.video as **two cooperating layers**:

- **Rust core and services** — project model, Kdenlive project codec, command/undo engine, MLT control, render workers, media services, CLI, local automation server, and MCP server.
- **Qt 6 desktop shell** — main window, docks, panels, dialogs, timeline view, and QML surfaces, written in C++/QML where Qt gives a decisive parity advantage.

Reuse **MLT 7.43.0** for the media graph, preview playback, and final rendering. Do not write a new compositor/renderer. MLT is what makes 1:1 render behavior achievable; a Rust-only engine would be a separate multi-year project and would drift from Kdenlive.

The canonical project is still a **`.kdenlive` file**. The Rust model is the live source of truth; the MLT graph is materialized for preview and render, and Kdenlive XML is written for persistence. Human and AI edits both go through one typed, transactional command bus.

**First usable milestone:** a real vertical slice at **month 3** — open a `.kdenlive` project, edit a simple multitrack cut, save it, render H.264 MP4, and let an AI agent inspect, propose, apply, undo, and render the same edits over MCP.

**Full parity estimate:** **30–32 months** with a **5–7 FTE** team and GPL reuse. A solo rebuild is roughly **3–4× longer**. The long tail is UI behavior, effect edge cases, and project-format compatibility, not the basic editor.

---

## 2. What “1:1” means

“1:1” is defined as four testable contracts, not “looks similar”:

| Contract | Requirement | Proof |
|---|---|---|
| Project compatibility | Open, edit, and save Kdenlive 26.08.3 projects without losing data; Kdenlive opens what we save; we open what Kdenlive saves. | Round-trip corpus, canonical XML diff, Kdenlive open/save oracle |
| Render parity | Timeline output matches Kdenlive using the same profile, preset, and effects. | Frame/audio comparison against bundled `melt` 7.43.0; frame-exact duration; tolerance-based image/audio checks |
| Feature parity | Every user-visible action, panel, setting, generator, transition, effect definition, render preset, and workflow in the target build is implemented or explicitly waived. | Generated parity ledger against the installed Kdenlive resources |
| Workflow parity | Shortcuts, drag/drop, selection, trim/split/ripple behavior, undo labels, layouts, and dialogs behave like Kdenlive. | UI action tests and a scripted manual parity checklist |

**Not goals:** pixel-identical chrome, copying bug-for-bug behavior, matching Kdenlive’s internal C++ class structure, or shipping Kdenlive branding. Parity means users can switch without relearning the editor or repairing their projects.

---

## 3. Baseline measured on this machine

The workspace starts empty. The installed reference is:

| Item | Observed |
|---|---|
| Kdenlive | 26.08.3, installed at `C:\Program Files\Kdenlive` |
| MLT | 7.43.0 (`melt.exe`) |
| Bundled FFmpeg | 8.1.1, with GPL and `--enable-nonfree` enabled |
| System FFmpeg | 7.1.1, separate from Kdenlive’s bundled build |
| UI stack | Qt 6 DLLs, KDE Frameworks 6, QML, widgets |
| Rust | rustup is installed, but no default toolchain is configured |
| Installed Kdenlive resources | 441 effect files, 153 transition files, 15 Kdenlive profiles plus 76 MLT profiles, 6 layouts, 496 XML files total, 13 Python scripts |
| Upstream source scale | KDE/kdenlive is GPL-3.0; GitHub reports about 11.0 MB of C++ and 0.78 MB of QML |

Consequences:

1. **Pin MLT 7.43.0 and the bundled FFmpeg generation.** Effect behavior, color handling, and encode output depend on these versions.
2. **Use the installed Kdenlive build as a compatibility oracle**, not as a runtime dependency. The bundled FFmpeg build enables `--enable-nonfree` and must not be redistributed. Ship a separately built, GPL-compatible FFmpeg.
3. **Do not underestimate the UI.** The upstream project is a large Qt Widgets + QML application. A pure-Rust widget toolkit would add years before parity work starts.

---

## 4. Architecture

```text
                  HUMAN                              AI AGENT / SCRIPT
                    │                                      │
          ┌─────────▼──────────┐                 ┌─────────▼──────────┐
          │ Qt 6 desktop shell │                 │ MCP server / CLI   │
          │ C++ widgets + QML  │                 │ `widevideo mcp`, `widevideo` │
          └─────────┬──────────┘                 └─────────┬──────────┘
                    │ typed bridge / in-process API        │ local JSON-RPC
                    └──────────────────┬───────────────────┘
                                       ▼
                         ┌───────────────────────────┐
                         │ widevideo-host                 │
                         │ authority, transactions,  │
                         │ undo/redo, proposals,     │
                         │ events, permissions       │
                         └─────────────┬─────────────┘
                                       ▼
        ┌──────────────────────────────┼──────────────────────────────┐
        ▼                              ▼                              ▼
┌───────────────┐            ┌──────────────────┐           ┌────────────────┐
│ widevideo-core     │            │ widevideo-project     │           │ widevideo-media     │
│ model, time,  │            │ .kdenlive codec, │           │ probe, proxy,  │
│ invariants,   │            │ lossless extras  │           │ thumbnail,     │
│ operation set │            └──────────────────┘           │ waveform, ASR  │
└───────┬───────┘                                           └───────┬────────┘
        │                                                           │
        ▼                                                           ▼
┌───────────────────────────────┐                       ┌────────────────────┐
│ widevideo-mlt                      │                       │ FFmpeg / analysis  │
│ scene builder, preview, render│──────────────────────▶│ libraries and jobs │
└───────────────┬───────────────┘                       └────────────────────┘
                ▼
        MLT 7.43.0 ──▶ preview consumer / widevideo-render worker ──▶ encoded output
```

### Core rules

- **One authority per open project.** The desktop app embeds the host while a project is open; `widevideod` provides the same host headlessly. A project lock prevents split brain.
- **One command path.** Toolbar clicks, timeline drags, CLI calls, and AI tool calls all reach the same dispatcher. The GUI may call it in-process for low latency; external clients use local IPC.
- **The MLT XML graph is not the domain model.** The Rust model owns clip identity, ranges, effects, keyframes, history, and validation. MLT is built from that model and is never edited by an AI directly.
- **External clients use JSON-RPC 2.0 over a local named pipe or Unix socket.** The MCP server and CLI are adapters over that protocol. JSON keeps requests inspectable and debuggable.
- **Rendering is isolated.** Final renders run in `widevideo-render` worker processes so a codec crash cannot take down the editor or corrupt project state.

---

## 5. Language and stack choices

| Layer | Choice | Reason |
|---|---|---|
| Domain, host, automation, render orchestration | **Rust** | Typed model, safe concurrency, strong CLI/daemon story, one schema for GUI, CLI, and AI |
| Desktop shell and timeline | **C++ Qt 6 Widgets + QML** | Only realistic route to Kdenlive-level docks, shortcuts, IME, accessibility, and timeline interaction; allows GPL reuse/porting of views |
| Rust ↔ UI bridge | `cxx` for typed calls; CXX-Qt where a QML surface benefits from Rust QObjects | Keeps view logic thin without inventing a new UI toolkit |
| Media graph, preview, render | **MLT 7.43.0** via a small Rust wrapper over its C API | Preserves transition/filter/keyframe/color behavior and project semantics |
| Media probing and analysis | Pinned FFmpeg 8.1.x-compatible build, `ffprobe` JSON, MLT-linked libraries | Avoids pressure from the unrelated system FFmpeg 7.1.1 |
| XML and schemas | `serde`, `quick-xml` / `roxmltree`, generated JSON Schema | Lossless property preservation and one machine-readable API for AI |
| Build | Cargo workspace + CMake/Corrosion for the Qt shell; Windows first, then Linux | Keeps Rust as the primary build while integrating Qt properly |

**Why not a pure-Rust UI (egui, Slint, iced):** none provides Kdenlive-class docking, native menus, complex text/IME, accessibility, tree/table views, multi-window dialogs, and QML timeline integration out of the box. Building those would consume the project and still trail Qt. Rust remains the majority of the logic and the place where reliability matters most.

**Why not a new Rust renderer:** MLT already encodes years of Kdenlive-specific behavior. A clean-room compositor would make the render-parity contract almost impossible to meet.

---

## 6. Domain model and project format

### Time

- All timeline positions and durations are integer frames on a rational project frame rate.
- Source time and project time are distinct types.
- Seconds exist only at media/API boundaries; AI and UI never pass floating-point seconds into edits.
- Video frames, audio samples, and MLT clock strings convert through one audited layer.

### Core entities

Every entity has a stable UUIDv7 preserved across saves.

- `Profile` — resolution, rational frame rate, pixel/sample aspect, progressive/scan mode, color space/transfer, audio sample rate and channels.
- `Project` — profile, settings, bin, sequences, render presets, guides, metadata.
- `Sequence` — tracks, clips, transitions, markers, zone, playhead-independent structure.
- `Track` — kind (video/audio), name, mute/hide/lock, height, ordering, track properties.
- `Source` — file path or generated source, probe data, hash, proxy, color/title/generator parameters.
- `ClipInstance` — source reference, timeline range, source range, speed, effects, groups, optional label/color.
- `Effect` / `Transition` — service ID, typed parameters, keyframes/easing, enabled state, in/out range, track targets.
- `Marker` / `Guide` / `Zone` — frame positions, text, category, color.
- `Transaction` — actor, label, base revision, operations, inverse operations, timestamp, affected ranges.

### Project file

- The saved project remains **`project.kdenlive`** (MLT XML).
- Stable IDs are stored as ignorable `widevideo:id` properties. Unknown Kdenlive/MLT properties and nodes are retained as opaque extras on the owning entity, so loading and saving an untouched project is lossless and unrelated data survives edits.
- A sidecar directory (working name `.widevideo/`, optionally stored in app data instead) holds caches, render manifests, and append-only transaction history. It is safe to delete and is not required to open the project in Kdenlive.
- Saves are atomic: write temp, flush, rename, keep rotating backups. A crash during a transaction leaves either the previous save or the committed save, plus an autosave/journal for recovery.
- The codec is tested in both directions against Kdenlive itself. Kdenlive’s MLT graph is reconstructed into the high-level model by a dedicated importer, not by ad hoc UI code.

### Edit semantics

- A transaction contains one or more typed operations, e.g. insert clip, move/overwrite, ripple trim, split, delete, add track, add effect, set keyframes, add transition, add marker, create title, submit render.
- The dispatcher checks invariants before commit: unique IDs, no invalid overlaps, valid source ranges, valid track references, frame bounds, profile compatibility, parameter types and ranges.
- High-level operations such as ripple delete expand into primitive changes inside the core and record a single undo step.
- Proposals are read-only transactions: they return the predicted diff, warnings, affected ranges, and an estimated render cost. A proposal expires when the project revision changes.

---

## 7. Human editor

The behavioral specification is Kdenlive 26.08.3. A **parity ledger** is generated from installed resources and the pinned source tag. Each row records area, feature, priority (P0 core, P1 common, P2 long tail), owner, conformance test, and status (`missing`, `partial`, `pass`, `waived`). A waiver needs an explicit product decision; it cannot be silently counted as complete.

### Shell and panels

Match the roles, docking behavior, and workflows of Kdenlive’s main surfaces:

- Project bin, clip properties, tags/search, project notes, missing-media relink, archive.
- Project monitor and clip monitor, transport controls, zone/range, monitor quality, scopes.
- Timeline with ruler, guides, markers, track headers, waveform, clip badges, fades, transition handles, snapping, zoom, multi-select.
- Effect stack, effects/transitions browser, presets, keyframe editor/curves.
- Title editor, subtitles, audio mixer, undo history, render queue, job/transcode progress.
- Settings, project settings, shortcuts, workspaces/layouts, and import/export dialogs.

Qt Widgets and KDE Frameworks handle the desktop shell where they fit. QML handles the timeline, keyframe canvas, and other custom-drawn surfaces. The shell contains presentation and gesture code only; edits are sent to Rust.

### Timeline interaction

The timeline is the highest-risk UI component. It uses a Rust-owned query/index model and a virtualized Qt/QML view with cached clip tiles and waveform tiles. During a drag, the view shows an optimistic local preview; on release it sends a typed operation. If the operation is rejected, the view snaps back to the last committed state and shows the reason. There is no second editing implementation in C++.

### Priority tiers

- **P0:** open/save, bin, multi-track timeline, split/trim/move/delete/ripple, undo/redo, monitors, common effects and transitions, keyframes, render queue, save/recovery.
- **P1:** titles, markers/guides, proxies, waveforms, subtitles, groups, sequence nesting, common color/audio tools, batch render/transcode, layouts, shortcuts, missing-media handling.
- **P2:** every remaining effect/transition definition, niche generators, LUT/preset corner cases, legacy import paths, platform-specific integrations.

---

## 8. Hybrid AI control plane

AI is a first-class client, not a chat box bolted onto the UI and not an XML-editing script.

### Principles

1. **Same commands as humans.** AI edits are validated, atomic, attributable transactions in the same undo stack. Undo works identically.
2. **Inspect → propose → commit.** An agent can read the model, ask for a dry run, inspect the predicted diff, optionally render a draft or contact sheet, then commit. It never needs to guess what an edit will do.
3. **No raw MLT XML by default.** The core owns graph construction. An expert-only escape hatch may expose validated raw properties later, never arbitrary graph mutation.
4. **Source media is read-only.** Rendering and transcoding write new outputs; only an explicit, gated media-management operation can move or rename project media.
5. **Everything is observable and reviewable.** Changes are highlighted in the UI with an actor label and appear in history as “AI: trim intro” or “AI: balance dialogue”.

### Protocol surface

The local host exposes versioned JSON-RPC methods. The MCP server wraps the same methods as a small set of high-level tools; the CLI mirrors them.

| Area | Methods / behavior |
|---|---|
| Project | `project.inspect`, partial timeline queries, selection/playhead context, revision, capabilities |
| Media | `media.probe`, thumbnails/contact sheets, waveform and peak ranges, silence/scene intervals, optional transcripts |
| Edits | `edit.propose`, `edit.apply`, `edit.batch`, `edit.undo`, `edit.redo`; operations address stable IDs and integer frames |
| Preview | `preview.frame`, `preview.contact_sheet` at specified frames/sizes |
| Render | `render.draft` (low-res/range/fast), `render.final`, status, cancel; results include output path and probe summary |
| Events | subscriptions for project changed, timeline changed, selection changed, render progress, errors |
| Session | actor identity, scoped token, permission mode, project lock status |

MCP tools stay compact: `project_inspect`, `timeline_inspect`, `edit_propose`, `edit_apply`, `edit_undo`, `media_analyze`, `preview_frames`, `render_start`, `render_status`, `render_cancel`. Composite operations are expressed as batches of primitives, not as an ever-growing catalog of hidden tools.

### Agent workflow example

1. Agent inspects the timeline and finds the dialogue clips, music bed, and markers.
2. It asks for silence intervals and a contact sheet of candidate B-roll frames.
3. It proposes a batch: split the music at marker 4, duck under dialogue, insert three cutaways on track V2, trim each to the beat.
4. The host returns the diff, affected frame ranges, and warnings about overlaps.
5. Agent renders a range draft, inspects sampled frames or waveform data, and revises the proposal if needed.
6. It commits the batch. The editor highlights the changed clips; a human can undo the whole batch in one step.

### Concurrency, approval, and safety

- All commits carry `base_revision` and an idempotency key. A stale revision returns a conflict plus the current diff; the host never silently rebases a stale AI edit.
- Human drag gestures commit on release. AI commits queue behind an in-flight gesture, and the UI reconciles from the resulting event.
- Three modes: **suggest only**, **co-edit** (default; non-destructive edits commit, destructive/system-level operations need approval), and **autonomous** (within project/export directories, with audit history and undo).
- Approval is required for deleting tracks/sequences, large multi-clip deletions, overwriting an existing export, moving/renaming media, archiving, or changing global settings.
- IPC is local-only by default, authenticated with a per-user session token and OS access controls. Tokens carry scopes: observe, edit, render, export, admin.
- Export paths come from project settings or user-granted directories. The protocol has no arbitrary shell or unrestricted filesystem method.
- A proposal is not a lock. If the revision moves, it is revalidated or rejected.
- History records actor, label, timestamp, transaction ID, and inverse operations; optional prompt text/hash is stored only if the user enables it. Media content is not sent anywhere by the core; any in-app agent is a separate, opt-in client using the user’s chosen provider.

### Why this is good for an AI editor like Freecode

An agent can work on a real project through MCP without screen-scraping or fragile mouse automation. It gets exact frame positions, stable clip IDs, structured validation errors, and the ability to see rendered frames and hear-derived data, then make edits a human can review and undo.

---

## 9. Repository layout

```text
wide.video/
  Cargo.toml                     workspace
  crates/
    widevideo-core/                   model, time, invariants, typed operations, undo
    widevideo-project/                .kdenlive import/export, preservation, migrations
    widevideo-mlt/                    safe MLT C-API wrapper, graph builder, profiles
    widevideo-media/                  probe, proxy, thumbnails, waveforms, analysis
    widevideo-host/                   dispatcher, transactions, proposals, events, IPC
    widevideo-schema/                 JSON Schema and client-facing protocol types
    widevideo-cli/                    `widevideo` binary
    widevideo-mcp/                    MCP adapter over the host protocol
    widevideo-render/                 isolated render worker
    widevideod/                       headless host daemon
  ui/                            Qt 6 C++/QML shell and Rust bridge
  tests/corpus/                  Kdenlive reference projects and media fixtures
  tests/parity/                  ledger generator, XML diff, render comparison
  tools/                         oracle scripts, fixtures, packaging
  docs/                          ADRs and this plan
```

---

## 10. Milestones

Estimates assume a 5–7 FTE team with Rust/media, Qt UI, and QA/build skills, GPL reuse of UI/resource material, and Windows-first delivery. Add 20–30% contingency. A clean-room/proprietary UI adds 30–50%.

| Milestone | When | Deliverables | Exit gate |
|---|---|---|---|
| **M0 — Compatibility lab** | Weeks 0–3 | Pin toolchains; bootstrap Rust workspace and Qt shell; build oracle harness around installed Kdenlive/`melt`; generate parity ledger; assemble corpus covering tracks, effects, transitions, titles, profiles, and broken media | Ledger generated from target build; reference render reproducible; round-trip and render diff commands run in CI |
| **M1 — “The Cut”** | Month 3 | Supported `.kdenlive` subset open/save; bin and project monitor; timeline with 2 video + 1 audio tracks; insert/move/trim/split/delete; undo/redo; H.264 MP4 render; CLI + MCP `inspect`, `propose`, `apply`, `undo`, `render` | Five reference projects round-trip; Kdenlive opens our saves; render comparison passes; an MCP agent makes a five-edit cut, renders it, and undoes the batch |
| **M2 — Daily-driver beta** | Month 9 | Full core timeline semantics, groups, track operations, common effects/transitions, keyframe editor, basic titles, markers/guides, proxies, waveforms, render queue/presets, autosave and crash recovery, common panels/shortcuts, Windows installer | 80% of P1 workflows pass; 8-hour edit/render soak; 500-clip timeline meets latency budgets; AI events, proposals, approval modes, provenance, draft renders, and contact sheets work |
| **M3 — Feature-complete parity** | Month 24 | All P0/P1 definitions and workflows; full effect/transition/template coverage; titles and animated titles; subtitles/speech-to-text; sequences; color management, LUTs, scopes; motion tracking/stabilization; audio tools; batch/transcode/archive; complete settings/dialogs; localization framework | Parity ledger has no unexplained P0/P1 gaps and every target definition is implemented or explicitly waived; corpus render conformance passes; no known data-loss bugs |
| **M4 — 1.0 parity release** | Months 24–32 | Hardening, performance parity, accessibility, installers, docs, translations, security review, licensing audit, Linux release; macOS if staffed | Release checklist passes; external beta sign-off; parity report published with the release |

**AI capability grows with each milestone.** M1 proves the read/propose/edit/render loop. M2 adds collaboration, approvals, provenance, and visual/audio inspection. M3 adds higher-level analysis tools (scene/shot detection, beats, silence, transcripts, optional local media search) built on the same operation layer. The editor remains fully usable offline with no model configured.

### 10.1 Revised roadmap (2026-12-19 direction)

> **Roadmap split 2026-12-21:** we now follow the **Main** roadmap (usable
> working prototype, M1–M8) in [ROADMAP.md](ROADMAP.md); everything else is on
> the **Future** roadmap. The slice table below is kept as the history of what
> shipped under the 2026-12-19 direction.

Supersedes the M2–M4 rows above. Each slice ships with fast local checks green
(Rust workspace tests, both oracle baselines byte-identical, Qt shell smoke,
portable packaging check) and is committed locally.

| Slice | Theme | Scope | Status |
|---|---|---|---|
| 1–6 | Kdenlive-parity foundation | Core model, lossless codec, timeline ops, effects/keyframes, AI control plane, diagnostics/package | Done (committed) |
| **7** | **Shell 2.0** | FCP-inspired dark/light visual system and layout (thumbnail Library, Source + Project viewers, tabbed Inspector, transport/timecode strip), recovery prompt, named snapshots/versions, marker drag, project settings dialog (`set_profile`), timecode entry, command palette + rebindable shortcuts | Done |
| **8** | **Proxies + real playback** | Proxy generation/cache and proxy-first editing, real video playback in the viewers, render queue + presets, MP4 + image-sequence export; follow-ups: audio meters from preview-clip levels, Source viewer In/Out marks, revision-pinned queue jobs (immutable enqueue-time snapshot plus pinned render plan and project profile, explicit refusal for legacy/missing snapshots or unpinned plans; approval-gated enqueues pinned at approval time); `render.status` (job by id or queue summary), running-job progress (`progress` field from melt `progress=1`) and running-job cancellation via a lock-free cancel marker (`render.cancel` returns `cancelling`, worker kills melt, cleans partial output and records `cancelled` / `render.job_cancelled`); proxy freshness (original size/mtime fingerprint, stale reporting, stale proxies rebuilt by `media.proxy` without `force` or Generate Proxies) and per-source proxy controls (`media.proxy.delete`, CLI `media proxy-delete`, shell Library Build/Rebuild/Delete Proxy context actions and amber STALE chip) | Done |
| **9** | **Editing depth + titles** | Ripple/J-L cut precision, transitions/motion/speed ramps, titles/captions (SRT), templates, audio mixer. Started: native title clips (`kdenlivetitle` producer with embedded title document, typed `Title` in the model, `UpdateTitle` op, `add-title`/`update-title` CLI, shell Add/Edit Title with text, size and colour, undo/redo, save/reopen, locked-track refusal, Unicode); opaque imported multi-item/styled titles preserved with a warning; SRT captions (`captions.import`/`captions.export` RPC + CLI, cue import as title clips, export from title clips); ripple-trim shell gesture (Alt+drag a clip edge); effect-dialog keyframe authoring (animated parameter + `frame[marker]=value` list); transition inspector with `update_transition` op, CLI `update-transition` and shell Transitions tab/dialog; audio mixer (`set_track_mix` op, Kdenlive internal volume/panner round-trip, CLI `set-track-mix`, shell Mixer tab); clip speed (`set_clip_speed` op, per-clip MLT timewarp producer round-trip, CLI `set-speed`, shell Clip tab); speed ramps (`set_clip_speed_ramp` op compiling a source-backed clip into gapless constant-speed timewarp segments, CLI `edit set-speed-ramp --points "0:0.5,0.5:2"`, shell Clip tab Speed Ramp row; stepped, not a continuous curve - MLT `timewarp` has a constant speed); J/L cut (`jl_cut` op rolling an audio cut point, CLI `jl-cut`, shell Timeline J/L Cut dialog); Library favorites + keywords (`set_source_metadata` op, `widevideo:favorite`/`widevideo:keywords` in `Source.extra` and Kdenlive producer properties, shell star/keyword card, Favorites-only filter, keyword-aware search, `KeywordsDialog`, Edit menu/context menu actions) | In progress |
| **10** | **Colour + motion** | Colour grading with LUTs and scopes, keyframe graph editor, effect stack/inspector authoring. Started: colour scopes (`widevideo-host::scopes` histogram/waveform/vectorscope, RPC `media.scopes`, CLI `media scopes`, shell Inspector Scopes tab) and lift/gamma/gain colour grading with presets (`Operation::SetClipGrade`, CLI `edit grade`, shell Inspector Colour tab) and 3D LUT loading per clip via `avfilter.lut3d` (`Operation::SetClipLut`, CLI `edit lut`, shell Colour tab) and static motion zoom/reposition presets via `qtblend` (`Operation::SetClipMotion`, CLI `edit motion`, shell Inspector Motion tab). graphical keyframe editor in the Inspector Keyframes tab (`KeyframeGraph` widget editing typed effect keyframes through `update_effect`). Keyframed motion remains blocked: installed MLT 7.43 `qtblend` ignores animated `rect` strings (verified by rendering) | In progress |
| **11** | **Style-copy AI + templates** | Copy the edit style of a reference video onto own footage (P0), AI co-edit workflows, MCP clients, style/analysis tools. Started: read-only reference style analysis (`widevideo-host::style::analyze_style`, RPC `style.analyze`, CLI `style`, MCP `style_analyze`) measuring pacing, cuts, transitions, speed changes, grades, LUTs, motion, titles and audio mix; style templates (`builtin_templates`, `template_from_profile`, `template_operations`, RPC `style.templates` / `style.apply`, CLI `template list|apply`, MCP `style_templates` / `style_apply`, shell File - Apply Style Template menu) applying a template's grade and zoom/position to the user's video clips; automatic re-cut to a reference's/template's pacing (`widevideo-host::recut`, RPC `style.recut`, CLI `recut`, MCP `style_recut`, shell File - Auto Re-cut) laying the bin's footage end to end on a new or empty video track with the optional dominant grade/motion, and project-unique effect ids for repeated grades/motion/LUTs. Transition replication from a reference (`StyleTemplate.transitions`, recut adds one track blend per distinct reference transition service on the re-cut track from the video track below, RPC `style.recut`/CLI `recut` report `transitions`/`transition_services`). Project templates/presets (`widevideo-host::project_templates`: six built-in profile/track layouts with recommended render presets; capture a project's layout into a JSON preset file; `Session::init_from_xml`; RPC `project.templates`/`project.template.capture`, CLI `project-template list|save` and `session new --template`, MCP `project_templates`/`project_template_capture`, shell File - New Project from Template). Reference text analysis (`StyleProfile.text`: title/caption counts and on-screen union seconds, first/last frames, canonical dominant colour `#rrggbb` and font size with sorted distinct values, up to 8 distinct sample strings in timeline order; opaque titles counted without metadata; title clips excluded from primary-track selection and shot/cut detection). Remaining for this slice: reference rendered-frame colour palette and beat analysis, beat-aligned cutting, speed-ramp fitting and LUT transfer | In progress |
| **12** | **Export queue + interchange** | EDL/FCPXML/AAF/SRT interchange, bundled pinned FFmpeg/MLT, release packaging. Started: CMX3600 EDL export (`widevideo-host::edl`, RPC `edl.export`, CLI `edl`, shell File > Export EDL), CMX3600 EDL import (`widevideo-host::edl::parse_edl`/`import_edl`, RPC `edl.import`, CLI `edl-import`, shell File > Import EDL, clip label persistence) FCPXML 1.10 export (`widevideo-host::fcpxml`, RPC `fcpxml.export`, CLI `fcpxml`, shell File > Export FCPXML) and FCPXML 1.10 import (`widevideo-host::fcpxml_import`, RPC `fcpxml.import`, CLI `fcpxml-import`, shell File > Import FCPXML), and AAF (Advanced Authoring Format) Edit Protocol export/import (`widevideo-host::aaf`, self-contained MS-CFB writer/reader validated with pyaaf2, RPC `aaf.export`/`aaf.import`, CLI `aaf`/`aaf-import`; cuts only, 48 kHz audio; no shell menu or MCP tool yet). Remaining: bundled pinned FFmpeg/MLT, packaging | In progress |
| Later | Deferred | Windows installer, code signing, auto-update, real-time collaboration, Linux port; macOS out | Deferred |

Cross-cutting requirements for every slice: reliability (no lost committed or
unsaved edits; 5 backups + 30 s autosave; recovery verified by 10+ crash tests), latency targets measured on the Celeron N4020 / 4 GB / integrated
GPU reference (preview start <100 ms, drag/trim <50 ms, export <2 h), approvals
for overwriting exports and importing outside media (P0), prompt logging opt-in,
`.kdenlive` kept as working session format, and local checks green each slice.

---

## 11. Verification plan

- **Parity ledger generation:** inventory the pinned Kdenlive source tag, menu/action XML, installed effect/transition/profile/preset manifests, and settings schema. CI fails if the target manifest gains an entry that is not in the ledger.
- **Project round-trip corpus:** load/save untouched files, compare canonical XML and unknown-node preservation; open our saves in real Kdenlive; open Kdenlive-edited saves in wide.video; test missing media, relative paths, proxy settings, titles, nested sequences, and malformed files.
- **Render conformance matrix:** for each fixture and profile, render with Kdenlive’s `melt` oracle and with wide.video. Check exact duration/frame count, decoded-image PSNR/SSIM (exact or near-exact for lossless), audio sample/peak differences, and stream metadata. Keep separate baselines for software and hardware encoders.
- **Property-based model tests:** random timelines and operation sequences; undo/redo restores the exact previous state; revisions increase monotonically; invalid transactions never partially apply; proposal diffs equal committed diffs.
- **UI action tests:** Qt Test / QML Test with offscreen runs for shortcuts, panels, drag/trim simulations, and layout persistence; a manual checklist for feel and native dialogs.
- **AI contract tests:** schema compatibility, dry-run/commit equivalence, stale-revision conflicts, idempotent retries, permission denials, and audit completeness.
- **Performance budgets:** 60 fps timeline scroll/zoom with 1,000 clips; drag feedback within one frame; typical command commit under 50 ms; preview without dropped audio; project open and autosave targets on reference hardware.
- **Crash/recovery tests:** terminate during save, render, and gesture; verify journal recovery and no project corruption.

---

## 12. Risks and mitigations

| Risk | Mitigation |
|---|---|
| Hidden Kdenlive/MLT XML semantics cause data loss or unreadable saves | Dedicated codec crate from day one; untouched round-trip and unknown-data preservation; oracle open/save tests; fuzzing; no unsupported writes until covered |
| UI parity takes longer than expected | Qt 6 shell with GPL reuse/porting; P0/P1/P2 ledger; ship M1 early; do not chase pixel parity |
| MLT C API/threading issues destabilize the editor | Thin safe wrapper; preview on dedicated threads; all final renders in worker processes; pin MLT version and verify per-platform modules |
| Effect/render differences across GPUs, OS builds, and hardware codecs | Pinned MLT/FFmpeg; software and hardware baselines; per-platform tolerance rules; clear unsupported-combination reporting |
| AI makes destructive or confusing edits | Proposals, dry-run diffs, revision checks, approvals, scoped tokens, full undo, audit/history, source media read-only |
| Timeline/resource performance falls behind | Rust indexes/query model; virtualized view; tile caches; budgets enforced in CI from M2 |
| Scope creep into “every Kdenlive feature ever” | Target is fixed at 26.08.3; P0/P1 before long-tail P2; waivers explicit; parity report published |
| Licensing or branding problem | GPL-3.0-or-later, own name/logo, attribution, rebuild FFmpeg without `--enable-nonfree`, legal review before release |

---

## 13. Licensing

Kdenlive is **GPL-3.0**. The recommended path is **GPL-3.0-or-later** for wide.video, which allows porting UI behavior and reusing GPL-compatible Kdenlive resources with attribution. Qt and KDE Frameworks are compatible when used under their applicable open-source licenses; MLT and a self-built FFmpeg are compatible. Use the wide.video name and original logo, describe compatibility as “Kdenlive-compatible,” and do not bundle Kdenlive’s own binary or its `--enable-nonfree` FFmpeg build.

If the product must be proprietary, the UI and resources must be clean-room redeveloped and the schedule/legal review changes substantially.

---

## 14. First 90 days

1. **Week 1:** confirm GPL-3.0-or-later, install a pinned Rust stable toolchain, Qt 6 development packages, Ninja, and MLT 7.43 headers/libs; create the Cargo workspace and a minimal Qt shell.
2. **Week 1–2:** write the oracle harness: generate reference renders with the installed Kdenlive `melt`, canonicalize XML, and build the XML/render diff tools.
3. **Week 2–3:** generate the parity ledger and build the initial corpus; record ADRs for MLT preview embedding, IPC authentication, and project sidecar location.
4. **Week 3–8:** implement the domain model, time types, supported `.kdenlive` codec slice, timeline materialization, and undo/transaction engine.
5. **Week 6–11:** build the Qt shell slice (bin, monitors, three-track timeline) and the render worker; add CLI and MCP adapters.
6. **Week 11–13:** run M1 exit gates, including the scripted AI cut-and-undo demonstration, and publish the first demo build.

The first demo should be narrow and real: one project, three tracks, a handful of edit operations, exact save/open compatibility, matching H.264 output, and an MCP agent performing and undoing a reviewable cut. Everything after that expands coverage behind the same contracts.
