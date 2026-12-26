# macOS installation and launch

This directory contains the macOS entry points and pinned DXVK package manifest.
The shared installer defaults to **DXVK-macOS 1.10.3-20230507 async** on macOS,
the same DLLs tested from the GameCasks download. Linux still defaults to Twintail.
No GameCasks Wine, settings, prefix or game patches are imported.

Build the Spritz Wine runtime as described in [../MACOS.md](../MACOS.md), then:

```bash
bash macos/install.sh --game-dir '/Volumes/data/gs-cn/Genshin Impact Game' --dry-run
# Check the paths, then remove --dry-run to install into a NEW prefix.
```

The wrapper prefers the locally built `wine-sigsys` runtime if installed,
otherwise `wine`. Installation defaults to
`~/.local/share/genshin-spritz-mac/macos/`, separate from Linux. On this NVIDIA
machine it detects the existing NVK ICD; it does not install or modify drivers.
Use `--wine`, `--install-dir`, `--vulkan-icd` and `--native-library-dir` to
override the defaults. Existing prefixes are refused, not replaced.

`dxvk.json` pins the upstream download URL and SHA-256. The installer can copy
a matching GameCasks cached archive, or download directly from Gcenx/DXVK-macOS.
It verifies the same hash in either case and installs only six x64/x32 DLLs in
`dxvk-macos/`, with provenance. A GameCasks installation is not required.
The non-repack archive is deliberate: it includes the tested `dxgi.dll`.
Other backends remain available with `--dxvk-source twintail`,
`--dxvk-source github`, `--dxvk-dir` or `--dxmt-dir`.

### Separate CN and international launch scripts

The original repository-root `genshin-spritz.sh` and `genshin-spritz-cn.sh`
are unchanged. Their macOS-only copies are:

```bash
# CN: /Volumes/data/gs-cn/Genshin Impact Game/YuanShen.exe
bash macos/genshin-spritz-cn.sh

# International (OS): /Volumes/data/gs/GenshinImpact.exe
bash macos/genshin-spritz.sh
```

Both use the selected macOS Spritz prefix and its installed DXVK; neither
rewrites graphics DLLs. They have separate log files, preserve arguments and
exit codes, and use macOS paths, `stat` and `date` syntax without Linux launch
branches or MangoHud. Run `GENSHIN_DRY_RUN=1 bash macos/genshin-spritz.sh`
(or the CN script) to inspect the command. Both share the current prefix, so
quit one client before starting the other. The international copy has only
been dry-run checked, not launched or visually verified.

The existing `macos/genshin-spritz.command` uses the runtime root's `current`
selection when present, otherwise the generated `macos/genshin-spritz.sh`.
On the development machine `current` selects the user-confirmed working
`dxvk-gamecasks-nvk` environment. The original Twintail and DXMT environments
are retained unchanged. A new installation does not silently change `current`;
its generated launcher can always be run directly.

### DXVK presentation

The [NVIDIA macOS driver source and offline Git archive](../patches/macos/DRIVER.md)
include the NVK Metal direct-present branch used for PR #816.

The CN SSD profile uses a [patched DXVK-macOS release](../patches/macos/dxvk/README.md)
with deferred image acquisition in Immediate mode. Set `DXVK_NVK_DEFER_ACQUIRE=0`
to use eager acquisition. The installer manifest `dxvk.json` points to the upstream archive.

The macOS launchers and CN apps use `dxvk-immediate.conf` for YuanShen.exe
and GenshinImpact.exe. `dxgi.syncInterval = 0` requests immediate presentation
without changing resolution, graphics quality or the game's own FPS limit.
Check the last `Present mode` in the game's `*_d3d11.log` for `IMMEDIATE`.
An explicit `DXVK_CONFIG_FILE` or `DXVK_CONFIG` takes precedence. The CN and
international scripts also respect an existing `dxvk.conf` in the game directory.

If you see tearing, set `GENSHIN_IMMEDIATE=0` for one launch or create
`~/.local/share/genshin-spritz-mac/immediate.off` to let the game control
VSync, including in the Finder apps. Remove the marker to re-enable the override.

The CN and international scripts also watch the game's DXVK log for repeated
swapchain creation at a constant size (at least eight times per second for
two consecutive samples). In a foreground, decorated game window the helper
can restore the client area to the buffer size if both axes are within 1%
and at most 16 pixels off. It checks for a stable window first and waits at
least 30 seconds between attempts. It uses the private LLVM toolchain and Wine
headers to build `window-guard.exe` on demand. The HUD is independent. Set
`GENSHIN_WINDOW_GUARD=0` or create `~/.local/share/genshin-spritz-mac/window-guard.off`
to disable automatic window adjustment.

### In-game performance display

The CN and international scripts above, their SSD wrappers and newly built CN
apps enable `DXVK_HUD=fps` by default. DXVK draws the game frame rate in the
upper left. A click-through macOS panel at the upper right shows overall GPU
and CPU utilization (0–100%, updated twice per second) for a foreground Wine
window. `--` means the driver provided no utilization reading. The helper
builds locally on first launch using Apple Clang and the system frameworks.
If it cannot build, DXVK can still display FPS.

