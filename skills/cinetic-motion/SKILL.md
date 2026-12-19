---
name: cinetic-motion
description: Deterministic beat-synced motion graphics, typography, rehearsal, and FFmpeg QA.
targets: both
---

# Cinetic Motion Graphics

1. Rehearse timelines in pure JSON before rendering (`peridot media rehearsal edit.json`); check reading speed (`<= 220 WPM`) and overlaps.
2. Track audio assets and licenses with SHA-256 provenance (`peridot media credits catalog.json [query]`).
3. Keep pose/camera functions pure functions of time `t`, fit typography by ink box with tabular numerals, and encode H.264 `yuv420p` with `bt709` color tags and two-pass EBU R128 loudness.
4. Probe outputs with `peridot media qa <video>` (via `ffprobe`) when installed.
