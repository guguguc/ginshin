#!/usr/bin/env python3
"""
genshin_dl.py - download any Genshin Impact / YuanShen client version via the
launcher's "chunk" (Sophon) download mode.

Version metadata comes from OriLight's public mihoyo-API archive:
    https://autopatch.hk4e.com/api_tracker/archive.json
which stores snapshots of the `sophon_chunk/api/getBuild` response, so even
versions that are no longer served by mihoyo (e.g. 7.0.0) are still listed and
their manifests are still downloadable (published builds are immutable).

Usage:
    python3 genshin_dl.py --list                     # list archived versions
    python3 genshin_dl.py --list --region cn         # list CN versions
    python3 genshin_dl.py -v 7.0.0                   # download global 7.0.0 (game only)
    python3 genshin_dl.py -v 7.0.0 --lang en-us      # + english voice pack
    python3 genshin_dl.py -v 7.0.0 --region cn -o /data/ys
    python3 genshin_dl.py -v 7.0.0 --list-files      # don't download, show file list
    python3 genshin_dl.py -v 7.0.0 --filter "GenshinImpact.exe|YuanShen.exe"
"""

import argparse
import concurrent.futures as cf
import hashlib
import json
import os
import re
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request

TRACKER = "https://autopatch.hk4e.com/api_tracker"
ARCHIVE_INDEX = f"{TRACKER}/archive.json"
AMAREA = "https://autopatch.amarea.cn/pkg_version/chunk"
BLOG_ZIP_CATALOG = "https://blog.amarea.cn/archives/genshin-windows-cn.html"

# archive keys: <game>_<region>_<branch>
BRANCHES = ("main", "predownload")
REGION_KEY = {"os": "hk4e_os", "cn": "hk4e_cn"}

LANGS = ("zh-cn", "en-us", "ja-jp", "ko-kr")

UA = {
    "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) genshin_dl/1.0",
    "Accept": "*/*",
}

_print_lock = threading.Lock()


def log(msg):
    with _print_lock:
        sys.stdout.write(msg + "\n")
        sys.stdout.flush()


def human(n):
    n = float(n)
    for u in ("B", "KB", "MB", "GB", "TB"):
        if n < 1024:
            return f"{n:.2f} {u}"
        n /= 1024
    return f"{n:.2f} PB"


# --------------------------------------------------------------------------- #
# HTTP
# --------------------------------------------------------------------------- #
def http_get(url, retries=5, timeout=60, binary=True):
    last = None
    for attempt in range(retries):
        try:
            req = urllib.request.Request(url, headers=UA)
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                return resp.read() if binary else resp.read().decode("utf-8", "replace")
        except Exception as e:  # noqa: BLE001
            last = e
            time.sleep(min(2 ** attempt, 15))
    raise RuntimeError(f"GET failed: {url} ({last})")


# --------------------------------------------------------------------------- #
# zstd
# --------------------------------------------------------------------------- #
try:
    import zstandard as _zstd

    _DCTX = _zstd.ZstdDecompressor()

    def zstd_decompress(data, hint=0):
        # decompressobj() works even when the frame header carries no content
        # size (tiny chunks/manifests often don't), plain decompress() would not.
        try:
            return _DCTX.decompressobj().decompress(data)
        except Exception:  # noqa: BLE001
            pass
        if hint:
            return _DCTX.decompress(data, max_output_size=hint)
        return _DCTX.decompress(data)

    HAVE_ZSTD_PY = True
except Exception:  # noqa: BLE001
    HAVE_ZSTD_PY = False

    def zstd_decompress(data, hint=0):  # fallback to the zstd CLI
        p = subprocess.run(
            ["zstd", "-d", "-c", "-q"],
            input=data,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            check=False,
        )
        if p.returncode != 0:
            raise RuntimeError("zstd decompression failed")
        return p.stdout


# --------------------------------------------------------------------------- #
# Minimal protobuf reader (no protoc needed)
# --------------------------------------------------------------------------- #
def _varint(buf, i):
    result = 0
    shift = 0
    while True:
        b = buf[i]
        i += 1
        result |= (b & 0x7F) << shift
        if not b & 0x80:
            return result, i
        shift += 7


