# Experimental Spritz macOS port

This port uses **upstream Wine 11.19 + patches from NelloKudo/spritz-wine**.
It does not use YAAGL's game patches or silently substitute YAAGL Wine.
The initial target is **macOS x86_64** (including an x86_64 environment on
Apple Silicon only if its complete toolchain supports it; not tested).
Native ARM64/ARM64EC is not implemented. Python 3.9+ is supported by the
new helper; the original setup script documents Python 3.10+.

**Status: experimental; visible game output with DXVK-macOS is user-confirmed.**
Audio after relaunch and account login/gameplay are not verified by the assistant.
Patch application, compilation, Wine smoke tests and game tests are separate stages.
Do not interpret a successful source preparation as a successful game launch.

## Sources and patches

Pinned sources:

- Wine: `wine-mirror/wine`, `455e3509b98a6919fd4ad1def4803e08c41c03b2` (11.19).
- Spritz: `NelloKudo/spritz-wine`, `98d6778e669ac80dd8f52d81c6177f1ac80a0044`.

For the **installed 25-patch Wine** (including the SIGSYS and OpenGL fixes),
use the [standalone macOS patch bundle](patches/macos/README.md). It needs
only the pinned Wine checkout for offline replay. The first 24 patches
reproduce the previous runtime's sources before the OpenGL optimization.

The original `build_spritz_macos.py` profile helper fetches patches directly from the pinned Spritz checkout and records
their SHA-256 hashes, local rebases and the prepared source commit in `prepared.json`.
Upstream patch authorship/license notices remain in the original patch files.

### Patch profiles

| Profile | Scope |
| --- | --- |
| `portable` (default) | 23 patches: Steam stub/loader, connection workaround, timeout, signature-encoding interoperability, controllers, address-space handling, shared UI, timing, WDF loader, internal waiting queues and font smoothing |
| `extended` | 31 patches: portable set plus the paired kernel32 workaround and six NIKKE-related ntoskrnl patches; not established as necessary for Genshin |
| `minimal` | Original four-patch baseline: Spritz `0003`, `0004`, `0005`, `0009` |

The complete upstream collection contains **163 patches**. `macos_patch_plan.py`
accounts for each one and rejects unknown entries. Each preparation writes
`patch-report.json` with paths, hashes, inclusion status, touched files and
reasons. Classification is not a claim that an excluded feature is impossible
to implement on macOS.

- Spritz `0001-spritz/0002` has been rebased in
  `patches/macos/0001-Rebase-Spritz-disconnect-on-upstream-Wine-11.19.patch`.
  Its original game/environment conditions are preserved. It does not
  automatically enable the workaround for Genshin.
- The WDF loader patches are included as a dependency chain, but implement
  only a small portion of WDF, not a full Windows kernel/driver environment.
- `10829-Futex-optimizations` changes Wine's process-local waiting queues,
  **not Linux futex syscalls**, and is included in the portable profile.
- X11/Wayland driver fixes are not applied to Wine's native Mac driver.
  Shared-code changes inside the Wayland series are explicitly **deferred**
  pending driver-contract/dependency review, not dismissed as Linux-only.
- Linux fsync/NTsync patches are not carried into macOS. Upstream Wine's Mac
  synchronization implementation remains in use; this is not feature parity.
- The Arial-copy patch is deferred because its external font asset is not
  supplied. The Wine-Staging diagnostics and staging-patch-file modification
  are not applicable to this upstream-based build.
- The non-Apple clock change is omitted: the Apple branch already uses
  `mach_continuous_time()` in both ntdll and wineserver.
- Upstream test-only changes are not selected; builds use `--disable-tests`.
- Wine-Staging is not automatically applied. Adding its full patchset would
  require a separate macOS compatibility review.

**The 23-patch portable profile has compiled and installed on macOS x86_64.**
`wine --version` returns `wine-11.19`; both Steam stub architectures were installed.
The initial build lacked GnuTLS and Vulkan; both are now required at configure
time. The TLS/Vulkan rebuild has completed and installed to
`~/.local/share/genshin-spritz-mac/wine-tls` with `-O2` optimization and `-g`
debug symbols for native code and both PE architectures. Debug symbols do not
disable optimization. Configure detected `libgnutls.30.dylib` and
`libvulkan.1.dylib`.
Runtime/game compatibility has not been verified. The extended
profile is available but has not completed the full preparation/build pipeline.

## Prepare and build

From this repository:

