"""Launch through a macOS directory view backed by the Linux AssetBundles cache."""
import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
if not (HERE / "genshin_ssd.py").is_file():  # The app bundles the shared module.
    sys.path.insert(0, str(HERE.parent))
import genshin_ssd as ssd

APP = Path('/Volumes/App')
GAMES = {'cn': Path('/Volumes/data/gs-cn/Genshin Impact Game'), 'os': Path('/Volumes/data/gs')}


def check_cache(game, source, cache, log):
    """Compare the same five fields used for an incremental sync, without writing."""
    target = cache / 'AssetBundles'
    state = cache / 'index.json'
    if any(p.is_symlink() for p in (source, cache.parent, cache, target, state)):
        raise ValueError('拒绝重定向的源目录或缓存')
    if source.is_mount() or target.samefile(source):
        raise ValueError('源目录已重定向')
    index = json.loads(state.read_bytes())
    files = ssd.snapshot(game, source)
    existing = ssd.inventory(target)
    if not isinstance(index, dict) or files.keys() != existing.keys():
        raise ValueError('缓存文件列表不符，请重新同步')
    for name, meta in files.items():
        if existing[name][0] != meta[0] or index.get(name) != meta + existing[name]:
            raise ValueError(f'缓存过期，请重新同步：{name}')
    log(f'只读检查通过：{len(files)} 个文件，{sum(v[0] for v in files.values())/ssd.GIB:.2f} GiB，{target}')
    return target


def prepare_view(game, data, target, view):
    """Keep a stable Wine path. Mirror only the three branch points with links."""
    if view.is_symlink() or view.parent.is_symlink():
        raise ValueError('启动目录不能是链接')
    for tree in (game, target.parent):
        if view.resolve().is_relative_to(tree.resolve()) or tree.resolve().is_relative_to(view.resolve()):
            raise ValueError('启动目录与游戏或缓存重叠')
    view.mkdir(parents=True, exist_ok=True)
    marker = view / '.spritz-source'
    if not any(view.iterdir()):
        marker.write_text(str(game))
    if marker.is_symlink() or not marker.is_file() or marker.read_text() != str(game):
        raise ValueError(f'非本启动器创建的目录：{view}')
    for folder, branch in ((Path('.'), data), (Path(data), 'StreamingAssets'),
                           (Path(data) / 'StreamingAssets', None)):
        dest = view / folder
        if dest.is_symlink():
            raise ValueError(f'启动子目录不能是链接：{dest}')
        dest.mkdir(exist_ok=True)
        # Never remove real files written by the client. Only retire our own links.
        links = {p.name: p for p in (game / folder).iterdir() if p.name != branch}
        if branch is None:
            links['AssetBundles'] = target
        for old in dest.iterdir():
            if old.is_symlink() and old.name not in links:
                if Path(os.readlink(old)) != game / folder / old.name:
                    raise ValueError(f'未知链接：{old}')
                old.unlink()
        for name, path in links.items():
            link = dest / name
            if link.is_symlink():
                if os.readlink(link) == str(path):
                    continue
                if branch is not None or name != 'AssetBundles':
                    raise ValueError(f'意外的链接：{link}')
                link.unlink()
            link.symlink_to(path)
    if not (view / data / 'StreamingAssets/AssetBundles').samefile(target):
        raise ValueError('SSD 目录映射失败')


def main(region, args):
    game = GAMES[region]
    _, data, launcher = ssd.REGIONS[region]
    root = Path(os.environ.get('GENSHIN_MAC_ROOT') or '~/.local/share/genshin-spritz-mac').expanduser().absolute()
    view = root / 'ssd-view' / region
    log_path = root / f'ssd-{region}.log'
    if args == ['--help']:
        print('默认只读复用 /Volumes/App/GenshinSSD；--sync-only 检查或同步并准备目录；--progress 查看进度。')
        print('指定其他可写 GENSHIN_SSD_ROOT 可增量同步。GENSHIN_SSD=0 使用原盘。')
        print(f'日志：{log_path}')
        return 0
    if args == ['--progress']:
        return ssd.progress(log_path)
    only = args == ['--sync-only'] or os.getenv('GENSHIN_SSD_SYNC_ONLY') == '1'
    dry = os.getenv('GENSHIN_DRY_RUN') == '1'
    original = ['/bin/bash', str(HERE / launcher), *args]
    env = os.environ.copy()
    env.pop('GENSHIN_MAC_VIEW', None)
    if os.getenv('GENSHIN_SSD') == '0':
        return 0 if only else subprocess.call(original, env=env)
    root.mkdir(parents=True, exist_ok=True)
    with log_path.open('a', encoding='utf-8') as out:
        def log(message):
            line = f"{time.strftime('%Y-%m-%d %H:%M:%S')} [{region}] {message}"
            print(line, file=out, flush=True)
            print(line, flush=True)

        try:
            fcntl.flock(out, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            print('本服正在同步或运行，请用 --progress 查看进度。', file=sys.stderr)
            return 1
        try:
            custom = os.getenv('GENSHIN_SSD_ROOT')
            base = Path(custom).expanduser() if custom else APP / 'GenshinSSD'
            if not base.is_absolute() or base.is_symlink():
                raise ValueError('请指定非链接的绝对缓存路径')
            base = base.resolve()
            cache = base / region
            source = game / data / 'StreamingAssets/AssetBundles'
            log(f'正在检查 {cache}')
            if not custom and (not APP.is_mount() or not base.is_relative_to(APP)):
                raise ValueError('App 分区未挂载')
            if base.is_relative_to('/Volumes') and (len(base.parts) < 3 or not Path(*base.parts[:3]).is_mount()):
                raise ValueError('缓存分区未挂载')
            if not custom or base.is_relative_to(APP) or dry or (
                    base.exists() and os.statvfs(base).f_flag & os.ST_RDONLY):
                target = check_cache(game, source, cache, log)
            else:
                target = ssd.sync(game, source, cache, log)
            if not dry:
                prepare_view(game, data, target, view)
            log(f'同步完成：{view} → {target}' if not dry else f'预览：{view} → {target}')
        except (OSError, ValueError, KeyError, TypeError) as exc:
            log(f'SSD 不可用：{exc}')
            if only:
                return 1
            log('回退到原盘启动')
        else:
            if only:
                return 0
            env['GENSHIN_MAC_VIEW'] = str(view)
        return subprocess.call(original, env=env)


if __name__ == '__main__':
    try:
        sys.exit(main(sys.argv[1], sys.argv[2:]))
    except KeyboardInterrupt:
        sys.exit(130)
