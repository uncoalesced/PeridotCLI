# Android and Termux Guide

Peridot CLI treats Android Termux as a first-class Linux target (`aarch64-linux-android` / POSIX `sh`), with zero Python or Node.js dependencies and zero telemetry. For the full step-by-step setup and troubleshooting walkthrough, see [ANDROID_INSTALLATION_GUIDE.md](ANDROID_INSTALLATION_GUIDE.md).

## Prerequisites in Termux

Install Rust, git, curl, and optional Termux clipboard integration via `pkg`:

```sh
pkg update && pkg upgrade -y
pkg install -y rust git curl termux-api
```

## Installing Peridot CLI

From GitHub:

```sh
curl -fsSL https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install.sh | sh
```

Or from a local clone:

```sh
git clone https://github.com/uncoalesced/PeridotCLI.git
cd PeridotCLI
sh ./scripts/install.sh
```

`scripts/install.sh` detects `$TERMUX_VERSION` (or `/data/data/com.termux/files/usr`), builds release binaries offline, and places `peridot`, `prdt`, and `pmem-mcp` directly into `$PREFIX/bin`, which is already on `PATH`. Bundled skills are copied into `~/.prdt/skills/`.

## Running the Local-Only Demo

Run the included Termux demo script inside the repository:

```sh
sh ./scripts/termux-demo.sh
```

This configures `[cloud] enabled = false` with `[learning] write_approval = true`, runs `peridot doctor` to confirm zero telemetry and offline isolation, checks `pmem` status, and verifies interactive command handling.

## Clipboard, Keys, and Local Models on Android

- **Clipboard (`Ctrl+C`, `Ctrl+X`, `Ctrl+V`):** Uses `termux-clipboard-set` and `termux-clipboard-get` (from the `termux-api` package + Termux:API companion app), with an in-process yank buffer fallback if `termux-api` is absent.
- **API keys:** If you use cloud providers, `peridot setup` keeps keys in memory for the current session and prints the exact `export` command for `~/.bashrc` or `$PREFIX/etc/bash.bashrc` instead of writing plain-text keys to disk.
- **On-device local models:** Compile `llama.cpp` (`llama-server`) inside Termux or copy a small GGUF model into `~/.prdt/models/`, then run `peridot --provider llama-server` with `[cloud] enabled = false` for 100% offline execution on your phone.
