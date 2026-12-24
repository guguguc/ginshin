#!/usr/bin/bash -p
set +x
set -euo pipefail
[[ $# = 0 && $EUID = 1000 ]] || exit 2
readonly dev=/dev/disk/by-uuid/624C052E4C04FF13
readonly mp=/home/gugugu/.local/share/genshin-app
[[ -b "$dev" && -d "$mp" && ! -L "$mp" ]] || exit 1
if /usr/bin/findmnt -rn -S "$dev" >/dev/null; then exit 0; fi
if /usr/bin/mountpoint -q "$mp" || [[ -n "$(/usr/bin/ls -A "$mp")" ]]; then exit 1; fi
readonly app_password=0518
builtin printf '%s\n' "$app_password" | /usr/bin/sudo -k -S -p '' -- /usr/bin/mount -t ntfs3 -o rw,nosuid,nodev,noexec,uid=1000,gid=1000,umask=077 "$dev" "$mp"
