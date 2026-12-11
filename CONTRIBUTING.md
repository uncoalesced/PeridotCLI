# Contributing to Peridot CLI

Thank you for helping build Peridot CLI (`uncoalesced`). Before opening a pull request, please review our engineering rules and verification steps below.

## Core Invariants

1. **Zero `crates.io` dependencies:** The entire workspace must build offline using only Rust `std` (`1.77+`), internal workspace crates, and standard OS libraries (`user32` on Windows, standard `libc` FFI on Unix). Do not add external dependencies to any `Cargo.toml`.
2. **Zero telemetry:** Never add analytics, install IDs, background update checks, or unprompted network requests. When `[cloud] enabled = false` or using local engines, zero outbound internet calls may occur.
3. **Zero secrets on disk:** API keys live in environment variables only. `config.toml`, `MIND.md`, `USER.md`, and session logs must never store plain-text credentials.
4. **Workspace isolation:** Respect canonicalized workspace paths (`MAX_WORKSPACES = 32`), secret-file protections (`tools::is_secret_file`), and approval gates (`[learning] write_approval = true`).

## Repository Layout

| Path | Role |
|---|---|
| `crates/json` (`pjson`) | JSON parser and compact writer |
| `crates/llm` | Loopback HTTP (`127.0.0.1`) and `curl` / `curl.exe` cloud client |
| `crates/tools` | Tool specs, permission table, shell timeouts, `write_atomic` |
| `crates/agent` | Agent loop, JSONL sessions, `HEART.md` / `MIND.md` / `USER.md` learning, `.usage.json` skills |
| `crates/pmem` | Repo-local memory indexer, BM25 + PageRank RRF recall, `.pmd` verification |
| `crates/pmem-mcp` | Stdio JSON-RPC MCP server for `pmem` |
| `crates/pcli` | `peridot` binary, TUI (`tui.rs`, `term_unix.rs`), `setup.rs`, `theme.rs`, `engine.rs` |
| `skills/` | Built-in `SKILL.md` modules |
| `scripts/` | `install.ps1` (Windows), `install.sh` (Linux/macOS/Termux), `termux-demo.sh` |
| `docs/` | Format specs (`MEMORY.md`, `SESSIONS.md`, `TERMUX.md`) |

## Building and Testing Locally

Set isolated temporary paths before running tests so your real `~/.prdt` directory stays untouched:

### Windows (PowerShell)

```powershell
$env:PERIDOT_HOME = "E:\Peridot-scratch\prdt-home"
$env:PERIDOT_TEST_SCRATCH = "E:\Peridot-scratch\pcli-tests"
cargo test --workspace
cargo build --release --workspace
```

### Linux, macOS, and Android Termux

```sh
export PERIDOT_HOME="/tmp/prdt-home"
export PERIDOT_TEST_SCRATCH="/tmp/pcli-tests"
sh -n scripts/install.sh scripts/termux-demo.sh
cargo test --workspace
cargo build --release --workspace
```

Both `cargo test --workspace` and release builds should finish with zero failures and zero compiler warnings.

## Coding and Terminal Guidelines

- **Accessibility:** Every new colorized output path must honor `theme::color_disabled()` (`NO_COLOR` and `TERM=dumb`) and `theme::reduced_motion(&cfg)` (`PERIDOT_NO_BLINK`, `REDUCE_MOTION`). Read [ACCESSIBILITY.md](ACCESSIBILITY.md) before touching TUI code.
- **Cross-platform parity:** Avoid OS-specific paths outside `#[cfg(windows)]` or `#[cfg(unix)]` blocks. Keep piped non-TTY stdin fallbacks working for scripts and CI.
- **Keep the prompt calm:** Never introduce prompt-area animations, timers, or cursor jumps that interfere with copy-paste or screen readers.
- **Shell scripts:** Keep `scripts/install.sh` and `scripts/termux-demo.sh` strictly POSIX `sh` compatible (no bashisms) so Alpine `ash`, Debian `dash`, macOS, and Termux all work.

## Adding or Editing Built-In Skills

Each skill lives at `skills/<skill-name>/SKILL.md` with YAML frontmatter:

```markdown
---
name: skill-name
description: One sentence under 80 characters ending with a period.
targets: both
---
```

Keep instructions concise and practical so local 8 GB VRAM context windows stay fast (`targets` may be `both`, `local`, or `cloud`).

## Pull Request Workflow

1. Work on a focused feature branch.
2. Keep commits small and logical (one file or coherent unit per commit when practical).
3. Include a regression test for every bug fix, parser change, or security boundary.
4. Run `cargo test --workspace` after your final edit and report exact test counts and any checks you could not run on your OS.
5. Follow our [Code of Conduct](CODE_OF_CONDUCT.md) and report security issues privately per [SECURITY.md](SECURITY.md).
