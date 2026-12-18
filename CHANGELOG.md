# Changelog

## v0.1.0 (2026-12-11)

- **Zero-dependency Rust workspace:** 7 offline crates (`peridot-pjson`, `peridot-llm`, `peridot-tools`, `peridot-agent-core`, `peridot-pmem`, `peridot-pmem-mcp`, `peridot-cli`) with zero `crates.io` dependencies and hardcoded zero telemetry.
- **Cross-platform terminal UI:** `peridot` / `prdt` REPL on Windows (`Win32`), Linux (glibc/musl `termios`), macOS (`termios` + `Option` word navigation), and Android Termux (`$PREFIX/bin` + `termux-clipboard`), featuring a 15x7 faceted hexagonal Peridot crystal (1,750 ms core blink), live `/` command popup, full `Ctrl+` line editor, and 5 persistent themes (`peridot`, `uncoalesced`, `obsidian`, `amber`, `phosphor`).
- **Accessibility controls:** `NO_COLOR`, `TERM=dumb`, `PERIDOT_NO_BLINK`, `REDUCE_MOTION`, `[ui] reduced_motion`, and piped non-TTY fallbacks.
- **Onboarding (`peridot setup`) & installers:** Guided wizard with 12-role `USER.md` profile setup, masked key entry, GitHub skill installer, Windows `install.ps1`, universal POSIX `install.sh`, and `scripts/termux-demo.sh`.
- **100% on-device learning:** `HEART.md` behavior spec, `MIND.md` (`2,200` chars) and `USER.md` (`1,400` chars) with confidence-scored instincts, secret-shape blocking, near-duplicate rejection, and auto-compaction, plus `skill_manage`, `.usage.json` stale/archive lifecycle, offline `session_search`, `/learn`, `/reflect`, and `/evolve` (gated by `[learning] write_approval = true`).
- **Multi-folder workspaces & 24 built-in skills:** Attach up to `32` roots via `--add-dir`, `peridot workspace`, or `/workspace`, with deduplicated `AGENTS.md` loading and 24 `SKILL.md` modules.
- **Project memory (`pmem`) & MCP (`pmem-mcp`):** Structural + git co-change indexing, BM25 + PageRank RRF recall, verified `.pmd` modules, path-traversal/secret-pointer guards, and stdio JSON-RPC server.
