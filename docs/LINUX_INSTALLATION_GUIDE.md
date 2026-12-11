# Linux Installation Guide

Detailed installation walkthrough for Peridot CLI across Debian/Ubuntu, Fedora/RHEL, Arch, Alpine (musl), openSUSE, Void, Gentoo, NixOS, and WSL2 on `x86_64`, `aarch64`, `armv7`, `x86`, and `riscv64` Linux kernels.

Peridot CLI compiles purely from Rust `std` with zero `crates.io` dependencies, zero telemetry, and direct POSIX `libc` `termios`/`poll` terminal support. Nothing leaves your machine unless you explicitly select a cloud provider.

---

## Requirements Across All Distros

- Rust toolchain `1.77` or newer (`rustc` + `cargo`)
- A C compiler and system linker (`gcc` or `clang`, plus C runtime headers)
- `git` (for `peridot` workspace/status detection and cloning)
- `curl` (only needed at runtime if you connect cloud HTTPS APIs; local `llama-server` uses direct loopback sockets)
- Optional clipboard helper:
  - Wayland: `wl-clipboard` (`wl-copy` / `wl-paste`)
  - X11: `xclip` or `xsel`
  - Headless / TTY without Wayland or X11: Peridot automatically falls back to its built-in in-process yank buffer

---

## Distro-by-Distro Setup

### Debian, Ubuntu, Linux Mint, Pop!_OS, Zorin, Elementary (`apt`)

1. Install the base build toolchain, `git`, `curl`, and optional clipboard tools:

```sh
sudo apt-get update
sudo apt-get install -y build-essential git curl pkg-config
# Optional clipboard helpers:
sudo apt-get install -y xclip wl-clipboard
```

2. Check your `rustc` version (`rustc --version`). Ubuntu 22.04 and Debian Bookworm `apt` repositories sometimes ship older Rust releases under `1.77`. Install current Rust via `rustup`:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
```

3. Verify `rustc --version` is `1.77.0+`, then install Peridot CLI (see [Build and Install](#build-and-install)).

### Fedora, RHEL, CentOS Stream, Rocky Linux, AlmaLinux, Nobara (`dnf`)

1. Install C toolchain, `git`, `curl`, and optional clipboard tools:

```sh
sudo dnf groupinstall -y "Development Tools"
sudo dnf install -y cargo rust git curl gcc
# Optional clipboard helpers:
sudo dnf install -y xclip wl-clipboard
```

2. Check `rustc --version`. If your enterprise derivative (such as RHEL 8/9) ships an older system package, remove distro `cargo`/`rust` and install via `rustup`:

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
. "$HOME/.cargo/env"
```

### Arch Linux, Manjaro, EndeavourOS, CachyOS, Garuda (`pacman`)

1. Sync packages and install Rust, `base-devel`, `git`, and `curl`:

```sh
sudo pacman -Syu --needed rust git curl base-devel
# Optional clipboard helpers:
sudo pacman -S --needed xclip wl-clipboard
```

2. Arch ships current `rust` cleanly. If you already manage toolchains with `rustup`, keep `rustup` and install `rustup toolchain install stable` instead of the `rust` package.

### Alpine Linux and postmarketOS (`musl`, `apk`)

Peridot CLI links dynamically or statically cleanly on `musl` libc (`termios` / `poll` FFI works identically on `musl`).

1. Install the `apk` build prerequisites:

```sh
apk update
apk add rust cargo git curl build-base
# Optional clipboard helpers on desktop/Wayland/X11:
apk add xclip wl-clipboard
```

2. Run `rustc --version`. If you are on an older Alpine edge branch and want `rustup` on `musl`, `apk add rustup && rustup-init -y` also works.
3. Build and install with `sh ./scripts/install.sh` (uses `cargo build --release --workspace`).

### openSUSE Tumbleweed and Leap (`zypper`)

1. Install Rust, C compiler, `git`, and `curl`:

```sh
sudo zypper refresh
sudo zypper install -y cargo rust git curl gcc
# Optional clipboard helpers:
sudo zypper install -y xclip wl-clipboard
```

2. On openSUSE Leap, verify `rustc --version >= 1.77.0`. If older, install `rustup` instead of the distribution `rust` package.

### Void Linux (`xbps`)

```sh
sudo xbps-install -Syu
sudo xbps-install -y rust cargo git curl base-devel
# Optional clipboard helpers:
sudo xbps-install -y xclip wl-clipboard
```

Both `glibc` and `musl` Void flavors are supported without extra crates or patches.

### Gentoo Linux (`emerge`)

Ensure `dev-lang/rust` (or `dev-lang/rust-bin`), `dev-vcs/git`, and `net-misc/curl` are emerged:

```sh
sudo emerge --ask dev-lang/rust dev-vcs/git net-misc/curl
```

Optional clipboard support: `x11-misc/xclip` or `gui-apps/wl-clipboard`.

### NixOS (`nix-shell` / `nix develop`)

Because NixOS avoids global FHS paths, enter a temporary shell with Rust and C tooling before running the installer:

```sh
nix-shell -p cargo rustc git curl gcc
```

