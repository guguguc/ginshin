# genshin_dl.py — download any Genshin Impact / 原神 client version

> **Experimental macOS Spritz port:** see [MACOS.md](MACOS.md) for the pinned
> Wine/Spritz source build, patch scope, setup options and current limitations.
> macOS entry points: [macos/README.md](macos/README.md). DXVK-macOS game output
> is user-confirmed; full gameplay/audio verification remains incomplete.
> No YAAGL game patches are used. Linux defaults remain unchanged.

A single-file Python tool that downloads **any published Genshin Impact (international) or
YuanShen (国服) client version** using miHoYo's launcher **"chunk" (Sophon) download mode**.

It can fetch versions that are **no longer served by the live launcher API** — e.g. `7.0.0`
while `7.1.0` is current — because published builds are immutable on miHoYo's CDN and a
public archive of the launcher's API responses is used to resolve each version's
`build_id` + manifest IDs.

Based on the protocol documented in
[原神启动器新 Chunk 下载模式分析](https://blog.amarea.cn/archives/genshin-launcher-chunk-download-mode.html).

---

## Quick start

```bash
# 1. see which versions are available
python3 genshin_dl.py --list

# 2. download the version you want (game body only)
python3 genshin_dl.py -v 7.0.0

# 3. add a voice pack and choose where it goes
python3 genshin_dl.py -v 7.0.0 --lang en-us -o /data/GenshinImpact-7.0.0
```

No dependencies beyond the standard library. `zstandard` is used if installed, otherwise the
`zstd` CLI is used as a fallback.

---

## Commands

### List archived versions

```bash
python3 genshin_dl.py --list                    # international (4.7.0 → 7.1.0)
python3 genshin_dl.py --list --region cn        # 国服
python3 genshin_dl.py --list --all              # also scan pre-download snapshots
python3 genshin_dl.py -v 6.7.0 -o ./6.7.0 --verify --workers 24 \
  --filter '^(GenshinImpact\.exe|GenshinImpact_Data/Managed/Metadata/global-metadata\.dat|GenshinImpact_Data/Managed/Metadata/startup-metadata\.dat)$'
```

Output looks like:

```
region=os  branch=main  (21 versions)
version    branch       snapshot
7.1.0      main         20260923060648
7.0.0      main         20260812060837
6.7.0      main         20260701060824
...
```

### Download a version

```bash
# international, game body only (~121 GB for 7.0.0)
python3 genshin_dl.py -v 7.0.0

# + english voice pack (~18 GB)
python3 genshin_dl.py -v 7.0.0 --lang en-us

# 国服 YuanShen
python3 genshin_dl.py -v 7.0.0 --region cn

# several voice packs at once
python3 genshin_dl.py -v 7.0.0 --lang zh-cn --lang ja-jp

# just the voice pack
python3 genshin_dl.py -v 7.0.0 --lang en-us --no-game

# faster, with md5 verification
python3 genshin_dl.py -v 7.0.0 --workers 24 --verify
```

### Inspect before downloading

```bash
# print the file list + sizes of a package instead of downloading
python3 genshin_dl.py -v 7.0.0 --list-files
python3 genshin_dl.py -v 7.0.0 --list-files --filter 'GenshinImpact\.exe'

# download only files matching a regex
python3 genshin_dl.py -v 7.0.0 --filter 'version|Launcher|\.exe$'
```

---

## Options

| Flag | Default | Description |
|------|---------|-------------|
| `-v, --version` | — | Version tag to download, e.g. `7.0.0`. Required unless `--list`. |
| `-l, --list` | off | List archived versions and exit. |
| `-r, --region` | `os` | `os` = international (Genshin Impact), `cn` = 国服 (YuanShen). |
| `-b, --branch` | `main` | `main` = released builds, `predownload` = pre-download snapshots. |
| `-o, --out` | `./GenshinImpact-<region>-<version>` | Output directory. |
| `--lang` | none | Add a voice pack. Repeatable: `zh-cn`, `en-us`, `ja-jp`, `ko-kr`. |
| `--no-game` | off | Skip the game body (voice packs only). |
| `--workers` | `8` | Parallel chunk downloads. |
| `--verify` | off | md5-verify every reconstructed file. |
| `--no-resume` | off | Re-download files that are already present. |
| `--all` | off | With `--list`: also scan pre-download snapshots. |
| `--list-files` | off | Print the file list instead of downloading. |
| `--filter` | none | Regex (Python `re`) to restrict which files are listed/downloaded. |

---

## How it works

1. **Resolve the version.** miHoYo's live `sophon_chunk/api/getBuild` only ever returns the
   newest build. The tool instead reads a public archive of that API's responses
   (`https://autopatch.hk4e.com/api_tracker`), which snapshots it over time, and finds the
   snapshot whose `tag` matches the requested version. That yields the `build_id`.
2. **Fetch the manifest.** `<manifest_download.url_prefix>/<manifest.id>` is a
   **zstd-compressed protobuf**. It is decompressed and parsed with a small built-in
   protobuf reader (no `protoc` needed). It lists every file, its size/md5, and the
   chunks it is made of.
3. **Download chunks.** Each chunk lives at
   `<chunk_download.url_prefix>/<Chunk.Id>`, where `Chunk.Id` is
   `xxhash64(compressed) + "_" + md5(uncompressed)`.
4. **Reassemble.** Each chunk is zstd-decompressed and written into place at its `Offset`
   inside the output file (via `os.pwrite`). No temp/staging copy, so disk usage stays at
   the final size.

```
Manifest { repeated File Files = 1; }
File {
  string Path = 1;
  repeated Chunk Chunks = 2;
  bool IsFolder = 3;
  int32 Size = 4;
  string Checksum = 5;      // md5
}
Chunk {
  string Id = 1;            // xxhash64_compressed_md5uncompressed
  string Checksum = 2;
  int32 Offset = 3;         // offset into the *decompressed* file
  int32 CompressedSize = 4;
  int32 UncompressedSize = 5;
  int32 Unknown = 6;
}
```

The launcher does the same thing on disk (`chunk/` → `staging/` → final); this tool writes
straight to the final layout instead.

### Resume

Files are written in place and a file whose existing size already matches the manifest is
skipped, so re-running the same command after an interruption continues where it stopped.
Use `--no-resume` to force a re-download.

### Caching

Version metadata and downloaded manifests are cached for 12 h under
`~/.cache/genshin_dl/` (override with `XDG_CACHE_HOME`), so `--list` is instant on re-runs.

---

## Versions found in the archive

| | international (`os`) | 国服 (`cn`) |
|--|--|--|
| 7.0.0 | `build_id=3XnPviMfoILi` | `build_id=K75N8sBHhKJk` |
| 7.1.0 | `build_id=sMXGW2ll3Fuu` | `build_id=dJsUs1m2gLGR` |

CDN hosts used: `autopatchhk.yuanshen.com` (international), `autopatchcn.yuanshen.com` (国服).

Rough sizes for the game body (compressed / extracted): ~121 GB / ~125 GB. Each voice pack
adds ~13–18 GB. Plan disk accordingly (the chunked mode avoids needing 2× space).

---

## Network tips

- If a VPN/proxy (e.g. Xray, Clash, sing-box TUN) is active, the game CDN can be routed
  through it and become very slow. Measured: **300 KB/s proxied vs 1.4 MB/s direct** for the
  same manifest. Set these to `DIRECT` or turn the proxy off:
  `*.yuanshen.com`, `*.hoyoverse.com`, `*.mihoyo.com`.
- Raise `--workers` (16–32) for a faster overall download on a good connection.

---

## Legal / fair use

This tool only fetches files that miHoYo's own official launcher fetches from miHoYo's own
public CDN. Please respect miHoYo's Terms of Service and local law; do not redistribute the
downloaded game files.

python3 /home/gugugu/Repo/genshin_spritz_setup.py \
  --game-dir /mnt/gs \
  --install-dir ./genshin-spritz
