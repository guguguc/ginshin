"""One-way AssetBundles cache. Only the child launcher sees the read-only bind."""

import fcntl
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
APP_UUID = "624C052E4C04FF13"
GIB = 1024 ** 3
REGIONS = {
    "os": ("/mnt/gs", "GenshinImpact_Data", "genshin-spritz.sh"),
    "cn": ("/mnt/gs-cn/Genshin Impact Game", "YuanShen_Data", "genshin-spritz-cn.sh"),
}


class DesktopNotifier:
    """Opt in from the desktop wrappers; notification failures must not affect launch."""

    def __init__(self, region):
        self.enabled = os.getenv("GENSHIN_SSD_NOTIFY") == "1"
        self.title = "原神（国服）" if region == "cn" else "原神（国际服）"
        self.notification_id = None
        self.last_update = None
        self.last_percent = 0

    def send(self, message, percent=None):
        if not self.enabled:
            return
        cmd = ["notify-send", "-p", "-e", "-t", "5000", "-a", self.title]
        if self.notification_id:
            cmd.extend(["-r", self.notification_id])
        if percent is not None:
            # Keep frequent log updates, but send at most one alert per 10% and 10 s.
            now = time.monotonic()
            if self.last_update is not None and (
                    now - self.last_update < 10 or percent - self.last_percent < 10):
                return
            self.last_update, self.last_percent = now, percent
            cmd.extend(["-h", f"int:value:{percent}", "-h", "boolean:suppress-sound:true"])
        try:
            result = subprocess.run([*cmd, self.title, message], check=True, timeout=1,
                                    capture_output=True, text=True)
            value = result.stdout.strip()
            self.notification_id = value if value.isdecimal() else None
        except (OSError, subprocess.SubprocessError, UnicodeError):
            self.enabled = False


def app_root():
    """Do not create a cache on the system disk if the Windows volume is absent."""
    def mounted():
        result = subprocess.run(["findmnt", "-J", "-o", "TARGET,UUID,FSTYPE,FSROOT", "-l"],
                                check=True, capture_output=True, text=True)
        for fs in json.loads(result.stdout)["filesystems"]:
            if (fs["uuid"] == APP_UUID and fs["fsroot"] == "/" and
                    fs["fstype"] in ("ntfs3", "fuseblk", "ntfs")):
                return Path(fs["target"])
        return None

    mount = mounted()
    if mount is None:
        helper = HERE / ".genshin-mount-app.local.sh"
        try:
            info = helper.lstat()
        except FileNotFoundError:
            info = None
        if info is not None:
            if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or
                    stat.S_IMODE(info.st_mode) != 0o700):
                raise ValueError("本机挂载脚本必须是当前用户所有、权限 700 的普通文件")
        elif not sys.stdin.isatty():
            raise ValueError("未挂载 App 分区，请在文件管理器打开 App 后重试")

        path = Path.home() / ".local/share/genshin-app"
        path.mkdir(parents=True, exist_ok=True)
        if path.is_symlink() or any(path.iterdir()):
            raise ValueError(f"挂载点非空或为链接: {path}")
        if info is not None:
            # The local helper takes no arguments. Keep its output out of game logs.
            subprocess.run([str(helper)], check=True, env={"PATH": os.defpath},
                           stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                           stderr=subprocess.DEVNULL)
        else:
            options = f"rw,nosuid,nodev,noexec,uid={os.getuid()},gid={os.getgid()},umask=077"
            subprocess.run(["sudo", "mount", "-t", "ntfs3", "-o", options,
                            f"/dev/disk/by-uuid/{APP_UUID}", str(path)], check=True)
        # Never infer a successful mount from the command's exit code alone.
        mount = mounted()
    if not mount or not mount.is_mount():
        raise ValueError("未挂载 App 分区，请在文件管理器打开 App 后重试")
    return mount / "GenshinSSD"


def inventory(root):
    files = {}

    def fail(exc):
        raise exc

    for directory, dirs, names in os.walk(root, onerror=fail):
        for name in dirs + names:
            path = Path(directory) / name
            if path.is_symlink():
                raise ValueError(f"拒绝符号链接: {path}")
        for name in names:
            path = Path(directory) / name
            if not path.is_file():
                raise ValueError(f"非普通文件: {path}")
            st = path.stat()
            files[path.relative_to(root).as_posix()] = [st.st_size, st.st_mtime_ns]
    return files


def snapshot(game, source):
    files = inventory(source)
    prefix = source.relative_to(game).as_posix() + "/"
    expected = {}
    with (game / "pkg_version").open("rb") as manifest:
        for line in manifest:
            if not line.strip():
                continue
            entry = json.loads(line)
            if entry["remoteName"].startswith(prefix):
                name = entry["remoteName"][len(prefix):]
                if name not in files or files[name][0] != int(entry["fileSize"]):
                    raise ValueError(f"资源缺失或大小不符: {name}")
                expected[name] = entry["md5"].lower()
    if not expected:
        raise ValueError("pkg_version 中找不到本服的资源清单")
    # Some installations retain extra blocks not listed by pkg_version.
    return {name: attrs + [expected.get(name)] for name, attrs in files.items()}


