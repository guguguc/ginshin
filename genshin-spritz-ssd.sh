#!/usr/bin/env bash
# International SSD test launcher. The original script remains the Wine entry point.
exec python3 -B "$(dirname -- "${BASH_SOURCE[0]}")/genshin_ssd.py" os "$@"
