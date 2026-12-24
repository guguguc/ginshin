#!/usr/bin/env python3
"""
Setup Spritz-Wine + DXVK + a fresh Wine prefix for Genshin Impact.

On macOS x86_64 use build_spritz_macos.py first, then --wine. The pinned
DXVK-macOS package in macos/dxvk.json is the default; --dxmt-dir selects
an external Metal backend instead. Linux still defaults to Twintail DXVK.
The macOS port is experimental and does not use YAAGL game patches.

This is a portable Linux x86_64 helper. It does NOT download the game and
does NOT need root. It downloads:

  * Spritz-Wine (patched Wine with the Steam stub used by Genshin)
  * Twintail's Proton runner, only to extract its bundled DXVK

and creates:

  <install-dir>/wine/
  <install-dir>/dxvk-twintail/
  <install-dir>/prefix/
  <install-dir>/genshin-spritz.sh

Requirements:
  * Linux x86_64
  * Python 3.10+
  * The native libraries required by Spritz-Wine (Arch package names:
    fontconfig freetype2 libx11 libxext libxi libxrandr libxkbcommon
    wayland libpulse libunwind libpcap)
  * A working graphical session for the initial wineboot.

The game directory may contain GenshinImpact.exe (international) or
YuanShen.exe (CN); the executable is detected automatically.

The Twintail Proton runner is a large archive (~350 MiB); only its
files/lib/wine/dxvk directory is extracted. Use --dxvk-source github to
download the much smaller official DXVK release instead.

The generated launcher enables MangoHud automatically when the `mangohud`
command is installed. Set GENSHIN_MANGOHUD=0 to disable it.

Examples:
  ./genshin_spritz_setup.py --dry-run
  ./genshin_spritz_setup.py --game-dir /mnt/gs
  ./genshin_spritz_setup.py --game-dir /mnt/gs --install-dir ~/.local/share/genshin-spritz
  ./genshin_spritz_setup.py --game-dir /mnt/gs --dxvk-source github
  ./genshin_spritz_setup.py --game-dir '/mnt/gs-cn/Genshin Impact Game'
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.error
import urllib.request
from pathlib import Path

GITHUB_API = "https://api.github.com"
WINE_REPO = "NelloKudo/spritz-wine"
DXVK_REPO = "doitsujin/dxvk"
TW_RUNNER_REPO = "TwintailTeam/proton-twintail"

# Used only if the GitHub API is unavailable/rate-limited.
WINE_FALLBACK_TAG = "spritz-wine-11.19-2"
WINE_FALLBACK_ASSET = "spritz-wine-tkg-staging-wow64-11.19-2-x86_64.tar.xz"
DXVK_FALLBACK_TAG = "v3.1.1"
DXVK_FALLBACK_ASSET = "dxvk-3.1.1.tar.gz"
TW_RUNNER_FALLBACK_TAG = "twintail-11.0-20261016-slr"
TW_RUNNER_FALLBACK_ASSET = "proton-twintail-11.0-20261016-slr-x86_64.tar.xz"
TW_RUNNER_FALLBACK_SHA256 = "bfb588d284dab8919546018b29672f47a9f92aeeb51ea73afb89d1085a73718e"


def log(message: str) -> None:
    print(message, flush=True)


def fail(message: str) -> "NoReturn":
    print(f"[!] {message}", file=sys.stderr, flush=True)
    raise SystemExit(1)


def http_json(url: str, token: str | None = None) -> dict:
    headers = {
        "User-Agent": "genshin-spritz-setup/1.0",
        "Accept": "application/vnd.github+json",
    }
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(url, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=60) as response:
            return json.load(response)
    except urllib.error.HTTPError as exc:
        body = exc.read().decode("utf-8", "replace")[:300]
        fail(f"GitHub API error {exc.code} for {url}: {body}")
    except urllib.error.URLError as exc:
        fail(f"cannot reach GitHub API: {exc}")


def fetch_release(repo: str, tag: str | None, token: str | None) -> dict:
    if tag:
        return http_json(f"{GITHUB_API}/repos/{repo}/releases/tags/{tag}", token)
    return http_json(f"{GITHUB_API}/repos/{repo}/releases/latest", token)


def pick_asset(release: dict, asset_name: str | None, suffix: str) -> dict:
    assets = release.get("assets") or []
    if asset_name:
        for asset in assets:
            if asset.get("name") == asset_name:
                return asset
        fail(f"asset not found in release {release.get('tag_name')}: {asset_name}")
    for asset in assets:
        if asset.get("name", "").endswith(suffix):
            return asset
    fail(f"no {suffix} asset found in release {release.get('tag_name')}")


def fallback_or_fetch(repo: str, tag: str | None, fallback_tag: str,
                      fallback_asset: str, suffix: str,
                      token: str | None) -> tuple[dict, dict, str]:
    """Return (release, asset, resolved_tag)."""
    requested_tag = tag or fallback_tag
    try:
        release = fetch_release(repo, tag, token)
        asset = pick_asset(release, fallback_asset if tag == fallback_tag else None, suffix)
        return release, asset, release.get("tag_name", requested_tag)
    except SystemExit:
        if tag:
            raise
        log(f"[*] GitHub API unavailable; using fallback {fallback_tag}")
        release = {
            "tag_name": fallback_tag,
            "assets": [{
                "name": fallback_asset,
                "browser_download_url": (
                    f"https://github.com/{repo}/releases/download/"
                    f"{fallback_tag}/{fallback_asset}"
                ),
                "digest": "",
                "size": 0,
            }],
        }
        return release, release["assets"][0], fallback_tag


def pick_twintail_runner_asset(release: dict) -> dict:
    for asset in release.get("assets") or []:
        name = asset.get("name", "")
        if (name.endswith(".tar.xz")
                and "x86_64" in name
                and "arm64" not in name
                and "_v3" not in name):
            return asset
    fail(f"no x86_64 Twintail runner archive in release {release.get('tag_name')}")


def fetch_twintail_runner(token: str | None, tag: str | None = None) -> tuple[dict, dict, str]:
    try:
        release = fetch_release(TW_RUNNER_REPO, tag, token)
        return release, pick_twintail_runner_asset(release), release.get("tag_name", tag or "")
    except SystemExit:
        if tag:
            raise
        log(f"[*] GitHub API unavailable; using Twintail runner fallback {TW_RUNNER_FALLBACK_TAG}")
        return ({
            "tag_name": TW_RUNNER_FALLBACK_TAG,
            "assets": [{
                "name": TW_RUNNER_FALLBACK_ASSET,
                "browser_download_url": (
                    f"https://github.com/{TW_RUNNER_REPO}/releases/download/"
                    f"{TW_RUNNER_FALLBACK_TAG}/{TW_RUNNER_FALLBACK_ASSET}"
                ),
                "digest": f"sha256:{TW_RUNNER_FALLBACK_SHA256}",
                "size": 0,
            }],
        }, {
            "name": TW_RUNNER_FALLBACK_ASSET,
            "browser_download_url": (
                f"https://github.com/{TW_RUNNER_REPO}/releases/download/"
                f"{TW_RUNNER_FALLBACK_TAG}/{TW_RUNNER_FALLBACK_ASSET}"
            ),
            "digest": f"sha256:{TW_RUNNER_FALLBACK_SHA256}",
            "size": 0,
        }, TW_RUNNER_FALLBACK_TAG)


def extract_twintail_dxvk(archive: Path, destination: Path, force: bool) -> None:
    if destination.exists() and not force:
        log(f"[*] already extracted: {destination}")
        return
    if destination.exists():
        shutil.rmtree(destination)

    with tempfile.TemporaryDirectory(prefix="twintail-dxvk-extract-") as temp:
        temp_path = Path(temp)
        log("[*] extracting DXVK from Twintail runner archive")
        with tarfile.open(archive, "r:*") as tar:
            wanted = [
                member for member in tar.getmembers()
                if member.isfile() and "/files/lib/wine/dxvk/" in member.name
            ]
            if not wanted:
                fail("Twintail runner does not contain files/lib/wine/dxvk")
            for index, member in enumerate(wanted, 1):
                if hasattr(tarfile, "data_filter"):
                    tar.extract(member, temp_path, filter="data")
                else:
                    tar.extract(member, temp_path)
                if sys.stdout.isatty():
                    progress_bar("extracting", index, len(wanted), final=index == len(wanted))
                elif index == len(wanted):
                    progress_bar("extracting", index, len(wanted), final=True)

        roots = list(temp_path.rglob("files/lib/wine/dxvk"))
        if not roots:
            fail("could not locate files/lib/wine/dxvk after extraction")
        source = roots[0]
        destination.mkdir(parents=True, exist_ok=True)
        for old_name, new_name in (("x86_64-windows", "x64"), ("i386-windows", "x32")):
            source_dir = source / old_name
            if not source_dir.is_dir():
                fail(f"Twintail DXVK is missing {old_name}: {source_dir}")
            shutil.copytree(source_dir, destination / new_name, dirs_exist_ok=True)
    log(f"[*] DXVK extracted: {destination}")


def human_bytes(value: int) -> str:
    value = max(0, int(value))
    for unit in ("B", "KiB", "MiB", "GiB"):
        if value < 1024 or unit == "GiB":
            return f"{value:.1f} {unit}" if unit != "B" else f"{value} B"
        value /= 1024.0
    return f"{value:.1f} GiB"


def progress_bar(label: str, done: int, total: int | None, final: bool = False) -> None:
    width = 28
    if total and total > 0:
        ratio = min(1.0, done / total)
        filled = int(width * ratio)
        bar = "#" * filled + "-" * (width - filled)
        text = (f"    {label} [{bar}] {ratio * 100:6.2f}% "
                f"{human_bytes(done)} / {human_bytes(total)}")
    else:
        text = f"    {label} {human_bytes(done)}"
    if sys.stdout.isatty():
        print("\r" + text, end="", flush=True)
        if final:
            print()
    elif final:
        print(text, flush=True)


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def download(url: str, destination: Path, expected_sha256: str | None = None) -> None:
    destination.parent.mkdir(parents=True, exist_ok=True)

    if destination.exists():
        if expected_sha256:
            actual = sha256_file(destination)
            if actual.lower() == expected_sha256.lower():
                log(f"[*] cached: {destination}")
                return
            log(f"[*] checksum mismatch in cache, re-downloading: {destination}")
            destination.unlink()
        else:
            log(f"[*] cached: {destination}")
            return

    part = destination.with_name(destination.name + ".part")
    if part.exists():
        part.unlink()

    log(f"[*] downloading: {url}")

    # Prefer curl: GitHub release redirects can drop long-lived urllib
    # connections. curl handles redirects, retries and resumable transfers.
    curl = shutil.which("curl")
    if curl:
        for attempt in range(1, 3):
            if part.exists():
                part.unlink()
            log(f"[*] curl attempt {attempt}/2")
            command = [
                curl, "-4", "-fL", "--retry", "5", "--retry-all-errors",
                "--retry-delay", "2", "--connect-timeout", "20",
                "--max-time", "3600", "--progress-bar",
                "-o", str(part), url,
            ]
            try:
                subprocess.run(command, check=True)
            except subprocess.CalledProcessError:
                if part.exists():
                    part.unlink()
                continue
            if not part.exists() or part.stat().st_size == 0:
                if part.exists():
                    part.unlink()
                continue
            if expected_sha256:
                actual = sha256_file(part)
                if actual.lower() != expected_sha256.lower():
                    log(f"[*] curl checksum mismatch: {actual}")
                    part.unlink()
                    continue
                log("[*] checksum OK")
            part.replace(destination)
            return
        log("[*] curl failed; falling back to urllib")

    if part.exists():
        part.unlink()
    req = urllib.request.Request(
        url,
        headers={"User-Agent": "genshin-spritz-setup/1.0"},
    )
    digest = hashlib.sha256()
    downloaded = 0
    try:
        with urllib.request.urlopen(req, timeout=120) as response, part.open("wb") as handle:
            total = int(response.headers.get("Content-Length") or 0) or None
            last_percent = -10
            last_bytes = 0
            while True:
                chunk = response.read(1024 * 1024)
                if not chunk:
                    break
                handle.write(chunk)
                digest.update(chunk)
                downloaded += len(chunk)
                if total:
                    percent = int(downloaded * 100 / total)
                    if sys.stdout.isatty() or percent >= last_percent + 10:
                        progress_bar("download", downloaded, total)
                        last_percent = percent
                elif downloaded - last_bytes >= 64 * 1024 * 1024:
                    progress_bar("download", downloaded, None)
                    last_bytes = downloaded
            if total:
                progress_bar("download", downloaded, total, final=True)
            else:
                progress_bar("download", downloaded, None, final=True)
    except Exception:
        if part.exists():
            part.unlink()
        raise

    if expected_sha256:
        actual = digest.hexdigest()
        if actual.lower() != expected_sha256.lower():
            part.unlink()
            fail(f"checksum mismatch for {destination.name}: {actual}")
        log("[*] checksum OK")

    part.replace(destination)


def extract_tar(archive: Path, destination: Path) -> Path:
    destination.mkdir(parents=True, exist_ok=True)
    log(f"[*] extracting: {archive.name}")
    with tarfile.open(archive, "r:*") as tar:
        if hasattr(tarfile, "data_filter"):
            tar.extractall(destination, filter="data")
        else:
            tar.extractall(destination)
    entries = [p for p in destination.iterdir() if p.name not in (".", "..")]
    if len(entries) == 1 and entries[0].is_dir():
        return entries[0]
    return destination


def install_archive(archive: Path, destination: Path, force: bool) -> None:
    if destination.exists() and not force:
        log(f"[*] already installed: {destination}")
        return
    if destination.exists():
        shutil.rmtree(destination)
    with tempfile.TemporaryDirectory(prefix="genshin-spritz-extract-") as temp:
        root = extract_tar(archive, Path(temp))
        if destination.exists():
            shutil.rmtree(destination)
        shutil.move(str(root), str(destination))
    log(f"[*] installed: {destination}")


def install_macos_dxvk(install_dir: Path) -> Path:
    """Install only six DXVK DLLs; never import another launcher's prefix."""
    manifest = json.loads((Path(__file__).resolve().parent / "macos" / "dxvk.json").read_text())
    archive = install_dir / ".cache" / manifest["archive"]
    if not archive.exists():
        cached = (Path.home() / "Library/Application Support/GameCasks/CasksDownloads/dxvk"
                  / manifest["archive"])
        if cached.is_file() and sha256_file(cached) == manifest["sha256"]:
            archive.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(cached, archive)
            log(f"[*] reusing hash-verified local DXVK archive: {cached}")
    download(manifest["url"], archive, manifest["sha256"])
    destination = install_dir / "dxvk-macos"
    hashes = {}
    with tarfile.open(archive, "r:gz") as tar:
        for arch in ("x64", "x32"):
            for name in ("d3d11.dll", "dxgi.dll", "d3d10core.dll"):
                relative = f"{arch}/{name}"
                member = tar.getmember(f"{manifest['directory']}/{relative}")
                if not member.isfile() or not 0 < member.size <= 64 * 1024 * 1024:
                    fail(f"invalid DXVK archive member: {member.name}")
                with tar.extractfile(member) as handle:
                    data = handle.read()
                digest = hashlib.sha256(data).hexdigest()
                target = destination / relative
                if target.is_symlink() or (target.exists() and sha256_file(target) != digest):
                    fail(f"refusing to overwrite existing DXVK file: {target}")
                if not target.exists():
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_bytes(data)
                hashes[relative] = digest
    provenance = dict(manifest, files=hashes)
    marker = destination / "provenance.json"
    if marker.is_symlink() or (marker.exists() and json.loads(marker.read_text()) != provenance):
        fail(f"refusing to overwrite existing DXVK provenance: {marker}")
    marker.write_text(json.dumps(provenance, indent=2) + "\n")
    return destination


