# Sourced by the two macOS launchers. DXVK counts real presented game frames.
HUD_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
HUD_BIN="$ROOT/performance-hud"
if [ -z "${GENSHIN_HUD:-}" ] && [ -f "$ROOT/hud.off" ]; then
    GENSHIN_HUD=0
fi
if [ "${GENSHIN_HUD:-1}" = 0 ]; then
    unset DXVK_HUD
else
    export DXVK_HUD="${DXVK_HUD:-fps}"
fi

stop_companions() {
    local pid
    for pid in "${HUD_PID:-}" "${GUARD_PID:-}"; do
        [ -n "$pid" ] || continue
        kill "$pid" 2>/dev/null || :
        wait "$pid" 2>/dev/null || :
    done
}

start_companions() {
    trap stop_companions EXIT
    if [[ ${GENSHIN_WINDOW_GUARD:-1} == 1 && ! -f "$ROOT/window-guard.off" ]]; then
        /usr/bin/python3 -B "$HUD_DIR/window_guard.py" "$ROOT" "$WINE" "$1" &
        GUARD_PID=$!
    fi
    [ "${GENSHIN_HUD:-1}" != 0 ] || return 0
    local src="$HUD_DIR/performance_hud.m" tmp
    if [ ! -x "$HUD_BIN" ] || [ "$src" -nt "$HUD_BIN" ]; then
        tmp=$(mktemp "$ROOT/.performance-hud.XXXXXX") || return 1
        if ! /usr/bin/clang -O2 -fobjc-arc -framework Cocoa -framework IOKit "$src" -o "$tmp" ||
           ! mv -f "$tmp" "$HUD_BIN"; then
            rm -f "$tmp"
            echo 'CPU/GPU HUD unavailable; continuing with DXVK HUD only.' >&2
            return 1
        fi
    fi
    "$HUD_BIN" &
    HUD_PID=$!
}
