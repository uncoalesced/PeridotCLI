# Android (Termux) Installation Guide

Full setup guide for running Peridot CLI natively inside Termux on Android (`aarch64` and `arm`).

Peridot CLI treats Termux as a first-class POSIX environment: zero external Rust crates, zero Python/Node runtimes, zero telemetry, native `$PREFIX/bin` installation, and `termux-clipboard-set` / `termux-clipboard-get` support.

---

## Step 1: Install Termux and Required Packages

Install Termux from the F-Droid or official GitHub releases (avoid older unmaintained Play Store builds). Open Termux and update packages:

```sh
pkg update && pkg upgrade -y
pkg install -y rust git curl
```

For OS clipboard sync (`Ctrl+C` / `Ctrl+X` / `Ctrl+V` between Peridot and Android apps), install `termux-api` alongside the matching Termux:API Android companion app:

```sh
pkg install -y termux-api
```

(If `termux-api` is not installed, Peridot still builds and falls back cleanly to its in-process yank buffer.)

Verify versions:

```sh
rustc --version
cargo --version
echo "$PREFIX"
```

---

## Step 2: Install Peridot CLI

### Option A: One-Line Remote Install

```sh
curl -fsSL https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install.sh | sh
```

### Option B: Local Clone + Demo

```sh
git clone https://github.com/uncoalesced/PeridotCLI.git
cd PeridotCLI
sh ./scripts/install.sh
```

`scripts/install.sh` detects `$TERMUX_VERSION` or `/data/data/com.termux/files/usr`, builds `peridot`, `prdt`, and `pmem-mcp` in release mode, installs them directly into `$PREFIX/bin` (already on `PATH` in Termux), and copies the `11` bundled skills into `~/.prdt/skills/`.

### Try the Offline Termux Demo Script

```sh
sh ./scripts/termux-demo.sh
```

This creates an isolated demo home under `~/.prdt-termux-demo`, writes an offline-only `[cloud] enabled = false` configuration with `reduced_motion = true` and `[learning] write_approval = true`, runs `peridot doctor` and `peridot memory status`, and runs a non-interactive TUI smoke check.

---

## Step 3: Configure Providers and Run

```sh
peridot setup
peridot doctor
```

### Cloud Providers (Termux Shell Keys)

If you use NVIDIA NIM, Anthropic, OpenAI, or Gemini from your phone, `peridot setup` keeps secrets out of disk configs and prints the exact `export` command for `$PREFIX/etc/bash.bashrc` or `~/.bashrc`, for example:

```sh
export NVIDIA_API_KEY="nvapi-..."
```

### 100% On-Device Local Models (No Internet)

To run inference on your phone without network calls:

1. Build `llama.cpp` (`llama-server`) for Android ARM64 inside Termux (`pkg install cmake clang` and compile `llama.cpp` with `-DLLAMA_CURL=OFF`), then place `llama-server` in `$PREFIX/bin` or `~/.prdt/bin`.
2. Download a compact quantized GGUF (for example a `1B` to `4B` `Q4_K_M` model matching phone RAM) into `~/.prdt/models/`.
3. Lock offline mode in `~/.prdt/config.toml`:

```toml
[cloud]
enabled = false

[defaults]
provider = "llama-server"
mode = "workspace-write"

[ui]
reduced_motion = true
```

4. Launch with `peridot` (or `prdt`).

---

## Mobile Notes & Troubleshooting

- **Storage access:** Run `termux-setup-storage` once if you want Peridot to work inside `/sdcard` or `~/storage/shared`. Opening directories outside `~` prompts the interactive folder-trust gate on first launch.
- **Background builds / kills:** Long `cargo build --release` runs can be paused by aggressive Android battery optimization; acquire a Termux wakelock from the notification shade during the initial compile or enable unrestricted battery usage for Termux.
- **Low-memory devices (`<= 4 GB` RAM):** If `cargo build --release` hits an OOM kill, limit parallel compiler jobs:

```sh
CARGO_BUILD_JOBS=2 sh ./scripts/install.sh
```

- **Small screens / TalkBack:** Export `NO_COLOR=1` and `PERIDOT_NO_BLINK=1` for clean screen-reader output with zero ANSI escapes or cursor blink timers. See [docs/TERMUX.md](TERMUX.md) and [ACCESSIBILITY.md](../ACCESSIBILITY.md).