```bash
# Check tools without downloading sources or installing packages.
python3 build_spritz_macos.py --check-deps

# Private dependencies, no package manager or administrator access.
# The basic clang/make/m4/pkg-config toolchain must already be installed.
source "$HOME/.local/share/genshin-spritz-mac/toolchain-env.sh"
python3 install_macos_tls.py

# Fetch pinned sources and apply the 23-patch portable profile. Does not compile.
python3 build_spritz_macos.py --prepare-only

# Build with the macOS driver and CoreAudio, without X11 or Wayland.
python3 build_spritz_macos.py

# Keep an existing build intact when adding TLS support.
python3 build_spritz_macos.py --install-dir "$HOME/.local/share/genshin-spritz-mac/wine-tls"

# Optional broader profile; this still does not mean all Linux patches apply.
python3 build_spritz_macos.py --profile extended --prepare-only

# Experimental native SIGSYS thread-state fix, installed separately.
python3 build_spritz_macos.py --macos-sigsys-fix \
  --install-dir "$HOME/.local/share/genshin-spritz-mac/wine-sigsys"

# Classify the existing pinned Spritz checkout without network/build activity.
python3 build_spritz_macos.py --report-only --spritz-dir /Users/macos/spritz-wine
```

Build prerequisites include Xcode Command Line Tools/macOS SDK, autoconf,
Bison >= 3, flex, make, pkg-config and a working PE compiler/linker toolchain
(llvm-mingw, or suitable LLVM/LLD tools). Apple's bundled Bison 2.3 is too old.
Wine's configure script performs additional compiler and library checks;
FreeType, GnuTLS, GStreamer, SDL and other optional/required dependencies must
be supplied appropriately for the intended features. The helper does not
install packages, request root, or disable Gatekeeper/SIP.

Sources/build files go into `.macos-build/<profile>/`. The default installed runtime is
`~/.local/share/genshin-spritz-mac/wine`. Existing install directories are
refused, not overwritten. If source preparation fails midway, inspect the
directory and choose a **new** `--work-dir`; the helper never resets user work.

On the development machine, autoconf/autoreconf, Bison >= 3, pkg-config,
FreeType and official LLVM 19.1.7 tools have been installed in a private user
directory, without Homebrew or MacPorts. Parallelism defaults to all detected
CPUs (28 on this machine). The builder regenerates syscall tables using Wine's
`tools/make_specfiles` before Autoconf, and records generated-file hashes to
allow safe incremental rebuilds without ignoring other source edits.
The opt-in `--macos-sigsys-fix` is tracked separately in `native-fixes.json`,
including the patch, original file and patched file hashes. It does not rewrite
`prepared.json` or change the selected Spritz profile. Once enabled in a workspace,
subsequent builds must pass the same option; the builder never silently removes
the fix. The installed runtime carries a separate native-fix manifest.
GnuTLS, FreeType and Vulkan are now required by configure rather than silently omitted.
Private dependency dylibs must remain available in the toolchain directory;
the installed runtime is not yet a relocatable distributable bundle.

### Development machine's NVIDIA Vulkan driver

This machine has an RTX 4070 SUPER (12 GB) with an NVK/NVMTL driver stack,
not the usual Apple-only graphics environment. A direct native probe created
a Vulkan instance and enumerated the GPU reporting Vulkan 1.4.363. The
`VK_EXT_depth_clip_enable`, `VK_KHR_maintenance5`, `VK_KHR_maintenance6`,
`VK_KHR_load_store_op_none`, `VK_EXT_robustness2` and
`VK_EXT_transform_feedback` device extensions were present. This is not yet
proof that DXVK device creation, presentation or the game works.

For this driver, add the following **before building** (no system files are changed):

```bash
export LDFLAGS="$LDFLAGS -L/Library/GPUBundles/nvmtl -Wl,-rpath,/Library/GPUBundles/nvmtl"
export VK_DRIVER_FILES=/Library/GPUBundles/nvmtl/nvk_icd.json
export MESA_SHADER_CACHE_DIR="$HOME/.local/share/genshin-spritz-mac/mesa-shader-cache"
mkdir -p "$MESA_SHADER_CACHE_DIR"
```

The intended path here is DXVK → Wine Vulkan → NVK → NVIDIA GPU, without
MoltenVK. Ordinary macOS drivers may instead require MoltenVK. Do not infer
which path is available merely from the GPU vendor or macOS name.

## Configure a separate prefix and launcher

The Mac branch uses the locally built Wine, never Linux Wine executables.
It now defaults to the pinned **DXVK-macOS 1.10.3-20230507 async** package
that the user confirmed displays the game. See [macos/README.md](macos/README.md)
for the macOS-only installer and launcher. Linux still defaults to Twintail.
`--dxvk-source twintail` explicitly selects the original runner;
`--dxvk-source github` selects official DXVK; `--dxvk-dir` reuses a package with
`x64` and `x32` subdirectories. The package's required Vulkan features must be
supported by the actual driver. Extracting DLLs is not a successful graphics test.