def _fields(buf):
    i, end = 0, len(buf)
    while i < end:
        key, i = _varint(buf, i)
        fn, wt = key >> 3, key & 7
        if wt == 0:
            val, i = _varint(buf, i)
        elif wt == 2:
            ln, i = _varint(buf, i)
            val = buf[i:i + ln]
            i += ln
        elif wt == 5:
            val = buf[i:i + 4]
            i += 4
        elif wt == 1:
            val = buf[i:i + 8]
            i += 8
        else:
            raise ValueError(f"unsupported wire type {wt}")
        yield fn, wt, val


def _s(v):
    return v.decode("utf-8", "replace") if isinstance(v, (bytes, bytearray)) else str(v)


def parse_chunk(buf):
    c = {"id": "", "checksum": "", "offset": 0,
         "compressed": 0, "uncompressed": 0}
    for fn, _wt, v in _fields(buf):
        if fn == 1:
            c["id"] = _s(v)
        elif fn == 2:
            c["checksum"] = _s(v)
        elif fn == 3:
            c["offset"] = v
        elif fn == 4:
            c["compressed"] = v
        elif fn == 5:
            c["uncompressed"] = v
    return c


def parse_file(buf):
    f = {"path": "", "chunks": [], "is_folder": False, "size": 0, "checksum": ""}
    for fn, _wt, v in _fields(buf):
        if fn == 1:
            f["path"] = _s(v)
        elif fn == 2:
            f["chunks"].append(parse_chunk(v))
        elif fn == 3:
            f["is_folder"] = bool(v)
        elif fn == 4:
            f["size"] = v
        elif fn == 5:
            f["checksum"] = _s(v)
    return f


def parse_manifest(buf):
    files = []
    for fn, _wt, v in _fields(buf):
        if fn == 1:
            files.append(parse_file(v))
    return files


# --------------------------------------------------------------------------- #
# Version index
# --------------------------------------------------------------------------- #
_cache_index = {}


CACHE_DIR = os.path.join(
    os.environ.get("XDG_CACHE_HOME", os.path.expanduser("~/.cache")), "genshin_dl")
CACHE_TTL = 12 * 3600
_meta_cache = {}


def load_index(refresh=False):
    if _cache_index and not refresh:
        return _cache_index
    path = os.path.join(CACHE_DIR, "archive.json")
    raw = None
    if not refresh and os.path.isfile(path) \
            and (time.time() - os.path.getmtime(path) < CACHE_TTL):
        try:
            raw = open(path, "r", encoding="utf-8").read()
        except OSError:
            raw = None
    if raw is None:
        log("[*] fetching version index ...")
        raw = http_get(ARCHIVE_INDEX, timeout=60, binary=False)
        try:
            os.makedirs(CACHE_DIR, exist_ok=True)
            with open(path, "w", encoding="utf-8") as fp:
                fp.write(raw)
        except OSError:
            pass
    data = json.loads(raw)
    _cache_index.clear()
    _cache_index.update(data)
    return _cache_index


def snapshots(key):
    """[(ts, build-data)] for an archive key, newest snapshot first (parallel)."""
    idx = load_index()
    stamps = sorted(idx.get(key) or [], reverse=True)

    def load(ts):
        path = os.path.join(CACHE_DIR, f"{key}_{ts}.json")
        raw = None
        if os.path.isfile(path) and (time.time() - os.path.getmtime(path) < CACHE_TTL):
            try:
                raw = open(path, "r", encoding="utf-8").read()
            except OSError:
                raw = None
        if raw is None:
            try:
                raw = http_get(f"{TRACKER}/archive/{key}/{ts}.json",
                               timeout=45, binary=False)
            except Exception:  # noqa: BLE001
                return ts, None
            try:
                os.makedirs(CACHE_DIR, exist_ok=True)
                tmp = f"{path}.{os.getpid()}.tmp"
                with open(tmp, "w", encoding="utf-8") as fp:
                    fp.write(raw)
                os.replace(tmp, path)
            except OSError:
                pass
        try:
            j = json.loads(raw)
        except ValueError:
            return ts, None
        data = j.get("data") or j
        return ts, (data if data.get("tag") else None)

    with cf.ThreadPoolExecutor(max_workers=10) as ex:
        res = list(ex.map(load, stamps))
    return [r for r in res if r[1] is not None]


