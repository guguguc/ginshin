"""Explicit macOS disposition of the pinned Spritz patch collection.

Profiles describe source integration, not tested game compatibility. Every
upstream patch must be accounted for; new/unknown patches fail closed.
"""
from __future__ import annotations

import hashlib
from pathlib import Path

CORE = (
    "0001-spritz/0003-programs-Add-Steam.exe-stub-from-Proton.patch",
    "0001-spritz/0004-ntdll-Allow-launching-apps-from-steam.exe-stub.patch",
    "0001-spritz/0005-HACK-ntdll-Set-WINE_ENABLE_STEAM_STUB-for-some-games.patch",
    "0001-spritz/0009-HACK-ws2_32-Allow-changing-request-timeout-with-WINE.patch",
)
DISCONNECT = "0001-spritz/0002-HACK-ws2_32-Block-first-internet-connection-for-some.patch"
PORTABLE = (
    DISCONNECT,
    *CORE,
    "0001-spritz/0010-crypt32-Don-t-sort-items-when-updating-attributes-fo.patch",
    "0002-proton-controllers/0001-winebus-Allow-overriding-hidraw-input-with-PROTON_DI.patch",
    "0002-proton-controllers/0002-winebus-Disable-Hidraw-by-default-add-log-message.patch",
    "0003-tkg/0001-ntdll-loader-add-support-for-overriding-IMAGE_FILE_L.patch",
    "0003-tkg/0003-user32-Update-system-colors.patch",
    "0003-tkg/0004-comctl32-Remove-rounded-edges-from-tabs.patch",
    "0003-tkg/0005-user32-Draw-buttons-as-flat-by-default.patch",
    "0003-tkg/0006-comctl32-Don-t-use-a-dotty-pen-for-treeview.patch",
    "0003-tkg/0007-user32-Draw-focus-rects-in-solid-blue.patch",
    "0005-misc/0004-ntdll-Never-use-CLOCK_REALTIME_COARSE.patch",
    "0005-misc/0005-ntdll-Implement-NtDelayExecution-relative-wait-using.patch",
    "0005-misc/0006-wdfldr.sys-Add-stub-dll.patch",
    "0005-misc/0007-wdfldr.sys-Semi-implement-WdfVersionBind.patch",
    "0005-misc/0008-wdfldr.sys-Populate-function-table-for-WdfDriverMini.patch",
    "0008-pending-MR/10829-Futex-optimizations/0001-ntdll-Make-futex-spinlock-adaptive.patch",
    "0008-pending-MR/10829-Futex-optimizations/0002-ntdll-Increase-number-of-futex-queues-to-1024.patch",
    "0008-pending-MR/10829-Futex-optimizations/0003-ntdll-Improve-futex-queue-selection-to-reduce-collis.patch",
    "0008-pending-MR/10871-Respect-runtime-font-smoothing-settings/0002-win32u-Respect-runtime-font-smoothing-settings.patch",
)
OTHER_GAMES = (
    "0005-misc/0002-HACK-kernel32-Spoof-GetProcAddress-of-KiUserApcDispa.patch",
    "0005-misc/0003-HACK-kernel32-Lock-GetProcAddress-hack-to-when-neede.patch",
    "0007-ntoskrnl/0001-ntoskrnl.exe-Call-DriverInit-with-bits-48-64-of-retu.patch",
    "0007-ntoskrnl/0002-ntoskrnl.exe-Add-MmCopyMemory-stub.patch",
    "0007-ntoskrnl/0003-ntoskrnl.exe-Pass-only-the-service-name-in-DriverExt.patch",
    "0007-ntoskrnl/0004-HACK-ntoskrnl.exe-Keep-section-views-mapped-while-a-.patch",
    "0007-ntoskrnl/0005-HACK-ntoskrnl.exe-Make-PsGetContextThread-a-thunk-ar.patch",
    "0007-ntoskrnl/0006-ntoskrnl.exe-Add-stub-for-PsGetProcessExitStatus.patch",
)
PROFILES = {"minimal": CORE, "portable": PORTABLE,
            "extended": tuple(sorted((*PORTABLE, *OTHER_GAMES)))}