On this machine the original script selected Twintail tag
`twintail-11.0-20261222-slr`, asset
`proton-twintail-11.0-20261222-slr-x86_64-llvm.tar.xz`, and the archive matched
the GitHub release SHA-256
`039d9ded3351fb68c2b4e1d7d831a8486e49beebeb5c040481e8a79ea59d3ad7`.
The upstream script picks the first matching non-v3 x86_64 asset, so it may
select the LLVM-labelled build; this is not an intentional switch of package.

```bash
python3 genshin_spritz_setup.py \
  --wine "$HOME/.local/share/genshin-spritz-mac/wine-sigsys/bin/wine" \
  --install-dir "$HOME/.local/share/genshin-spritz-mac/macos" \
  --vulkan-icd /Library/GPUBundles/nvmtl/nvk_icd.json \
  --native-library-dir /Library/GPUBundles/nvmtl \
  --native-library-dir "$HOME/.local/share/genshin-spritz-mac/toolchain/lib" \
  --game-dir '/Volumes/data/gs-cn/Genshin Impact Game' \
  --dry-run

# Remove --dry-run only after checking the printed paths.
```

`--vulkan-icd` and repeatable `--native-library-dir` options are applied during
setup and saved in the launcher. The Mesa shader cache uses a writable directory
inside the chosen install directory instead of the inherited system-service cache.

DXMT remains an optional alternative via `--dxmt-dir`, not a requirement.
It needs `d3d10core.dll`, `d3d11.dll`, `dxgi.dll`, `winemetal.dll` and
`winemetal.so`; flat and architecture-specific layouts are accepted.
No YAAGL game patches, Steam extras, settings or prefix are imported.
For prefix-only diagnostics use `--no-dxvk` without either backend directory.

Setup requires a **new prefix** and refuses Mac `--force`, so existing YAAGL
prefixes and game files are not altered. DXMT is installed into the isolated
runtime and new prefix, not the YAAGL runtime. An interrupted setup may leave
an incomplete prefix: inspect it and use a new `--prefix` on retry.

Generated launchers:

```text
~/.local/share/genshin-spritz-mac/macos/genshin-spritz.sh
~/.local/share/genshin-spritz-mac/macos/genshin-spritz.command
```

The `.command` file is a Terminal-friendly wrapper. Both preserve launch
arguments and the game's exit code. Logs are written beside the launcher.
`GENSHIN_DRY_RUN=1` prints the launch configuration without starting Wine.
MangoHud is Linux-only. The launcher retains Spritz's Steam-stub and timeout
environment variables; support comes from the compiled patches, not the
variable names alone.

No additional test code is being added. Existing `test_macos.py` is retained,
but its earlier results do not validate the expanded patch profiles or new
DXVK options (the old rejection assertion predates Mac DXVK support).

### Verified runtime status

- TLS/Vulkan Wine build, install and version check completed.
- A separate prefix initialized and the three D3D11 DLL overrides were set.
- All six installed 32-/64-bit DXVK DLLs match the extracted original package.
- GnuTLS 3.8.14 loads, including in the running game process.
- The CN executable is `/Volumes/data/gs-cn/Genshin Impact Game/YuanShen.exe`.
  The initial setup used the international path only to generate a launcher;
  it did not launch the international executable. The launcher was corrected
  to CN before the game was started.
- CN startup reached the Spritz Steam stub and created a game process. It
  then reported an execute-access page fault at `0x4154eab0`, followed by a
  debugger loader-lock timeout, and the launcher returned exit code 1.
- No successful DXVK D3D11 device creation, game rendering, login or gameplay
  was established with the initial runtime. Standalone Wine `dxdiag` completed
  and enumerated NVK Vulkan; it was not a DXVK device-creation test.
- A second startup with exception tracing loaded the native DXGI DLL, then
  produced repeated SIGSYS-dispatch access faults at offset `0x320` and an
  unhandled execute fault; it exited with code 5. Inspection identified a
  suspected missing thread-state restoration in Wine's native SIGSYS handler.
  The opt-in fix compiled incrementally with 28 jobs in 26 seconds and installed
  to `wine-sigsys`. This successful build alone does not confirm the diagnosis.