def _vkey(tag):
    nums = re.findall(r"\d+", tag)[:3]
    return tuple(int(x) for x in nums) + (0,) * (3 - len(nums))


def chunk_keys(region, branch):
    """Archive keys for a region/branch, including the legacy '_old' variant."""
    base = f"{REGION_KEY[region]}_chunk_{branch}"
    return [base, f"{base}_old"]


def list_versions(region="os", branches=("main",)):
    """[(tag, snapshot_ts, branch)] newest version first, deduped."""
    seen, uniq = set(), []
    for b in branches:
        for key in chunk_keys(region, b):
            for _ts, data in snapshots(key):
                tag = data["tag"]
                if tag not in seen:
                    seen.add(tag)
                    uniq.append((tag, _ts, b))
    uniq.sort(key=lambda r: _vkey(r[0]), reverse=True)
    return uniq


def find_build(region, branch, version):
    for b in (branch,) + tuple(x for x in BRANCHES if x != branch):
        for key in chunk_keys(region, b):
            for _ts, data in snapshots(key):
                if data.get("tag") == version:
                    return data
    # CN archive goes one version deeper (4.3.0+) than the tracker
    if region == "cn":
        return amarea_build(version)
    return None


def available_versions(region="os", branches=BRANCHES):
    vs = set()
    for b in branches:
        for key in chunk_keys(region, b):
            for _ts, data in snapshots(key):
                vs.add(data["tag"])
    return vs


# --------------------------------------------------------------------------- #
# Download
# --------------------------------------------------------------------------- #
class Progress:
    """Thread-safe progress: bytes + file counts, with ETA and average speed.

    On a TTY it draws an in-place bar; when redirected to a file it emits a plain
    status line every few seconds instead, so logs stay readable.
    """

    BAR = 32

    def __init__(self, label=""):
        self.label = label
        self.total = 0
        self.done = 0
        self.files_total = 0
        self.files_done = 0
        self.files_failed = 0
        self.t0 = time.time()
        self.tty = sys.stderr.isatty()
        self._lock = threading.Lock()
        self._last = 0.0

    def add_total(self, nbytes, nfiles):
        with self._lock:
            self.total += nbytes
            self.files_total += nfiles

    def add(self, nbytes):
        with self._lock:
            self.done += nbytes
        self.render()

    def add_file(self, ok=True):
        with self._lock:
            if ok:
                self.files_done += 1
            else:
                self.files_failed += 1

    def render(self, force=False):
        now = time.time()
        with self._lock:
            if not force and (now - self._last) < (0.15 if self.tty else 5):
                return
            self._last = now
            done, total = self.done, self.total
            fdone, ftot, ffail = self.files_done, self.files_total, self.files_failed

        elapsed = max(now - self.t0, 0.001)
        rate = done / elapsed
        pct = (done / total * 100) if total else 0.0
        eta = int((total - done) / rate) if (rate > 0 and total > done) else 0
        fstr = f"{fdone}/{ftot} files" + (f" +{ffail} failed" if ffail else "")

        if self.tty:
            filled = int(self.BAR * pct / 100)
            bar = "#" * filled + "-" * (self.BAR - filled)
            sys.stderr.write(
                f"\r  [{bar}] {pct:5.1f}%  {human(done)}/{human(total)}"
                f"  {human(rate)}/s  ETA {eta_fmt(eta) if eta else '--:--'}"
                f"  [{fstr}]      ")
            sys.stderr.flush()
        else:
            sys.stderr.write(
                f"  {pct:5.1f}%  {human(done)}/{human(total)}  {human(rate)}/s"
                f"  ETA {eta_fmt(eta) if eta else '--:--'}  {fstr}\n")
            sys.stderr.flush()

    def clear(self):
        if self.tty:
            sys.stderr.write("\n")
            sys.stderr.flush()

    def summary(self):
        self.clear()
        el = max(time.time() - self.t0, 0.001)
        log(f"[*] {human(self.done)} in {fmt_dur(el)} "
            f"(avg {human(self.done / el)}/s), "
            f"{self.files_done} files ok, {self.files_failed} failed")


