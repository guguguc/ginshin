# DXVK 1.10.3 reads a Windows file path, not inline DXVK_CONFIG options.
# Prefer explicit user settings and any existing game-local configuration.
if [[ ${GENSHIN_IMMEDIATE:-1} == 1 && ! -f "$ROOT/immediate.off" &&
      -z ${DXVK_CONFIG_FILE:-} && -z ${DXVK_CONFIG:-} &&
      ! -f "${GAME_DIR:-$PWD}/dxvk.conf" ]]; then
    config_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
    if [[ -r "$config_dir/dxvk-immediate.conf" ]]; then
        export DXVK_CONFIG_FILE="Z:$config_dir/dxvk-immediate.conf"
    fi
fi
