# Blood toolchain and backend rewrite

Option A rewrites the Rust backend (`widevideo-core`, `widevideo-project`,
`widevideo-host`, `widevideo-cli`) in Blood behind the same `widevideo` CLI and
JSON-RPC contract. The Qt 6 shell, bundled MLT/FFmpeg runtime, `.kdenlive` XML,
session/journal/snapshot/archive formats and test corpus stay untouched.
Module-by-module scope is in [blood-porting-map.md](blood-porting-map.md).

## Pinned compiler

| Item | Value |
|---|---|
| Blood | `0.0.28` (`blood 0.0.28 (#905363dd, store vintage #b6a0044a)`) |
| Windows archive | `blood-0.0.28-windows-x86_64.zip` |
| SHA-256 | `096ab95093b94792736121437f43f5eed7a240d14030196c126db79dd1f6aa0b` |
| Local backup | `0.0.27`, `blood-0.0.27-windows-x86_64.zip`, SHA-256 `38552892462cdf22eb3e1cf50a91ad9946105e298c2b87b2864ae0acc6eb0051` |

The pin lives in `.blood-version`. When the Blood workspace exists,
`workspace.blood` also carries `toolchain: "0.0.28"`. Blood's own
`blood toolchain install`/download path does not work on Windows yet, so each
compiler version is installed manually under `.blood/toolchains/`.

## Local layout (not committed)

Everything is portable under `.blood/` (git-ignored); no machine-wide install
or administrator rights are needed.

| Path | Contents |
|---|---|
| `.blood/toolchains/v0.0.28/` | Blood 0.0.28 and `bdev.exe` from the release ZIP |
| `.blood/toolchains/llvm-23.1.7/` | LLVM 23.1.7 (`clang.exe`, `lld-link.exe`) from `clang+llvm-23.1.7-x86_64-pc-windows-msvc.tar.zst` |
| `.blood/toolchains/windows-sdk/` | Windows SDK 10.0.28000.3231 headers and x64 import libraries (NuGet `microsoft.windows.sdk.cpp` and `.x64`) |
| `.blood/toolchains/xwin/` | MSVC CRT headers/import libraries (including `vcruntime.lib`, `msvcrt.lib`, `legacy_stdio_definitions.lib`) from `xwin 0.10.0 splat` |
| `.blood/tools/zstd-v1.6.0-win64/` | Standalone zstd used to unpack the LLVM archive (Windows `bsdtar` cannot decode its large zstd frame) |
| `.blood/tools/xwin-0.10.0-x86_64-pc-windows-msvc/` | xwin release binary |
| `.blood/releases/` | Blood v0.0.28 and backup v0.0.27 ZIPs, `SHA256SUMS.txt`, `UPGRADE.md`, `api-diff.txt` |
| `.blood/downloads/` | Raw downloaded archives/packages (large, disposable) |

Build machine note: the CPU here (Intel Celeron N4020) has no AVX2. Blood's
default codegen uses AVX2 and the resulting binary fails at startup with
`0xC000001D` (illegal instruction), so `tools/blood/env.ps1` defaults
`BLOOD_CPU=x86-64`.

## Commands

Run from Windows PowerShell 5.1 (no PowerShell 7 required):

```powershell
# Toolchain gate: creates a throwaway package in .blood/scratch, builds, runs.
powershell -ExecutionPolicy Bypass -File tools\blood\check-toolchain.ps1
# -> BLOOD_TOOLCHAIN_OK

# Interactive shell with PATH, BLOOD_CC, INCLUDE, LIB, BLOOD_CPU set.
. .\tools\blood\env.ps1
blood --version
blood test
blood build <package.entry> -o build\blood\widevideo.exe

# Workspace build (checks prerequisites, then builds the Blood CLI).
powershell -ExecutionPolicy Bypass -File tools\blood\build.ps1
powershell -ExecutionPolicy Bypass -File tools\blood\build.ps1 -Test -Entry widevideo.cli.main

# Phase 1 gate: the Qt shell opens a session against the Blood host.
powershell -ExecutionPolicy Bypass -File tools\blood\check-shell-open.ps1
```

`build.ps1` checks the workspace, CLI package, `.blood-version` pin and the SDK
include/import-library directories before invoking `blood`.

`env.ps1` sets `BLOOD_CC` to LLVM's `clang.exe`, prepends Blood and LLVM to
`PATH`, and points `INCLUDE`/`LIB` at the portable SDK and CRT directories.

## Contract fixtures

`tests/contract/golden/` holds black-box CLI/JSON-RPC fixtures captured from
the Rust reference binary (`target\release\widevideo.exe`). Capture:

```powershell
powershell -ExecutionPolicy Bypass -File tools\blood\capture-fixtures.ps1
```

The script captures `--version`, `--help`, every subcommand `--help`, a fresh
session created from `tests/corpus/kdenlive-dataset/av.kdenlive`, a baseline
set of JSON-RPC methods (`session.status`, `project.inspect`,
`timeline.inspect`, `events.list`, `history.list`, `snap.query`,
`session.context`) and the unknown-method error envelope. Machine and session
paths are normalized to `<ROOT>` and `<SESSION>`. Recapture only for an
intentional contract change.