def eta_fmt(sec):
    sec = int(sec)
    h, rem = divmod(sec, 3600)
    m, s = divmod(rem, 60)
    return f"{h:d}:{m:02d}:{s:02d}" if h else f"{m:d}:{s:02d}"


def fmt_dur(sec):
    sec = int(sec)
    h, rem = divmod(sec, 3600)
    m, s = divmod(rem, 60)
    return f"{h}h {m:02d}m {s:02d}s" if h else f"{m}m {s:02d}s"



# --------------------------------------------------------------------------- #
# Legacy (pre-chunk) ZIP packages, CN only
# --------------------------------------------------------------------------- #
AUDIO_PREFIX = (
    ("zh-cn", "Audio_Chinese_"),
    ("en-us", "Audio_English"),
    ("ja-jp", "Audio_Japanese_"),
    ("ko-kr", "Audio_Korean_"),
)


HYP_PACKAGES = ("https://sg-hyp-api.hoyoverse.com/hyp/hyp-connect/api/"
                "getGamePackages?launcher_id=VYTpXlbWo8&game_id=gopR6Cufr3")


def zip_catalog_os():
    """Global ZIP packages still published by the HYP API (only 5.5.0 now)."""
    path = os.path.join(CACHE_DIR, "zip_catalog_os.json")
    if os.path.isfile(path) and (time.time() - os.path.getmtime(path) < CACHE_TTL):
        try:
            return json.load(open(path, "r", encoding="utf-8"))
        except (OSError, ValueError):
            pass
    data = json.loads(http_get(HYP_PACKAGES, timeout=60, binary=False))["data"]
    pkg = next(g for g in data["game_packages"]
               if g["game"]["biz"] == "hk4e_global")
    main = pkg["main"]
    major = main["major"]
    entry = {"game": [], "audio": {}}
    for i, p in enumerate(major.get("game_pkgs") or [], 1):
        name = p["url"].rsplit("/", 1)[-1]
        entry["game"].append({"name": name, "url": p["url"],
                              "size": float(p["size"]) if p.get("size") else None})
    for p in major.get("audio_pkgs") or []:
        lang = p.get("language") or "zh-cn"
        name = p["url"].rsplit("/", 1)[-1]
        entry["audio"].setdefault(lang, []).append(
            {"name": name, "url": p["url"],
             "size": float(p["size"]) if p.get("size") else None})
    cat = {major["version"]: entry}
    try:
        os.makedirs(CACHE_DIR, exist_ok=True)
        with open(path, "w", encoding="utf-8") as fp:
            json.dump(cat, fp)
    except OSError:
        pass
    return cat


def zip_catalog(region="cn", refresh=False):
    """{version: {"game": [...], "audio": {lang: [...]}}} for ZIP packages."""
    if region == "os":
        return zip_catalog_os()
    path = os.path.join(CACHE_DIR, "zip_catalog.json")
    raw = None
    if not refresh and os.path.isfile(path) \
            and (time.time() - os.path.getmtime(path) < CACHE_TTL):
        try:
            raw = open(path, "r", encoding="utf-8").read()
        except OSError:
            raw = None
    if raw is None:
        log("[*] fetching legacy ZIP catalog ...")
        html = http_get(BLOG_ZIP_CATALOG, timeout=90, binary=False)
        heads = [(m.start(), m.group(1)) for m in
                 re.finditer(r"<h3[^>]*>\s*([0-9]+\.[0-9]+\.[0-9]+)\s*</h3>", html)]
        cat = {}
        link_rx = re.compile(
            r'href="(https://autopatchcn\.yuanshen\.com/client_app/[^"]+\.zip(?:\.\d+)?)"'
            r'[^>]*>([^<]+)</a>\s*(?:\(([^)]*)\))?')
        for i, (pos, ver) in enumerate(heads):
            end = heads[i + 1][0] if i + 1 < len(heads) else len(html)
            entry = {"game": [], "audio": {}}
            for m in link_rx.finditer(html[pos:end]):
                url, fname, sz = m.group(1), m.group(2).strip(), m.group(3) or ""
                if fname.startswith("YuanShen_"):
                    kind = "game"
                else:
                    kind = next((tag for tag, pre in AUDIO_PREFIX
                                 if fname.startswith(pre)), None)
                if kind is None:
                    continue
                mm = re.search(r"([0-9.]+)\s*(GB|MB)", sz, re.I)
                size = None
                if mm:
                    size = float(mm.group(1)) * (
                        1024 ** 3 if mm.group(2).upper() == "GB" else 1024 ** 2)
                rec = {"name": fname, "url": url, "size": size}
                if kind == "game":
                    entry["game"].append(rec)
                else:
                    entry["audio"].setdefault(kind, []).append(rec)
            if entry["game"]:
                cat[ver] = entry
        raw = json.dumps(cat)
        try:
            os.makedirs(CACHE_DIR, exist_ok=True)
            with open(path, "w", encoding="utf-8") as fp:
                fp.write(raw)
        except OSError:
            pass
    return json.loads(raw)


