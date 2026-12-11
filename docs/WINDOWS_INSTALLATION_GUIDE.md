# Windows Installation Guide

Step-by-step installation guide for Peridot CLI on Windows 10 and Windows 11 (`x64` and `ARM64`).

Peridot CLI builds natively using pure Rust `std` and direct Win32 Console APIs (`ReadConsoleInputW`, `ENABLE_VIRTUAL_TERMINAL_PROCESSING`, `MoveFileExW`) with zero `crates.io` crates, zero Node.js, zero Python, and zero telemetry.

---

## Requirements

- Windows 10 (`1903+`) or Windows 11 (`x64` or `ARM64`)
- PowerShell 5.1 (`powershell.exe`) or PowerShell 7+ (`pwsh.exe`)
- `curl.exe` (included in modern Windows 10/11) and `git`
- Rust `1.77+` (`rustup`) with Microsoft C++ Build Tools (**Desktop development with C++** workload in Visual Studio Installer)

---

## Step 1: Install Prerequisites

1. **Git for Windows:** Install from `git-scm.com` or `winget install Git.Git`.
2. **MSVC Build Tools + Rust:**
   - Install **Visual Studio Build Tools** with the **Desktop development with C++** workload (Windows 10/11 SDK + MSVC compiler).
   - Install `rustup` (`winget install Rustlang.Rustup` or download `rustup-init.exe` from `https://rustup.rs`).
3. Open a fresh PowerShell window and verify:

```powershell
rustc --version
cargo --version
git --version
```

---

## Step 2: Install Peridot CLI

### Option A: Remote PowerShell Installer

```powershell
curl.exe -fsSL https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install.ps1 | powershell -NoProfile -Command -
```

Or with `irm`:

```powershell
irm https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install.ps1 | iex
```

### Option B: Build from Local Clone (Recommended for Development)

```powershell
git clone https://github.com/uncoalesced/PeridotCLI.git
cd "PeridotCLI"
cargo test --workspace
powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1
```

Where files are installed:

- Binaries (`peridot.exe`, `prdt.exe`, `pmem-mcp.exe`): placed into `%USERPROFILE%\.prdt\bin` (or `E:\Peridot-bin` when `scripts\install.ps1` runs from a local checkout and drive `E:\` exists).
- Home directory: `%USERPROFILE%\.prdt\` (overrideable via `$env:PERIDOT_HOME`).
- Bundled skills (`11` `SKILL.md` modules): copied into `%PERIDOT_HOME%\skills\`.

`install.ps1` adds the binary directory to your User `PATH` automatically. Open a new terminal window after installing.

---

## Step 3: Onboard & Verify

Run onboarding and diagnostics:

```powershell
peridot setup
peridot doctor
```

Check that `doctor` reports:

- `telemetry:  disabled (hardcoded; zero network tracking)`
- `git / curl: git=true curl.exe=true`

### Local GGUF Engine (`llama-server.exe`)

For 100% offline GPU inference:

1. Place `llama-server.exe` in `%USERPROFILE%\.prdt\bin\` or configure `[engine] llama_bin = "..."` in `config.toml`.
2. Place a `.gguf` file in `%USERPROFILE%\.prdt\models\` or set `[engine] model_path = "..."`.
3. Set `[cloud] enabled = false` and `[defaults] provider = "llama-server"` in `config.toml`.

### Cloud API Keys on Windows

When using NVIDIA NIM, Anthropic, OpenAI, or Gemini, `peridot setup` stores keys via User environment variables (`[Environment]::SetEnvironmentVariable(..., "User")`) so API keys never appear in `config.toml`.

---

## Workspace Trust & `.gitignore`

- Opening any folder outside `%USERPROFILE%` interactively shows a trust confirmation (`Yes, I trust this folder` / `No, exit`) before loading repo `AGENTS.md`, repo skills, or executing tools.
- First-time creation of `.peridot\` in a repository writes `.peridot\ensure-gitignore.sh`, appends `.peridot/` to the end of `.gitignore` once, and drops `.peridot\.gitignore_done` so `.gitignore` is never modified repeatedly.

---

## Troubleshooting

- **Execution policy blocks `install.ps1`:** Run `powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1`.
- **`link.exe not found` during `cargo build`:** Install the C++ Build Tools workload in Visual Studio Installer and restart PowerShell.
- **Screen readers / low-color terminals:** Set `$env:NO_COLOR = "1"` and `$env:PERIDOT_NO_BLINK = "1"` or enable `reduced_motion = true` under `[ui]` in `config.toml`. See [ACCESSIBILITY.md](../ACCESSIBILITY.md).
- **Windows Terminal recommended:** Windows 11 Windows Terminal supports 24-bit RGB colors (`#00FF19` peridot emerald) cleanly; Windows `conhost` falls back cleanly and VT sequences are enabled automatically at launch.