LOCAL_PATCH = "patches/macos/0001-Rebase-Spritz-disconnect-on-upstream-Wine-11.19.patch"


def selected_patches(profile: str) -> tuple[str, ...]:
    return PROFILES[profile]


def disposition(name: str) -> tuple[str, str]:
    if name == DISCONNECT:
        return "ported", "Rebased connect() hunk on upstream 11.19; original game/env conditions preserved."
    if name in CORE:
        return "portable", "Steam stub/loader or timeout compatibility; no Linux-only syscall introduced."
    if name in OTHER_GAMES:
        return "other-games", "Extended profile only: upstream targets NIKKE or Endfield/EM; not established as required for Genshin."
    if name in PORTABLE:
        if "crypt32" in name:
            return "portable", "Preserve signed attribute wire order for Windows verification interoperability; signature verification remains enabled."
        if "10829-" in name:
            return "portable", "Wine process-local RtlWaitOnAddress queues, NOT the Linux fsync backend."
        if "wdfldr" in name:
            return "portable", "Windows WDF loader compatibility; dependent patches included together; incomplete WDF emulation."
        return "portable", "Shared Wine implementation; included with its preceding dependencies."
    if name.startswith("0006-winewayland/"):
        if name.split("/")[-1].split("-", 1)[1].startswith(("win32u-", "user32-", "server-", "HACK-win32u-")):
            return "deferred", "Shared-code change in a Wayland series; Mac-driver contract/dependencies require separate review, not presumed Linux-only."
        return "not-applicable", "Wayland-driver implementation; macOS build uses winemac.drv. No equivalent Mac bug demonstrated."
    if name.startswith("0004-proton-fsync/"):
        return "not-applicable", "Linux fsync/NTsync backend; retain upstream Wine macOS synchronization. No false mapping of WINEFSYNC to a Mac feature."
    basename = name.rsplit("/", 1)[-1]
    if "winex11" in basename:
        return "not-applicable", "X11 driver/window-manager behavior; native Mac driver is used."
    if name.startswith("0001-spritz/0001-"):
        return "not-applicable", "Changes Wine-Staging diagnostics; this source build does not include that staging block."
    if name.startswith("0001-spritz/0007-"):
        return "deferred", "Requires an external arial.ttf font asset; do not install an INF reference to an absent file."
    if name.startswith("0003-tkg/0002-"):
        return "not-applicable", "Edits a Wine-Staging patch file, not upstream Wine source."
    if name.startswith("0005-misc/0011-"):
        return "not-applicable", "Adds X11 window-manager identification driver hook; macOS does not use that contract."
    if name.startswith("0008-pending-MR/9866-"):
        return "not-applicable", "Changes non-Apple clock branch; Apple branch already uses mach_continuous_time in both ntdll and server."
    if name.startswith("0008-pending-MR/10871-") and "/0001-" in name:
        return "not-selected", "Upstream regression test only; this port does not add tests and builds with --disable-tests."
    raise ValueError(f"unclassified upstream patch: {name}")


def patch_report(spritz: Path, profile: str) -> list[dict]:
    root = spritz / "patches"
    chosen = set(selected_patches(profile))
    paths = sorted(root.rglob("*.patch"))
    present = {p.relative_to(root).as_posix() for p in paths}
    if chosen - present:
        raise ValueError(f"patches missing from upstream checkout: {sorted(chosen - present)}")
    report = []
    for path in paths:
        name = path.relative_to(root).as_posix()
        status, reason = disposition(name)
        text = path.read_text()
        report.append({
            "path": name, "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
            "disposition": status, "included": name in chosen, "reason": reason,
            "files": [line.split(" b/", 1)[1] for line in text.splitlines()
                      if line.startswith("diff --git ")],
        })
    return report
