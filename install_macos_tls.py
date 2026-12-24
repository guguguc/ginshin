#!/usr/bin/env python3
"""Build private GnuTLS dependencies without Homebrew, MacPorts or sudo.

Requires the basic toolchain (clang, make, m4 and pkg-config) on PATH.
Downloads unmodified release tarballs over HTTPS; records observed SHA-256
hashes for provenance (not a substitute for publisher signature verification).
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shlex
import subprocess
import time

PACKAGES = (
    ("gmp-6.3.0", "https://mirrors.kernel.org/gnu/gmp/gmp-6.3.0.tar.xz", []),
    ("nettle-3.10.2", "https://mirrors.kernel.org/gnu/nettle/nettle-3.10.2.tar.gz",
     ["--disable-documentation"]),
    ("libunistring-1.5", "https://mirrors.kernel.org/gnu/libunistring/libunistring-1.5.tar.xz", []),
    ("libtasn1-4.21.0", "https://mirrors.kernel.org/gnu/libtasn1/libtasn1-4.21.0.tar.gz",
     ["--disable-doc"]),
    ("gnutls-3.8.14", "https://www.gnupg.org/ftp/gcrypt/gnutls/v3.8/gnutls-3.8.14.tar.xz",
     ["--disable-doc", "--disable-tools", "--disable-tests", "--disable-guile",
      "--disable-cxx", "--disable-nls", "--without-p11-kit", "--without-tpm",
      "--without-tpm2", "--without-idn", "--without-brotli", "--without-zstd",
      "--with-default-trust-store-file=/etc/ssl/cert.pem"]),
)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prefix", default="~/.local/share/genshin-spritz-mac/toolchain")
    parser.add_argument("--work-dir", default=".macos-build/tls-dependencies")
    parser.add_argument("--jobs", type=int, default=os.cpu_count() or 2)
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("--jobs must be positive")
    prefix = Path(args.prefix).expanduser().resolve()
    work = Path(args.work_dir).expanduser().resolve()
    work.mkdir(parents=True, exist_ok=True)
    env = os.environ.copy()
    env.update(PATH=f"{prefix}/bin:/usr/bin:/bin:/usr/sbin:/sbin",
               CC="/usr/bin/clang", CXX="/usr/bin/clang++",
               CPPFLAGS=f"-I{prefix}/include", LDFLAGS=f"-L{prefix}/lib",
               PKG_CONFIG_PATH=f"{prefix}/lib/pkgconfig:{prefix}/share/pkgconfig",
               PKG_CONFIG_LIBDIR=f"{prefix}/lib/pkgconfig:{prefix}/share/pkgconfig")

    def run(command, label, cwd=None):
        logfile = work / f"{time.time_ns()}.log"
        print(f"[*] {label} | log: {logfile}", flush=True)
        with logfile.open("w") as log:
            log.write(shlex.join(map(str, command)) + "\n")
            log.flush()
            process = subprocess.Popen(list(map(str, command)), cwd=cwd, env=env,
                                       stdout=log, stderr=subprocess.STDOUT)
            started = time.monotonic()
            while True:
                try:
                    code = process.wait(timeout=10)
                    break
                except subprocess.TimeoutExpired:
                    print(f"[*] {label} | {int(time.monotonic() - started)}s", flush=True)
        if code:
            raise SystemExit(f"{label} failed ({code}); inspect {logfile}")

    for index, (name, url, options) in enumerate(PACKAGES, 1):
        marker = prefix / f".{name}-installed.json"
        label = f"{index}/{len(PACKAGES)} {name}"
        if marker.exists():
            print(f"[*] {label} | already installed", flush=True)
            continue
        archive = work / url.rsplit("/", 1)[-1]
        if not archive.exists():
            partial = archive.with_name(archive.name + ".part")
            run(["curl", "-fL", "--retry", "2", "--connect-timeout", "10",
                 "--speed-limit", "1024", "--speed-time", "20", "-C", "-",
                 "-o", partial, url], label + " download")
            partial.rename(archive)
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        source = work / name
        if not source.exists():
            source.mkdir()
            run(["tar", "-xf", archive, "-C", source, "--strip-components=1"], label + " extract")
        run([source / "configure", f"--prefix={prefix}", "--enable-shared",
             "--disable-static", *options], label + " configure", source)
        run(["make", f"-j{args.jobs}"], label + " compile", source)
        run(["make", "install"], label + " install", source)
        marker.write_text(json.dumps({"url": url, "sha256": digest}, indent=2) + "\n")
    run(["pkg-config", "--exists", "gnutls"], "GnuTLS development files")
    print(f"[*] TLS dependencies installed in {prefix}; keep this directory for runtime dylibs")


if __name__ == "__main__":
    main()
