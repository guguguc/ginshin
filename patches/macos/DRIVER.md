# NVIDIA macOS 驱动仓库归档

[`nvidia-macos-driver/`](nvidia-macos-driver/) 是 [guguguc/nvidia-macos-driver 的 `nvk/metal-direct-present` 分支](https://github.com/guguguc/nvidia-macos-driver/tree/nvk/metal-direct-present) 在提交 `52b7d38ab3e35c1616bf6f3d5d79b7b2444921b1` 的完整受版本控制源码，包含 [PR #816](https://github.com/nullmoth/nvidia-macos-driver/pull/816) 的修改。共 1,740 个文件。许可证及第三方说明见仓库内的 [LICENSE](nvidia-macos-driver/LICENSE) 和 [NOTICE](nvidia-macos-driver/NOTICE)。

相邻的 `nvidia-macos-driver.bundle` 保存本次归档的 `main`、`nvk/metal-direct-present` 和全部可达历史（1,620 个提交），可直接离线克隆。工作目录没有嵌套 `.git`，以便父仓库记录实际文件。构建产物、私有工具链和临时文件不属于源码树。

| 基线 | 提交 |
| --- | --- |
| [nullmoth/nvidia-macos-driver](https://github.com/nullmoth/nvidia-macos-driver) 的 `main`（PR 父提交） | `9b26f2568be635f99f492371d9d409112d43a1a7` |
| `nvk/metal-direct-present` | `52b7d38ab3e35c1616bf6f3d5d79b7b2444921b1`（源码树 `748c09c3ab5e3e46f43a9a2b20ed982a1ca2ae0e`） |
| 本机驱动编译基线 `v3.4.1` | `f2ca179bedcfb96eeff35aec2947648a434850c2`（归档含此提交，使用 SHA 检出） |
| [Mesa 26.3.0-rc3](https://github.com/chaotic-cx/mesa-mirror) | `90a959ebba9dbb36f2ea5176091c15d6ebdd0af0` |
| [NVIDIA open-gpu-kernel-modules 610.57.04](https://github.com/NVIDIA/open-gpu-kernel-modules) | `e4a5faa2567f28c8eabe0ebb6422b6d0abcf37eb` |

## 离线核对和还原

在本文件所在目录执行，选择新的目标目录：

```bash
shasum -a 256 -c DRIVER.SHA256SUMS
repo="$HOME/Repo/nvidia-macos-driver-restored"
git clone --branch nvk/metal-direct-present ./nvidia-macos-driver.bundle "$repo"
git -C "$repo" fsck --full
git -C "$repo" show --stat HEAD
```

本机运行的是 **3.4.1 + #816 的 NVK 改动**。如果需要复原这一编译基线，在上述新克隆中另建工作树，保留 PR 分支：

```bash
release="$HOME/Repo/nvidia-macos-driver-3.4.1-restored"
git -C "$repo" worktree add --detach "$release" f2ca179bedcfb96eeff35aec2947648a434850c2
git -C "$repo" diff 9b26f2568be635f99f492371d9d409112d43a1a7 52b7d38ab3e35c1616bf6f3d5d79b7b2444921b1 -- nvk/nvk-metal-wsi.patch | git -C "$release" apply --index -
git -C "$release" write-tree  # 213bcc5a049482ebc1320aa292734172201b5d4f
```

只需移植 `nvk/nvk-metal-wsi.patch` 的差异。该文件本身是驱动构建时按序应用到 Mesa 的补丁，不能直接对驱动仓库再应用一次。构建还需要独立的 Mesa、OGKM 和工具链；3.4.1 的 `build/build_nvk.sh` 使用补丁组 `3.1`、`NVK_JOBS=28`、`NVK_FLOOR=15.0`。使用新的专用输出目录，原脚本会重新创建其中的 Mesa 和 OGKM 目录。

## 本机已安装 NVK 指纹

- `/Library/GPUBundles/nvmtl/libvulkan_nouveau.dylib`（x86_64）
- SHA-256：`e837b69f2848244d38081ca182e493a3663054c7bb9891603826e0757509c471`
- UUID：`70EC33A2-415A-3F9E-BDAF-55ABCB229573`

兼容的 Immediate 单层 BGRA8 UNORM/sRGB 交换链可直接呈现到 IOSurface 显存。需要强制使用原路径时同时设置 `NVMTL_PROCESS_ENV=1` 与 `NVK_METAL_DIRECT=0`。此功能在驱动的 Metal WSI 中实现，与 Wine 和 DXVK 的补丁分别校验。
