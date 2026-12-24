#!/usr/bin/env bash
# Force-stop Genshin Impact launched through genshin-spritz.sh.
#
# Why this exists:
#   Closing the game window (or killing only GenshinImpact.exe) can leave
#   wineserver / explorer.exe / services.exe behind.  Their hidden X11
#   InputOnly window keeps an Xwayland pointer grab, so the mouse cursor
#   disappears system-wide until reboot.
#
# This script kills the whole Wine session:
#   - every process using this WINEPREFIX
#   - GenshinImpact.exe / steam.exe launch stubs for this game
#   - the bundled wineserver
#
# Usage:
#   ./genshin-spritz-kill.sh              # kill the game if running
#   ./genshin-spritz-kill.sh --dry-run    # only list what would be killed
#   ./genshin-spritz-kill.sh -h
#
# Environment overrides:
#   GENSHIN_SPRITZ_DIR  install directory (default: ./genshin-spritz)
#   WINEPREFIX          Wine prefix (default: <install>/prefix)
#   WINESERVER          wineserver binary (default: <install>/wine/bin/wineserver)
#   GAME_EXE            Linux path to the game exe
#   GAME_WIN_EXE        Windows path to the game exe

set -u

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
INSTALL_DIR=${GENSHIN_SPRITZ_DIR:-"$SCRIPT_DIR/genshin-spritz"}
export WINEPREFIX=${WINEPREFIX:-"$INSTALL_DIR/prefix"}
WINESERVER=${WINESERVER:-"$INSTALL_DIR/wine/bin/wineserver"}
GAME_EXE=${GAME_EXE:-"/mnt/gs/GenshinImpact.exe"}
GAME_WIN_EXE=${GAME_WIN_EXE:-'G:\gs\GenshinImpact.exe'}
GAME_WIN_EXE_FWD=${GAME_WIN_EXE//\\//}

DRY_RUN=0

usage() {
    cat <<'EOF'
Force-stop Genshin Impact launched through genshin-spritz.sh.

Why this exists:
  Closing the game window (or killing only GenshinImpact.exe) can leave
  wineserver / explorer.exe / services.exe behind.  Their hidden X11
  InputOnly window keeps an Xwayland pointer grab, so the mouse cursor
  disappears system-wide until reboot.

This script kills the whole Wine session:
  - every process using this WINEPREFIX
  - GenshinImpact.exe / steam.exe launch stubs for this game
  - the bundled wineserver

Usage:
  ./genshin-spritz-kill.sh              # kill the game if running
  ./genshin-spritz-kill.sh --dry-run    # only list what would be killed
  ./genshin-spritz-kill.sh -h

Environment overrides:
  GENSHIN_SPRITZ_DIR  install directory (default: ./genshin-spritz)
  WINEPREFIX          Wine prefix (default: <install>/prefix)
  WINESERVER          wineserver binary (default: <install>/wine/bin/wineserver)
  GAME_EXE            Linux path to the game exe
  GAME_WIN_EXE        Windows path to the game exe
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        -n|--dry-run) DRY_RUN=1 ;;
        -h|--help) usage; exit 0 ;;
        *)
            echo "unknown argument: $1" >&2
            echo "try: $0 --help" >&2
            exit 2
            ;;
    esac
    shift
done

if [ ! -x "$WINESERVER" ]; then
    echo "error: wineserver not found or not executable: $WINESERVER" >&2
    exit 1
fi

# Never kill this script or its parent shells.
declare -A SKIP=()
pid=$$
while [ "$pid" -gt 1 ] 2>/dev/null; do
    SKIP[$pid]=1
    pid=$(awk '/^PPid:/{print $2}' "/proc/$pid/status" 2>/dev/null)
    [ -n "${pid:-}" ] || break
done

PIDS=()
declare -A SEEN=()
add_pid() {
    local p=$1
    [ -n "$p" ] || return
    [ -n "${SKIP[$p]:-}" ] && return
    [ -n "${SEEN[$p]:-}" ] && return
    SEEN[$p]=1
    PIDS+=("$p")
}

# Match:
#   1. any process carrying this exact WINEPREFIX (game, explorer, services,
#      wineserver, launch shell, tee, ...)
#   2. orphaned GenshinImpact.exe processes from this install (in case their
#      environment is unreadable)
for d in /proc/[0-9]*; do
    p=${d#/proc/}
    [ -d "$d" ] || continue

    env=$(cat "$d/environ" 2>/dev/null | tr '\0' '\n') || env=
    if [ -n "$env" ] \
            && printf '%s\n' "$env" | grep -qxF "WINEPREFIX=$WINEPREFIX"; then
        add_pid "$p"
        continue
    fi

    cmd=$(cat "$d/cmdline" 2>/dev/null | tr '\0' ' ') || continue
    case "$cmd" in
        *"$GAME_EXE"*|*"$GAME_WIN_EXE"*|*"$GAME_WIN_EXE_FWD"*)
            add_pid "$p"
            ;;
    esac
done

if [ ${#PIDS[@]} -eq 0 ]; then
    echo "no Genshin/Wine processes found for: $WINEPREFIX"
    exit 0
fi

echo "WINEPREFIX: $WINEPREFIX"
echo "found ${#PIDS[@]} process(es):"
ps -o pid,ppid,etime,stat,args -p "$(IFS=,; echo "${PIDS[*]}")" || true

if [ "$DRY_RUN" -eq 1 ]; then
    echo "dry run: nothing killed"
    exit 0
fi

# Ask the prefix's wineserver to terminate the session first.
timeout 5 "$WINESERVER" -k 2>/dev/null || true

# SIGTERM for anything that survived (e.g. orphaned processes whose
# wineserver is already gone).
for p in "${PIDS[@]}"; do
    kill -TERM "$p" 2>/dev/null || true
done

# Give them up to 5 seconds to exit.
for _ in $(seq 1 50); do
    alive=0
    for p in "${PIDS[@]}"; do
        kill -0 "$p" 2>/dev/null && alive=1 && break
    done
    [ "$alive" -eq 0 ] && break
    sleep 0.1
done

# SIGKILL the stubborn ones.
KILLED=()
for p in "${PIDS[@]}"; do
    if kill -0 "$p" 2>/dev/null; then
        kill -KILL "$p" 2>/dev/null || true
        KILLED+=("$p")
    fi
done

sleep 0.2

REMAIN=()
for p in "${PIDS[@]}"; do
    kill -0 "$p" 2>/dev/null && REMAIN+=("$p")
done

if [ ${#KILLED[@]} -gt 0 ]; then
    echo "sent SIGKILL to: ${KILLED[*]}"
fi

if [ ${#REMAIN[@]} -gt 0 ]; then
    echo "warning: still alive: ${REMAIN[*]}" >&2
    ps -o pid,ppid,etime,stat,args -p "$(IFS=,; echo "${REMAIN[*]}")" >&2 || true
    exit 1
fi

echo "done: Genshin/Wine session stopped"
