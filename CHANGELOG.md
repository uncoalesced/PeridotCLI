# Changelog

## Unreleased

- **New CLI identity:** Peridot CLI has its own logo (`assets/logos/`): the Peridot gem as a frame around a terminal screen with a lime `>_` prompt, plus a `PERIDOT CLI` wordmark. The app keeps the solid gem with the gold core.
- **New startup banner:** the ANSI-shadow wordmark and slash-drawn gem are replaced by half-block art that uses no ambiguous-width glyphs, so it lines up in every monospace font. Terminals under 76 columns get a one-line banner instead of a wrapped one.
- **Fixed:** the banner blink never ran when a startup tip or a wrapped status line was shown, because the gem's row was computed before they scrolled the screen.
- **Changed:** the `peridot setup` and `peridot onboarding` headers are plain lines headed `>_ PERIDOT CLI`; the setup box had rows of different widths.

## v0.1.0 (2026-12-19)

- **Zero-dependency Rust workspace:** 7 offline crates (`pjson`, `llm`, `tools`, `agent`, `pmem`, `pmem-mcp`, `pcli`) with zero `crates.io` dependencies, MSRV `1.77+`, and hardcoded zero telemetry.
- **256-scenario preprompt engine & Ponytail discipline:** Sub-100ms local prompt assembly across global/local/cloud splits and 256 situational scenarios, plus built-in Ponytail coding discipline (`off | lite | full | ultra | review | audit`) and `rea` binary inspection.
- **Full-spectrum hardware profiler & orchestration (2 GB Edge -> 1 TB+ ClusterUltra):** Automatic RAM/VRAM/unified-memory/GPU profiling saved to `~/.prdt/hardware.json`, multi-instance local pools (`-np`, `[engine.instances.<name>]`), bidirectional local <-> cloud `delegate` and Kahn-validated parallel `subagent` DAGs, and Hugging Face + Hugging Bay hub (`peridot models recommend|search|pull`, including `--uncensored`/`--abliterated` and arbitrary model IDs with zero censorship).
- **Complete media suite (`sd-server` / `sd-cli` / OpenVideoHarness / `cinetic`):** Diffusion ON by default with opt-out during `peridot setup`, native async video jobs, chunked HTTP decoding, cloud image request builders, and `peridot media` subcommands.
- **Native zero-dep Agent Wire (`wire_*`):** Opt-in pure Rust `std` + `pjson` + `curl` live internet access (`wire_search`, `wire_feed` for reddit/hn/github/arxiv/rss, `wire_read`, `wire_cite`, `wire_run` Code Mode) with SSRF guard, stealth-Unicode & hidden-HTML sanitization, `UNTRUSTED_DATA` spotlight envelopes, and automatic disablement when `[cloud] enabled = false`.
- **Checkpoints, verification gate, flight recorder, arena, LSP & MCP:** SHA-256 checkpoints (`/checkpoints`, `/diff`, `/restore`, `/undo --changes`), default-FAIL verification gate (`peridot verify`), opt-in secret-scrubbed flight recorder, RAII worktree model arena (`peridot arena`), Content-Length LSP adapter, and newline JSON-RPC MCP client.
- **Multimodal paste chips, macOS ergonomics, themes & HTML export:** Claude CLI-style `[Pasted text #N]` / `[Image #N]` chips (2 MiB cap, `Up`-arrow inline inspect/edit), `Alt+V` / `Option+V` clipboard image paste (Win32 `CF_PNG`/`CF_DIB` + pure-`std` PNG encoder; macOS `pngpaste`/Finder/`osascript`; Linux `wl-paste`/`xclip`), bracketed paste & Kitty CSI-u macOS shortcuts, **`Sandy Shores`** cream light mode, 5-hex **`/theme custom`** builder (`~/.prdt/themes/`), and self-contained `/export --html`.
- **Split `peridot setup` vs `peridot onboarding`, contextual `/tips`, 52 skills & installers:** Keyboard-only `pick_many` checkbox selector, expanded 12-role profile, default-ON `/tips` (`/tip off|disable`), **52 bundled `SKILL.md` modules**, and `<= 10`-click platform-specific installers (`install.ps1`, `install.cmd`, `install-linux.sh`, `install-macos.sh`, `install-termux.sh`, `install.sh` via `uncoalesced.com` + GitHub raw fallback).
- **100% on-device learning & project memory (`pmem` + `pmem-mcp`):** `HEART.md`, `MIND.md`, `USER.md`, `.usage.json` skill curation, structural + git co-change indexing, BM25 + PageRank RRF recall, verified `.pmd` modules, and stdio JSON-RPC MCP server.
- **Accessibility controls:** `NO_COLOR`, `TERM=dumb`, `PERIDOT_NO_BLINK`, `REDUCE_MOTION`, `[ui] reduced_motion`, and piped non-TTY fallbacks.
