#!/usr/bin/env python3
"""Experimental macOS x86_64 Wine build using only selected Spritz patches.

No YAAGL game patches, Wine-Staging patches, or Linux build scripts are used.
Dependencies are checked, never installed automatically. Python 3.9+.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import shlex
import shutil
import subprocess
from pathlib import Path

from macos_patch_plan import CORE, DISCONNECT, LOCAL_PATCH, PROFILES, patch_report, selected_patches

SPRITZ_URL = "https://github.com/NelloKudo/spritz-wine.git"
SPRITZ_COMMIT = "98d6778e669ac80dd8f52d81c6177f1ac80a0044"
WINE_URL = "https://github.com/wine-mirror/wine.git"
WINE_COMMIT = "455e3509b98a6919fd4ad1def4803e08c41c03b2"
# Kept as a public list of the required loader/timeout features for callers.
PATCHES = tuple(Path(name).name for name in CORE)
SIGSYS_PATCH = "patches/macos/0002-ntdll-Restore-thread-state-after-SIGSYS.patch"
SIGSYS_FILE = "dlls/ntdll/unix/signal_x86_64.c"


def sigsys_overlay(work: Path, source: Path, prepared_commit: str,
                   enabled: bool, apply: bool = False) -> dict:
    """Track an opt-in native fix separately from immutable Spritz preparation."""
    marker = work / "native-fixes.json"
    patch = Path(__file__).resolve().parent / SIGSYS_PATCH
    digest = hashlib.sha256(patch.read_bytes()).hexdigest()
    if marker.exists():
        if not enabled:
            raise ValueError("workspace has the SIGSYS fix; pass --macos-sigsys-fix or use a fresh --work-dir")
        recorded = json.loads(marker.read_text())
        base = subprocess.check_output(["git", "show", f"{prepared_commit}:{SIGSYS_FILE}"], cwd=source)
        expected = {"prepared_commit": prepared_commit, "patch": SIGSYS_PATCH,
                    "patch_sha256": digest, "base_sha256": hashlib.sha256(base).hexdigest(),
                    "file": SIGSYS_FILE,
                    "file_sha256": hashlib.sha256((source / SIGSYS_FILE).read_bytes()).hexdigest()}
        if recorded != expected:
            raise ValueError("native fix provenance changed; existing source will not be overwritten")
        run(["git", "apply", "--reverse", "--check", str(patch)], source)
        return recorded
    if not enabled or not apply:
        return {}
    before = hashlib.sha256((source / SIGSYS_FILE).read_bytes()).hexdigest()
    run(["git", "apply", "--check", str(patch)], source)
    run(["git", "apply", str(patch)], source)
    recorded = {"prepared_commit": prepared_commit, "patch": SIGSYS_PATCH,
                "patch_sha256": digest, "base_sha256": before, "file": SIGSYS_FILE,
                "file_sha256": hashlib.sha256((source / SIGSYS_FILE).read_bytes()).hexdigest()}
    marker.write_text(json.dumps(recorded, indent=2) + "\n")
    return recorded


def run(command: list[str], cwd: Path | None = None) -> None:
    print("[*] " + shlex.join(command), flush=True)
    subprocess.run(command, cwd=cwd, check=True)


def output(command: list[str], cwd: Path) -> str:
    return subprocess.check_output(command, cwd=cwd, text=True).strip()


def checkout(url: str, commit: str, path: Path, expected_head: str | None = None) -> None:
    """Only create new checkouts; never reset or clean existing user files."""
    if not path.exists():
        run(["git", "init", str(path)])
        run(["git", "fetch", "--depth", "1", url, commit], path)
        run(["git", "checkout", "--detach", "FETCH_HEAD"], path)
    if output(["git", "rev-parse", "HEAD"], path) != (expected_head or commit):
        raise ValueError(f"unexpected commit in {path}; use a fresh --work-dir")


def prepare(work: Path, profile: str = "portable", macos_sigsys_fix: bool = False) -> tuple[Path, dict]:
    work.mkdir(parents=True, exist_ok=True)
    spritz, source = work / "spritz", work / "wine"
    marker = work / "prepared.json"
    previous = json.loads(marker.read_text()) if marker.exists() else None
    checkout(SPRITZ_URL, SPRITZ_COMMIT, spritz)
    checkout(WINE_URL, WINE_COMMIT, source,
             previous.get("prepared_commit") if previous else None)
    if output(["git", "status", "--porcelain"], spritz):
        raise ValueError(f"modified Spritz checkout: {spritz}")
    report = patch_report(spritz, profile)
    patches = [(Path(__file__).resolve().parent / LOCAL_PATCH if name == DISCONNECT
                else spritz / "patches" / name) for name in selected_patches(profile)]
    manifest = {
        "schema": 2,
        "experimental": True,
        "profile": profile,
        "spritz_commit": SPRITZ_COMMIT,
        "wine_commit": WINE_COMMIT,
        "architecture": "x86_64",
        "patches": {name: hashlib.sha256((spritz / "patches" / name).read_bytes()).hexdigest()
                    for name in selected_patches(profile)},
        "local_patches": ({LOCAL_PATCH: hashlib.sha256(patches[0].read_bytes()).hexdigest()}
                          if DISCONNECT in selected_patches(profile) else {}),
        "patch_report": report,
    }
    if marker.exists():
        if {k: v for k, v in previous.items() if k != "prepared_commit"} != manifest:
            raise ValueError("preparation metadata changed; use a fresh --work-dir")
        # The recorded commit and patch hashes identify the prepared tree.
        # Do not reverse-check a whole series against the final tree: later
        # dependent patches can legitimately change earlier patch context.
        generated_marker = work / "generated-files.json"
        generated = json.loads(generated_marker.read_text()) if generated_marker.exists() else {}
        allowed = []
        native_fix = sigsys_overlay(work, source, previous["prepared_commit"], macos_sigsys_fix)
        if native_fix:
            allowed.append(f":(exclude){SIGSYS_FILE}")
        if generated.get("prepared_commit") == previous.get("prepared_commit"):
            for name, digest in generated.get("files", {}).items():
                if name not in ("configure", "include/config.h.in", "dlls/ntdll/ntsyscalls.h"):
                    raise ValueError("unexpected generated-file entry")
                if hashlib.sha256((source / name).read_bytes()).hexdigest() != digest:
                    raise ValueError(f"generated file changed: {name}")
                allowed.append(f":(exclude){name}")
        run(["git", "diff", "--exit-code", "--", ".", *allowed], source)
        run(["git", "diff", "--cached", "--exit-code"], source)
        manifest = previous
    else:
        if output(["git", "status", "--porcelain"], source):
            raise ValueError(f"source is modified: {source}; use a fresh --work-dir")
        # Check and apply each patch against its actual predecessor tree.
        # A single git-apply invocation does not reliably handle overlapping
        # file hunks distributed across dependent patch files.
        for name, patch in zip(selected_patches(profile), patches):
            print(f"[*] applying {name}", flush=True)
            run(["git", "apply", "--check", str(patch)], source)
            run(["git", "apply", "--index", str(patch)], source)
        # A local commit records precisely which upstream changes were applied.
        run(["git", "-c", "user.name=Spritz macOS builder",
             "-c", "user.email=builder@localhost", "-c", "commit.gpgsign=false",
             "commit", "-m", "Apply selected Spritz patches for experimental macOS build"], source)
        manifest["prepared_commit"] = output(["git", "rev-parse", "HEAD"], source)
        marker.write_text(json.dumps(manifest, indent=2) + "\n")
    sigsys_overlay(work, source, manifest["prepared_commit"], macos_sigsys_fix, apply=True)
    (work / "patch-report.json").write_text(json.dumps(report, indent=2) + "\n")
    print(f"[*] {len(patches)} patches selected; full disposition report: {work / 'patch-report.json'}")
    return source, manifest


def dependencies() -> list[str]:
    errors = []
    for name in ("git", "clang", "make", "autoconf", "autoreconf", "bison", "flex", "pkg-config", "xcrun"):
        if not shutil.which(name):
            errors.append(f"missing {name}")
    if shutil.which("bison"):
        version = subprocess.check_output(["bison", "--version"], text=True)
        match = re.search(r"\b(\d+)\.(\d+)", version)
        if not match or int(match[1]) < 3:
            errors.append("bison >= 3.0 required (Apple's system bison 2.3 is too old)")
    if not (shutil.which("x86_64-w64-mingw32-gcc") or shutil.which("x86_64-w64-mingw32-clang")
            or (shutil.which("lld-link") and shutil.which("llvm-dlltool"))):
        errors.append("missing PE toolchain: install llvm-mingw or LLVM with lld-link and llvm-dlltool")
    if shutil.which("pkg-config"):
        for name in ("freetype2", "gnutls"):
            if subprocess.run(["pkg-config", "--exists", name]).returncode:
                errors.append(f"missing {name} development library (private toolchain supported)")
    return errors


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work-dir", help="dedicated source/build workspace (default: .macos-build/<profile>)")
    parser.add_argument("--profile", choices=tuple(PROFILES), default="portable",
                        help="portable: shared compatibility patches (default); extended: also other-game hacks; minimal: old four-patch baseline")
    parser.add_argument("--install-dir", default="~/.local/share/genshin-spritz-mac/wine")
    parser.add_argument("--prepare-only", action="store_true", help="fetch pinned sources and apply patches; do not build")
    parser.add_argument("--check-deps", action="store_true", help="check local build prerequisites only")
    parser.add_argument("--report-only", action="store_true", help="classify an existing pinned Spritz checkout; no build or network")
    parser.add_argument("--spritz-dir", help="existing checkout used only by --report-only")
    parser.add_argument("--jobs", type=int, default=os.cpu_count() or 2)
    parser.add_argument("--macos-sigsys-fix", action="store_true",
                        help="opt in to the tracked native SIGSYS thread-state fix; preserves prepared.json")
    args = parser.parse_args()
    if args.report_only:
        if not args.spritz_dir:
            parser.error("--report-only requires --spritz-dir")
        root = Path(args.spritz_dir).expanduser().resolve()
        if output(["git", "rev-parse", "HEAD"], root) != SPRITZ_COMMIT:
            parser.error("report requires the pinned Spritz commit")
        if output(["git", "status", "--porcelain"], root):
            parser.error("report requires a clean Spritz checkout")
        print(json.dumps(patch_report(root, args.profile), indent=2))
        return
    if args.spritz_dir:
        parser.error("--spritz-dir is only used with --report-only")
    if platform.system() != "Darwin" or platform.machine().lower() not in ("x86_64", "amd64"):
        parser.error("this initial port targets macOS x86_64 only; native ARM64 is not implemented")
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    errors = dependencies()
    if args.check_deps or (errors and not args.prepare_only):
        for error in errors:
            print("[!] " + error)
        if errors:
            raise SystemExit(1)
        if args.check_deps:
            print("[*] basic build prerequisites found; configure will check libraries and compiler support")
            return
    work = Path(args.work_dir or f".macos-build/{args.profile}").expanduser().resolve()
    source, manifest = prepare(work, args.profile, args.macos_sigsys_fix)
    if args.prepare_only:
        print(f"[*] patched source ready: {source}; compilation and runtime are NOT verified")
        return
    install = Path(args.install_dir).expanduser().resolve()
    if install.exists():
        parser.error("--install-dir already exists; choose a new directory (existing runtimes are never overwritten)")
    build = work / "build"
    build.mkdir(exist_ok=True)
    # Spritz's address-space patch adds an ntdll syscall. Its PE stubs,
    # Unix dispatch table and WoW64 thunk table share this generated header.
    run(["perl", "tools/make_specfiles"], source)
    run(["autoreconf", "-f"], source)
    (work / "generated-files.json").write_text(json.dumps({
        "prepared_commit": manifest["prepared_commit"],
        "files": {name: hashlib.sha256((source / name).read_bytes()).hexdigest()
                  for name in ("configure", "include/config.h.in", "dlls/ntdll/ntsyscalls.h")},
    }, indent=2) + "\n")
    run([str(source / "configure"), f"--prefix={install}", "--enable-archs=x86_64,i386",
         "--disable-tests", "--without-x", "--without-wayland", "--with-coreaudio",
         "--with-freetype", "--with-gnutls", "--with-vulkan"], build)
    run(["make", f"-j{args.jobs}"], build)
    run(["make", "install"], build)
    (install / "spritz-macos-build.json").write_text(json.dumps(manifest, indent=2) + "\n")
    if args.macos_sigsys_fix:
        shutil.copy2(work / "native-fixes.json", install / "spritz-macos-native-fixes.json")
    run([str(install / "bin" / "wine"), "--version"])
    print("[*] build installed; prefix, graphics backend and game still require runtime testing")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.CalledProcessError) as exc:
        raise SystemExit(f"[!] {exc}") from exc
