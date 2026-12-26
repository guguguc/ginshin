# macOS 国服 SSD · DXVK 1.10.3 正式版

本目录包含国服 SSD 所用的单队列 DXVK 源码补丁、构建脚本、原版许可与校验清单。补丁应用于 DXVK 源码，与上一级的 Wine 补丁序列独立。

| 项目 | 固定值 |
| --- | --- |
| 源码 | [Gcenx/DXVK-macOS](https://github.com/Gcenx/DXVK-macOS) |
| 检出 | `v1.10.3-20230507`，detached HEAD，未跟踪移动分支 |
| 提交 | [`4948b304195f2898c13689a9ed1d231394402767`](https://github.com/Gcenx/DXVK-macOS/commit/4948b304195f2898c13689a9ed1d231394402767) |
| 原版 Git tree | `deb4f7dc0d87b4bca67240dd9cc8bf310ce72886` |
| 正式版 Git tree | `64c2b8fb21309132870fdb0605289052eae36ff1` |

## 改动

`0001-vulkan-Defer-image-acquisition-in-Immediate-mode.patch` 只改 `src/vulkan/vulkan_presenter.cpp` 和 `vulkan_presenter.h`。当实际呈现模式为 `VK_PRESENT_MODE_IMMEDIATE_KHR` 时，提交线程在呈现后不再预先获取下一张图像，改由下一次 `acquireNextImage()` 获取。`DXVK_NVK_DEFER_ACQUIRE=0` 恢复预获取。该开关按呈现模式生效，不检查游戏名或显卡型号。

启动器的 `macos/dxvk-immediate.conf` 负责请求 Immediate；`macos/dxvk.json` 指向上游预编译包。直接呈现到 IOSurface 显存由 NVK 驱动 [PR #816](https://github.com/nullmoth/nvidia-macos-driver/pull/816) 实现。此处为正式版 DXVK，未纳入双队列、计时或对照实验。

## 重建 64 位 DLL

在本目录执行。已有本地 Git 仓库时可直接使用上述提交的干净检出，跳过下载。脚本使用 `git write-tree` 核对已暂存的源码，故应用时要带 `--index`，在构建前保留暂存状态。

```bash
bundle="$PWD"
shasum -a 256 -c SHA256SUMS
src="$HOME/Repo/DXVK-macOS-defer-rebuild"
git clone --depth 1 --branch v1.10.3-20230507 https://github.com/Gcenx/DXVK-macOS.git "$src"
cd "$src"
git apply --index "$bundle/0001-vulkan-Defer-image-acquisition-in-Immediate-mode.patch"
bash "$bundle/build-macos.sh"
```

工具版本：Meson 1.6.1、Ninja 1.11.1、LLVM-MinGW `20250613-ucrt-macos-universal`（Clang/LLD/llvm-strip 20.1.7）、glslangValidator 15.1.0。默认私有工具目录为 `~/.local/share/genshin-spritz-mac/dxvk-tools`，可设置 `DXVK_TOOLS` 或在 `PATH` 中提供工具。

构建使用 `build-win64.txt`、Release、`-O3`、28 个任务，只生成 DXGI 与 D3D11。脚本复用 `build-macos-release/` 并对两个 DLL 的副本执行 `x86_64-w64-mingw32-strip`，输出至同一个 `build-macos-release/pair.*/` 目录。脚本不安装 DLL。两个文件必须使用同一次构建的配对产物。

## 已安装正式版 SHA-256

以下为原始发布构建经过 strip 后的文件指纹，供核对当前国服 SSD 的 `prefix/drive_c/windows/system32/`。重新构建的时间戳、路径或工具链可能影响二进制哈希。补丁内容以源码树校验为准。

```text
a71b45f4be15d67372e7e5b5acf6cbb5ea23c877b16af412020056ee4b2aa1f8  dxgi.dll
bb4a06422fa067413f947a53de5034723841970fdae08fa9e132c7c77c0bcfde  d3d11.dll
```
