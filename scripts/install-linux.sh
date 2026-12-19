#!/usr/bin/env sh
# Engineered by uncoalesced
# Linux installer for Peridot CLI with automatic distro detection (glibc & musl).
# Zero telemetry. Installs peridot, prdt, pmem-mcp, and bundled SKILL.md modules locally.

set -eu

PRDT_HOME="${PERIDOT_HOME:-$HOME/.prdt}"
INSTALL_BIN="$PRDT_HOME/bin"
mkdir -p "$PRDT_HOME/bin" "$PRDT_HOME/skills" "$PRDT_HOME/plugins" "$PRDT_HOME/themes" "$PRDT_HOME/memory" "$PRDT_HOME/memories" "$PRDT_HOME/sessions" "$PRDT_HOME/tmp"

install_deps_hint() {
  DISTRO="unknown"
  if [ -r /etc/os-release ]; then
    . /etc/os-release
    DISTRO="${ID:-unknown}"
  fi
  echo "[peridot] Missing tool: $1 (detected distro: $DISTRO)" >&2
  case "$DISTRO" in
    ubuntu|debian|pop|linuxmint)
      echo "  Run: sudo apt-get update && sudo apt-get install -y cargo rustc git curl build-essential" >&2
      ;;
    fedora|rhel|centos|rocky|almalinux)
      echo "  Run: sudo dnf install -y cargo rust git curl gcc" >&2
      ;;
    arch|manjaro|endeavouros)
      echo "  Run: sudo pacman -S --needed rust git curl base-devel" >&2
      ;;
    alpine)
      echo "  Run: sudo apk add rust cargo git curl build-base" >&2
      ;;
    opensuse*|sles)
      echo "  Run: sudo zypper install -y cargo rust git curl gcc" >&2
      ;;
    nixos)
      echo "  Run: nix-shell -p cargo rustc git curl gcc" >&2
      ;;
    *)
      echo "  Install Rust 1.77+ (https://rustup.rs), git, curl, and a C linker." >&2
      ;;
  esac
  exit 1
}

command -v cargo >/dev/null 2>&1 || install_deps_hint "cargo (Rust 1.77+)"
command -v curl >/dev/null 2>&1 || install_deps_hint "curl"
command -v git >/dev/null 2>&1 || install_deps_hint "git"

copy_skills() {
  src="$1"
  if [ -d "$src" ]; then
    for d in "$src"/*; do
      if [ -f "$d/SKILL.md" ]; then
        name=$(basename "$d")
        mkdir -p "$PRDT_HOME/skills/$name"
        cp "$d/SKILL.md" "$PRDT_HOME/skills/$name/SKILL.md"
      fi
    done
  fi
}

SRC_DIR="$PRDT_HOME/tmp/PeridotCLI-src"
rm -rf "$SRC_DIR"
git clone --depth 1 "https://github.com/uncoalesced/PeridotCLI.git" "$SRC_DIR"
(
  cd "$SRC_DIR"
  cargo build --release --workspace --locked
  cp target/release/peridot "$INSTALL_BIN/peridot"
  cp target/release/peridot "$INSTALL_BIN/prdt"
  cp target/release/pmem-mcp "$INSTALL_BIN/pmem-mcp"
  chmod +x "$INSTALL_BIN/peridot" "$INSTALL_BIN/prdt" "$INSTALL_BIN/pmem-mcp"
  copy_skills "$SRC_DIR/skills"
)
rm -rf "$SRC_DIR"

echo "[peridot] Installed peridot, prdt, pmem-mcp -> $INSTALL_BIN"
case ":${PATH:-}:" in
  *":$INSTALL_BIN:"*) ;;
  *)
    echo "[peridot] Add to ~/.bashrc or ~/.zshrc: export PATH=\"$INSTALL_BIN:\$PATH\""
    ;;
esac
echo "[peridot] Next: peridot onboarding  (or: peridot setup)"
