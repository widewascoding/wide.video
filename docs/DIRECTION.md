# wide.video — product direction

Recorded 2026-12-19 from the owner's questionnaire answers (kept private, not
published; commit baseline: slice 6, `6e12c24`).

Status: **confirmed by the owner 2026-12-19** (all section 9 items resolved).
This replaces the Kdenlive-parity-first framing in [PLAN.md](PLAN.md) as the
product brief; PLAN.md stays as the technical plan until it is re-based.

Slice 7 starts from the recorded direction: **Shell 2.0 — FCP-inspired UX +
recovery UX** (see section 10).

## 1. Vision

- **All-in-one video editor**: take the best features of every major editor
  and put them in one program. Explicitly replacing DaVinci Resolve and After
  Effects; UI/UX modelled on **Apple Final Cut Pro** ("clean", "eye candy",
  not cluttered).
- **Playback**: real playback is P0 (resolved); it lands with proxies (slice 8).
- **Primary output**: cinematic short-form social-media videos, roughly
  **<1 minute to 3 minutes**, **4K 60 fps**, **50+ clips**, **5–7 tracks**,
  mixed camera media and heavy sound design (camera files; mp4, mkv, mp3).
- **Team**: 2 people, about 8 hours/day through the end of 2026. Consumer-ready
  polish (installer, signing, public distribution) is an explicit non-goal for
  the next 3 months.
- **Kdenlive is no longer the product lens.** It is a compatible format/engine
  we keep working, not the feature checklist we chase.

## 2. North-star jobs (in the owner's order)

1. Creating cinematic masterpieces.
2. Colour grading.
3. Great collaboration with AI on editing.
4. **Extra, rated P0**: copy the edit style of any reference video seen on the
   internet and apply it to own footage (turn the reference into a template).

Typical workflow the owner described: find a cool reference video → gather own
footage → import and build a rough timeline → use AI for inspiration and first
steps, copy the reference's edit style, adjust to taste → export → post.

## 3. Feature priorities (owner's ratings)

### P0 — must have

- Precise trims, ripple edits, J/L cuts.
- Titles / text overlays / captions / subtitles (and a titles/text editor).
- Colour correction / LUTs / scopes.
- Transitions and motion (zoom/pan, speed ramps).
- Templates / reusable project presets.
- Proxy workflow for heavy camera footage.
- **Copy the edit style of a reference video** → reusable template.
- Other editors' interchange formats (EDL, XML/FCP, AAF, SRT).
- Project bin / media library with thumbnails, tags, search.
- Project monitor with **real playback** (see Q2).
- Timeline; effect inspector / keyframe authoring (rated P2; timeline keyframe
  editing wanted, graph editor P1).
- Audio mixer / meters.
- Project settings dialog (profile, fps, resolution, colour).
- Marker drag-to-move along the ruler.
- Render queue and presets.
- Recovery / dirty-session prompt in the shell.
- Export: generic H.264/AAC MP4; image sequence / frame export.
- Named project snapshots / versions ("extremely needed").
- AI approvals: overwriting existing exports, importing media from outside the
  project.

### P1 — should have

- Audio cleanup, levels, ducking, music.
- Export presets; source monitor; render/export dialog with presets.
- Keyframe graph editor (resolved).
- Markers / guides list; track header drag-reorder.
- MLT 7.43 XML in general; MCP clients (Claude Code, Freecode) driving the editor.
- AI approvals: deleting clips/tracks/markers.

### P2 — nice to have

- Fast rough cut from raw footage (selects, subclips, markers).
- Batch/automated jobs; audio-only export.
- Effect stack / inspector.
- History / undo stack dock; undo history jump-to-state.
- AI panel: approvals, events, provenance, tokens.
- Keyframe authoring in the shell effect dialog.
- Ripple-trim gesture on clip edges; multi-select / box select.
- Groups / nested tracks; track reorder.
- Mode / token / admin changes needing approval.
- `.kdenlive` open/save/render parity (was the old P0 goal).
- Real-time simultaneous editing (resolved: not a priority for now).

### W — waived / not wanted

- CLI scripting / automation as a product surface (RPC/MCP stays).
- Human approval for batch renders.
- Platform-specific export presets (B5 rates "export presets" P1; H1 waives the
  platform-preset list — see Q3).