def amarea_build(version, refresh=False):
    """CN-only archived getBuild response (covers 4.3.0+, one version deeper
    than the tracker)."""
    path = os.path.join(CACHE_DIR, f"amarea_hk4e_{version}.json")
    raw = None
    if not refresh and os.path.isfile(path) \
            and (time.time() - os.path.getmtime(path) < CACHE_TTL):
        try:
            raw = open(path, "r", encoding="utf-8").read()
        except OSError:
            raw = None
    if raw is None:
        try:
            raw = http_get(f"{AMAREA}/hk4e_{version}.json", timeout=45, binary=False)
        except Exception:  # noqa: BLE001
            raw = '{"data": null}'
        try:
            os.makedirs(CACHE_DIR, exist_ok=True)
            with open(path, "w", encoding="utf-8") as fp:
                fp.write(raw)
        except OSError:
            pass
    try:
        data = json.loads(raw).get("data")
    except ValueError:
        return None
    return data if isinstance(data, dict) and data.get("manifests") else None


def check_manifest(cat):
    """HEAD the game manifest; True if still downloadable."""
    url = f"{cat['manifest_download']['url_prefix']}/{cat['manifest']['id']}"
    try:
        req = urllib.request.Request(url, headers=UA, method="HEAD")
        with urllib.request.urlopen(req, timeout=30) as r:
            return 200 <= r.status < 300
    except Exception:  # noqa: BLE001
        return False


def download_file(url, dest, prog=None, label=""):
    """Streaming download with resume via HTTP Range."""
    os.makedirs(os.path.dirname(dest) or ".", exist_ok=True)
    have = os.path.getsize(dest) if os.path.exists(dest) else 0
    req = urllib.request.Request(url, headers=UA)
    if have:
        req.add_header("Range", f"bytes={have}-")
    try:
        resp = urllib.request.urlopen(req, timeout=90)
    except urllib.error.HTTPError as e:
        if e.code == 416 and have:      # already complete
            return have
        raise
    with resp:
        if have and resp.status != 206:
            have = 0                    # server ignored Range -> restart
        mode = "ab" if have else "wb"
        with open(dest, mode) as fp:
            while True:
                block = resp.read(1 << 20)
                if not block:
                    break
                fp.write(block)
                if prog:
                    prog.add(len(block))
    return os.path.getsize(dest)


def download_zip(version, outdir, langs, workers, prog, region="cn"):
    cat = zip_catalog(region)
    entry = cat.get(version)
    if not entry:
        zips = sorted(cat, key=_vkey, reverse=True)
        print(f"{version} has no legacy ZIP package. ZIP versions: "
              f"{zips[0]} .. {zips[-1]}", file=sys.stderr)
        return 1

    items = list(entry["game"])
    for lang in langs:
        items += entry["audio"].get(lang, [])
    known = sum(x["size"] or 0 for x in items)
    if prog:
        prog.add_total(known, len(items))

    log(f"[*] {version} legacy ZIP: {len(items)} file(s), "
        f"~{human(known)} ({'global' if region == 'os' else 'CN'} server)")

    lock = threading.Lock()
    res = {"ok": 0, "fail": 0}

    def one(it):
        dest = os.path.join(outdir, it["name"])
        try:
            got = download_file(it["url"], dest, prog)
            if it["size"] and abs(got - it["size"]) > 1024 * 1024:
                raise RuntimeError(f"size {human(got)} != expected {human(it['size'])}")
            with lock:
                res["ok"] += 1
                if prog:
                    prog.add_file(True)
        except Exception as e:  # noqa: BLE001
            with lock:
                res["fail"] += 1
                if prog:
                    prog.add_file(False)
            log(f"  [!] {it['name']}: {e}")

    with cf.ThreadPoolExecutor(max_workers=workers) as ex:
        list(ex.map(one, items))

    log(f"[*] {res['ok']} ok, {res['fail']} failed -> {os.path.abspath(outdir)}")
    parts = [x["name"] for x in entry["game"]]
    if len(parts) > 1:
        log("[i] multi-volume zip: 7z x " + os.path.join(outdir, parts[0]))
        log("    or: cat " + os.path.join(outdir, parts[0][:-4]) + "* > game.zip && unzip game.zip")
    else:
        log("[i] unzip: " + os.path.join(outdir, parts[0]))
    return 0 if res["fail"] == 0 else 1



