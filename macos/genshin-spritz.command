#!/usr/bin/env bash
set -eu
ROOT="${GENSHIN_MAC_ROOT:-$HOME/.local/share/genshin-spritz-mac}"
LAUNCHER="$ROOT/current/genshin-spritz.sh"
if [ ! -f "$LAUNCHER" ]; then
    LAUNCHER="$ROOT/macos/genshin-spritz.sh"
fi
if [ ! -f "$LAUNCHER" ]; then
    echo "error: no macOS launcher found; see macos/README.md" >&2
    exit 1
fi
exec /bin/bash "$LAUNCHER" "$@"