- Linux / macOS (Linux ticked in C5 but noted "not a priority; stick to
  Windows for now").

## 4. Compatibility and formats

- **Own format is acceptable** as long as export works; "Kdenlive-compatible"
  is not the goal. Keep `.kdenlive` as the working session format for now and
  add interchange export rather than rewriting the model (confirmed).
- Interchange formats (EDL, XML/FCP, AAF, SRT) are P0; MLT XML P1;
  `.kdenlive` round-trip/render parity P2 (keep working, do not expand).
- Track whatever Kdenlive is current (no pinned version) — needs a simple
  re-validation policy.
- Unknown nodes/effects in an opened file: **preserve untouched and warn
  visibly in the UI**.
- Platform: Windows 10/11 x64 only for now; Linux later, macOS not in scope.
- **Bundle a pinned GPL-compatible FFmpeg/MLT** is the chosen end state;
  relying on the installed Kdenlive tools is acceptable in the meantime.
  Timing: see Q6.
- Keep **GPL-3.0-or-later**; no legal review planned. Keep the name `wide.video`
  and be ready for a brand later.

## 5. UI/UX

- Owner's blunt take on the current shell: "It's bland, there is no life and I
  feel like editing on it would be a sore experience." A visual/UX redesign is
  the headline request; the shell should be a pleasure to use.
- **Apple Final Cut Pro-inspired** look and feel and layout (resolved:
  library sidebar, viewers, timeline, inspector).
- Dark + light themes; comfortable density; visual polish expanded over time.
- Shortcuts: own scheme, **very customisable**; command palette / rebindable
  shortcuts wanted. Accessibility is nice to have, not a priority.
- Timeline direct manipulation — all of it wanted: drag across tracks, edge
  trim, ripple-trim, keyframe editing in the timeline, marker drag, track
  header reorder, box/multi-select, snapping.
- Playback: precise frame stepping + timecode entry is the stated minimum
  (see Q2).
- Clutter and a missing intuitive manual are the biggest trust risks →
  uncluttered layouts and a real user guide/help are part of the bar.

## 6. Hybrid AI

- Use pattern: **occasionally** ask an agent to inspect/propose edits that the
  owner approves.
- MCP clients named: **Claude Code** and **Freecode**.
- Default safety mode stays **`co_edit`**.
- Approval requirements: P0 overwriting existing exports and importing media
  from outside the project; P1 deleting clips/tracks/markers; P2 mode/token/
  admin changes; W batch renders.
- Prompt-logging policy left blank → keep **opt-in** (Q9).
- First AI workflows desired: creative inspiration, and an agent that can
  **watch a reference video and describe/apply its editing style**.

## 7. Performance, scale and reliability

- Target hardware (dev and users): **Intel Celeron N4020, 4 GB DDR4,
  integrated GPU**; secondary machine i5-4590. GPU encoders are "not much" of
  a priority.
- Scale targets: 50+ clips, 1–3 minute timeline, 5–7 tracks.
- Targets: preview start **<100 ms**, drag/trim feedback **<50 ms**, export
  **<2 hours**. (Reality check in Q7: 4K60 on this hardware requires proxies
  and a low-memory design.)
- Reliability: losing a committed edit **or an unsaved edit** is unacceptable.
- Shell must prompt/auto-recover on a dirty session (P0): show a summary
  (revision, autosave, backups) and let the user choose.
- Named project versions are "extremely needed"; 5 rotating backups is fine;
  30 s autosave is fine; expect crash tests (about 10+ per project).

## 8. Export, packaging, quality gates

- Export: H.264/AAC MP4 P0; image sequence P0; project archive/interchange P1;
  audio-only P2; render queue and presets P0 (resolved); quality-control
  expectations not specified yet.
- Packaging: portable ZIP and Windows installer both wanted eventually, not a
  priority now; code signing not needed; auto-update wanted (later);
  distribution is to the team. Installer, signing and auto-update are not a
  priority for now (resolved) and come after the 3-month consumer-ready freeze.
- Gates the owner cares about: 80% of P1 workflows (heavy), 8-hour soak
  (necessary), 500-clip latency within the hardware's capacity, parity-ledger
  triage (priority), crash tests (yes), property-based tests (not now),
  installer/signing/auto-update (not now), UI parity checklist (unsure),
  tests/CI blocking only before releases (see Q10).
- Non-goal for the next 3 months: making it consumer-ready.

## 9. Resolved items (owner answers, 2026-12-19)

All items were confirmed by the owner; the resolutions below are settled
direction for slice 7 onward.

| # | Question | Resolution |
|---|---|---|
| 1 | UI layout: Kdenlive-like tick vs Final Cut Pro note | **Follow the note: FCP-inspired UI/UX.** Library sidebar, viewers, timeline, inspector. |
| 2 | Playback vs stepped preview | **Real playback is P0** (not stepped-only). It lands with the proxy/playback work (slice 8) since the target hardware needs proxies. |
| 3 | Render queue + presets vs sync rendering | **Render queue and presets are P0.** (Queue means the async job table is promoted into the export/queue slice rather than deferred.) |
| 4 | Inspector vs keyframe graph | **Keyframe graph editor is P1.** The effect stack/inspector stays P2 with keyframe authoring in the dialog P2; timeline keyframe editing stays P1/P2 as rated. |
| 5 | Interchange order | **No priority order** — any of EDL / FCPXML / AAF / SRT first; all P0. Style-copy is separate from file interchange. |
| 6 | Bundling FFmpeg/MLT | **Confirmed**: after the immediate UX/feature slices; installed Kdenlive tools are acceptable meanwhile. |
| 7 | Budget realism | **Proxies-first confirmed.** Latency numbers are targets for proxy/HD material, measured on the target machine. |
| 8 | Real-time simultaneous editing | **Not a priority for now** — deferred. |
| 9 | Prompt logging | **Opt-in** (unchanged: prompt text/hash only stored when `session.policy` enables it). |
| 10 | Per-slice checks | **Keep the fast local checks green at every slice** (tests, oracle baselines, shell smoke, no CI workflow yet); release gating stays "before releases". |
| 11 | Parity ledger | **Confirmed**: triage for import/export compatibility and build a cross-editor (FCP/Resolve/AE) feature checklist for M3. |
| 12 | `.kdenlive` as working format | **Confirmed**: keep it for the session format now; add native/interchange export later. |
| 13 | Platforms | **Windows-only now**; Linux later (not a priority); macOS out of scope. |
| 14 | Installer / auto-update | **Not a priority for now**: deferred past the 3-month non-consumer-ready window. |

## 10. Proposed slice 7+ roadmap (for confirmation)

Baseline: current slice 6 shell + host are healthy (101 tests, both oracles
pass, packaged ZIP works).

**Slice 7 — "Shell 2.0: FCP-inspired UX + recovery UX"**
- Visual system: dark **and** light theme, comfortable density, custom-painted
  modern widgets/icons, clean typography, animated micro-interactions; kill
  the default-Qt blandness.
- Layout rebuilt around a Final Cut-style topology: library/bin sidebar
  (thumbnail grid, filters/tags/search), viewer area (source + project),
  timeline, inspector, bottom tool strip. Same Rust host and JSON-RPC contract.
- Recovery UX (7b items): detect a dirty/stale session on open, show a summary
  (revision, autosave snapshot, backups, stale temp files) and offer recover /
  open read-only / cancel; surface archived backups after recovery.
- Named project snapshots/versions (save, list, restore-as-copy).
- P0 UX essentials: marker drag-to-move, project-settings dialog, timecode
  entry, command palette + rebindable shortcuts (own default scheme).
- Extend headless smoke; keep tests and both oracles green.

**Slice 8 — "Proxies + real playback"**: proxy generation/management (4K →
proxy), **real viewer playback using proxies (P0)**, audio playback + mixer/
meters, waveform sync; measure preview-start <100 ms and drag <50 ms on the
target hardware. (Queue/presets work moves up with export.)

**Slice 9 — "Editing depth + titles"**: inspector with keyframe graph/time
editor (P1), timeline keyframes, titles/text/captions editor (SRT), box/
multi-select and batch clip ops, ripple-trim gesture, track drag-reorder,
groups/nested.

**Slice 10 — "Colour + motion"**: colour grading (wheels/curves, LUTs, scopes,
grade presets), transitions and motion presets, speed ramps, zoom/pan,
project colour settings.

**Slice 11 — "Style-copy AI + templates"**: reference-video analysis (shots,
cuts, pacing, transitions, text, colour, beat), style template model, apply to
own footage, AI inspiration workflow, new MCP tools; reusable project
templates/presets.

**Slice 12 — "Export queue, interchange + bundle"**: render queue + presets
(P0), MP4 quality presets, image sequence, audio-only, project archive,
EDL/FCPXML/AAF/SRT (any order), bundle pinned GPL-compatible FFmpeg/MLT.

**Later**: installer + auto-update, real-time collaboration, Linux, parity
report, consumer-ready release.

## 11. Repo consequences

- README/PLAN/STATUS still describe the Kdenlive-parity-first plan; update them
  after the [CONFIRM] items are settled (a slice-7 kickoff step).
- Local planning notes and handoff files are not part of the public repository.
- The raw questionnaire answers are kept private outside the public repository.
