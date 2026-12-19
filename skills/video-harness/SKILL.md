---
name: video-harness
description: Folder-as-project deterministic video production using window.film and budget gates.
targets: both
---

# Video Harness (`window.film`)

1. Initialize projects via `peridot media ovh-init [dir] [title]` (`.ovh/project.json`, `assets/ledger.json`, `BRIEF.md`).
2. Write `window.film.frame(t)` as a pure deterministic function of `t` (no `Math.random`, `Date.now`, or CSS transitions).
3. Enforce budget ledger checks before any external/paid step, and check tool availability with `peridot media doctor`.
4. Keep diffusion generation off unless the user explicitly enables `[media] enabled = true` and `allow_diffusion = true`.
