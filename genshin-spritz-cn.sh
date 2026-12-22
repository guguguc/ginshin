#!/usr/bin/env bash
# YuanShen (CN) launcher using the existing Spritz-Wine + DXVK prefix.
# Optional: GENSHIN_DRY_RUN=1 to print the setup without starting the game.
# Optional: GENSHIN_LOG_LOADDLL=1 to add Wine DLL loading lines.
# Optional: GENSHIN_MANGOHUD=0 to disable the MangoHud overlay.

set -u

unset SteamGameId SteamAppId SteamOS
unset STEAM_COMPAT_APP_ID STEAM_COMPAT_DATA_PATH STEAM_COMPAT_INSTALL_PATH
unset STEAM_COMPAT_CLIENT_INSTALL_PATH STEAM_COMPAT_TOOL_PATHS
unset STEAM_COMPAT_LIBRARY_PATHS STEAM_COMPAT_SHADER_PATH STEAM_COMPAT_CONFIG
unset PROTON_LOG PROTONFIXES_DISABLE

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
INSTALL_DIR="$SCRIPT_DIR/genshin-spritz"
export WINEPREFIX="$INSTALL_DIR/prefix"
export WINEARCH="win64"
export WINE_ENABLE_STEAM_STUB="1"
export WINE_ENABLE_TIMEOUT_FIX="1"
export WINEDLLOVERRIDES="d3d11,dxgi,d3d10core=n,b"

WINE="$INSTALL_DIR/wine/bin/wine"
GAME_DIR='/mnt/gs-cn/Genshin Impact Game'
GAME='G:\gs-cn\Genshin Impact Game\YuanShen.exe'
LOG="$INSTALL_DIR/genshin-spritz-cn.log"

if [ ! -x "$WINE" ]; then
    echo "error: Wine not found or not executable: $WINE" >&2
    exit 1
fi
if [ ! -f "$GAME_DIR/YuanShen.exe" ]; then
    echo "error: game executable not found: $GAME_DIR/YuanShen.exe" >&2
    exit 1
fi

mkdir -p "$(dirname "$LOG")"
if [ -f "$LOG" ] && [ "$(stat -c%s "$LOG")" -gt 52428800 ]; then
    mv -f "$LOG" "$LOG.old"
fi

if [ "${GENSHIN_LOG_LOADDLL:-0}" = "1" ]; then
    export WINEDEBUG="+loaddll"
elif [ -z "${WINEDEBUG:-}" ]; then
    export WINEDEBUG="err+all"
fi

MANGOHUD_WRAP=()
if [ "${GENSHIN_MANGOHUD:-1}" = "1" ] && command -v mangohud >/dev/null 2>&1; then
    MANGOHUD_WRAP=(mangohud)
    export MANGOHUD=1
    if [ -f "$HOME/.config/MangoHud/MangoHud.conf" ]; then
        export MANGOHUD_CONFIGFILE="$HOME/.config/MangoHud/MangoHud.conf"
    fi
fi

{
    echo
    echo "===== $(date -Is) start pid=$$ ====="
    echo "script=$0"
    echo "WINEPREFIX=$WINEPREFIX"
    echo "WINE=$WINE"
    echo "WINE_ENABLE_STEAM_STUB=$WINE_ENABLE_STEAM_STUB"
    echo "WINE_ENABLE_TIMEOUT_FIX=$WINE_ENABLE_TIMEOUT_FIX"
    echo "WINEDLLOVERRIDES=$WINEDLLOVERRIDES"
    echo "WINEDEBUG=$WINEDEBUG"
    echo "mangohud=${MANGOHUD_WRAP[*]:-disabled}"
    echo "game_dir=$GAME_DIR"
    echo "command=$WINE $GAME $*"

    if [ "${GENSHIN_DRY_RUN:-0}" = "1" ]; then
        echo "dry run: not launching"
        echo "===== $(date -Is) dry-run end ====="
        exit 0
    fi

    cd -- "$GAME_DIR" || exit 1
    "${MANGOHUD_WRAP[@]}" "$WINE" "$GAME" "$@"
    rc=$?
    echo "===== $(date -Is) exit rc=$rc ====="
    exit "$rc"
} 2>&1 | tee -a "$LOG"

exit "${PIPESTATUS[0]}"
