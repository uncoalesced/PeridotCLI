#!/usr/bin/env sh
# Engineered by uncoalesced
# Android Termux installer for Peridot CLI (installs into $PREFIX/bin).
# Zero telemetry. Uses Termux pkg mirrors cleanly.

set -eu

PRDT_HOME="${PERIDOT_HOME:-$HOME/.prdt}"
INSTALL_BIN="${PREFIX:-$PRDT_HOME}/bin"
mkdir -p "$PRDT_HOME/skills" "$PRDT_HOME/plugins" "$PRDT_HOME/themes" "$PRDT_HOME/memory" "$PRDT_HOME/memories" "$PRDT_HOME/sessions" "$PRDT_HOME/tmp" "$INSTALL_BIN"

if ! command -v pkg >/dev/null 2>&1; then
  echo "[peridot] Not inside Termux? Use install-linux.sh on standard Linux." >&2
fi

if ! command -v cargo >/dev/null 2>&1 || ! command -v git >/dev/null 2>&1 || ! command -v curl >/dev/null 2>&1; then
  echo "[peridot] Installing Termux dependencies (rust, git, curl, termux-api)..."
  pkg update -y && pkg install -y rust git curl termux-api
fi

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
echo "[peridot] Zero telemetry. Next: peridot onboarding  (or: peridot setup)"
