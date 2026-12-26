#!/usr/bin/env bash
# macOS-only copy of ../genshin-spritz-cn.sh, for the CN client.
# Uses the selected Spritz prefix and its already installed DXVK DLLs.
# GENSHIN_DRY_RUN=1 prints the configuration without starting Wine.
set -u

unset SteamGameId SteamAppId SteamOS
unset STEAM_COMPAT_APP_ID STEAM_COMPAT_DATA_PATH STEAM_COMPAT_INSTALL_PATH
unset STEAM_COMPAT_CLIENT_INSTALL_PATH STEAM_COMPAT_TOOL_PATHS
unset STEAM_COMPAT_LIBRARY_PATHS STEAM_COMPAT_SHADER_PATH STEAM_COMPAT_CONFIG
unset PROTON_LOG PROTONFIXES_DISABLE

ROOT="${GENSHIN_MAC_ROOT:-$HOME/.local/share/genshin-spritz-mac}"
INSTALL_DIR="$ROOT/current"
if [ ! -d "$INSTALL_DIR/prefix" ]; then
    INSTALL_DIR="$ROOT/macos"
fi
export WINEPREFIX="$INSTALL_DIR/prefix"
export WINEARCH="win64"
export WINE_ENABLE_STEAM_STUB="1"
export WINE_ENABLE_TIMEOUT_FIX="1"
export WINEDLLOVERRIDES="d3d11,dxgi,d3d10core=n,b"

WINE="$ROOT/wine-sigsys/bin/wine"
if [ ! -x "$WINE" ]; then
    WINE="$ROOT/wine/bin/wine"
fi
GAME_DIR='/Volumes/data/gs-cn/Genshin Impact Game'
LOG="$INSTALL_DIR/genshin-spritz-cn.log"

if [ ! -x "$WINE" ] || [ ! -d "$WINEPREFIX" ]; then
    echo "error: missing macOS Spritz runtime or prefix; see macos/README.md" >&2
    exit 1
fi
if [ ! -f "$GAME_DIR/YuanShen.exe" ]; then
    echo "error: game executable not found: $GAME_DIR/YuanShen.exe" >&2
    exit 1
fi
if [ -n "${GENSHIN_MAC_VIEW:-}" ]; then
    [[ "$GENSHIN_MAC_VIEW" = /* ]] || exit 1
    [[ "${GENSHIN_DRY_RUN:-0}" = 1 || "$GENSHIN_MAC_VIEW/YuanShen.exe" -ef "$GAME_DIR/YuanShen.exe" ]] || exit 1
    GAME_DIR="$GENSHIN_MAC_VIEW"
fi
GAME="Z:${GAME_DIR//\//\\}\\YuanShen.exe"

export DYLD_FALLBACK_LIBRARY_PATH="$ROOT/toolchain/lib:/usr/local/lib:/usr/lib"
if [ -f /Library/GPUBundles/nvmtl/libvulkan.1.dylib ]; then
    export DYLD_FALLBACK_LIBRARY_PATH="/Library/GPUBundles/nvmtl:$DYLD_FALLBACK_LIBRARY_PATH"
    if [[ -z ${VK_DRIVER_FILES:-}${VK_ICD_FILENAMES:-}${VK_ADD_DRIVER_FILES:-} &&
          ! -r ${XDG_DATA_HOME:-$HOME/.local/share}/vulkan/icd.d/nullmoth_nvk_icd.json &&
          ! -r /usr/local/share/vulkan/icd.d/nullmoth_nvk_icd.json &&
          -r /Library/GPUBundles/nvmtl/nvk_icd.json ]]; then
        export VK_DRIVER_FILES=/Library/GPUBundles/nvmtl/nvk_icd.json
    fi
fi
export MESA_SHADER_CACHE_DIR="$INSTALL_DIR/mesa-shader-cache"
export DXVK_LOG_PATH="$INSTALL_DIR"
mkdir -p "$MESA_SHADER_CACHE_DIR"
if [ -f "$LOG" ] && [ "$(stat -f%z "$LOG")" -gt 52428800 ]; then
    mv -f "$LOG" "$LOG.old"
fi
if [ "${GENSHIN_LOG_LOADDLL:-0}" = "1" ]; then
    export WINEDEBUG="+loaddll"
elif [ -z "${WINEDEBUG:-}" ]; then
    export WINEDEBUG="err+all"
fi

. "$(dirname -- "${BASH_SOURCE[0]}")/dxvk_present.sh"
. "$(dirname -- "${BASH_SOURCE[0]}")/performance_hud.sh"
{
    echo
    echo "===== $(date '+%Y-%m-%dT%H:%M:%S%z') start pid=$$ ====="
    echo "script=$0"
    echo "WINEPREFIX=$WINEPREFIX"
    echo "WINE=$WINE"
    echo "Vulkan ICD=${VK_DRIVER_FILES:-${VK_ICD_FILENAMES:-auto}}"
    echo "WINEDLLOVERRIDES=$WINEDLLOVERRIDES"
    echo "game_dir=$GAME_DIR"
    echo "DXVK_CONFIG_FILE=${DXVK_CONFIG_FILE:-default}"
    echo "DXVK_STATE_CACHE_PATH=${DXVK_STATE_CACHE_PATH:-default}"
    echo "GENSHIN_HUD=${GENSHIN_HUD:-1} DXVK_HUD=${DXVK_HUD:-off}"
    printf 'command: '
    printf '%q ' "$WINE" "$GAME" "$@"
    printf '\n'
    if [ "${GENSHIN_DRY_RUN:-0}" = "1" ]; then
        echo "dry run: not launching"
        exit 0
    fi
    cd -- "$GAME_DIR" || exit 1
    start_companions YuanShen
    "$WINE" "$GAME" "$@"
    rc=$?
    echo "===== $(date '+%Y-%m-%dT%H:%M:%S%z') exit rc=$rc ====="
    exit "$rc"
} 2>&1 | tee -a "$LOG"
exit "${PIPESTATUS[0]}"
