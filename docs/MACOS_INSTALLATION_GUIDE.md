# macOS Installation Guide

Step-by-step installation guide for Peridot CLI on macOS (Apple Silicon `arm64` and Intel `x86_64`).

Peridot CLI compiles purely from Rust `std` with zero `crates.io` dependencies, zero telemetry, POSIX `termios`/`poll` input handling, and native `pbcopy`/`pbpaste` clipboard integration.

---

## Requirements

- macOS `12+` (Monterey or newer recommended; Apple Silicon or Intel)
- Xcode Command Line Tools (`clang`, `git`, `curl`, system SDK headers)
- Rust `1.77+` (`rustup` or Homebrew `rust`)

---

## Step 1: Install Prerequisites

1. Install Xcode Command Line Tools if not already present:

```sh
xcode-select --install
```

2. Install Rust `1.77+`:

Using `rustup` (recommended):

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
```

Or using Homebrew:

```sh
brew install rust git curl
```

Confirm versions:

```sh
rustc --version
cargo --version
curl --version
```

---

## Step 2: Install Peridot CLI

### Option A: One-Line Remote Install

```sh
curl -fsSL https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install.sh | sh
```

### Option B: Build from Local Clone

```sh
git clone https://github.com/uncoalesced/PeridotCLI.git
cd PeridotCLI
cargo test --workspace
sh ./scripts/install.sh
```

`scripts/install.sh` builds release binaries (`peridot`, `prdt`, `pmem-mcp`) into `~/.prdt/bin` (overrideable with `PERIDOT_HOME`) and copies the `11` bundled `SKILL.md` files into `~/.prdt/skills/`.

---

## Step 3: Update `PATH` & Verify

macOS defaults to Zsh. Add `~/.prdt/bin` to `~/.zshrc` and reload:

```sh
echo 'export PATH="$HOME/.prdt/bin:$PATH"' >> ~/.zshrc
source ~/.zshrc
```

If you use Bash on macOS, add that export to `~/.bash_profile` or `~/.bashrc` instead.

Verify setup:

```sh
peridot setup
peridot doctor
```

---

## Clipboard, Keys, and Local Metal Inference

- **Clipboard (`Ctrl+C`, `Ctrl+X`, `Ctrl+V`):** Uses macOS `pbcopy` and `pbpaste` directly (`Opt+Backspace` / `Ctrl+Backspace` and Word navigation also work inside Terminal.app and iTerm2; enable Option as Esc+ in Terminal preferences if needed for `Esc`/`Meta` combos).
- **API keys:** On macOS, `peridot setup` keeps cloud keys in your active process and prints the `export` line to place in `~/.zshrc` rather than writing keys to disk.
- **Local Metal models (`llama-server`):** Install `llama.cpp` (`brew install llama.cpp`) and place `.gguf` weights in `~/.prdt/models/`. Set `[cloud] enabled = false` in `~/.prdt/config.toml` for 100% offline execution. Peridot checks `/opt/homebrew/bin` (Apple Silicon), `/usr/local/bin` (Intel), and `~/.prdt/bin` automatically when locating `llama-server`.

---

## Troubleshooting

- **`xcrun: error: invalid active developer path`:** Run `xcode-select --install` and accept the license prompt.
- **Homebrew `rust` version under `1.77`:** Run `brew upgrade rust` or switch to `rustup`.
- **Gatekeeper or terminal focus permissions:** Because binaries are compiled locally on your Mac with `cargo build --release`, macOS does not quarantine them.
- **Accessibility:** Set `NO_COLOR=1` and `PERIDOT_NO_BLINK=1`, or set `reduced_motion = true` in `~/.prdt/config.toml`. See [ACCESSIBILITY.md](../ACCESSIBILITY.md).
