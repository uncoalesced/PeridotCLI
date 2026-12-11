#!/usr/bin/env sh
# Engineered by uncoalesced
# Universal POSIX installer for Peridot CLI: Linux (glibc/musl, all distros), macOS, and Android/Termux.
# Zero telemetry. Installs peridot, prdt, pmem-mcp, and bundled SKILL.md modules locally.

set -eu

PRDT_HOME="${PERIDOT_HOME:-$HOME/.prdt}"
mkdir -p "$PRDT_HOME/bin" "$PRDT_HOME/skills" "$PRDT_HOME/plugins" "$PRDT_HOME/memory" "$PRDT_HOME/memories" "$PRDT_HOME/sessions" "$PRDT_HOME/tmp"

IS_TERMUX=0
if [ -n "${TERMUX_VERSION:-}" ] || [ -d "/data/data/com.termux/files/usr" ]; then
  IS_TERMUX=1
fi

if [ "$IS_TERMUX" -eq 1 ] && [ -n "${PREFIX:-}" ] && [ -d "$PREFIX/bin" ]; then
  INSTALL_BIN="$PREFIX/bin"
else
  INSTALL_BIN="$PRDT_HOME/bin"
fi
mkdir -p "$INSTALL_BIN"

print_missing_dep_help() {
  echo "[peridot] Missing required tool: $1" >&2
  if [ "$IS_TERMUX" -eq 1 ]; then
    echo "  Termux: pkg update && pkg install rust git curl" >&2
  elif command -v apt-get >/dev/null 2>&1; then
    echo "  Debian/Ubuntu: sudo apt-get update && sudo apt-get install -y cargo rustc git curl build-essential" >&2
  elif command -v dnf >/dev/null 2>&1; then
    echo "  Fedora/RHEL: sudo dnf install -y cargo rust git curl gcc" >&2
  elif command -v pacman >/dev/null 2>&1; then
    echo "  Arch/Manjaro: sudo pacman -S --needed rust git curl base-devel" >&2
  elif command -v apk >/dev/null 2>&1; then
    echo "  Alpine: apk add rust cargo git curl build-base" >&2
  elif command -v zypper >/dev/null 2>&1; then
    echo "  openSUSE: sudo zypper install -y cargo rust git curl gcc" >&2
  elif command -v brew >/dev/null 2>&1; then
    echo "  macOS (Homebrew): brew install rust git curl" >&2
  elif command -v nix-shell >/dev/null 2>&1; then
    echo "  NixOS: nix-shell -p cargo rustc git curl gcc" >&2
  else
    echo "  Install Rust 1.77+ (https://rustup.rs), git, and curl." >&2
  fi
  exit 1
}

command -v cargo >/dev/null 2>&1 || print_missing_dep_help "cargo (Rust 1.77+)"
command -v curl >/dev/null 2>&1 || print_missing_dep_help "curl"

copy_skills() {
  src_skills="$1"
  if [ -d "$src_skills" ]; then
    for d in "$src_skills"/*; do
      if [ -f "$d/SKILL.md" ]; then
        name=$(basename "$d")
        mkdir -p "$PRDT_HOME/skills/$name"
        cp "$d/SKILL.md" "$PRDT_HOME/skills/$name/SKILL.md"
      fi
    done
  fi
}

install_from_repo() {
  repo_dir="$1"
  (
    cd "$repo_dir"
    cargo build --release --workspace
    cp target/release/peridot "$INSTALL_BIN/peridot"
    cp target/release/peridot "$INSTALL_BIN/prdt"
    cp target/release/pmem-mcp "$INSTALL_BIN/pmem-mcp"
    chmod +x "$INSTALL_BIN/peridot" "$INSTALL_BIN/prdt" "$INSTALL_BIN/pmem-mcp"
    copy_skills "$repo_dir/skills"
  )
}

SCRIPT_DIR=""
if [ -n "${0:-}" ] && [ -f "$0" ]; then
  SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
  CANDIDATE_ROOT=$(dirname -- "$SCRIPT_DIR")
else
  CANDIDATE_ROOT=""
fi

if [ -n "$CANDIDATE_ROOT" ] && [ -f "$CANDIDATE_ROOT/Cargo.toml" ] && [ -d "$CANDIDATE_ROOT/crates/pcli" ]; then
  echo "[peridot] Building from local repo: $CANDIDATE_ROOT"
  install_from_repo "$CANDIDATE_ROOT"
else
  command -v git >/dev/null 2>&1 || print_missing_dep_help "git"
  SRC_DIR="$PRDT_HOME/tmp/PeridotCLI-src"
  rm -rf "$SRC_DIR"
  git clone --depth 1 "https://github.com/uncoalesced/PeridotCLI.git" "$SRC_DIR"
  install_from_repo "$SRC_DIR"
  rm -rf "$SRC_DIR"
fi

echo "[peridot] Installed peridot, prdt, pmem-mcp -> $INSTALL_BIN"
echo "[peridot] Home directory: $PRDT_HOME"
case ":${PATH:-}:" in
  *":$INSTALL_BIN:"*)
    echo "[peridot] $INSTALL_BIN is already on PATH."
    ;;
  *)
    if [ "$(uname -s 2>/dev/null || echo Linux)" = "Darwin" ]; then
      echo "[peridot] Add to ~/.zshrc: export PATH=\"$INSTALL_BIN:\$PATH\""
    else
      echo "[peridot] Add to ~/.bashrc or ~/.profile: export PATH=\"$INSTALL_BIN:\$PATH\""
    fi
    ;;
esac
echo "[peridot] Zero telemetry. Everything stays on-device. Run 'peridot setup' or 'peridot doctor'."