```bash
GENSHIN_HUD=0 macos/genshin-spritz-cn.sh        # disable both for this launch
DXVK_HUD=fps,frametimes macos/genshin-spritz.sh # also show frame times
```

For Finder/Dock launches, create `~/.local/share/genshin-spritz-mac/hud.off`
to disable both displays or remove that marker to re-enable them. Changes
take effect on the next launch. To sample CPU and GPU once after the first
build, run `~/.local/share/genshin-spritz-mac/performance-hud --sample`.

### Reuse the Linux SSD cache on macOS

Use `macos/genshin-spritz-cn-ssd.sh` for CN or `macos/genshin-spritz-ssd.sh`
for international. Both require `/usr/bin/python3` (3.9+) and the original game
on `/Volumes/data`. The default is **read-only** access to the existing
`/Volumes/App/GenshinSSD/{cn,os}` tree. The launcher checks `pkg_version`,
file lists and both disks' size/mtime against the Linux `index.json` (including
the recorded manifest hashes). This is not a full rehash on every launch.
If App is absent or stale, normal launches fall back to the original game.
Refresh the App cache on Linux after game updates.

```bash
# Check the existing cache and prepare links without opening the game.
macos/genshin-spritz-cn-ssd.sh --sync-only
macos/genshin-spritz-ssd.sh --sync-only
# Create a separate CN SSD application with the same game icon and app log.
python3 macos/create_cn_app.py --ssd
open "$HOME/Applications/原神国服 SSD.app"
```

macOS uses a persistent directory under `~/.local/share/genshin-spritz-mac/ssd-view/{cn,os}`
instead of Linux `bwrap`. Wine starts from this directory. `AssetBundles` links
to the SSD; other existing entries link to the original installation. New files
created at the three mirrored directory levels can remain in the view. Update
the original installation, never the view. Quit the game before updating or
switching launchers. The ordinary app and scripts still launch from `/Volumes/data`.

If closing the window leaves the CN SSD game running, double-click
`quit-cn-ssd.command` and confirm with `y`. It targets one exact SSD-view
`YuanShen.exe` process and checks its start time again before signaling it.
Use `macos/quit-cn-ssd.command --check` for detection only. The helper does
not target games launched directly from the original disk.

For a separate CN SSD default, `~/.local/share/genshin-spritz-mac/cn-ssd-default`
can point to a runtime root with its own `current/prefix` and a shared `ssd-cn.log`
linked to the main lock. This machine selects `trial-dxvk-1.10.3-immediate`.
The CN SSD app and shell entry use that profile's `current` for the DXVK state
cache and show `fps,compiler`. An explicit `GENSHIN_MAC_ROOT` takes precedence.
Remove only the `cn-ssd-default` symlink to return to the main runtime.

`--progress` follows `~/.local/share/genshin-spritz-mac/ssd-{cn,os}.log`.
`--sync-only` returns failure instead of falling back. `GENSHIN_DRY_RUN=1`
previews the launch without copying assets or creating links. `GENSHIN_SSD=0`
bypasses the cache. An explicit `GENSHIN_SSD_ROOT` outside `/Volumes/App` on
a writable volume opts into the shared Python incremental copy and verification
routine (allow roughly 60 GiB per client). Use the same variable for subsequent
launches. Unlike the read-only NTFS volume, a writable cache has no mount-level
write protection on macOS.

### CN application with persistent logs

Create a double-clickable application without administrator access:

```bash
python3 macos/create_cn_app.py
open "$HOME/Applications/原神国服.app"
```

The application can be dragged to the Dock. It contains a copy of the CN shell
launcher, so it does not need the repository at launch time. Wine, DXVK, prefix
and the game remain external; this is not a standalone game distribution.
It uses the same `current` selection and CN game path as the shell launcher.
It does not start a Terminal window. Launch failures display an alert with the
log location. Re-running the creator refuses to overwrite an existing app;
use `--output` with a new name when rebuilding after launcher changes.

- App console/Wine output: `~/Library/Logs/GenshinSpritzCN/launcher.log`
  (10 MiB rotation to `launcher.log.previous`).
- CN shell launch log: `~/.local/share/genshin-spritz-mac/current/genshin-spritz-cn.log`.
- DXVK logs: `YuanShen_dxgi.log` / `YuanShen_d3d11.log` in the selected runtime
  environment (`current`).

The application icon is extracted read-only from `YuanShen.exe` and converted
to a macOS icon; no game image is downloaded or committed to the repository.
Use `--game-exe /path/to/YuanShen.exe` to select a different game location.
To update only the icon of the existing CN app, without replacing its launcher:

```bash
python3 macos/create_cn_app.py --update-icon
```

The generated application was ad-hoc signed locally. Bundle signature,
metadata, shell syntax and resource-launch dry-run/log writing were checked;
this did not start another game instance or verify LaunchServices launching
the game. Quit an existing client before opening the app.

## Sound after changing the system output

The system output was set to Built-in Digital Output instead of the HECATE USB
speaker. After selecting HECATE, browser audio worked. If the game was already
running, quit it normally and relaunch: its open audio stream may still target
the old output. Do not restart macOS or change EFI/drivers as a first step.
Game sound after relaunch still requires listening verification. If it remains
silent, check game volume and the isolated Wine audio-device selection next.