- With the native fix, the same CN executable and original DXVK proceeded past
  the previous early crash. DXVK identifies itself as
  `v3.2.1-9-g882df4655e72c71-pcos`, finds the RTX 4070 SUPER with NVK 26.3.0,
  creates a D3D11 feature-level 11_1 device and a 2560x1440 Vulkan swapchain
  with three images, and uses 28 compiler threads. The Unity game log confirms
  graphics initialization and GameManager initialization. This strongly
  supports the native SIGSYS diagnosis. The CN 7.3.0 game log subsequently
  reports successful async initialization, SDK initialization and
  `Login.AccountLogin pluginui is showed`. This confirms reaching the login UI
  code path, not a visual inspection or successful account login/gameplay.
  The generated CN launcher now selects
  `wine-sigsys`; the previous runtimes remain intact.
- Switching runtime paths caused Wine to update this isolated prefix and show
  an optional Mono installer. Cancelling that installer allowed startup to
  continue. All six original DXVK DLL hashes were rechecked after the update.
- Existing offline checks currently report **11 passed, 1 failed**. The failing
  assertion expects Mac setup to reject the GitHub DXVK source, which the new
  implementation intentionally supports. Test files have not been changed.

### DXMT comparison on the NVIDIA machine

Visual inspection of the DXVK run showed only the desktop, despite the game
logging that the login UI was shown. Creating a swapchain is not proof of
visible presentation. NVK logs also reported unsupported `pte_kind` values and
compressed-allocation fallbacks; these are observations, not a proven root cause.

A separate `wine-sigsys-dxmt` runtime was copied from the fixed runtime (no hard
links), and `dxmt-nvidia/prefix` was initialized independently. Only
`d3d10core.dll`, `d3d11.dll`, `dxgi.dll`, `winemetal.dll` and `winemetal.so` were
copied from the existing `~/Library/Application Support/Yaagl/dxmt` assets.
The YAAGL runtime, game patches, settings and prefix were not imported or changed.
The DXVK runtime and prefix remain available for comparison. Asset hashes are
recorded in `dxmt-nvidia/dxmt-provenance.json`.

The DXMT launcher is
`~/.local/share/genshin-spritz-mac/dxmt-nvidia/genshin-spritz.command`.
DXMT initialization, Metal compatibility and visible rendering require their
own validation; successful prefix setup alone does not establish compatibility.
The comparison launch created a D3D11 device but exited with status 3 and
`Failed to create metal view, it seems like your Wine has no exported symbols
needed by DXMT`. This is a Wine/DXMT interface compatibility blocker, not a
measurement of NVIDIA Metal rendering quality. No DXMT source was modified.

### GameCasks DXVK comparison

At the user's request, a second DXVK comparison used the already downloaded
`dxvk-macOS-async-v1.10.3-20230507.tar.gz` from GameCasks. Only the six x64/x32
D3D11/DXGI/D3D10Core DLLs were extracted into
`~/.local/share/genshin-spritz-mac/gamecasks-dxvk-assets`; source archive and DLL
SHA-256 hashes are recorded there in `provenance.json`. The source archive hash
is `f67d99d0a8eeedd7d406b283a3df9f939b5965acb00efcb33d0c6235c195a516`
(local provenance, not an independently verified publisher checksum).

The comparison uses the same `wine-sigsys` runtime, CN game files and NVIDIA NVK
ICD, with a new `dxvk-gamecasks-nvk/prefix`. It does not use GameCasks Wine,
game patches or bottle settings, and does not replace the original Twintail
DXVK environment. Launch it with:

```bash
~/.local/share/genshin-spritz-mac/dxvk-gamecasks-nvk/genshin-spritz.command
```

The log identifies `DXVK: v1.10.3-20230507-async (macOS)` and the RTX 4070 SUPER,
creates a 2560×1440 three-image swapchain, and reaches the login UI code path.
The game was still running after the 85-second observation. Screenshots at
35 and 85 seconds showed only the desktop, not game pixels. Unsupported
`pte_kind` and compressed-allocation fallback warnings also occurred. The user
subsequently confirmed that the GameCasks DXVK comparison **does display the
game successfully**. The earlier desktop-only captures therefore must not be
treated as proof that this backend cannot display the game. Visible output is
user-confirmed; the cause of the initial capture discrepancy and the difference
from Twintail DXVK remain undiagnosed. Account login/gameplay has not been
verified by the assistant.

This DXVK build's effective configuration reports an AMD Radeon Pro 5300M to
the application; its Vulkan adapter log still identifies the actual NVIDIA GPU.
The reported AMD name is not evidence that an AMD GPU performed rendering.

The runtime root's `current` symlink now selects `dxvk-gamecasks-nvk`, and the
root-level `genshin-spritz.sh` / `.command` aliases and repository
`macos/genshin-spritz.command` use that selection. No old runtime or prefix was
overwritten. New installs use the pinned package by default; actual DLLs and
prefixes remain outside the Git repository in the macOS runtime directory.