def safe_relpath(p):
    p = p.replace("\\", "/").lstrip("/")
    parts = [x for x in p.split("/") if x not in ("", ".", "..")]
    return os.path.join(*parts) if parts else None


def fetch_manifest(cat):
    url = f"{cat['manifest_download']['url_prefix']}/{cat['manifest']['id']}"
    cpath = os.path.join(CACHE_DIR, f"manifest_{cat['manifest']['id'].replace('/', '_')}.bin")
    raw = None
    if os.path.isfile(cpath) and (time.time() - os.path.getmtime(cpath) < CACHE_TTL):
        try:
            raw = open(cpath, "rb").read()
        except OSError:
            raw = None
    if raw is None:
        log(f"[*] manifest: {cat['category_name']} ({cat['manifest']['id']})")
        raw = http_get(url, timeout=300)
        try:
            os.makedirs(CACHE_DIR, exist_ok=True)
            tmp = f"{cpath}.{os.getpid()}.tmp"
            with open(tmp, "wb") as fp:
                fp.write(raw)
            os.replace(tmp, cpath)
        except OSError:
            pass
    else:
        log(f"[*] manifest: {cat['category_name']} (cached)")
    return parse_manifest(zstd_decompress(raw, int(cat["manifest"]["uncompressed_size"])))


def download_package(cat, outdir, workers, verify, skip_existing, prog=None,
                     pattern=None):
    files = fetch_manifest(cat)
    rx = re.compile(pattern) if pattern else None
    if rx:
        files = [f for f in files if not f["is_folder"] and rx.search(f["path"])]
    total_bytes = sum(f["size"] for f in files)
    if not files:
        log(f"[*] {cat['category_name']}: nothing matches {pattern!r}, skipping")
        return {"n": 0, "skip": 0, "fail": 0, "bytes": 0}
    if prog:
        prog.add_total(total_bytes, len(files))
    log(f"[*] {cat['category_name']}: {len(files)} files, "
        f"{human(total_bytes)} to download")

    lock = threading.Lock()
    counter = {"n": 0, "skip": 0, "fail": 0, "bytes": 0}

    def handle(f):
        rel = safe_relpath(f["path"])
        if rel is None:
            return
        dest = os.path.join(outdir, rel)
        try:
            if skip_existing and os.path.isfile(dest) \
                    and os.path.getsize(dest) == f["size"]:
                with lock:
                    counter["skip"] += 1
                    if prog:
                        prog.add(f["size"])
                        prog.add_file(True)
                return

            os.makedirs(os.path.dirname(dest) or ".", exist_ok=True)
            base = cat["chunk_download"]["url_prefix"]
            fd = os.open(dest, os.O_RDWR | os.O_CREAT, 0o644)
            try:
                os.ftruncate(fd, f["size"])
                for c in f["chunks"]:
                    blob = http_get(f"{base}/{c['id']}", timeout=120)
                    data = blob
                    if c["compressed"] != c["uncompressed"]:
                        data = zstd_decompress(blob, c["uncompressed"])
                    if len(data) != c["uncompressed"]:
                        raise RuntimeError(
                            f"chunk size mismatch {c['id']}: "
                            f"{len(data)} != {c['uncompressed']}")
                    os.pwrite(fd, data, c["offset"])
                    with lock:
                        counter["bytes"] += len(data)
                        if prog:
                            prog.add(len(data))
            finally:
                os.close(fd)

            if verify and f["checksum"]:
                h = hashlib.md5()
                with open(dest, "rb") as fp:
                    for block in iter(lambda: fp.read(1 << 20), b""):
                        h.update(block)
                if h.hexdigest() != f["checksum"]:
                    raise RuntimeError(f"md5 mismatch: {f['path']}")

            with lock:
                counter["n"] += 1
                if prog:
                    prog.add_file(True)
                    prog.render()
        except Exception as e:  # noqa: BLE001
            with lock:
                counter["fail"] += 1
                if prog:
                    prog.add_file(False)
                log(f"  [!] {f['path']}: {e}")
            try:
                if os.path.exists(dest):
                    os.remove(dest)
            except OSError:
                pass

    with cf.ThreadPoolExecutor(max_workers=workers) as ex:
        list(ex.map(handle, files))

    log(f"[*] done: {counter['n']} files written, {counter['skip']} already present, "
        f"{counter['fail']} failed")
    return counter