def wine_env(prefix: Path, extra: dict[str, str] | None = None) -> dict[str, str]:
    env = os.environ.copy()
    env.update({
        "WINEPREFIX": str(prefix),
        "WINEARCH": "win64",
        "WINEDEBUG": "-all",
        "WINEDLLOVERRIDES": "mscoree=d;mshtml=d",
    })
    if extra:
        env.update(extra)
    return env


def run(command: list[str], env: dict[str, str], timeout: int | None = None) -> subprocess.CompletedProcess:
    log("[*] " + " ".join(shlex.quote(part) for part in command))
    return subprocess.run(command, env=env, check=True, timeout=timeout)


def windows_path(wine: Path, prefix: Path, path: Path) -> str:
    result = subprocess.run(
        [str(wine), "winepath", "-w", str(path)],
        env=wine_env(prefix),
        check=True,
        capture_output=True,
        text=True,
        timeout=60,
    )
    value = result.stdout.strip().replace("\r", "")
    if not value:
        fail(f"winepath returned no path for {path}")
    return value


def write_launcher(install_dir: Path, wine: Path, prefix: Path,
                   game_exe_win: str, game_dir: Path,
                   use_dxvk: bool = True, macos: bool = False,
                   native_env: dict[str, str] | None = None) -> Path:
    launcher = install_dir / "genshin-spritz.sh"
    log_file = install_dir / "genshin-spritz.log"
    native_exports = "\n".join(f"export {name}={shlex.quote(value)}"
                               for name, value in (native_env or {}).items()
                               if name in ("VK_DRIVER_FILES", "MESA_SHADER_CACHE_DIR",
                                           "DYLD_FALLBACK_LIBRARY_PATH"))
    content = f"""#!/usr/bin/env bash
# Generated by genshin_spritz_setup.py
set -u

unset SteamGameId SteamAppId SteamOS
unset STEAM_COMPAT_APP_ID STEAM_COMPAT_DATA_PATH STEAM_COMPAT_INSTALL_PATH
unset STEAM_COMPAT_CLIENT_INSTALL_PATH STEAM_COMPAT_TOOL_PATHS
unset STEAM_COMPAT_LIBRARY_PATHS STEAM_COMPAT_SHADER_PATH STEAM_COMPAT_CONFIG
unset PROTON_LOG PROTONFIXES_DISABLE

export WINEPREFIX={shlex.quote(str(prefix))}
export WINEARCH="win64"
export WINE_ENABLE_STEAM_STUB="1"
export WINE_ENABLE_TIMEOUT_FIX="1"
export WINEDLLOVERRIDES={shlex.quote('d3d11,dxgi,d3d10core=n,b' if use_dxvk else 'mscoree=d;mshtml=d')}
export WINEDEBUG="${{WINEDEBUG:-err+all}}"
{native_exports}

LOG={shlex.quote(str(log_file))}
mkdir -p "$(dirname "$LOG")"
export DXVK_LOG_PATH="${{DXVK_LOG_PATH:-$(dirname "$LOG")}}"

COMMAND=({shlex.quote(str(wine))} {shlex.quote(game_exe_win)})
MANGOHUD_WRAP=""
if [ "$(uname -s)" = "Linux" ] && [ "${{GENSHIN_MANGOHUD:-1}}" = "1" ] && command -v mangohud >/dev/null 2>&1; then
    MANGOHUD_WRAP="mangohud"
    COMMAND=(mangohud "${{COMMAND[@]}}")
    export MANGOHUD=1
    if [ -f "$HOME/.config/MangoHud/MangoHud.conf" ]; then
        export MANGOHUD_CONFIGFILE="$HOME/.config/MangoHud/MangoHud.conf"
    fi
fi

{{
    echo
    echo "===== $(date '+%Y-%m-%dT%H:%M:%S%z') start pid=$$ ====="
    echo "WINEPREFIX=$WINEPREFIX"
    echo "WINEDLLOVERRIDES=$WINEDLLOVERRIDES"
    echo "mangohud=${{MANGOHUD_WRAP:-disabled}}"
    printf 'command: '
    printf '%q ' "${{COMMAND[@]}}" "$@"
    printf '\\n'
    if [ "${{GENSHIN_DRY_RUN:-0}}" = "1" ]; then
        echo "dry run: not launching"
        exit 0
    fi
    cd -- {shlex.quote(str(game_dir))} || exit 1
    "${{COMMAND[@]}}" "$@"
    rc=$?
    echo "===== $(date '+%Y-%m-%dT%H:%M:%S%z') exit rc=$rc ====="
    exit "$rc"
}} 2>&1 | tee -a "$LOG"
exit "${{PIPESTATUS[0]}}"
"""
    launcher.write_text(content, encoding="utf-8")
    launcher.chmod(0o755)
    if macos:
        command_launcher = install_dir / "genshin-spritz.command"
        command_launcher.write_text(
            "#!/bin/bash\nexec /bin/bash " + shlex.quote(str(launcher)) + ' "$@"\n',
            encoding="utf-8",
        )
        command_launcher.chmod(0o755)
    return launcher


