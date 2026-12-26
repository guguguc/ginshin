#!/usr/bin/python3 -B
"""Manually end a stuck CN SSD game without stopping other Wine programs."""
import fcntl
import os
from pathlib import Path
import signal
import subprocess
import sys
import time


BASE = Path.home() / '.local/share/genshin-spritz-mac'
PROFILE = BASE / 'cn-ssd-default'
ROOT = PROFILE.resolve(strict=True) if PROFILE.is_symlink() else BASE
GAME = 'Z:' + str(ROOT / 'ssd-view/cn/YuanShen.exe').replace('/', '\\')


def games():
    output = subprocess.check_output(
        ['/bin/ps', '-ww', '-U', str(os.getuid()), '-o', 'pid=,lstart=,comm='],
        text=True, errors='replace', env=dict(os.environ, LC_ALL='C'))
    result = {}
    for line in output.splitlines():
        parts = line.split(None, 6)
        if len(parts) == 7 and parts[6] == GAME:
            result[int(parts[0])] = tuple(parts[1:6])
    return result


def lock_free():
    with (ROOT / 'ssd-cn.log').open('rb') as log:
        try:
            fcntl.flock(log, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return False
        return True


def wait_for(done):
    for _ in range(40):
        if done():
            return True
        time.sleep(0.25)
    return False


def main():
    targets = games()
    if len(targets) != 1:
        print(f'匹配到 {len(targets)} 个国服 SSD 主进程，未执行退出。')
        return
    pid, started = next(iter(targets.items()))
    print(f'原神国服 SSD · YuanShen.exe · PID {pid}')
    if sys.argv[1:] or not sys.stdin.isatty():
        print('仅检查，未执行退出。')
        return
    for sig, prompt in [(signal.SIGTERM, '结束本次游戏？'),
                        (signal.SIGKILL, '等待 10 秒仍未退出，强制结束本次游戏？')]:
        if input(prompt + ' 输入 y 并回车确认，直接回车取消：').strip().lower() != 'y':
            print('已取消。')
            return
        if games().get(pid) != started:
            print('原进程已退出或发生变化，已停止操作。')
            return
        try:
            os.kill(pid, sig)
        except ProcessLookupError:
            break
        if wait_for(lambda: games().get(pid) != started):
            break
    else:
        print('尚未确认游戏退出，请在活动监视器中检查。')
        return
    if wait_for(lock_free):
        print('游戏已退出，国服 SSD 锁已释放。')
    else:
        print('游戏主进程已退出，启动器仍占用 SSD 锁，请稍后再启动。')


if __name__ == '__main__':
    try:
        main()
    except (EOFError, KeyboardInterrupt):
        print('\n已停止。')
    except (OSError, subprocess.CalledProcessError) as exc:
        sys.exit(f'无法完成检查：{exc}')