## Shell host discovery order

Recorded from `shell/src/main.cpp` and `shell/src/sessionhost.cpp` at
`ad291e4`. The shell resolves `widevideo.exe` in this order:

1. `--widevideo <path>` command-line flag.
2. Saved launcher path (`QSettings` key `launcher/widevideoExe`), if set and
   the file exists.
3. `WIDEVIDEO_EXE` environment variable, if set and the file exists.
4. Next to the shell executable: `widevideo.exe`, then
   `target/debug/widevideo.exe`, then `target/release/widevideo.exe`.
5. Relative to a root copy at `wide.video.exe`:
   `../../target/debug/widevideo.exe`, then `../../target/release/widevideo.exe`.
6. `widevideo` on `PATH`, else the literal `widevideo.exe`.

Once started, `SessionHost::start` deletes `<session>/server.json`, spawns
`widevideo serve <sessionDir>`, polls for `server.json` every 50 ms for up to
10 s, then attaches over TCP.

## Phase 0 and Phase 1 status

Phase 0 is complete: portable toolchain and `BLOOD_TOOLCHAIN_OK`, pin
`0.0.28` with local `0.0.27` backup, 38 black-box golden fixtures under
`tests/contract/golden/`, and the Rust baseline re-run at `ad291e4`
(`cargo test --workspace --offline --no-fail-fast`: 275 passed, 0 failed).

Phase 1 (`blood/widevideo-{core,project,host,cli}`): the Blood CLI reproduces
`--version`, `--help`, `help`, `help serve`, `serve --help` and clap's
argument errors byte-for-byte against the golden files; `serve` writes
`server.json`, performs the token handshake on `127.0.0.1` and answers the
shell's open-time JSON-RPC methods (`session.recovery`, `timeline.inspect`,
`project.inspect`, `session.status`, `events.list`, `history.list`,
`snapshot.list`, `render.queue`, `media.proxies`, `session.context`,
`session.autosave`) with structurally valid placeholder results. The gate
`tools/blood/check-shell-open.ps1` passes: the shell opens the session through
the Blood host, the discovery pid is the Blood binary, and stderr has no
`wide.video:` error line. Full result parity (journal, locks, real status
values), the remaining RPC methods and the full shell smoke script are
Phase 2+ work.

## Phase 2 and Phase 3 status

Phase 2 (`blood/widevideo-core`) is complete: all core modules and engine
behaviour are ported, with 57 Blood tests covering the Rust core suite.

Phase 3 (`blood/widevideo-project`) is complete: `error`, `xml`, `title`,
`inspect`, `import` and `sync` are ported, with 42 Blood tests including all
23 sync tests and the fixture round-trips. The full Blood workspace passes
`blood test` (110 passed) and `blood build widevideo.cli.main` produces
`build\blood\widevideo.exe`.

Phase 4 (`blood/widevideo-host`) is next: the walking-skeleton RPC/IPC files
exist, while journal, locks, events, session, archive, media and the remaining
RPC methods still need full parity.

## Linux mirror and portability

The build scripts target Windows PowerShell 5.1 because the build machine is
Windows; the source tree itself is portable. To mirror the toolchain on Linux:

1. Install Blood `0.0.28` from the matching Linux release archive into
   `.blood/toolchains/v0.0.28/`; keep the previous archive under
   `.blood/releases/`.
2. Provide `clang`/`lld` (LLVM 23.1.7) and point `BLOOD_CC` at Clang, as
   `env.ps1` does; no Windows SDK or xwin CRT is needed.
3. Set `BLOOD_CPU=x86-64` when the host lacks AVX2 (same reason as Windows).
4. Run `blood test` / `blood build widevideo.cli.main -o build/blood/widevideo`
   from `workspace.blood`. `check-shell-open.ps1` and `build.ps1` have no
   Linux equivalent yet; use the same steps by hand (session init, launch the
   shell with `--widevideo`).

## Upgrading Blood

1. Pick a release from `https://github.com/anomalyco/blood/releases` and keep
   the previous ZIP in `.blood/releases/` as a local rollback.
2. Download `blood-<ver>-windows-x86_64.zip`, `SHA256SUMS.txt`, `UPGRADE.md`
   and `api-diff.txt`; verify the ZIP matches `SHA256SUMS.txt`.
3. Extract the ZIP to `.blood/toolchains/v<ver>/` and confirm
   `bin\blood.exe --version`.
4. Update `.blood-version`, `workspace.blood`'s `toolchain` pin,
   `tools/blood/env.ps1` paths and `tools/blood/check-toolchain.ps1` version
   checks. Review `UPGRADE.md` / `api-diff.txt` before changing code.
5. Re-run `tools\blood\check-toolchain.ps1`, `tools\blood\build.ps1 -Test`, the
   contract fixtures and the shell smoke suite.