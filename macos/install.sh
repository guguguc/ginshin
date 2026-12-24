#!/usr/bin/env bash
# macOS-only entry point; explicit arguments override these local defaults.
set -eu
if [ "$(uname -s)" != Darwin ]; then
    echo "error: this installer is macOS-only" >&2
    exit 1
fi
SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
ROOT="$HOME/.local/share/genshin-spritz-mac"
WINE="$ROOT/wine/bin/wine"
if [ -x "$ROOT/wine-sigsys/bin/wine" ]; then
    WINE="$ROOT/wine-sigsys/bin/wine"
fi
OPTIONS=(--wine "$WINE" --install-dir "$ROOT/macos" --dxvk-source macos)
if [ -d "$ROOT/toolchain/lib" ]; then
    OPTIONS+=(--native-library-dir "$ROOT/toolchain/lib")
fi
if [ -f /Library/GPUBundles/nvmtl/nvk_icd.json ]; then
    OPTIONS+=(--vulkan-icd /Library/GPUBundles/nvmtl/nvk_icd.json
              --native-library-dir /Library/GPUBundles/nvmtl)
fi
exec python3 "$SCRIPT_DIR/../genshin_spritz_setup.py" "${OPTIONS[@]}" "$@"
