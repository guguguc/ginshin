#!/bin/bash
base="$HOME/.local/share/genshin-spritz-mac"
if [[ -z ${GENSHIN_MAC_ROOT:-} && -L "$base/cn-ssd-default" ]]; then
    profile=$(cd -P -- "$base/cn-ssd-default" && pwd) || exit 1
    if [[ ! -d "$profile/current/prefix" || ! "$profile/ssd-cn.log" -ef "$base/ssd-cn.log" ]]; then
        echo "国服 SSD 环境或共享锁无效：$profile" >&2
        exit 1
    fi
    export GENSHIN_MAC_ROOT="$profile"
    export DXVK_STATE_CACHE_PATH="${DXVK_STATE_CACHE_PATH:-Z:$profile/current}"
    export DXVK_HUD="${DXVK_HUD:-fps,compiler}"
    [[ -f "$base/hud.off" ]] && export GENSHIN_HUD="${GENSHIN_HUD:-0}"
    [[ -f "$base/window-guard.off" ]] && export GENSHIN_WINDOW_GUARD="${GENSHIN_WINDOW_GUARD:-0}"
    [[ -f "$base/immediate.off" ]] && export GENSHIN_IMMEDIATE=0
fi
exec /usr/bin/python3 -B "$(dirname -- "${BASH_SOURCE[0]}")/mac_ssd.py" cn "$@"