def copy_file(src, dest, expected):
    dest.parent.mkdir(parents=True, exist_ok=True)
    digest = hashlib.md5(usedforsecurity=False)
    out = tempfile.NamedTemporaryFile(dir=dest.parent, delete=False)
    part = Path(out.name)
    try:
        with out, src.open("rb") as inp:
            while block := inp.read(2 ** 20):
                digest.update(block)
                out.write(block)
        if expected and digest.hexdigest() != expected:
            raise ValueError(f"资源校验失败: {src}")
        check = hashlib.md5(usedforsecurity=False)
        with part.open("rb") as inp:
            while block := inp.read(2 ** 20):
                check.update(block)
        if check.digest() != digest.digest():
            raise ValueError(f"副本校验失败: {dest}")
        part.replace(dest)
    finally:
        part.unlink(missing_ok=True)


def sync(game, source, cache, log, notify=None):
    if source.is_symlink() or source.is_mount():
        raise ValueError(f"源目录已重定向: {source}")
    if cache.resolve().is_relative_to(game.resolve()) or game.resolve().is_relative_to(cache.resolve()):
        raise ValueError("缓存不能与游戏目录重叠")
    files = snapshot(game, source)
    target = cache / "AssetBundles"
    state = cache / "index.json"
    if any(p.is_symlink() for p in (cache.parent, cache, target, state)):
        raise ValueError("拒绝写入链接指向的缓存")
    if cache.exists() and not state.is_file() and any(cache.iterdir()):
        raise ValueError(f"不是本脚本创建的缓存: {cache}")
    cache.mkdir(parents=True, exist_ok=True)
    previous = json.loads(state.read_text()) if state.exists() else {}
    if not isinstance(previous, dict):
        raise ValueError("缓存索引格式错误")
    existing = inventory(target) if target.exists() else {}
    # The source tuple includes pkg_version's digest, even for same-size updates
    # with unchanged timestamps. Track the SSD size/mtime independently of exFAT.
    pending = [n for n, meta in files.items() if n not in existing or
               previous.get(n) != meta + existing[n] or meta[0] != existing[n][0]]
    removed = existing.keys() - files.keys()
    if removed - previous.keys():
        raise ValueError("缓存中存在不属于本脚本的文件，请检查缓存目录")
    total = sum(files[n][0] for n in pending)
    free = shutil.disk_usage(cache).free
    needed = sum(max(0, files[n][0] - existing.get(n, [0])[0]) for n in pending)
    log(f"源 {source} → {target}")
    log(f"文件 {len(files)}，待复制 {len(pending)} 个 / {total/GIB:.2f} GiB，剩余空间 {free/GIB:.2f} GiB")
    if pending and free < needed + max(files[n][0] for n in pending) + GIB:
        raise ValueError("可用空间不足，需另留 1 GiB")

    def save():
        tmp = tempfile.NamedTemporaryFile(mode="w", dir=cache, delete=False)
        try:
            with tmp:
                json.dump(previous, tmp)
            Path(tmp.name).replace(state)
        finally:
            Path(tmp.name).unlink(missing_ok=True)

    if not state.exists():
        save()
    start = last = time.monotonic()
    copied = 0
    if pending:
        log(f"  0.00% 0/{len(pending)} 0.00/{total/GIB:.2f} GiB 正在复制…")
        if notify:
            notify(f"正在同步 {len(pending)} 个资源文件到 SSD…", 0)
    try:
        for i, name in enumerate(pending, 1):
            dest = target / name
            copy_file(source / name, dest, files[name][2])
            st = dest.stat()
            previous[name] = files[name] + [st.st_size, st.st_mtime_ns]
            copied += st.st_size
            now = time.monotonic()
            if now - last >= 3 or i == len(pending):
                rate = copied / max(now - start, 0.001)
                eta = int((total - copied) / max(rate, 1))
                percent = 100 * copied / total if total else 100
                log(f"{percent:6.2f}% {i}/{len(pending)} "
                    f"{copied/GIB:.2f}/{total/GIB:.2f} GiB {rate/2**20:.1f} MiB/s "
                    f"剩余 {eta//60:02}:{eta%60:02} {name}")
                if i < len(pending):
                    if notify:
                        notify(f"正在同步 {int(percent)}%（{copied/GIB:.2f}/{total/GIB:.2f} GiB）"
                               f"\n预计剩余 {eta//60:02}:{eta%60:02}", int(percent))
                    save()
                last = now
    finally:
        if pending:
            save()
    if snapshot(game, source) != files:
        raise ValueError("复制期间源文件发生变化，请等更新完成后重试")
    # Keep replaced-version leftovers outside the active tree; never delete originals.
    for name in removed:
        retired = cache / "retired" / name
        if not retired.resolve().is_relative_to(cache.resolve()):
            raise ValueError("归档路径异常")
        retired.parent.mkdir(parents=True, exist_ok=True)
        (target / name).replace(retired)
        previous.pop(name, None)
    if removed:
        save()
    if inventory(target) != {n: previous[n][-2:] for n in files}:
        raise ValueError("副本目录校验失败")
    log(f"同步完成：复制并校验 {len(pending)}，跳过 {len(files)-len(pending)}，归档 {len(removed)}，"
        f"用时 {time.monotonic()-start:.1f} 秒")
    return target


