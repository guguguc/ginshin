# NVIDIA macOS 驱动仓库归档

**复原本机安装版请选择 [`nvmtl/3.4.1-present`](https://github.com/guguguc/nvidia-macos-driver/tree/nvmtl/3.4.1-present) 的 `f86ea2a`**。它在 3.4.1 上仅改了 `nvk/nvk-metal-wsi.patch` 和 `plugin/` 下的 `NVMTLEventSync.m`、`NVMTLObjects.h`、`NVMTLObjects.m`。本机仓库位于 `~/Repo/nvidia-macos-driver`。

[`nvidia-macos-driver/`](nvidia-macos-driver/) 展示从 [#816](https://github.com/nullmoth/nvidia-macos-driver/pull/816) 直接追加 NVMTL 修复的 [`nvmtl/present-scheduled`](https://github.com/guguguc/nvidia-macos-driver/tree/nvmtl/present-scheduled) 快照，共 1,740 个文件。该分支的父版本含有 3.4.1 之后的其他改动。相邻的 `nvidia-macos-driver.bundle` 保存四个分支和全部 1,623 个可达提交，默认 `HEAD` 指向 `63c7f01`。许可证和第三方说明见 [LICENSE](nvidia-macos-driver/LICENSE) 和 [NOTICE](nvidia-macos-driver/NOTICE)。

| 基线 | 提交 |
| --- | --- |
| [nullmoth/nvidia-macos-driver](https://github.com/nullmoth/nvidia-macos-driver) 的 `main`（PR 父提交） | `9b26f2568be635f99f492371d9d409112d43a1a7` |
| `nvk/metal-direct-present` | `52b7d38ab3e35c1616bf6f3d5d79b7b2444921b1`（源码树 `748c09c3ab5e3e46f43a9a2b20ed982a1ca2ae0e`） |
| `nvmtl/present-scheduled` | `63c7f01c13379b5d0b7d5b69abf925fc7fb6f7dc`（源码树 `8217e2c2e443422886adcbbac758cbcfd5075f18`） |
| 本机驱动编译基线 `v3.4.1` | `f2ca179bedcfb96eeff35aec2947648a434850c2`（归档含此提交，使用 SHA 检出） |
| 3.4.1 加 #816 | `f366cc496ec0361a8758b414176f2a9e7154272f` |
| `nvmtl/3.4.1-present` | `f86ea2a181c620962363a3bc887d09f69b0cb172`（源码树 `8751a1d409a92310193ac5a62415716663e3831e`） |
| [Mesa 26.3.0-rc3](https://github.com/chaotic-cx/mesa-mirror) | `90a959ebba9dbb36f2ea5176091c15d6ebdd0af0` |
| [NVIDIA open-gpu-kernel-modules 610.57.04](https://github.com/NVIDIA/open-gpu-kernel-modules) | `e4a5faa2567f28c8eabe0ebb6422b6d0abcf37eb` |

## 离线核对和还原

在本文件所在目录执行，选择新的目标目录：

```bash
shasum -a 256 -c DRIVER.SHA256SUMS
repo="$HOME/Repo/nvidia-macos-driver-restored"
git clone --branch nvmtl/3.4.1-present ./nvidia-macos-driver.bundle "$repo"
git -C "$repo" fsck --full
git -C "$repo" rev-parse HEAD 'HEAD^{tree}'
git -C "$repo" diff --name-only f2ca179 HEAD
```

## NVMTL 呈现修复

在 Parallels Desktop 26.5.0（57613）中，原版 NVMTL 没有注册 `addPresentScheduledHandler:`。`-[AsyncDrawable present] + 56` 调用空的 `callbackBlock`，访问地址 `0x10`。修复按 Drawable 能力注册回调。每次呈现只确认一次，错误和放弃提交时释放等待，延迟确认只影响提交它的命令队列。

修复已编入系统 `NVMTLDriver`，普通启动无需 `PrlPresent.dylib`、调试器或专用启动脚本。原 Windows 10 虚拟机在 `highest` 3D 下完成了冷启动和挂起恢复。恢复后的 `prl_vm_app` 加载了下列两个系统文件，Parallels Display Adapter（WDDM 20.18.2650.57613）状态为 `OK`。

## 本机增量构建

以下命令使用本机私有的 `.local-build/`，其中保留了工具链、SDK 压缩包、Mesa 与 OGKM 源码、增量缓存和回滚文件。离线 Git 包只含驱动源码和历史。构建命令只生成本地文件。

```bash
cd ~/Repo/nvidia-macos-driver/.local-build
bash nvk-private-3.4.1/build.sh
python3 nvk-private-3.4.1/candidate/build.py
bash nvmtl/build-local.sh
```

第一步从 `f2ca179` 导出 `build/`、`nvk/` 和 `licenses/`，使用补丁组 `3.1`、`NVK_JOBS=28`、`NVK_FLOOR=15.0` 构建原版基线。脚本临时创建旧工具链路径，退出时移除。第二步重编 #816 的三个 WSI 对象，链接 IOSurface，验证导出、导入、签名和哈希。仅重建 #816 时可直接执行第二步。从 `f86ea2a` 全新构建时，其 `nvk/nvk-metal-wsi.patch` 已包含 #816，按驱动构建顺序应用一次即可。原仓库的 `build/build_nvk.sh` 会重建输出目录内的 Mesa 和 OGKM，应指定新的输出目录。

第三步临时导出 `f86ea2a` 的 `plugin/` 并解压 SDK 26.1（压缩包 SHA-256 `beee7212d265a6d2867d0236cc069314b38d5fb3486a6515734e76fa210c784c`）。为匹配该 SDK，在 `NVMTLDevice.m` 的 `NVMTLDevice` 接口内补充 `@property (readonly) BOOL supportsPlacementSparse;`，供已有的 `@dynamic` 使用。此声明只写入构建副本。

复建使用 Apple clang 17.0.0、Mesa 的 `include/` 和 `-arch x86_64 -mmacosx-version-min=15.0 -bundle -fobjc-arc -O1 -DNVMTL_RELEASE=1`，编译 `NVMTLDevice.m`、`nvmtl_dlss.c`、`dlss/elfhost.c`、`dlss/lnxlibc.c`，链接 Foundation、Metal、IOSurface、IOKit、CoreFoundation、MetalFX 和 iconv。单独 ad hoc 签名后的 `nvmtl/rebuilt/NVMTLDriver` SHA-256 为 `84415105224e0ffa2a3fc39e1851975e65a13ab04c0a91f9ae64cca3909e081a`。将其放入完整的 3.4.1 bundle 副本并执行 `codesign --force --sign -` 对整个副本签名后，得到下列系统文件指纹。两个重建结果均已与安装文件逐字节比对。

## 本机安装指纹

### NVMTL

- `/Library/GPUBundles/NVMTLDriver.bundle/Contents/MacOS/NVMTLDriver`（x86_64）
- SHA-256 `3e11f8486078bf291ddaa30d94c6dc417cb091f037164adba0e5c2534a7dd16c`
- UUID `CB04728B-9C38-31CE-A749-A0D2AA43294D`

### NVK

- `/Library/GPUBundles/nvmtl/libvulkan_nouveau.dylib`（x86_64）
- SHA-256：`e837b69f2848244d38081ca182e493a3663054c7bb9891603826e0757509c471`
- UUID：`70EC33A2-415A-3F9E-BDAF-55ABCB229573`

兼容的 Immediate 单层 BGRA8 UNORM/sRGB 交换链可直接呈现到 IOSurface 显存。需要强制使用原路径时同时设置 `NVMTL_PROCESS_ENV=1` 与 `NVK_METAL_DIRECT=0`。此功能在驱动的 Metal WSI 中实现，与 Wine 和 DXVK 的补丁分别校验。

## 本机回滚

NVMTL 原版完整备份在 `/Library/NullMoth/nvmtl-backup-ac0fcd1e/NVMTLDriver.bundle`，主程序 SHA-256 为 `ac0fcd1e2ec9932fd527e20332a4408710911766b3cdcd23d1276d8a2707c6e5`。NVK 原版在 `.local-build/nvk-private-3.4.1/candidate/rollback-1401-3.4.1/`，库的 SHA-256 为 `aea0ff958931fc728b7282c9bc1400180787bfcea8c2c8717949bf2f3101c1c0`。

只撤销呈现修复时执行前两行。要恢复两个原版文件，再执行第三行。NVMTL 脚本要求当前 NVK 为 #816，因此重新安装时按相反顺序运行两个脚本，将 `rollback` 改为 `install`。已运行的进程在下次启动时加载替换后的文件。

```bash
cd ~/Repo/nvidia-macos-driver/.local-build
sudo /bin/bash nvmtl/install-nvmtl.sh rollback
/bin/bash nvk-private-3.4.1/candidate/system-nvk.sh rollback
```
