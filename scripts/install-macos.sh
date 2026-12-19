#!/usr/bin/env sh
# Engineered by uncoalesced
# macOS installer for Peridot CLI (Apple Silicon & Intel).
# Zero telemetry. Checks Xcode CLT, Homebrew/Rust, builds offline, configures PATH hint.

set -eu

PRDT_HOME="${PERIDOT_HOME:-$HOME/.prdt}"
INSTALL_BIN="$PRDT_HOME/bin"
mkdir -p "$PRDT_HOME/bin" "$PRDT_HOME/skills" "$PRDT_HOME/plugins" "$PRDT_HOME/themes" "$PRDT_HOME/memory" "$PRDT_HOME/memories" "$PRDT_HOME/sessions" "$PRDT_HOME/tmp"

if ! xcode-select -p >/dev/null 2>&1; then
  echo "[peridot] Xcode Command Line Tools missing." >&2
  echo "  Run: xcode-select --install" >&2
  exit 1
fi

if ! command -v cargo >/dev/null 2>&1; then
  echo "[peridot] Rust (cargo) missing." >&2
  if command -v brew >/dev/null 2>&1; then
    echo "  Run: brew install rust git curl" >&2
  else
    echo "  Run: curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
  fi
  exit 1
fi

command -v git >/dev/null 2>&1 || { echo "[peridot] git missing (run: xcode-select --install)" >&2; exit 1; }
command -v curl >/dev/null 2>&1 || { echo "[peridot] curl missing" >&2; exit 1; }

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

if ! command -v pngpaste >/dev/null 2>&1; then
  echo "[peridot] Tip: install optional clipboard image helper: brew install pngpaste"
fi
echo "[peridot] Installed peridot, prdt, pmem-mcp -> $INSTALL_BIN"
case ":${PATH:-}:" in
  *":$INSTALL_BIN:"*) ;;
  *)
    echo "[peridot] Add to ~/.zshrc: export PATH=\"\$HOME/.prdt/bin:\$PATH\""
    ;;
esac
echo "[peridot] macOS shortcuts: Cmd+V text, Option+V image, Shift+Tab mode. Next: peridot onboarding"