Inside that shell:

```sh
git clone https://github.com/uncoalesced/PeridotCLI.git
cd PeridotCLI
sh ./scripts/install.sh
```

To expose `wl-copy`/`xclip` cleanly inside Wayland or X11 sessions, include `wl-clipboard` or `xclip` in `environment.systemPackages` or `home.packages`.

### Windows Subsystem for Linux (WSL2)

Inside Ubuntu/Debian/Arch/Alpine under WSL2:

1. Follow your distro's package steps above inside the WSL terminal.
2. Keep repositories inside the Linux filesystem (for example `~/src/...`) when compiling and running `pmem` / `cargo` so builds stay fast and avoid cross-filesystem `9P` overhead.
3. Install `wslu` or `wl-clipboard` (WSLg provides Wayland clipboard bridge on Windows 11) if you want `Ctrl+V` / `Ctrl+C` shared with Windows.

---

## Build and Install

### Option A: One-Line Remote Install

```sh
curl -fsSL https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts/install.sh | sh
```

### Option B: Local Clone + Full Test Run

```sh
git clone https://github.com/uncoalesced/PeridotCLI.git
cd PeridotCLI
cargo test --workspace
sh ./scripts/install.sh
```

What `scripts/install.sh` does:

1. Compiles `target/release/peridot` and `target/release/pmem-mcp` offline (`cargo build --release --workspace`).
2. Installs `peridot`, `prdt` (short alias), and `pmem-mcp` into `~/.prdt/bin` (or `$PERIDOT_HOME/bin`).
3. Copies all `11` bundled `SKILL.md` modules into `~/.prdt/skills/`.
4. Prints zero-telemetry confirmation without storing any shell secrets.

---

## Configure Your Shell `PATH`

Add `~/.prdt/bin` to your active shell profile and reload it:

### Bash (`~/.bashrc` or `~/.profile`)

```sh
echo 'export PATH="$HOME/.prdt/bin:$PATH"' >> ~/.bashrc
. ~/.bashrc
```

### Zsh (`~/.zshrc`)

```sh
echo 'export PATH="$HOME/.prdt/bin:$PATH"' >> ~/.zshrc
. ~/.zshrc
```

### Fish (`~/.config/fish/config.fish`)

```fish
fish_add_path "$HOME/.prdt/bin"
```

### POSIX `sh` / Dash / Ash (`~/.profile`)

```sh
echo 'export PATH="$HOME/.prdt/bin:$PATH"' >> ~/.profile
. ~/.profile
```

Verify installation:

```sh
which peridot
peridot doctor
```

---

## Optional Local GPU Inference (`llama-server`)

To run models 100% locally with zero internet access:

1. Build `llama.cpp` (`llama-server`) for your GPU backend (CUDA for NVIDIA, HIP/ROCm for AMD, Vulkan, or CPU):
   - Place the compiled `llama-server` binary at `~/.prdt/bin/llama-server` or anywhere on `PATH` (or set `engine.llama_bin` in `~/.prdt/config.toml`).
2. Put a `.gguf` model inside `~/.prdt/models/`.
3. Lock Peridot CLI into strict offline mode (`~/.prdt/config.toml`):

```toml
[cloud]
enabled = false

[defaults]
provider = "llama-server"
mode = "workspace-write"

[learning]
write_approval = true
```

If you connect cloud APIs (`nim`, `anthropic`, `openai`, `gemini`), `peridot setup` sets variables for your current process and prints the `export NVIDIA_API_KEY=...` line so keys never hit disk inside `config.toml`.

---

## First Launch & Verification

```sh
cd /path/to/your/project
peridot
```

- When opening any directory outside your home folder (`$HOME`) interactively for the first time, Peridot pauses with a folder-trust prompt (`Yes, I trust this folder` / `No, exit`) before loading repo `AGENTS.md`, skills, or starting tools.
- When `pmem` initializes `.peridot/` inside a project for the first time, it appends `.peridot/` to the end of `.gitignore` once and leaves a `.gitignore_done` marker so `.gitignore` is never touched repeatedly.
- Check health and paths at any time:

```sh
peridot doctor
```

---

## Troubleshooting

- **Missing linker `cc` during `cargo build`:** Install `build-essential` (Debian/Ubuntu), `gcc` (Fedora/openSUSE), `base-devel` (Arch/Void), or `build-base` (Alpine).
- **Cursor / `Ctrl+C` / key echo glitch after an unclean kill (`SIGKILL`):** Run `reset` or `stty sane` in your terminal to restore canonical mode. Normal `peridot` exits and panics restore `termios` automatically via `RawModeGuard`.
- **Colors or blinking cursor in screen readers / CI logs:** Export `NO_COLOR=1` and `PERIDOT_NO_BLINK=1` (or set `reduced_motion = true` under `[ui]` in `~/.prdt/config.toml`). See [ACCESSIBILITY.md](../ACCESSIBILITY.md).
- **Clipboard shows `[yank]` internal fallback only:** Install `wl-clipboard` (Wayland) or `xclip`/`xsel` (X11) so Peridot talks to your OS clipboard.
