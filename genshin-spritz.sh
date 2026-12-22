#!/usr/bin/env bash
# Genshin Impact launcher for Spritz-Wine.
# - Uses Spritz's built-in Steam stub.
# - Uses the DXVK DLLs already installed in the prefix.
# - Clears Twintail's Steam/Proton compatibility environment so Spritz's
#   Steam stub does not crash with SteamGameId=0.
#
# Logs: ~/Repo/genshin-spritz.log
# Optional: GENSHIN_LOG_LOADDLL=1 to add Wine DLL loading lines.
# Optional: GENSHIN_DRY_RUN=1 to print the setup without starting the game.
# Optional: GENSHIN_MANGOHUD=0 to disable the MangoHud overlay.

set -u

unset SteamGameId SteamAppId SteamOS
unset STEAM_COMPAT_APP_ID STEAM_COMPAT_DATA_PATH STEAM_COMPAT_INSTALL_PATH
unset STEAM_COMPAT_CLIENT_INSTALL_PATH STEAM_COMPAT_TOOL_PATHS
unset STEAM_COMPAT_LIBRARY_PATHS STEAM_COMPAT_SHADER_PATH STEAM_COMPAT_CONFIG
unset PROTON_LOG PROTONFIXES_DISABLE

export WINEPREFIX="/home/gugugu/Repo/ginshin/genshin-spritz/prefix"
export WINEARCH="win64"
export WINE_ENABLE_STEAM_STUB="1"
export WINE_ENABLE_TIMEOUT_FIX="1"
export WINEDLLOVERRIDES="d3d11,dxgi,d3d10core=n,b"

WINE="/home/gugugu/Repo/ginshin/genshin-spritz/wine/bin/wine"
GAME='G:\gs\GenshinImpact.exe'
LOG="$HOME/Repo/ginshin/genshin-spritz/genshin-spritz.log"

mkdir -p "$(dirname "$LOG")"
if [ -f "$LOG" ] && [ "$(stat -c%s "$LOG")" -gt 52428800 ]; then
    mv -f "$LOG" "$LOG.old"
fi

# Keep useful Wine errors in the log; don't spam fixmes by default.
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
    echo "command=$WINE $GAME $*"

    if [ "${GENSHIN_DRY_RUN:-0}" = "1" ]; then
        echo "dry run: not launching"
        echo "===== $(date -Is) dry-run end ====="
        exit 0
    fi

    cd /mnt/gs || exit 1
    "${MANGOHUD_WRAP[@]}" "$WINE" "$GAME" "$@"
    rc=$?
    echo "===== $(date -Is) exit rc=$rc ====="
    exit "$rc"
} 2>&1 | tee -a "$LOG"

exit "${PIPESTATUS[0]}"
