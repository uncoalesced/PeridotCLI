#!/usr/bin/env sh
# Engineered by uncoalesced
# Android / Termux quick-start demo for Peridot CLI (100% on-device, zero telemetry).
# Works both inside real Android Termux and in a simulated POSIX shell with TERMUX_VERSION=1.

set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
REPO_ROOT=$(dirname -- "$SCRIPT_DIR")

export TERMUX_VERSION="${TERMUX_VERSION:-0.118.1}"
export PREFIX="${PREFIX:-/tmp/peridot-termux-prefix}"
export PERIDOT_HOME="${PERIDOT_HOME:-$HOME/.prdt-termux-demo}"
export NO_COLOR="${NO_COLOR:-1}"
export PERIDOT_NO_BLINK="${PERIDOT_NO_BLINK:-1}"

mkdir -p "$PREFIX/bin" "$PERIDOT_HOME/memories" "$PERIDOT_HOME/skills" "$PERIDOT_HOME/sessions" "$PERIDOT_HOME/tmp"

echo "=== Peridot CLI Android / Termux Demo ==="
echo "PREFIX       : $PREFIX"
echo "PERIDOT_HOME : $PERIDOT_HOME"

if command -v cargo >/dev/null 2>&1; then
  sh "$REPO_ROOT/scripts/install.sh"
  export PATH="$PREFIX/bin:$PATH"

  cat > "$PERIDOT_HOME/config.toml" << 'EOF'
[cloud]
enabled = false

[defaults]
provider = "llama-server"
mode = "workspace-write"

[ui]
theme = "peridot"
reduced_motion = true

[learning]
write_approval = true
EOF

  echo "--- Running peridot doctor (offline + zero telemetry) ---"
  "$PREFIX/bin/peridot" doctor

  echo "--- Running peridot memory status inside repo ---"
  "$PREFIX/bin/peridot" memory --cd "$REPO_ROOT" status || true

  echo "--- Running non-interactive TUI smoke check ---"
  printf "/help\n/skills\nexit\n" | "$PREFIX/bin/peridot" --provider llama-server --cd "$REPO_ROOT"
else
  echo "[demo] Rust toolchain (cargo) not found in PATH."
  echo "[demo] On Android Termux, install prerequisites with:"
  echo "  pkg update && pkg upgrade -y"
  echo "  pkg install -y rust git curl termux-api"
  echo "  sh \"$REPO_ROOT/scripts/install.sh\""
  echo "[demo] Syntax-checking POSIX scripts..."
  sh -n "$REPO_ROOT/scripts/install.sh" "$REPO_ROOT/scripts/termux-demo.sh"
  echo "[demo] POSIX script syntax OK."
fi
