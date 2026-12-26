#!/usr/bin/env python3
"""Create a user-local CN launcher app; no runtime or game files are bundled."""
from __future__ import annotations

import argparse
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile

from game_icon import create_game_icon


APPLESCRIPT = '''on run
    set resourceDir to POSIX path of (path to resource "launch-cn.sh")
    try
        do shell script "/bin/bash " & quoted form of resourceDir
    on error messageText number errorNumber
        display alert "原神国服启动失败" message ("退出码：" & errorNumber & return & "日志：~/Library/Logs/GenshinSpritzCN/launcher.log" & return & messageText) as critical
    end try
end run
'''

LAUNCHER = '''#!/bin/bash
set -u
export PATH="/usr/bin:/bin:/usr/sbin:/sbin"
RESOURCE_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
LOG_DIR="$HOME/Library/Logs/GenshinSpritzCN"
mkdir -p "$LOG_DIR" || exit 1
LOG="$LOG_DIR/launcher.log"
if [ -f "$LOG" ] && [ "$(stat -f%z "$LOG")" -gt 10485760 ]; then
    mv -f "$LOG" "$LOG.previous" || exit 1
fi
{
    echo
    echo "===== $(date '+%Y-%m-%dT%H:%M:%S%z') 原神国服.app ====="
    echo "Resources=$RESOURCE_DIR"
    echo "App log=$LOG"
    /bin/bash "$RESOURCE_DIR/@ENTRY@" "$@"
    rc=$?
    echo "===== $(date '+%Y-%m-%dT%H:%M:%S%z') launcher exit=$rc ====="
    exit "$rc"
} 2>&1 | tee -a "$LOG"
exit "${PIPESTATUS[0]}"
'''


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--ssd", action="store_true", help="build the separate App SSD cache launcher")
    parser.add_argument("--game-exe", type=Path,
                        default=Path('/Volumes/data/gs-cn/Genshin Impact Game/YuanShen.exe'))
    parser.add_argument("--update-icon", action="store_true",
                        help="update only the icon and signature of an existing CN application")
    args = parser.parse_args()
    name = "原神国服 SSD" if args.ssd else "原神国服"
    identifier = "local.ginshin.spritz.cn" + (".ssd" if args.ssd else "")
    output = (args.output or Path.home() / "Applications" / f"{name}.app").expanduser().absolute()
    if args.update_icon:
        info = output / "Contents/Info.plist"
        with info.open("rb") as handle:
            metadata = plistlib.load(handle)
        if metadata.get("CFBundleIdentifier") != identifier:
            parser.error("refusing to update an unrelated application")
        with tempfile.TemporaryDirectory(prefix="genshin-icon-", dir=output.parent) as temp:
            icon = create_game_icon(args.game_exe, Path(temp))
            shutil.copy2(icon, output / "Contents/Resources/genshin.icns")
        metadata["CFBundleIconFile"] = "genshin.icns"
        with info.open("wb") as handle:
            plistlib.dump(metadata, handle)
        subprocess.run(["/usr/bin/codesign", "--force", "--sign", "-", str(output)], check=True)
        output.touch()
        print(f"Updated game icon: {output}")
        return
    if output.exists() or output.is_symlink():
        parser.error(f"refusing to overwrite existing application: {output}")
    source = Path(__file__).resolve().parent / "genshin-spritz-cn.sh"
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="genshin-cn-app-", dir=output.parent) as temp:
        work = Path(temp)
        script = work / "main.applescript"
        script.write_text(APPLESCRIPT.replace('原神国服', name))
        bundle = work / output.name
        subprocess.run(["/usr/bin/osacompile", "-o", str(bundle), str(script)], check=True)
        resources = bundle / "Contents/Resources"
        icon = create_game_icon(args.game_exe, work)
        shutil.copy2(icon, resources / "genshin.icns")
        shutil.copy2(source, resources / source.name)
        for helper in ('performance_hud.sh', 'performance_hud.m',
                       'dxvk_present.sh', 'dxvk-immediate.conf', 'window_guard.py', 'window_guard.c'):
            shutil.copy2(source.parent / helper, resources / helper)
        entry = source.name
        if args.ssd:
            entry = 'genshin-spritz-cn-ssd.sh'
            for file in (source.parent / entry, source.parent / 'mac_ssd.py',
                         source.parent.parent / 'genshin_ssd.py'):
                shutil.copy2(file, resources / file.name)
            subprocess.run(['/bin/bash', '-n', str(resources / entry)], check=True)
        launcher = resources / "launch-cn.sh"
        launcher.write_text(LAUNCHER.replace('@ENTRY@', entry).replace('原神国服.app', name + '.app'))
        launcher.chmod(0o755)
        (resources / source.name).chmod(0o755)
        for file in (launcher, resources / source.name):
            subprocess.run(["/bin/bash", "-n", str(file)], check=True)
        info = bundle / "Contents/Info.plist"
        with info.open("rb") as handle:
            metadata = plistlib.load(handle)
        metadata.update({"CFBundleIdentifier": identifier,
                         "CFBundleName": name,
                         "CFBundleDisplayName": name,
                         "CFBundleShortVersionString": "1.0",
                         "CFBundleVersion": "1",
                         "CFBundleIconFile": "genshin.icns",
                         "NSHighResolutionCapable": True})
        with info.open("wb") as handle:
            plistlib.dump(metadata, handle)
        subprocess.run(["/usr/bin/codesign", "--force", "--sign", "-", str(bundle)], check=True)
        bundle.rename(output)
    print(f"Created: {output}")
    print("Log: ~/Library/Logs/GenshinSpritzCN/launcher.log")


if __name__ == "__main__":
    main()
