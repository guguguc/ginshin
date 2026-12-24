#!/usr/bin/env bash
# CN SSD test launcher. Never reuse the international cache.
exec python3 -B "$(dirname -- "${BASH_SOURCE[0]}")/genshin_ssd.py" cn "$@"