def macos_runtime(wine: Path) -> Path:
    """Require the isolated Spritz build, never silently use a YAAGL binary."""
    from build_spritz_macos import PATCHES, SPRITZ_COMMIT, WINE_COMMIT
    from macos_patch_plan import DISCONNECT, LOCAL_PATCH, PROFILES, selected_patches

    root = wine.parent.parent
    marker = root / "spritz-macos-build.json"
    if not wine.is_file() or not os.access(wine, os.X_OK) or not marker.is_file():
        fail("macOS requires an isolated Spritz build. Run build_spritz_macos.py first; "
             "a Linux or unmodified YAAGL Wine is not a substitute")
    try:
        metadata = json.loads(marker.read_text())
    except (ValueError, OSError) as exc:
        fail(f"invalid macOS build metadata: {exc}")
    recorded = metadata.get("patches", {})
    if (not isinstance(recorded, dict)
            or metadata.get("wine_commit") != WINE_COMMIT
            or metadata.get("spritz_commit") != SPRITZ_COMMIT
            or metadata.get("architecture") != "x86_64"):
        fail(f"unexpected macOS build metadata: {marker}")
    if metadata.get("schema") == 2:
        profile = metadata.get("profile")
        if profile not in PROFILES or set(recorded) != set(selected_patches(profile)):
            fail(f"incomplete/unknown macOS patch profile: {marker}")
        local = metadata.get("local_patches", {})
        if DISCONNECT in selected_patches(profile) and set(local) != {LOCAL_PATCH}:
            fail(f"missing rebased macOS patch metadata: {marker}")
    elif set(recorded) != set(PATCHES):
        fail(f"unexpected legacy macOS build metadata: {marker}")
    # A manifest is provenance information, not proof that the game works.
    return root


