# macOS x86_64 Wine 11.19 独立补丁包

本目录同时收录 [DXVK-macOS 正式版补丁](dxvk/README.md) 和 [NVIDIA macOS 驱动仓库](nvidia-macos-driver/README.md)。[驱动分支、离线还原与校验说明](DRIVER.md) 记录了 #816 与本机 3.4.1 的关系。下文的 `series` 和 `apply.py` 只适用于 Wine。

当前正式版使用 `series` 的全部 **25** 项：22 个 Spritz 原文件和 3 个本地补丁。
整个目录可以独立复制。重放只需要 Python 3.9+、Git 和下列 Wine 提交的完整源码及 Git 对象；无需 Spritz 检出、游戏、Prefix 或项目根目录的脚本。

| 来源 | 版本与固定提交 |
| --- | --- |
| [wine-mirror/wine](https://github.com/wine-mirror/wine) | `wine-11.19` · [`455e3509b98a6919fd4ad1def4803e08c41c03b2`](https://github.com/wine-mirror/wine/commit/455e3509b98a6919fd4ad1def4803e08c41c03b2) |
| [NelloKudo/spritz-wine](https://github.com/NelloKudo/spritz-wine) | Spritz-Wine-TkG 11.19-2 · [`98d6778e669ac80dd8f52d81c6177f1ac80a0044`](https://github.com/NelloKudo/spritz-wine/tree/98d6778e669ac80dd8f52d81c6177f1ac80a0044/patches) |

两个仓库的默认分支均为 `master`，实测构建均使用上表固定提交（detached HEAD）。
原始 `portable` 构建的本地准备提交为 `9d915682263431bb40d9eaae100069ddd0f193eb`。复现时对比 `MANIFEST.json` 中的源码树 ID，不依赖本地提交的作者、时间或提交 ID。

## 重放与验证

在本目录执行。已有本地 Wine 仓库时可以跳过下载，直接指定 `wine`。

```bash
wine="$HOME/Repo/wine-11.19-macos"
# 仅首次获取干净的 Wine 基线需要联网：
git clone --depth 1 --branch wine-11.19 https://github.com/wine-mirror/wine.git "$wine"
```

```bash
shasum -a 256 -c SHA256SUMS
python3 -B apply.py "$wine"          # 离线检查全部补丁与各阶段源码树
python3 -B apply.py "$wine" --apply  # 在干净的指定基线上应用正式版，结果已暂存
git -C "$wine" diff --cached --stat
git -C "$wine" write-tree
```

只检查时在临时 Git 索引中按 `series` 逐项重放，不改变原仓库。`--apply` 会在校验全部通过后用一次 `git apply --index` 写入合并后的改动，不创建提交。不要按文件名字典序应用，也不要对已经打过补丁的目录重复应用。

| `series` 范围 | 用途 | 生成文件更新前的 Git tree |
| --- | --- | --- |
| 1–23 | 原始 `portable` | `11e14ebbd90e7e3ad907e7fd6f7d8fbdc7d06642` |
| 1–24 | 旧正式版，含 SIGSYS；在另一份干净基线上使用 `--previous --apply` | `2cdd3fc0d5f1ffde6f0000cf73518e71a93392f2` |
| 1–25 | 当前正式版，含 OpenGL 启动优化 | `b994acb9b87cac5b0a0d48f3dcedb809bf7adf00` |

## 补丁来源与用途

`series` 的行号对应下表序号。子目录中的 22 个文件与固定 Spritz 提交下的 `patches/<相同相对路径>` 逐字节一致，原文件名、邮件头及署名均保留。Spritz 仓库许可见 `LICENSE.spritz`；Wine 及各补丁中的原有许可声明仍适用。

| 序号 | 作者或来源 | 作用 |
| --- | --- | --- |
| 1 | 本地 `0001`，基于 NelloKudo 的 `b4d1e5fe606053f9a464d830490bbe69b29477a8` | 适配 Wine 11.19 的 `ws2_32` 首次连接处理，替代 Spritz `0001-spritz/0002-HACK-ws2_32-Block-first-internet-connection-for-some.patch`，只应用一次 |
| 2–4 | NelloKudo | 依次加入 Steam stub、加载器支持和环境变量选择 |
| 5–6 | teapot4195 | 支持网络超时设置；验证签名时保留属性顺序 |
| 7–8 | NelloKudo | 控制器输入覆盖设置；Hidraw 默认行为和日志 |
| 9 | Steven Noonan | 加载器大地址空间标志覆盖 |
| 10–14 | Joshua Ashton | 系统颜色、标签页边角、按钮、树视图和焦点框 |
| 15 | William Horvath | 避免 `CLOCK_REALTIME_COARSE` |
| 16 | Etaash Mathamsetty | 用 QPC 实现 `NtDelayExecution` 相对等待 |
| 17–19 | NelloKudo | WDF 加载器桩、部分版本绑定、卸载函数表 |
| 20–22 | Marc-Aurel Zent | Wine 进程内等待队列的自适应锁、队列数和分配策略 |
| 23 | Ziqing Hui | 运行时字体平滑设置 |
| 24 | 本地 `0002`，Spritz macOS port contributors | macOS x86_64 SIGSYS 返回前恢复线程状态 |
| 25 | 本地 `0003` | 未编入 EGL 时跳过无结果的 GPU 查询，保留真正的 OpenGL 初始化 |

## 从已应用补丁的源码编译

实测环境：Intel macOS，SDK 15.5，Apple Clang 17.0.0（Unix）、LLVM/LLD 19.1.7（PE，含 `llvm-dlltool`）、Autoconf 2.72、Bison 3.8.2、Flex 2.6.4、GNU Make 3.81、pkg-config 0.29.2、FreeType 2.13.3、GnuTLS 3.8.14、Vulkan loader `libvulkan.1.dylib`。还需 Perl、m4 和开发头文件。原配置 Unix 与两个 PE 架构均为 `-g -O2`，Unix 另有 `-U_FORTIFY_SOURCE -D_FORTIFY_SOURCE=0`。`0003` 对应的构建未定义 `SONAME_LIBEGL`。

以下命令使用本机私有工具链布局。移植时调整 `tools`、`vk`、`build` 和 `install`。使用独立安装路径，保留 `build` 供后续增量编译。`make_specfiles` 生成地址空间补丁需要的系统调用表，必须在配置前执行。

```bash
(
  set -eu
  tools="$HOME/.local/share/genshin-spritz-mac/toolchain"
  vk=/Library/GPUBundles/nvmtl
  build="$HOME/Repo/wine-11.19-macos-build"
  install="$HOME/.local/share/genshin-spritz-mac/wine-11.19-rebuilt"
  export PATH="$tools/bin:$tools/llvm/bin:/usr/bin:/bin:/usr/sbin:/sbin"
  export CC=/usr/bin/clang CXX=/usr/bin/clang++
  export PKG_CONFIG_PATH="$tools/lib/pkgconfig:$tools/share/pkgconfig"
  export PKG_CONFIG_LIBDIR="$PKG_CONFIG_PATH"
  export CPPFLAGS="-I$tools/include"
  export LDFLAGS="-L$tools/lib -L$vk -Wl,-rpath,$vk"
  cd "$wine"
  perl tools/make_specfiles
  autoreconf -f
  mkdir -p "$build"
  cd "$build"
  "$wine/configure" --prefix="$install" --enable-archs=x86_64,i386 \
    --disable-tests --without-x --without-wayland --with-coreaudio \
    --with-freetype --with-gnutls --with-vulkan
  make -j28
  make install
  "$install/bin/wine" --version
)
```

项目原 `build_spritz_macos.py` 的 `portable` 配置处理前 23 项，`--macos-sigsys-fix` 加入第 24 项。重建当前正式版使用本目录的完整序列与上述编译步骤。源码树校验不要求不同安装路径、SDK 和工具链生成完全相同的二进制文件。
