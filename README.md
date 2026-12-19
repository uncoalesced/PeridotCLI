<div align="center">

```text
██████╗ ███████╗██████╗ ██╗██████╗  ██████╗ ████████╗
██╔══██╗██╔════╝██╔══██╗██║██╔══██╗██╔═══██╗╚══██╔══╝
██████╔╝█████╗  ██████╔╝██║██║  ██║██║   ██║   ██║   
██╔═══╝ ██╔══╝  ██╔══██╗██║██║  ██║██║   ██║   ██║   
██║     ███████╗██║  ██║██║██████╔╝╚██████╔╝   ██║   
╚═╝     ╚══════╝╚═╝  ╚═╝╚═╝╚═════╝  ╚═════╝    ╚═╝   
```

### `PERIDOT CLI v0.1.0`: Local-First Terminal Coding Agent

[![STATUS](https://img.shields.io/badge/VERSION-v0.1.0-00FF19?style=for-the-badge&labelColor=0a0a0a)](CHANGELOG.md)
[![CRATES.IO](https://img.shields.io/badge/CRATES.IO-peridot--cli-8C87C9?style=for-the-badge&labelColor=0a0a0a)](https://crates.io/crates/peridot-cli)
[![ZERO_DEPS](https://img.shields.io/badge/DEPS-ZERO-00FF19?style=for-the-badge&labelColor=0a0a0a)](Cargo.toml)
[![TELEMETRY](https://img.shields.io/badge/TELEMETRY-ZERO-EF2D56?style=for-the-badge&labelColor=0a0a0a)](SECURITY.md)
[![LICENSE](https://img.shields.io/badge/LICENSE-MIT-F19143?style=for-the-badge&labelColor=0a0a0a)](LICENSE)

**Engineered by [uncoalesced](https://github.com/uncoalesced)** · Companion to [Peridot](https://github.com/uncoalesced/peridot)

*A zero-dependency Rust coding agent (`peridot` / `prdt`) for Windows, Linux, macOS, and Android Termux with local GPU inference (`llama-server`), cloud API orchestration, project memory (`pmem`), and 100% on-device persona and skill learning.*

</div>

---

## Why We Built Peridot CLI

Most terminal coding agents pull in Node.js, Python virtual environments, or dozens of third-party crates, phone home for analytics, and bloat system prompts before a local 8 GB GPU generates one token. We wanted a small binary that compiles offline with Rust `std` alone, starts instantly, keeps every byte on-device when running local models, and improves alongside you over time without silently rewriting its own rules.

### Architecture

Peridot CLI splits across seven offline workspace crates (`Cargo.toml`, Rust 1.77+):

| Crate | Responsibility |
|---|---|
| `crates/json` (`pjson`) | Zero-dependency JSON parser and deterministic serializer |
| `crates/llm` | Loopback HTTP (`127.0.0.1`) via `std::net::TcpStream` and cloud HTTPS via `curl` / `curl.exe` stdin config |
| `crates/tools` | Sandboxed `read`, `write`, `edit`, `bash`, `grep`, `ls`, `find`, `plan`, `recall`, `memory_write`, `local_model`/`delegate`, `persona_memory`, `skill_manage`, `session_search`, `lsp_*`, `mcp__*`, checkpoints, SHA-256 |
| `crates/agent` | Multi-turn loop, JSONL session branching, `HEART.md` / `MIND.md` / `USER.md` learning, `.usage.json` skill curation, `AGENTS.md` multi-root discovery |
| `crates/pmem` | Repo-scoped project memory: AST/symbol indexer, git co-change graph, BM25 + Personalized PageRank RRF, `.pmd` verification |
| `crates/pmem-mcp` | Stdio JSON-RPC MCP server exposing `pmem` to external clients |
| `crates/pcli` | `peridot` binary, interactive terminal UI (`Win32` + POSIX `termios`), setup wizard, `doctor`, and `llama-server` auto-loader |

---

## Quick Install

### Windows (PowerShell)

1. Install Rust `1.77+` (`rustup`) with the Visual Studio C++ Build Tools workload (`x64` or `ARM64`).
2. Run the installer in PowerShell:

```powershell
curl.exe -fsSL https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install.ps1 | powershell -NoProfile -Command -
```

3. Open a new shell and run `peridot setup` followed by `peridot doctor`.

For a more detailed installation guide look at [WINDOWS_INSTALLATION_GUIDE.md](docs/WINDOWS_INSTALLATION_GUIDE.md).

### Linux (All Distros)

1. Install Rust `1.77+`, `git`, `curl`, and a C compiler/linker from your distribution package manager.
2. Run the POSIX installer:

```sh
curl -fsSL https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install.sh | sh
```

3. Add `~/.prdt/bin` to your shell `PATH` (`~/.bashrc`, `~/.zshrc`, or `config.fish`) and run `peridot setup`.

For a more detailed installation guide look at [LINUX_INSTALLATION_GUIDE.md](docs/LINUX_INSTALLATION_GUIDE.md).

### macOS (Apple Silicon & Intel)

1. Install Xcode Command Line Tools (`xcode-select --install`) and Rust `1.77+` (`brew install rust curl` or `rustup`).
2. Run `curl -fsSL https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install.sh | sh`.
3. Add `export PATH="$HOME/.prdt/bin:$PATH"` to `~/.zshrc`, open a new terminal, and run `peridot setup`.

For a more detailed installation guide look at [MACOS_INSTALLATION_GUIDE.md](docs/MACOS_INSTALLATION_GUIDE.md).

### Android (Termux)

1. Install Termux (F-Droid/GitHub release) and run `pkg update && pkg upgrade -y && pkg install -y rust git curl termux-api`.
2. Run `curl -fsSL https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install.sh | sh` (places binaries in `$PREFIX/bin`).
3. Run `peridot setup` (or `sh ./scripts/termux-demo.sh` inside a local clone).

For a more detailed installation guide look at [ANDROID_INSTALLATION_GUIDE.md](docs/ANDROID_INSTALLATION_GUIDE.md) and [docs/TERMUX.md](docs/TERMUX.md).

### Home Directory Layout

After building (`cargo test --workspace`) or installing, Peridot keeps state under `~/.prdt` (`%USERPROFILE%\.prdt` on Windows, overridable via `PERIDOT_HOME`):

```text
~/.prdt/
  config.toml         # non-secret settings (refuses secret-like keys)
  HEART.md            # optional user-editable behavior spec
  USER.md             # optional user profile (1,400 chars in learning / 4 KB cap)
  memories/
    MIND.md           # cross-project instincts and durable facts (2,200 char budget)
  skills/
    .usage.json       # skill usage counts, pins, and 14d/30d stale/archive tracking
  plugins/          # opt-in local plugins (<name>/plugin.json; disabled by default)
  checkpoints/      # reversible workspace file snapshots (skips secret files)
  traces/           # opt-in redacted flight recorder JSONL traces (`[trace] enabled`)
  memory/           # global project registry (projects.txt)
  sessions/         # resumable & branchable JSONL transcripts
  tmp/                # scratch logs and local engine output
```

---

## Onboarding (`peridot setup`)

Run the guided wizard to choose local-only offline execution, hybrid cloud + local GPU offload, or a full walkthrough with arrow-key selection (and automatic numbered stdin fallback when piped):

```sh
peridot setup           # full onboarding wizard (mode, model/keys, skills, 12-role profile, theme)
peridot setup model     # switch provider, model, or API key
peridot setup skills    # install SKILL.md modules from GitHub (owner/repo)
peridot setup profile   # configure USER.md with name and role
peridot doctor          # check .prdt layout, binaries, keys, a11y flags, and zero telemetry
peridot config          # print active config path and values
```

---

## Interactive Terminal (`peridot` / `prdt`)

Launch `peridot` (or `prdt`) inside any project directory:

```sh
peridot
peridot --provider llama-server --cd ~/src/my-repo
peridot --provider nim --cd E:\MyProject --add-dir E:\SharedLibs
peridot --plan --resume <session-id>
```

The interactive terminal renders a 15x7 hexagonal Peridot crystal beside the wordmark, blinks only the single core cell every 1,750 ms (disabled under `PERIDOT_NO_BLINK=1`, `REDUCE_MOTION=1`, or `[ui] reduced_motion = true`), keeps the prompt area still, and opens a live `/` command popup as you type.

### Keyboard Editing and Clipboard

Works natively on Windows (`ReadConsoleInputW` + Win32 clipboard), Linux (glibc/musl `termios` + `wl-copy`/`xclip`/`xsel`), macOS (`termios` + `Option+Left/Right` + `pbcopy`/`pbpaste`), and Android Termux (`termios` + `termux-clipboard-set`/`get`), with an in-process yank buffer fallback on headless SSH:

- `Shift+Tab`: cycle active `/permissions` mode (`auto` -> `manual` -> `accept-edits` -> `plan`)
- `Ctrl+A`: select all prompt text
- `Ctrl+C`: copy selection, clear non-empty line, or press twice on empty line to exit
- `Ctrl+X` / `Ctrl+V`: cut and paste
- `Ctrl+W` / `Ctrl+U` / `Ctrl+K`: delete word back, clear to start, clear to end
- `Ctrl+L`: clear screen
- `Ctrl+Left` / `Ctrl+Right` (or `Option+Left` / `Option+Right` on macOS), `Home`, `End`, `Delete`, `Up` / `Down` history

Prompt layout defaults to a fixed 4-row bottom dock showing the active permissions, access level, provider/model, effort/thinking mode, and disclaimer (`Peridot is AI and can make mistakes, be sure to double check its outputs.`). Set `[ui] input_position = "inline"` in `config.toml` to keep the prompt inline instead.

### Slash Commands

| Command | Action |
|---|---|
| `/help` | List all interactive commands |
| `/setup [model\|skills\|profile]` | Run onboarding wizard (`/connect` aliases `/setup model`) |
| `/model [provider\|local\|p:m\|fav p:m]` | Interactive picker (default, `local`, up to 3 favorites, all providers), live `/models` fetch, or direct switch |
| `/effort [level]` | Dynamic thinking & effort control per model (`fast` turns thinking off; thinking is ON by default) |
| `/permissions [plan\|manual\|accept-edits\|auto]` | Set workflow permission mode (`Shift+Tab` cycles live) |
| `/access [strict\|auto\|full]` | Set local shell & filesystem access tier |
| `/provider <name>` | Switch provider (`llama-server`, `strata-poly`, `nim`, `anthropic`, `openai`, `gemini`, or custom `[providers.NAME]`) |
| `/workspace [list\|add <dir>\|remove <dir\|idx>]` | Attach or detach up to 32 workspace folders (`/ws` alias) |
| `/theme [name]` | Switch persistent theme (`peridot`, `uncoalesced`/`mosaic`, `obsidian`, `amber`, `phosphor`) |
| `/skills [install <repo>\|pin <name>\|unarchive <name>]` | List, install, pin, or restore skills |
| `/learn [topic]` | Distill the current workflow or topic into a `SKILL.md` module |
| `/reflect` | Review the session and save durable learnings (`pmem`, `MIND.md`, or skills) |
| `/evolve` | Group high-confidence `MIND.md` instincts into reusable skills |
| `/memory [target]` | Run `pmem` Tier 0 router or `focus <target>` |
| `/init` | Initialize `.peridot/memory`, `AGENTS.md`, and `USER.md` |
| `/review` | Review uncommitted `git diff --stat` changes |
| `/doctor` | Verify layout, engine, keys, accessibility state, and zero telemetry |
| `/btw <question>` | Ask a one-shot side question without mutating session history |
| `/new` / `/clear` | Start a fresh session |
| `/undo [--changes]` | Pop the last user/assistant exchange (with `--changes`, restore last file checkpoint) |
| `/checkpoints` | List recorded reversible file checkpoints |
| `/restore <id>` | Conflict-safe restore of files from checkpoint `<id>` |
| `/diff [id]` | Show unified diff against a recorded checkpoint |
| `/context [budget\|explain <section>]` | Inspect exact system prompt section bytes, pruning stats, and token usage |
| `/compact` | Summarize older turns to free context (`[models.roles] summarizer` if configured) |
| `/fork` | Branch current conversation into a new JSONL session |
| `/export [file]` | Export conversation history as JSON inside the workspace |
| `/reload` | Reload `config.toml`, `HEART.md`, `MIND.md`, `AGENTS.md`, `USER.md`, and skills |
| `/sessions` | List saved sessions |
| `/mode <read-only\|workspace-write\|yolo>` | Switch tool permission mode |
| `/exit` / `/quit` (or bare `exit` / `quit`) | Exit Peridot CLI |

---

## 100% On-Device Learning and Memory

We separate repo context, cross-project instincts, and behavior rules into distinct files so one project never crowds out another and old notes do not corrupt fresh runs:

1. **`HEART.md` (`~/.prdt/HEART.md`):** Optional behavior spec loaded at the start of the system prompt (defaults to a short, direct, zero-filler spec). Workspace repositories cannot override it.
2. **`MIND.md` (`~/.prdt/memories/MIND.md`) and `USER.md` (`~/.prdt/USER.md`):**
   - Loaded as a frozen snapshot at session start so prompt and KV caches stay warm across turns (`/reload` refreshes on demand).
   - Stored as `§`-delimited declarative entries (`2,200` char cap for `MIND.md`, `1,400` char cap for `USER.md`).
   - Supports optional instinct tags (`[domain=rust conf=0.90] ...`). When `MIND.md` reaches its budget, `persona_memory` drops the lowest-confidence (tie-break: oldest) entry first rather than failing writes.
   - Rejects empty filler (`"nothing to save"`), near-duplicates (`>= 75%` token overlap, prompting `patch`), secret key patterns, and invisible/bidi Unicode characters.
3. **Self-Patching Skills (`skill_manage` + `.usage.json`):**
   - Agents create new `SKILL.md` modules (max `80` chars for catalog descriptions) and supporting `references/`, `templates/`, or `scripts/` files, or patch existing skills when they hit new environment pitfalls.
   - `.usage.json` tracks usage and auto-archives unused non-pinned agent-created skills after 30 days (`14` days stale) so prompt budgets stay lean on small local GPUs.
4. **Offline Cross-Session Recall (`session_search`):** Searches `~/.prdt/sessions/*.jsonl` locally without SQLite or external embeddings.
5. **Repo-Scoped Project Memory (`pmem`):** Code structure, git co-change graphs, BM25 + PageRank RRF recall, and `.pmd` freshness verification live inside `<repo>/.peridot/memory/`. See [docs/MEMORY.md](docs/MEMORY.md).

By default, `[learning] write_approval = true` prompts `[approve] [y/N]` before any `persona_memory` or `skill_manage` write lands on disk.

---

## Multi-Folder Workspaces and Built-In Skills

Attach up to `32` workspaces at launch (`--cd` + repeatable `--add-dir`), via `peridot workspace add <dir>`, or live with `/workspace add <dir>`. Tools resolve paths across all attached roots, and `project_docs_multi` loads deduplicated `AGENTS.md` files from each root.

Twenty-four built-in skills ship in `skills/` covering code review, debugging, project memory, multi-workspace tasks, Obsidian vaults, documents (`docx`, `pdf`, `pptx`, `xlsx`), UI/canvas design, MCP servers, web testing, and `uncoalesced` brand styling. See [skills/README.md](skills/README.md) for the complete index.

---

## Local GPU, Hybrid Cloud, and 100% Offline Mode

- **100% On-Device Mode:** Set `[cloud] enabled = false` (chosen automatically by `Local GPU Only` and `Minimal Offline` in `peridot setup`) and use `--provider llama-server` or `strata-poly`. Peridot talks only to `http://127.0.0.1:<port>` over `std::net::TcpStream` and makes zero outbound internet requests.
- **Hybrid Mode (`nim` + `local_model`):** Cloud orchestrators (`nim`, `anthropic`, `openai`, `gemini`) stay active while `local_model` lazily starts `llama-server` on demand for local boilerplate, extraction, or summarization.

---

## Headless Execution and MCP (`pmem-mcp`)

```sh
peridot exec --provider llama-server "summarize crates/pmem"
peridot exec --plan "audit this repository"
peridot exec --resume <id>@e3 "try another approach"
peridot verify --strict --json
peridot run task-graph.json
peridot trace <run-id>
peridot arena --prompt "fix clippy warnings" --candidates "nim:meta/llama-3.3-70b-instruct;anthropic:claude-sonnet-4-5"
peridot sessions
peridot memory status
peridot memory audit
```

### Opt-In Verification, Tracing, Router, LSP, MCP, and Plugins (`config.toml`)

Multi-value config lists use `;` separators. Optional subsystems stay opt-in so offline local GPUs remain lightweight:

- `[verify] enabled = false`: enable post-turn verification commands (`peridot verify` or `--verify`) with configurable `commands`, `allow_auto`, and `strict`.
- `[trace] enabled = false`: write redacted flight recorder events (`tool_call`, `tool_result`, `usage`, `fallback`, `verify`, `final`, `session`, `error` frozen in `exec --json`) to `<data_dir>/traces/<run-id>.trace.jsonl`.
- `[capabilities.<pattern>]` & `[models.roles]`: configure tier capability metadata, transient-error model routing, `delegate`, and `summarizer` model selection.
- `[lsp.<NAME>]`: configure optional read-only `lsp_definition`, `lsp_references`, and `lsp_diagnostics` servers (`lsp_*` schemas are omitted when binaries are missing).
- `[mcp.<NAME>]`: connect newline-delimited JSON-RPC 2.0 stdio MCP tools as `mcp__<server>__<tool>` (strictly gated on `Ask` by default; denied in `Plan` unless `read_only = true`).
- `[plugins.<NAME>] enabled = true`: activate manifests under `~/.prdt/plugins/<name>/plugin.json` (disabled by default).

`pmem-mcp` exposes `peridot_memory_recall`, `peridot_memory_focus`, `peridot_memory_query`, `peridot_memory_trace`, `peridot_memory_write`, `peridot_memory_status`, and `peridot_memory_compact` over stdio JSON-RPC (`docs/SESSIONS.md`, `docs/MEMORY.md`).

---

## Honest Trade-Offs and Platform Status

- **Live platform verification:** Workspace unit/integration tests and release builds with zero `crates.io` dependencies pass on Windows x86_64; GitHub Actions CI covers Windows, Ubuntu, and macOS (`ci.yml` + `hygiene.yml`). Live PTY testing on Android Termux depends on native device runs.
- **API keys on Unix:** Unlike Windows (which persists keys in User Environment variables), `peridot setup` on Linux, macOS, and Termux sets the key for the active process and prints an `export` line for your shell rc file rather than writing plain-text keys to dotfiles.

---

## Documentation and Policies

- [Privacy Policy](PRIVACY.md): zero telemetry, loopback local execution, explicit Cloud API boundary, key scrubbing, and deletion controls
- [Security Policy](SECURITY.md): airgap guarantees, credential handling, and vulnerability reporting
- [Accessibility Statement](ACCESSIBILITY.md): `NO_COLOR`, reduced motion, keyboard navigation, and current limitations
- [Contributing Guide](CONTRIBUTING.md): offline build rules, testing, and PR expectations
- [Code of Conduct](CODE_OF_CONDUCT.md): community standards and enforcement
- [Changelog](CHANGELOG.md): release notes for `v0.1.0`
- [Android / Termux Guide](docs/TERMUX.md): building and running Peridot on Android Termux
- [License (MIT)](LICENSE): Copyright (c) 2026 uncoalesced
