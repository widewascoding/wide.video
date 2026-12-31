# Blood porting map — Option A

Baseline: Rust backend at commit `ad291e4`, **275 tests** (core 56, project 41,
host 146, CLI 32 integration tests in 25 files). The Qt 6 shell, MLT/FFmpeg
bundle, `.kdenlive` XML, session/journal/snapshot/archive formats, CLI and
JSON-RPC contract are unchanged by this rewrite.

The Blood workspace lives at the repository root (`workspace.blood`) with
four packages under `blood/`, mirroring the Rust crates. Rust code stays as the
differential oracle until each Blood package passes the contract gates.

Status: Phase 0 (toolchain, golden fixtures, 275-test Rust baseline),
Phase 1 (walking skeleton: CLI help/version/serve, token handshake, loopback
JSON-RPC stubs, shell open gate via `tools/blood/check-shell-open.ps1`),
Phase 2 (core package) and Phase 3 (project package) are complete; `blood test`
passes 110 tests and `blood build widevideo.cli.main` builds the Blood binary.
Phase 4 (host package) is next. See `docs/BLOOD.md` for gate evidence and the
recorded shell host discovery order.

## Package map

| Rust crate | Planned Blood package | Modules (raw lines, inline `#[test]` count) |
|---|---|---|
| `crates/widevideo-core` | `blood/widevideo-core` | `lib.rs` 3587 (33), `engine.rs` 2246 (0), `keyframes.rs` 912 (7), `model.rs` 788 (0), `operation.rs` 427 (0), `diff.rs` 391 (2), `snap.rs` 371 (3), `library.rs` 349 (3), `srt.rs` 300 (4), `color.rs` 278 (0), `motion.rs` 237 (0), `time.rs` 236 (4) — 10,122 lines, 56 tests |
| `crates/widevideo-project` | `blood/widevideo-project` | `sync.rs` 4426 (23), `import.rs` 1656 (7), `inspect.rs` 808 (3), `xml.rs` 543 (4), `title.rs` 411 (4), `error.rs` 41 (0), `lib.rs` 16 (0) — 7,901 lines, 41 tests |
| `crates/widevideo-host` | `blood/widevideo-host` | `rpc.rs` 7710 (40), `media.rs` 2201 (6), `session.rs` 2123 (11), `archive.rs` 1828 (6), `edl.rs` 1564 (12), `fcpxml_import.rs` 1339 (5), `style.rs` 1314 (6), `jobs.rs` 1300 (8), `fcpxml.rs` 951 (8), `mlt_native.rs` 762 (4), `proxies.rs` 749 (8), `project_templates.rs` 662 (4), `render_xml.rs` 493 (4), `ipc.rs` 451 (2), `lock.rs` 425 (2), `control.rs` 393 (1), `captions.rs` 352 (2), `scopes.rs` 299 (2), `events.rs` 279 (2), `journal.rs` 253 (1), `lib.rs` 61 (0), `error.rs` 36 (0), plus `aaf/` (`tables.rs` 1822, `store.rs` 1619 (3), `import.rs` 1111 (2), `export.rs` 929 (3), `cfb.rs` 839 (2), `util.rs` 225 (2), `mod.rs` 15) — 32,105 lines, 146 tests |
| `crates/widevideo-cli` | `blood/widevideo-cli` | `src/main.rs` 5346 (0 inline), 32 integration tests across 25 files in `crates/widevideo-cli/tests/` |

Raw total: ~65.5k source lines (non-blank lines ~53k).

## Suggested build order

1. **Walking skeleton (Phase 1, done)** — workspace, `widevideo --version`/`--help`,
   loopback `serve` + token handshake, JSON-RPC dispatch stubs
   (`session.recovery`, `session.status`, `project.inspect`,
   `timeline.inspect`, `events.list`, `history.list`, `snapshot.list`,
   `render.queue`, `media.proxies`, `session.context`, `session.autosave`),
   shell opens a session through `--widevideo` / `WIDEVIDEO_EXE`. Full result
   parity and the remaining methods land with the Host package port.
2. **Core** — `time`, `color`, `model`, `operation`, `keyframes`, `motion`,
   `diff`, `snap`, `library`, `srt`, then `engine`, with the core tests ported
   one-for-one (target 56).
3. **Project** — `xml`/`inspect`, `import`, `sync`, `title`, `error`, keeping
   XML round-trip and diff semantics identical (target 41).
4. **Host** — `error`, `journal`, `lock`, `events`, `session`, `snapshots`,
   `rpc` dispatcher, `archive`, `control`, `ipc`, `captions`, `edl`, `fcpxml`,
   `aaf`, `style`, `media`, `proxies`, `jobs`, `render_xml`, `mlt_native`,
   `project_templates`, `scopes` (target 146).
5. **CLI** — all 27 subcommands, `serve`, `rpc`, `ipc-call`, with the 32
   integration tests reproduced black-box against the Blood binary.
6. **Cutover** — run the contract fixtures, shell smoke suite and full corpus
   against Blood `widevideo.exe`, then replace the Rust binary in packaging.

## Contract surfaces to preserve

- CLI text: `--version`, `--help`, every subcommand `--help`; golden copies in
  `tests/contract/golden/cli/`.
- JSON-RPC: method names, params, result shapes, error envelopes, scoped-token
  and event behavior; golden session baseline in `tests/contract/golden/rpc/`.
- On-disk formats: `.kdenlive`, `working.kdenlive`, `base.kdenlive`,
  `journal.jsonl`, snapshots, archives, render queue, server/token files.
- Shell integration: binary discovery via `--widevideo`, saved launcher
  path, `WIDEVIDEO_EXE`, beside the shell, or `PATH` (full order in
  `docs/BLOOD.md`); all `WIDEVIDEO_*` media overrides.