def progress(path):
    """Follow the current sync without starting another copy or taking the lock."""
    if not path.is_file():
        print(f"还没有同步日志：{path}")
        return 1
    with path.open(encoding="utf-8") as stream:
        lines = stream.readlines()[-1:]
        while True:
            for line in lines:
                message = line.partition("] ")[2].strip()
                percent = message.partition("%")[0]
                if "%" in message and percent.replace(".", "", 1).isdigit():
                    length = min(20, int(float(percent) / 5))
                    print(f"[{'#' * length:<20}] {message}", flush=True)
                else:
                    print(line, end="", flush=True)
                if message.startswith("SSD 不可用"):
                    return 1
                if message.startswith(("同步完成", "回退到", "使用进程内")):
                    return 0
            try:
                fcntl.flock(stream, fcntl.LOCK_SH | fcntl.LOCK_NB)
            except BlockingIOError:
                time.sleep(1)
            else:
                print(stream.read(), end="")
                return 0
            lines = stream.readlines()


def main(region, args):
    base, data, launcher = REGIONS[region]
    logfile = HERE / "genshin-spritz" / f"ssd-{region}.log"
    if args == ["--progress"]:
        return progress(logfile)
    if args == ["--help"]:
        print("默认增量同步并启动；--sync-only 只同步；--progress 查看进度（Ctrl+C 退出查看）。")
        print("Linux 默认使用 App 分区；未挂载时优先调用本机挂载脚本。")
        print("macOS 仅支持 --sync-only，需设置 GENSHIN_GAME_DIR 和 GENSHIN_SSD_ROOT。")
        print(f"日志：{logfile}")
        return 0
    original = [str(HERE / launcher), *args]
    only = args == ["--sync-only"] or os.getenv("GENSHIN_SSD_SYNC_ONLY") == "1"
    if os.getenv("GENSHIN_DRY_RUN") == "1" or os.getenv("GENSHIN_SSD") == "0":
        return 0 if only else subprocess.call(original)
    if sys.platform != "linux" and not only:
        raise SystemExit("非 Linux 平台请使用 GENSHIN_SSD_SYNC_ONLY=1 仅同步")
    game = Path(os.getenv("GENSHIN_GAME_DIR", base) if only else base)
    source = game / data / "StreamingAssets/AssetBundles"
    notify = DesktopNotifier(region).send
    logfile.parent.mkdir(exist_ok=True)
    with logfile.open("a", encoding="utf-8") as out:
        def log(message):
            line = f"{time.strftime('%F %T')} [{region}] {message}"
            print(line, file=out, flush=True)
            print(line, flush=True)

        try:
            fcntl.flock(out, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            print("本服缓存正在使用中，不重复同步或启动。用 --progress 查看进度。", file=sys.stderr)
            notify("本服正在同步资源或游戏已在运行，不重复启动。")
            return 1
        notify("正在检查 SSD 游戏资源…")
        try:
            custom = os.getenv("GENSHIN_SSD_ROOT")
            if not custom and sys.platform != "linux":
                raise ValueError("请指定 GENSHIN_SSD_ROOT 缓存路径")
            root = Path(custom).expanduser().resolve() if custom else app_root()
            target = sync(game, source, root / region, log, notify)
            if only:
                notify("SSD 资源同步完成。")
                return 0
            cmd = ["bwrap", "--dev-bind", "/", "/", "--ro-bind", str(target), str(source), "--"]
            subprocess.run([*cmd, "test", "-d", str(source)], check=True)
        except (OSError, ValueError, KeyError, TypeError, subprocess.CalledProcessError) as exc:
            log(f"SSD 不可用：{exc}")
            if only:
                notify(f"SSD 同步失败，请查看 {logfile.name}。")
                return 1
            log("回退到原启动脚本，不使用未完成的副本")
            notify("SSD 缓存不可用，正在使用移动硬盘启动游戏。")
            return subprocess.call(original)
        log("使用进程内只读 SSD 绑定启动，退出后自动解除")
        notify("SSD 资源已就绪，正在启动游戏。")
        return subprocess.call(cmd + original)


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1], sys.argv[2:]))
    except KeyboardInterrupt:
        sys.exit(130)
