# Oracle harness

`run-baseline.ps1` proves the M0 compatibility loop on a real Kdenlive fixture:

1. validate and inspect the project;
2. parse and reserialise it, proving canonical XML equality;
3. render a frame range with Kdenlive's installed `melt` (7.43.0);
4. render the same range from the roundtripped project;
5. compare stream metadata and video PSNR (identical files report `inf`).

```powershell
cargo build -p widevideo-cli
.\tools\oracle\run-baseline.ps1
```

Outputs go to `artifacts/oracle/av/` by default. Override `-Project`, `-OutDir`, or `-Frames` as needed.

The renderer is located in this order: `--melt`, `WIDEVIDEO_MELT`, the installed
`C:\Program Files\Kdenlive\bin\melt.exe`, a sibling of `widevideo.exe`, then `PATH`.
`ffprobe` and `ffmpeg` are resolved the same way from the directory of `melt`.

## Current limits

- The M0 CLI renders through the pinned oracle `melt`; it does not yet have its
  own native preview or render pipeline.
- `compare` checks duration/resolution/frame-rate/frame-count plus video PSNR.
  Audio sample comparison and per-frame reports are planned for M1.
- Fixtures that reference generated colour clips or missing Kdenlive test media
  may need their `root` attribute or files adjusted before rendering.

Run the XML/render diff tools directly:

```powershell
target\debug\widevideo.exe xml-diff a.kdenlive b.kdenlive
target\debug\widevideo.exe compare reference.mp4 candidate.mp4
```
