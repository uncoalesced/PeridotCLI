<div align="center">

<pre>
██████╗ ███████╗██████╗ ██╗██████╗  ██████╗ ████████╗
██╔══██╗██╔════╝██╔══██╗██║██╔══██╗██╔═══██╗╚══██╔══╝
██████╔╝█████╗  ██████╔╝██║██║  ██║██║   ██║   ██║   
██╔═══╝ ██╔══╝  ██╔══██╗██║██║  ██║██║   ██║   ██║   
██║     ███████╗██║  ██║██║██████╔╝╚██████╔╝   ██║   
╚═╝     ╚══════╝╚═╝  ╚═╝╚═╝╚═════╝  ╚═════╝    ╚═╝   
</pre>

### `PERIDOT CLI v0.1.0` — Local-First Sovereign Terminal Coding Agent

[![VERSION](https://img.shields.io/badge/VERSION-v0.1.0-00FF19?style=for-the-badge&labelColor=0a0a0a)](CHANGELOG.md)
[![ZERO_DEPS](https://img.shields.io/badge/CRATES.IO-ZERO__DEPS-8C87C9?style=for-the-badge&labelColor=0a0a0a)](Cargo.toml)
[![TELEMETRY](https://img.shields.io/badge/TELEMETRY-ZERO-EF2D56?style=for-the-badge&labelColor=0a0a0a)](SECURITY.md)
[![MSRV](https://img.shields.io/badge/RUST-1.77%2B-F19143?style=for-the-badge&labelColor=0a0a0a)](Cargo.toml)
[![SKILLS](https://img.shields.io/badge/SKILLS-52__BUNDLED-748E54?style=for-the-badge&labelColor=0a0a0a)](skills/)
[![LICENSE](https://img.shields.io/badge/LICENSE-MIT-A18276?style=for-the-badge&labelColor=0a0a0a)](LICENSE)

**Companion to [Peridot](https://github.com/uncoalesced/peridot)** · **Package: [crates.io/crates/peridot-cli](https://crates.io/crates/peridot-cli)** (offline source build; zero external crate dependencies) · **Engineered by [uncoalesced](https://github.com/uncoalesced)**

*A zero-dependency Rust coding agent (`peridot` / `prdt`) engineered for instant startup, sub-100ms local dispatch, zero telemetry, zero censorship, and full-spectrum hardware from 2 GB Edge devices to 1 TB+ unified-memory multi-GPU clusters — across Windows, Linux, macOS, and Android Termux.*

</div>

---

## Why Peridot CLI

Most terminal coding agents drag in Node.js, Python virtual environments, or hundreds of third-party crates, phone home for analytics, choke local hardware with bloated prompts, and stall before a single token is generated.

**Peridot CLI takes the opposite engineering stance:**

- **Zero `crates.io` dependencies:** Compiles offline with Rust `std` alone (MSRV `1.77+`). No transitive supply-chain surface, no telemetry SDKs, no hidden update pings.
- **Built for speed (`< 100ms` local dispatch cap):** Preprompt assembly across **256 situational scenarios**, permission lattice checks, binary inspection, and paste/UI operations stay strictly under `100ms` on local hardware so your machine — not the harness — sets the pace.
- **2 GB Edge to 1 TB+ ClusterUltra:** Automatically profiles RAM, VRAM, unified memory, and GPU count (`~/.prdt/hardware.json`) to tune slot concurrency (`-np`), multi-instance local model pools (`[engine.instances.<name>]`), context budgets, and Hugging Face / Hugging Bay recommendations — including **uncensored / abliterated / arbitrary model IDs**.
- **True bidirectional orchestration:** Local models can call cloud APIs when needed, and cloud models can delegate subtasks to local GPUs or parallel subagent DAGs respecting exact VRAM limits.
- **Full-stack local capability:** Built-in repo-scoped project memory (`pmem` + `pmem-mcp`), SHA-256 checkpoints & rollback (`/undo --changes`), verification gate, flight recorder, model arena, LSP adapter, MCP client, native zero-dep **Agent Wire** (`wire_search` / `wire_feed` / `wire_read` / `wire_cite` / `wire_run`), complete **`sd-server` / `sd-cli` / OpenVideoHarness / `cinetic`** media suite (diffusion ON by default with opt-out during setup), **52 bundled skills**, and Claude CLI-style `[Pasted text #1]` / `[Image #1]` copy-paste chips (`Alt+V` / `Option+V`).
- **Zero telemetry:** When running local engines or `[cloud] enabled = false`, zero bytes leave your machine.

---

## System Architecture

```text
+------------------------------------------------------------------------------+
|                            PERIDOT CLI  (v0.1.0)                             |
|                Rust std-only · 7 workspace crates · 0 deps                   |
+------------------------------------------------------------------------------+
|  [TUI / CLI]  peridot / prdt  ·  Win32 + POSIX termios + Kitty CSI-u macOS   |
|               [Pasted text #1] / [Image #1] chips  ·  Sandy Shores + Custom  |
|               /onboarding  ·  /setup  ·  /tips (default ON)  ·  /export HTML |
+------------------------------------+-----------------------------------------+
                                     |
        +----------------------------+----------------------------+
        v                            v                            v
+---------------+          +------------------+          +----------------+
| crates/agent  |          |  crates/tools    |          |  crates/llm    |
|---------------|          |------------------|          |----------------|
| 256 scenarios |          | sandbox r/w/edit |          | loopback TCP   |
| Ponytail core |          | SHA-256 ckpt     |          | curl stdin cfg |
| verify gate   |          | bash / hooks     |          | OpenAI / Anth  |
| flight record |          | MCP + LSP stdio  |          | Gemini / NIM   |
| HEART/MIND/   |          | sd-server / OVH  |          | Multimodal img |
| USER learning |          | Agent Wire (*)   |          | router + retry |
+-------+-------+          +--------+---------+          +--------+-------+
        |                           |                             |
        +-------------+-------------+                             |
                      v                                           v
            +-------------------+                        +------------------+
            |  crates/pmem      |                        |  crates/json     |
            |  crates/pmem-mcp  |                        |  (pjson std)     |
            +-------------------+                        +------------------+
            AST + git co-change + BM25 + PPR             Zero-dep JSON I/O
```

### Orchestrator & Bidirectional Dispatch

```text
   User Prompt / [Pasted text #1] / [Image #1]
                       |
                       v
        +-----------------------------+
        |  Primary Model (Local/Cloud)|  <-- ~/.prdt/hardware.json (2GB -> 1TB+)
        +--+----------+------------+--+
           |          |            |
   delegate|   subagent DAG   wire_* (opt-in, off when cloud=false)
           v          v            v
   +-------------+  +-------+  +-------------------------------+
   | Local Pool  |  | Kahn  |  | SSRF Guard + Stealth-Unicode  |
   | llama-server|  | Pool  |  | Strip + UNTRUSTED_DATA Shield |
   | strata-poly |  | (1-N) |  | HN / Reddit / GH / arXiv/ RSS |
   +-------------+  +-------+  +-------------------------------+
```

### Terminal UI Preview

```text
+------------------------------------------------------------------------------+
|  PERIDOT v0.1.0  ·  local/llama-server  ·  [auto]  ·  sandy-shores / peridot |
+------------------------------------------------------------------------------+
|  > Analyze [Pasted text #1] and fix the bug shown in [Image #1]              |
|  Tip: Press Up to inspect/edit [Pasted text #1], or Alt+V / Option+V image.  |
|       To turn off tips, enter /tip off or /tip disable.                      |
+------------------------------------------------------------------------------+
|  Shift+Tab mode  ·  Ctrl+V / Cmd+V text  ·  Alt+V / Option+V image  ·  /help |
+------------------------------------------------------------------------------+
```

### Workspace Crates

| Crate | Responsibility |
|---|---|
| `crates/json` (`pjson`) | Zero-dependency JSON parser and deterministic serializer |
| `crates/llm` | Loopback HTTP (`127.0.0.1`) via `std::net::TcpStream`, cloud HTTPS via `curl`/`curl.exe` stdin config, multimodal `ImagePart`, capability router, fallback & secret scrubber |
| `crates/tools` | Sandboxed `read`/`write`/`edit`/`bash`/`grep`/`ls`/`find`, SHA-256 checkpoints, hooks, `rea` binary inspector, MCP client, LSP adapter, full `sd-server`/`sd-cli`/OVH media suite, native **Agent Wire** |
| `crates/agent` | Multi-turn loop, 256-scenario preprompt engine, Ponytail discipline core, verification gate, flight recorder, JSONL sessions, `HEART.md`/`MIND.md`/`USER.md`, 52 bundled skills |
| `crates/pmem` | Repo-scoped project memory: AST/symbol indexer, git co-change graph, BM25 + Personalized PageRank RRF, `.pmd` verification |
| `crates/pmem-mcp` | Stdio JSON-RPC MCP server exposing `pmem` to external clients |
| `crates/pcli` | `peridot`/`prdt` binary, TUI (`Win32` + POSIX `termios` + Kitty CSI-u), hardware profiler (`2 GB–1 TB+`), HF/Hugging Bay hub, `setup` vs `onboarding`, `/tips`, paste chips, `Sandy Shores` + custom 5-hex themes |

---

## Quick Install (`<= 10` Clicks)

Every installer is platform-specific, zero-telemetry, served over hardened HTTPS (`https://uncoalesced.com` with SHA-256 integrity headers), and includes a direct **GitHub raw** fallback command if you prefer bypassing the gateway. Every single command below is in its own 1-click copyable block.

<details>
<summary><b>Windows (PowerShell · CMD · Win+R)</b></summary>

**Option A — PowerShell (recommended):**
```powershell
curl.exe -fsSL https://uncoalesced.com/install.ps1 | powershell -NoProfile -Command -
```

**Option B — Command Prompt (CMD):**
```cmd
curl.exe -fsSL https://uncoalesced.com/install.cmd -o "%TEMP%\peridot.cmd" && "%TEMP%\peridot.cmd"
```

**Option C — `Win + R` Run Dialog (paste & press Enter):**
```cmd
cmd /c curl.exe -fsSL https://uncoalesced.com/install.cmd -o "%TEMP%\peridot.cmd" && "%TEMP%\peridot.cmd"
```

**Direct GitHub Raw Fallback (PowerShell):**
```powershell
curl.exe -fsSL https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install.ps1 | powershell -NoProfile -Command -
```

Detailed guide: [docs/WINDOWS_INSTALLATION_GUIDE.md](docs/WINDOWS_INSTALLATION_GUIDE.md)

</details>

<details>
<summary><b>Linux (Auto-Distro Detection: Debian/Ubuntu, Fedora, Arch, Alpine, openSUSE, NixOS)</b></summary>

**Primary installer (`uncoalesced.com`):**
```sh
curl -fsSL https://uncoalesced.com/install-linux.sh | sh
```

**Universal dispatcher:**
```sh
curl -fsSL https://uncoalesced.com/install.sh | sh
```

**Direct GitHub Raw Fallback:**
```sh
curl -fsSL https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install-linux.sh | sh
```

**Add to `PATH` (if not already present):**
```sh
export PATH="$HOME/.prdt/bin:$PATH"
```

Detailed guide: [docs/LINUX_INSTALLATION_GUIDE.md](docs/LINUX_INSTALLATION_GUIDE.md)

</details>

<details>
<summary><b>macOS (Apple Silicon & Intel — separate copyable steps)</b></summary>

**Step 1 — Install Xcode Command Line Tools:**
```sh
xcode-select --install
```

**Step 2a — Install Rust, git & curl via Homebrew:**
```sh
brew install rust git curl
```

**Step 2b — Or install Rust via `rustup` (if you don't use Homebrew):**
```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
```

**Step 3 — Optional clipboard image helper (`Option+V` image paste):**
```sh
brew install pngpaste
```

**Step 4 — Run the macOS installer (`uncoalesced.com`):**
```sh
curl -fsSL https://uncoalesced.com/install-macos.sh | sh
```

**Direct GitHub Raw Fallback:**
```sh
curl -fsSL https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install-macos.sh | sh
```

**Step 5 — Add to `PATH` (`~/.zshrc`):**
```sh
echo 'export PATH="$HOME/.prdt/bin:$PATH"' >> ~/.zshrc && source ~/.zshrc
```

Detailed guide: [docs/MACOS_INSTALLATION_GUIDE.md](docs/MACOS_INSTALLATION_GUIDE.md)

</details>

<details>
<summary><b>Android (Termux — F-Droid / GitHub release)</b></summary>

**Step 1 — Update Termux packages & install Rust, git, curl, Termux API:**
```sh
pkg update && pkg upgrade -y && pkg install -y rust git curl termux-api
```

**Step 2 — Run the Termux installer (`$PREFIX/bin`):**
```sh
curl -fsSL https://uncoalesced.com/install-termux.sh | sh
```

**Direct GitHub Raw Fallback:**
```sh
curl -fsSL https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install-termux.sh | sh
```

Detailed guide: [docs/ANDROID_INSTALLATION_GUIDE.md](docs/ANDROID_INSTALLATION_GUIDE.md) and [docs/TERMUX.md](docs/TERMUX.md)

</details>

---

## Onboarding vs Setup (Keyboard-Only)

Peridot splits environment setup from personal preferences so you can run either flow without touching your mouse:

```sh
peridot onboarding      # 12-role profile, local/cloud/hybrid, hidden API keys, optional Agent Wire,
                        # keyboard checkbox picker (Space/Enter) for per-repo skills & plugins,
                        # theme picker (incl. Sandy Shores & +custom), and contextual tips
peridot setup           # Hardware profiler -> ~/.prdt/hardware.json (2 GB -> 1 TB+), .prdt dirs,
                        # folder trust explanation, diffusion opt-out (ON by default), model hub, plugins
peridot doctor --hw     # Inspect hardware tier, VRAM/RAM, engines, plugins, keys, zero telemetry
```

### Contextual Tips (Default ON)

First-time users automatically receive concise, non-intrusive tips pointing to the fastest keyboard shortcuts and commands. Every tip ends with:

> `To turn off tips, enter /tip off or /tip disable.`

Toggle anytime with `/tips`, `/tip on`, `/tip off`, `/tip enable`, `/tip disable`, or `/tip list`.

---

## Key Features & Commands

| Area | Commands |
|---|---|
| **Models & Hub (incl. Uncensored)** | `peridot models recommend`, `peridot models search --uncensored <q>`, `peridot models pull <id>`, `/model local` |
| **Agent Wire (Live Web / Reddit / HN / arXiv)** | `peridot wire status\|search\|feed\|read\|cite`, `/wire on\|off` (auto-disabled when `[cloud] enabled = false`) |
| **Media Suite (`sd-server` / OVH / `cinetic`)** | `peridot media doctor\|models\|image\|video\|ovh-init\|ovh-check\|ovh-serve` (diffusion ON by default) |
| **Checkpoints & Verification** | `/checkpoints`, `/diff`, `/restore`, `/undo --changes`, `peridot verify [--strict] [--json]` |
| **Orchestration & Arena** | `peridot arena`, `peridot run`, bidirectional `delegate` & Kahn-validated parallel `subagent` DAGs |
| **Context & Discipline** | `/context`, `/compact`, `/ponytail [off\|lite\|full\|ultra\|review\|audit]`, `/debt` |
| **Themes & Export** | `/theme sandy-shores` (light mode), `/theme custom` (5-hex builder saved in `~/.prdt/themes/`), `/export --html [file]` |
| **Paste & macOS Ergonomics** | `Ctrl+V`/`Cmd+V` -> `[Pasted text #1]` (Up to inspect/edit), `Alt+V`/`Option+V` -> `[Image #1]`, `Shift+Tab` mode |

---

## Home Directory Layout

Peridot keeps all local state under `~/.prdt` (`%USERPROFILE%\.prdt` on Windows, overridable via `PERIDOT_HOME`):

```text
~/.prdt/
  config.toml         # non-secret settings (rejects api_key / secret / token keys)
  hardware.json       # detected 2 GB Edge -> 1 TB+ ClusterUltra capability profile
  HEART.md            # optional user-editable behavior spec
  USER.md             # 12-role profile (4 KB cap)
  memories/MIND.md    # cross-project instincts and durable facts
  skills/             # 52 bundled SKILL.md modules + .usage.json tracking
  plugins/            # local extensions
  themes/             # user-created 5-hex custom themes (<name>.toml)
  memory/             # global project registry (projects.txt)
  sessions/           # resumable & branchable JSONL transcripts
  traces/             # opt-in redacted flight recorder traces (sibling of sessions/)
  tmp/                # scratch logs and local engine output
```

---

## Building from Source

```sh
git clone https://github.com/uncoalesced/PeridotCLI.git
cd PeridotCLI
cargo test --workspace --locked
cargo build --release --workspace --locked
```

---

## Documentation & Policies

- [CHANGELOG.md](CHANGELOG.md) — Release history
- [PRIVACY.md](PRIVACY.md) — Zero-telemetry guarantee (`mail@uncoalesced.com`)
- [SECURITY.md](SECURITY.md) — Security policy & reporting (`mail@uncoalesced.com`)
- [ACCESSIBILITY.md](ACCESSIBILITY.md) — `NO_COLOR`, reduced motion, screen-reader friendliness
- [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) — Community standards
- [docs/MEMORY.md](docs/MEMORY.md) · [docs/SESSIONS.md](docs/SESSIONS.md) · [docs/TERMUX.md](docs/TERMUX.md)

## License

MIT — Engineered by [uncoalesced](https://github.com/uncoalesced). Contact: `mail@uncoalesced.com`.