def dxmt_files(directory: Path) -> list[tuple[Path, str]]:
    """Accept both older flat and current architecture-specific DXMT layouts."""
    windows = directory / "x86_64-windows"
    unix = directory / "x86_64-unix"
    if not windows.is_dir():
        windows = directory
    if not unix.is_dir():
        unix = directory
    files = [(windows / name, "x86_64-windows") for name in
             ("d3d10core.dll", "d3d11.dll", "dxgi.dll", "winemetal.dll")]
    files.append((unix / "winemetal.so", "x86_64-unix"))
    for source, _ in files:
        if not source.is_file():
            fail(f"incomplete x86_64 DXMT backend: {source}")
    return files


def setup_macos(args: argparse.Namespace, install_dir: Path, prefix: Path,
                game_dir: Path, game_exe: Path) -> None:
    if args.wine_tag:
        fail("macOS requires a locally built Wine; --wine-tag is Linux-only")
    if args.force:
        fail("--force is disabled for the experimental Mac port; use a new install directory/prefix")
    wine = (Path(args.wine).expanduser().resolve() if args.wine
            else install_dir / "wine" / "bin" / "wine")
    root = macos_runtime(wine)
    # Do not alter an existing prefix, including YAAGL's prefix or registry.
    if prefix.exists():
        fail(f"Mac setup requires a new prefix; existing directory will not be changed: {prefix}")
    if (prefix == game_dir or prefix in game_dir.parents or game_dir in prefix.parents
            or prefix == root or prefix in root.parents or root in prefix.parents):
        fail("prefix must be separate from the game directory and Wine runtime")
    if args.no_dxvk and args.dxmt_dir:
        fail("--no-dxvk and --dxmt-dir are mutually exclusive on macOS")
    local_dxvk = getattr(args, "dxvk_dir", None)
    if local_dxvk and (args.no_dxvk or args.dxmt_dir):
        fail("--dxvk-dir cannot be combined with --no-dxvk or --dxmt-dir")
    backend = dxmt_files(Path(args.dxmt_dir).expanduser().resolve()) if args.dxmt_dir else []
    use_dxvk = not args.no_dxvk and not args.dxmt_dir
    dxvk_dir = Path(local_dxvk).expanduser().resolve() if local_dxvk else None
    native_env = {}
    icd = getattr(args, "vulkan_icd", None)
    if icd:
        icd = Path(icd).expanduser().resolve()
        if not icd.is_file():
            fail(f"Vulkan ICD file not found: {icd}")
        native_env["VK_DRIVER_FILES"] = str(icd)
    libraries = [Path(p).expanduser().resolve() for p in getattr(args, "native_library_dir", [])]
    if any(not p.is_dir() for p in libraries):
        fail("every --native-library-dir must be an existing directory")
    if libraries:
        native_env["DYLD_FALLBACK_LIBRARY_PATH"] = ":".join(map(str, libraries)) + ":/usr/local/lib:/usr/lib"
    native_env["MESA_SHADER_CACHE_DIR"] = str(install_dir / "mesa-shader-cache")
    env = wine_env(prefix, native_env)
    if dxvk_dir:
        for arch in ("x64", "x32"):
            for name in ("d3d11.dll", "dxgi.dll", "d3d10core.dll"):
                if not (dxvk_dir / arch / name).is_file():
                    fail(f"incomplete DXVK backend: {dxvk_dir / arch / name}")
    log(f"[*] experimental macOS Spritz runtime: {wine}")
    log(f"[*] new prefix: {prefix}")
    log(f"[*] game: {game_exe}")
    graphics = "Wine built-in (diagnostic only)"
    if backend:
        graphics = "DXMT (external backend)"
    elif use_dxvk:
        graphics = f"DXVK ({dxvk_dir or args.dxvk_source})"
    log(f"[*] graphics: {graphics}")
    if args.dry_run:
        log("[*] dry-run: configuration validated; no Wine commands or file changes")
        return
    # Smoke-test the Mach-O loader before creating the prefix or installing graphics.
    try:
        run([str(wine), "--version"], env, timeout=60)
    except (OSError, subprocess.CalledProcessError, subprocess.TimeoutExpired) as exc:
        fail(f"Mac Wine failed to start: {exc}; inspect native dependencies with otool -L {shlex.quote(str(wine))}")
    install_dir.mkdir(parents=True, exist_ok=True)
    if use_dxvk and dxvk_dir is None:
        token = os.environ.get("GITHUB_TOKEN") or None
        cache = install_dir / ".cache"
        if args.dxvk_source == "macos":
            dxvk_dir = install_macos_dxvk(install_dir)
        elif args.dxvk_source == "twintail":
            _, asset, tag = fetch_twintail_runner(token, args.tw_runner_tag)
            dxvk_dir = install_dir / "dxvk-twintail"
        else:
            _, asset, tag = fallback_or_fetch(DXVK_REPO, args.dxvk_tag,
                                             DXVK_FALLBACK_TAG, DXVK_FALLBACK_ASSET,
                                             ".tar.gz", token)
            dxvk_dir = install_dir / f"dxvk-{tag.lstrip('v')}"
        if args.dxvk_source != "macos":
            archive = cache / asset["name"]
            download(asset["browser_download_url"], archive,
                     (asset.get("digest") or "").removeprefix("sha256:") or None)
            if args.dxvk_source == "twintail":
                extract_twintail_dxvk(archive, dxvk_dir, False)
            else:
                install_archive(archive, dxvk_dir, False)
    Path(native_env["MESA_SHADER_CACHE_DIR"]).mkdir(exist_ok=True)
    prefix.mkdir(parents=True)
    run([str(wine), "wineboot", "-u"], env, timeout=180)
    run([str(root / "bin" / "wineserver"), "-w"], env, timeout=180)
    system32 = prefix / "drive_c" / "windows" / "system32"
    if not system32.is_dir():
        fail(f"wineboot did not create system32: {system32}")
    for source, architecture in backend:
        target_dir = root / "lib" / "wine" / architecture
        if not target_dir.is_dir():
            fail(f"Wine library layout incompatible with DXMT: {target_dir}")
        target = target_dir / source.name
        if target.is_symlink():
            fail(f"refusing to replace symlink in runtime: {target}")
        shutil.copy2(source, target)
        if architecture.endswith("windows"):
            # wineboot may have created builtin DLL symlinks; replace the link,
            # never follow it into the runtime or another installation.
            destination = system32 / source.name
            if destination.is_symlink():
                destination.unlink()
            shutil.copy2(source, destination)
    if use_dxvk:
        for arch, folder in (("x64", "system32"), ("x32", "syswow64")):
            destination = prefix / "drive_c" / "windows" / folder
            if not destination.is_dir():
                fail(f"missing prefix directory: {destination}")
            for name in ("d3d11.dll", "dxgi.dll", "d3d10core.dll"):
                source = dxvk_dir / arch / name
                if not source.is_file():
                    fail(f"missing DXVK DLL: {source}")
                target = destination / name
                if target.is_symlink():
                    target.unlink()
                shutil.copy2(source, target)
    if backend or use_dxvk:
        for dll in ("d3d11", "dxgi", "d3d10core"):
            run([str(wine), "reg", "add", "HKCU\\Software\\Wine\\DllOverrides",
                 "/v", dll, "/d", "native,builtin", "/f"], env, timeout=60)
    # The standard Z: mapping accesses the game without changing its files.
    game_exe_win = "Z:" + str(game_exe).replace("/", "\\")
    launcher = write_launcher(install_dir, wine, prefix, game_exe_win,
                              game_dir, use_dxvk=bool(backend) or use_dxvk, macos=True,
                              native_env=native_env)
    log(f"[*] launcher: {launcher}")
    log("[*] setup finished; this is not a successful game-launch test")


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Download Spritz-Wine + DXVK and create a fresh Genshin prefix.",
    )
    parser.add_argument("--install-dir", default="~/.local/share/genshin-spritz",
                        help="installation directory (default: ~/.local/share/genshin-spritz)")
    parser.add_argument("--prefix", default=None,
                        help="Wine prefix directory (default: <install-dir>/prefix)")
    parser.add_argument("--game-dir", default="/mnt/gs",
                        help="game directory containing GenshinImpact.exe or YuanShen.exe (default: /mnt/gs)")
    parser.add_argument("--wine-tag", default=None,
                        help="Spritz-Wine release tag (default: latest)")
    parser.add_argument("--wine", default=None,
                        help="macOS only: bin/wine from build_spritz_macos.py")
    parser.add_argument("--dxmt-dir", default=None,
                        help="macOS only: x86_64 DXMT graphics backend directory")
    parser.add_argument("--dxvk-dir", default=None,
                        help="macOS only: existing DXVK directory with x64/x32 DLLs")
    parser.add_argument("--vulkan-icd", default=None,
                        help="macOS only: Vulkan ICD JSON to use in setup and launcher")
    parser.add_argument("--native-library-dir", action="append", default=[],
                        help="macOS only: native dylib search directory (repeatable)")
    parser.add_argument("--dxvk-tag", default=None,
                        help="GitHub DXVK release tag (default: latest; implies --dxvk-source github)")
    parser.add_argument("--tw-runner-tag", default=None,
                        help="Twintail Proton runner tag (default: latest)")
    parser.add_argument("--dxvk-source", choices=("macos", "twintail", "github"),
                        default=None,
                        help="DXVK source (default: pinned DXVK-macOS on macOS; Twintail on Linux)")
    parser.add_argument("--force", action="store_true",
                        help="re-download/re-extract Wine and DXVK, and recreate the prefix")
    parser.add_argument("--no-dxvk", action="store_true",
                        help="create the prefix without installing DXVK")
    parser.add_argument("--dry-run", action="store_true",
                        help="resolve versions and print paths without downloading")
    args = parser.parse_args()

    if args.dxvk_tag:
        args.dxvk_source = "github"

    system = platform.system()
    if system not in ("Linux", "Darwin"):
        fail("this script supports Linux and experimental macOS only")
    if args.dxvk_source is None:
        args.dxvk_source = "macos" if system == "Darwin" else "twintail"
        if args.tw_runner_tag:
            args.dxvk_source = "twintail"
    if system == "Linux" and args.dxvk_source == "macos":
        fail("--dxvk-source macos is macOS-only")
    if platform.machine().lower() not in ("x86_64", "amd64"):
        fail("this script currently supports x86_64 only")

    token = os.environ.get("GITHUB_TOKEN") or None
    if system == "Darwin" and args.install_dir == "~/.local/share/genshin-spritz":
        args.install_dir = "~/.local/share/genshin-spritz-mac"
    if system == "Linux" and (args.wine or args.dxmt_dir or args.dxvk_dir
                               or args.vulkan_icd or args.native_library_dir):
        fail("local Wine/backend and native library options are macOS-only")
    install_dir = Path(args.install_dir).expanduser().resolve()
    prefix = (Path(args.prefix).expanduser().resolve()
              if args.prefix else install_dir / "prefix")
    game_dir = Path(args.game_dir).expanduser().resolve()
    game_exe = game_dir / "GenshinImpact.exe"
    if not game_exe.is_file() and (game_dir / "YuanShen.exe").is_file():
        game_exe = game_dir / "YuanShen.exe"

    if not args.dry_run and not game_dir.is_dir():
        fail(f"game directory not found: {game_dir}")
    if not args.dry_run and not game_exe.is_file():
        fail(f"neither GenshinImpact.exe nor YuanShen.exe found in: {game_dir}")

    if system == "Darwin":
        setup_macos(args, install_dir, prefix, game_dir, game_exe)
        return

    log("[*] resolving releases")
    wine_release, wine_asset, wine_tag = fallback_or_fetch(
        WINE_REPO, args.wine_tag, WINE_FALLBACK_TAG, WINE_FALLBACK_ASSET,
        ".tar.xz", token,
    )

    dxvk_asset = None
    dxvk_tag = ""
    tw_runner_asset = None
    tw_runner_tag = ""
    dxvk_dir: Path | None = None
    if not args.no_dxvk:
        if args.dxvk_source == "twintail":
            log("[*] resolving Twintail runner for its bundled DXVK")
            _, tw_runner_asset, tw_runner_tag = fetch_twintail_runner(
                token, args.tw_runner_tag,
            )
            dxvk_dir = install_dir / "dxvk-twintail"
            dxvk_label = f"Twintail ({tw_runner_tag})"
        else:
            _, dxvk_asset, dxvk_tag = fallback_or_fetch(
                DXVK_REPO, args.dxvk_tag, DXVK_FALLBACK_TAG, DXVK_FALLBACK_ASSET,
                ".tar.gz", token,
            )
            dxvk_version = dxvk_tag.lstrip("v")
            dxvk_dir = install_dir / f"dxvk-{dxvk_version}"
            dxvk_label = dxvk_version

    log(f"[*] Spritz-Wine: {wine_tag}")
    if not args.no_dxvk:
        log(f"[*] DXVK:        {dxvk_label}")
    log(f"[*] install dir: {install_dir}")
    log(f"[*] prefix:      {prefix}")
    log(f"[*] game:        {game_exe}")
    log(f"[*] wine asset:  {wine_asset.get('name')}")
    if not args.no_dxvk and args.dxvk_source == "twintail":
        log(f"[*] runner asset:{tw_runner_asset.get('name')} (large archive, DXVK only is extracted)")
    elif not args.no_dxvk:
        log(f"[*] dxvk asset:  {dxvk_asset.get('name')}")

    if args.dry_run:
        log("[*] dry-run: no files downloaded or changed")
        return

    install_dir.mkdir(parents=True, exist_ok=True)
    cache_dir = install_dir / ".cache"
    cache_dir.mkdir(parents=True, exist_ok=True)

    wine_archive = cache_dir / str(wine_asset["name"])
    wine_digest = (wine_asset.get("digest") or "").split(":", 1)[-1] or None
    download((wine_asset.get("browser_download_url") or
              f"https://github.com/{WINE_REPO}/releases/download/{wine_tag}/{wine_archive.name}"),
             wine_archive, wine_digest)

    wine_dir = install_dir / "wine"
    install_archive(wine_archive, wine_dir, args.force)

    if not args.no_dxvk:
        if args.dxvk_source == "twintail":
            tw_archive = cache_dir / str(tw_runner_asset["name"])
            tw_digest = (tw_runner_asset.get("digest") or "").split(":", 1)[-1] or None
            download((tw_runner_asset.get("browser_download_url") or
                      f"https://github.com/{TW_RUNNER_REPO}/releases/download/"
                      f"{tw_runner_tag}/{tw_archive.name}"),
                     tw_archive, tw_digest)
            assert dxvk_dir is not None
            extract_twintail_dxvk(tw_archive, dxvk_dir, args.force)
        else:
            dxvk_archive = cache_dir / str(dxvk_asset["name"])
            dxvk_digest = (dxvk_asset.get("digest") or "").split(":", 1)[-1] or None
            download((dxvk_asset.get("browser_download_url") or
                      f"https://github.com/{DXVK_REPO}/releases/download/"
                      f"{dxvk_tag}/{dxvk_archive.name}"),
                     dxvk_archive, dxvk_digest)
            assert dxvk_dir is not None
            install_archive(dxvk_archive, dxvk_dir, args.force)

    wine = wine_dir / "bin" / "wine"
    wineboot = wine_dir / "bin" / "wineboot"
    if not wine.is_file():
        fail(f"wine binary not found after extraction: {wine}")
    wineboot_cmd = [str(wineboot), "-u"] if wineboot.is_file() else [str(wine), "wineboot", "-u"]
    try:
        run([str(wine), "--version"], wine_env(prefix), timeout=60)
    except subprocess.CalledProcessError:
        fail(f"wine failed to start; check missing native libraries with: ldd {wine}")

    if args.force and prefix.exists():
        shutil.rmtree(prefix)
    if args.force or not (prefix / "drive_c").is_dir():
        prefix.mkdir(parents=True, exist_ok=True)
        run(wineboot_cmd, wine_env(prefix), timeout=180)
    else:
        log(f"[*] reusing existing prefix: {prefix}")

    if not args.no_dxvk:
        assert dxvk_dir is not None
        system32 = prefix / "drive_c" / "windows" / "system32"
        syswow64 = prefix / "drive_c" / "windows" / "syswow64"
        if not system32.is_dir():
            fail(f"prefix system32 not found: {system32}")
        for source_dir, destination in ((dxvk_dir / "x64", system32),
                                         (dxvk_dir / "x32", syswow64)):
            if not source_dir.is_dir():
                fail(f"DXVK directory missing: {source_dir}")
            for dll in source_dir.glob("*.dll"):
                shutil.copy2(dll, destination / dll.name)
        for dll in ("d3d11", "dxgi", "d3d10core"):
            run([str(wine), "reg", "add", "HKCU\\Software\\Wine\\DllOverrides",
                 "/v", dll, "/d", "native,builtin", "/f"],
                wine_env(prefix), timeout=60)

    game_exe_win = windows_path(wine, prefix, game_exe)
    launcher = write_launcher(install_dir, wine, prefix, game_exe_win, game_dir,
                              use_dxvk=not args.no_dxvk)

    log("")
    log("[*] done")
    log(f"[*] wine:     {wine}")
    log(f"[*] prefix:   {prefix}")
    if not args.no_dxvk:
        log(f"[*] dxvk:     {dxvk_dir}")
    log(f"[*] launcher: {launcher}")
    log("")
    log(f"Run: {shlex.quote(str(launcher))}")


if __name__ == "__main__":
    main()
