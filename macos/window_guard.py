"""Watch only new DXVK log data; normal frames do not launch a Wine helper."""
from pathlib import Path
import os
import re
import subprocess
import sys
import tempfile
import time


def build(root, wine):
    source = Path(__file__).with_suffix('.c')
    exe = root / 'window-guard.exe'
    if exe.is_file() and exe.stat().st_mtime >= source.stat().st_mtime:
        return exe
    llvm = root / 'toolchain/llvm/bin'
    include = wine.parent.parent / 'include/wine'
    libs = wine.parent.parent / 'lib/wine/x86_64-windows'
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        obj = Path(tmp) / 'guard.obj'
        out = Path(tmp) / exe.name
        subprocess.run([llvm / 'clang', '--target=x86_64-windows', '-D__WINE_PE_BUILD',
                        '-I', include / 'windows', '-I', include / 'msvcrt', '-O2',
                        '-fno-stack-protector', '-c', source, '-o', obj], check=True)
        subprocess.run([llvm / 'lld-link', '/entry:entry', '/subsystem:console', '/nodefaultlib',
                        '/out:' + str(out), obj, libs / 'libkernel32.a', libs / 'libuser32.a'], check=True)
        out.replace(exe)
    return exe


def watch(root, wine, game):
    log = Path(os.environ['DXVK_LOG_PATH']) / (game + '_d3d11.log')
    parent = os.getppid()
    pos = log.stat().st_size if log.exists() else 0
    previous = None
    cooldown = 0
    while os.getppid() == parent:
        time.sleep(1)
        try:
            size = log.stat().st_size
            if size <= pos or time.monotonic() < cooldown:
                previous = None
                pos = size
                continue
            with log.open('rb') as stream:
                stream.seek(max(pos, size - 32768))
                data = stream.read(size - stream.tell())
            pos = size
        except FileNotFoundError:
            previous, pos = None, 0
            continue
        sizes = re.findall(rb'Buffer size:\s+(\d{3,5})x(\d{3,5})\s*$', data, re.M)
        current = sizes[-1] if len(sizes) >= 8 and len(set(sizes)) == 1 else None
        if not current or current != previous:
            previous = current
            continue
        width, height = (n.decode('ascii') for n in current)
        env = dict(os.environ, GS_BUFFER_WIDTH=width, GS_BUFFER_HEIGHT=height,
                   GS_CN=str(int(game == 'YuanShen')), WINEDEBUG='-all')
        for key in ('WINE_ENABLE_STEAM_STUB', 'DXVK_HUD', 'WINEDLLOVERRIDES'):
            env.pop(key, None)
        exe = build(root, wine)
        if os.getppid() != parent or (root / 'window-guard.off').exists():
            return
        result = subprocess.run([wine, exe], cwd=root, env=env, timeout=8)
        print(f'Window guard: target={width}x{height} status={result.returncode}', flush=True)
        previous, cooldown = None, time.monotonic() + 30


if __name__ == '__main__':
    try:
        watch(Path(sys.argv[1]), Path(sys.argv[2]), sys.argv[3])
    except (OSError, subprocess.SubprocessError) as exc:
        print(f'Window guard unavailable: {exc}', file=sys.stderr)
