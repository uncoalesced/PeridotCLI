#!/usr/bin/env sh
# Engineered by uncoalesced
# Platform dispatcher for Peridot CLI: routes to install-termux.sh, install-macos.sh, or install-linux.sh.
# Primary: https://uncoalesced.com  |  Fallback: https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts

set -eu

PRIMARY_BASE="https://uncoalesced.com"
FALLBACK_BASE="https://raw.githubusercontent.com/uncoalesced/PeridotCLI/main/scripts"

TARGET="install-linux.sh"
if [ -n "${TERMUX_VERSION:-}" ] || [ -d "/data/data/com.termux/files/usr" ]; then
  TARGET="install-termux.sh"
elif [ "$(uname -s 2>/dev/null || echo Linux)" = "Darwin" ]; then
  TARGET="install-macos.sh"
fi

SCRIPT_DIR=""
if [ -n "${0:-}" ] && [ -f "$0" ]; then
  SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
fi

if [ -n "$SCRIPT_DIR" ] && [ -f "$SCRIPT_DIR/$TARGET" ]; then
  exec sh "$SCRIPT_DIR/$TARGET" "$@"
fi

TMP_SCRIPT="${TMPDIR:-/tmp}/peridot-$TARGET.$$"
trap 'rm -f "$TMP_SCRIPT"' EXIT INT TERM

if curl -fsSL "$PRIMARY_BASE/$TARGET" -o "$TMP_SCRIPT" 2>/dev/null; then
  exec sh "$TMP_SCRIPT" "$@"
fi

echo "[peridot] Primary gateway unavailable; falling back to GitHub raw..." >&2
curl -fsSL "$FALLBACK_BASE/$TARGET" -o "$TMP_SCRIPT"
exec sh "$TMP_SCRIPT" "$@"