def show_files(cat, pattern=None):
    files = fetch_manifest(cat)
    rx = re.compile(pattern) if pattern else None
    total = 0
    for f in sorted(files, key=lambda x: x["path"]):
        if f["is_folder"]:
            continue
        if rx and not rx.search(f["path"]):
            continue
        total += f["size"]
        print(f"{f['size']:>14,}  {f['path']}")
    print(f"{total:>14,}  TOTAL ({human(total)})")


# --------------------------------------------------------------------------- #
def main():
    ap = argparse.ArgumentParser(
        description="Download a specific Genshin Impact / YuanShen version "
                    "using the launcher's chunk download mode.",
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    ap.add_argument("-v", "--version", help="version tag, e.g. 7.0.0")
    ap.add_argument("-l", "--list", action="store_true",
                    help="list archived versions")
    ap.add_argument("-r", "--region", choices=("os", "cn"), default="os",
                    help="os = international (Genshin Impact), cn = 国服 (YuanShen)")
    ap.add_argument("-b", "--branch", choices=BRANCHES, default="main",
                    help="main = released, predownload = pre-download")
    ap.add_argument("-o", "--out", default=None,
                    help="output dir (default: ./GenshinImpact-<region>-<version>)")
    ap.add_argument("--lang", action="append", choices=LANGS, default=[],
                    help="also download a voice pack (repeatable)")
    ap.add_argument("--no-game", action="store_true",
                    help="skip the base game package (voice packs only)")
    ap.add_argument("--workers", type=int, default=8, help="parallel chunk downloads")
    ap.add_argument("--verify", action="store_true", help="md5-verify every file")
    ap.add_argument("--no-resume", action="store_true",
                    help="re-download files even if already present")
    ap.add_argument("--all", action="store_true",
                    help="with --list: also scan pre-download snapshots")
    ap.add_argument("--list-files", action="store_true",
                    help="print the file list instead of downloading")
    ap.add_argument("--filter", default=None,
                    help="regex to restrict --list-files output")
    ap.add_argument("--zip", action="store_true",
                    help="download legacy multi-part ZIP packages (CN, 1.0.0-5.5.0)")
    ap.add_argument("--check", action="store_true",
                    help="with --list: verify each manifest/chunk build is still online")
    args = ap.parse_args()

    if not args.list and not args.version:
        ap.error("give --version <tag> or --list")

    if args.list:
        if not args.all:
            # fast path: one region, released builds only
            rows = list_versions(args.region, ("main",))
            if not rows:
                print("no archived versions found")
                return 1
            print(f"region={args.region}  ({len(rows)} chunk-mode versions)")
            print(f"{'version':<10} snapshot")
            for tag, ts, _b in rows:
                print(f"{tag:<10} {ts}")
            print("\nuse --all for the merged OS/CN/ZIP table, "
                  "--branch predownload for pre-download builds")
            return 0

        # merged table: probe the CN-only deep archive + legacy ZIP catalog
        branches = BRANCHES
        os_map, cn_map = {}, {}
        for region, bucket in (("os", os_map), ("cn", cn_map)):
            for tag, ts, br in list_versions(region, branches):
                bucket.setdefault(tag, (br, ts))
        try:
            zips = zip_catalog("cn")
        except Exception:  # noqa: BLE001
            zips = {}
        try:
            ozips = zip_catalog("os")
        except Exception:  # noqa: BLE001
            ozips = {}

        versions = sorted(set(os_map) | set(cn_map) | set(zips) | set(ozips),
                          key=_vkey, reverse=True)
        # amarea only fills versions newer than the ZIP era and missing from CN
        probe = [v for v in versions if v not in cn_map]
        am_map = {}
        if probe:
            with cf.ThreadPoolExecutor(max_workers=8) as ex:
                for v, b in zip(probe, ex.map(amarea_build, probe)):
                    if b:
                        am_map[v] = b

        print(f"{'version':<9} {'os-chunk':<9} {'os-zip':<8} {'cn-chunk':<9} "
              f"{'cn-zip':<8} {'cn-deep':<9} note")
        print("-" * 72)
        for v in versions:
            osb = "yes" if v in os_map else "-"
            oz = ozips.get(v)
            ozs = f"{len(oz['game'])}p" if oz else "-"
            cnb = "yes" if v in cn_map else "-"
            z = zips.get(v)
            zstr = f"{len(z['game'])}p" if z else "-"
            am = "yes" if v in am_map else "-"
            note = ""
            if args.check:
                b = os_map.get(v) and find_build("os", "main", v) \
                    or find_build("cn", "main", v) or am_map.get(v)
                cat = None
                if b:
                    cat = next((c for c in b["manifests"]
                                if c["matching_field"] == "game"), None)
                note = "DEAD" if (cat and not check_manifest(cat)) else "ok"
            print(f"{v:<9} {osb:<9} {ozs:<8} {cnb:<9} {zstr:<8} {am:<9} {note}")
        print(f"\n{len(versions)} versions")
        print("  os-chunk = international chunk mode (4.6.0+)")
        print("  os-zip   = international ZIP still served by HYP (5.5.0 only)")
        print("  cn-chunk = 国服 chunk mode via tracker (4.6.0+)")
        print("  cn-deep  = 国服 chunk mode via amarea archive (4.3.0+)")
        print("  cn-zip   = legacy multi-part ZIP (1.0.0-5.5.0, 国服 only)")
        return 0

    if args.zip:
        outdir = args.out or f"YuanShen-{args.version}-zip"
        os.makedirs(outdir, exist_ok=True)
        log(f"[+] output: {os.path.abspath(outdir)}")
        prog = Progress(args.version)
        rc = download_zip(args.version, outdir, args.lang, args.workers, prog,
                          region=args.region)
        prog.clear()
        prog.summary()
        return rc

    build = find_build(args.region, args.branch, args.version)
    if not build:
        avail = ", ".join(sorted(available_versions(args.region), reverse=True))
        print(f"version {args.version} not found in archive. available: {avail}",
              file=sys.stderr)
        return 1

    print(f"[*] {build['tag']}  build_id={build['build_id']}  "
          f"region={args.region} branch={args.branch}")

    cats = list(build["manifests"])
    if not args.lang:
        cats = [c for c in cats if c["matching_field"] == "game"]
    else:
        wanted = set(args.lang)
        cats = [c for c in cats if c["matching_field"] in wanted]
        if not args.no_game:
            cats = [c for c in cats if c["matching_field"] == "game"] + cats

    if not cats:
        print("no packages selected", file=sys.stderr)
        return 1

    outdir = args.out or f"GenshinImpact-{args.region}-{args.version}"

    if args.list_files:
        for c in cats:
            print(f"\n=== {c['category_name']} ({c['matching_field']}) ===")
            show_files(c, args.filter)
        return 0

    os.makedirs(outdir, exist_ok=True)
    log(f"[+] output: {os.path.abspath(outdir)}")
    log(f"[+] zstd backend: {'python-zstandard' if HAVE_ZSTD_PY else 'zstd CLI'}")

    prog = Progress(args.version)
    for c in cats:
        download_package(
            c, outdir, args.workers, args.verify,
            skip_existing=not args.no_resume, prog=prog,
            pattern=args.filter,
        )

    prog.clear()
    prog.summary()
    log(f"[+] finished {args.version} -> {os.path.abspath(outdir)}")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        log("\ninterrupted - re-run the same command to resume")
        sys.exit(130)