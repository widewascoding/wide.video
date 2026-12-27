# Kdenlive test dataset fixtures

The `.kdenlive` and sample media files in this directory were copied from the
KDE/kdenlive repository's `tests/dataset/` directory on 2026-12-17, for use as
compatibility fixtures.

- Source: <https://github.com/KDE/kdenlive/tree/master/tests/dataset>
- Raw base: <https://raw.githubusercontent.com/KDE/kdenlive/master/tests/dataset>
- License: GPL-3.0-or-later (same as Kdenlive; see the upstream `COPYING`)

Files fetched: `av.kdenlive`, `test-keyframes.kdenlive`,
`test-nesting.kdenlive`, `clip-ids.kdenlive`, `missing-proxy.kdenlive`,
`blue.mp4`, `green.mp4`, `red.mp4`, `yellow.mp4`, `red.png`, `green.png`,
`blue.png`, `yellow.png`.

These files are unmodified test fixtures. Some reference media paths that do not
exist in the upstream dataset (so inspection intentionally reports missing
media); `av.kdenlive` uses MLT's generated `blipflash` producer and renders
without external media through the oracle `melt`.
