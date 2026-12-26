# Ginshin · 原神启动器

Rust + GPUI 0.3 桌面应用。布局参考 [TwintailLauncher](https://github.com/TwintailTeam/TwintailLauncher/tree/36d23d48c6158a42bee787319975959ffc555944/src/components/layout)。背景和图标通过官方 `getGames` 接口获取并缓存；离线时可直接使用已安装游戏。运行时不调用项目的 Python、Shell、GTK 或 PowerShell 脚本。

## 一键编译安装（Arch Linux / macOS）

在完整的 Ginshin 仓库里，用普通用户运行 [install.sh](install.sh)。首次安装和更新都用同一条命令。

```bash
~/ginshin/launcher/install.sh
```

- **Arch Linux x86_64** 缺少 `base-devel` 时先用 `sudo pacman -S --needed base-devel` 安装。随后按 [PKGBUILD](arch/PKGBUILD) 用 `makepkg` 补齐依赖、编译并生成 `.pkg.tar.zst`，再由 `pacman -U` 安装。可在应用菜单搜索 **Ginshin** 或运行 `/usr/bin/ginshin`。
- **macOS** 需要 Xcode 命令行工具和 Rust。脚本会从 `ginshin.png` 生成应用图标，打包并验证本地签名后安装到 `~/Applications/Ginshin 原神启动器.app`。可直接在 Finder 中打开。

脚本使用 `Cargo.lock` 构建 Release 版，默认并行 28 个任务，后续构建复用已有产物。内存较少时可运行 `CARGO_BUILD_JOBS=8 ~/ginshin/launcher/install.sh`。首次启动后，在「环境」中选择已有 Wine 环境或初始化容器。系统显卡驱动由操作系统管理。

### Arch Linux 单独打包

运行以下命令会安装缺少的构建依赖并生成安装包，跳过启动器安装。脚本最后会显示完整包路径。同一版本再次打包会覆盖原包。

```bash
cd ~/ginshin/launcher
./install.sh --package-only
```

当前版本的包位于 `target/arch/ginshin-0.1.0-1-x86_64.pkg.tar.zst`。可用 `pacman -Qlp <包路径>` 查看文件，用 `sudo pacman -U <包路径>` 安装或更新，用 `sudo pacman -R ginshin` 卸载。包内只含启动器、菜单入口和图标，用户配置、Wine 环境与游戏文件独立保存。

## 使用

1. **设置**：分别选择包含 `YuanShen.exe`、`GenshinImpact.exe` 的原始国服和国际服目录。不要选择 SSD 映射视图。设置立即保存。左侧 CN / OS 切服。
2. **环境**：macOS、Linux 优先识别已有 Spritz 环境。选择「容器管理 → 新建并初始化容器」后，程序下载并校验运行库、解压、运行 `wineboot -u`、等待 wineserver 退出、部署 DXVK，然后启用该容器。已存在的容器可切回，不会被重建。Windows 直接运行游戏 EXE，使用系统 DirectX。
3. **更新**：点「检查更新」查询官方正式版，发现更新后在更新页选择目标版本。只更新当前选中的已安装客户端及已有语音包，不提供全量安装。更新期间请保持窗口打开。
4. **SSD**：选择现有缓存根目录或一个已挂载的空目录（例如 `GenshinSSD`，不带 `cn`/`os`），启用后启动时自动检查。根据实际写入权限，只读目录只检查已有缓存，可写目录按原五字段 `index.json` 增量同步。缓存无效或无法创建链接时，从原盘启动并显示原因。Windows 创建符号链接需要开发者模式或相应权限。Linux 需先挂载目标盘。
5. **启动**：游戏运行时可最小化启动器。日志保存在所选环境的状态目录 `ginshin-cn.log` / `ginshin-os.log`。配置 `settings.json` 和下载缓存位于 macOS `~/Library/Application Support/ginshin`、Linux `$XDG_DATA_HOME/ginshin`（默认 `~/.local/share/ginshin`）或 Windows `%LOCALAPPDATA%\ginshin`。

6. **停止游戏**：检测到游戏主进程后，首页主按钮切换为「停止游戏」。确认后向当前游戏发送退出请求（Wine：SIGTERM，Windows：WM_CLOSE）。等待 10 秒仍未退出才显示「强制结束」，需再次确认。重新打开启动器或切服时，会检查当前环境的原盘及已启用的 SSD 视图。仅匹配同一用户、游戏路径及相应运行环境，操作前重新核对 PID 和启动时间。不会按名称批量结束 Wine。`ginshin --game-status cn` / `os` 可只读查询。

## 增强 SSD（macOS / Linux）

在设置中将「基础模式」切换为「增强模式」，点击「检查并同步 SSD」。两服共用一个 `GenshinSSD` 根目录，仍分别使用原有的 `cn/AssetBundles` 和 `os/AssetBundles`。增强数据只写入该目录下的 `Enhanced-v1`，不要求两个系统有相同的盘符或挂载路径。首次复制显示当前区服、文件名、按字节计算的进度、总大小和速度；每个文件写完关闭后重新打开校验。更新完成后自动检查已开启的 SSD 模式，启动前也会重试。

- `cn/core`、`os/core`：主程序、Unity 资源、插件和部分流式资源。仅使用原盘存在且与清单相符的项目；本地改动、禁用的 DLL、游戏配置和 DXVK 缓存沿用原安装。增强视图位于原环境的 `ssd-enhanced-view`，其中只有映射和游戏自己创建的文件。
- `audio`：仅 `Banks*.pck`、`Streamed*.pck` 和 `Minimum.pck`，以大小和 MD5 定位。不同内容分别存放。视频、音乐和语言包留在原盘。
- 打开启动器只检查本地游戏版本。点击启动游戏后才检查 SSD：大目录用最多 8 个线程读取文件信息；清单摘要、两端文件大小和修改时间均与索引一致时，不重读音频内容。首次为另一区服建立索引时仍要核对共享音频；换挂载方式、修复游戏或修改文件也可能触发重新校验。
- `cn/blocks`、`os/blocks`：仅覆盖 `Persistent/AssetBundles/blocks`。启动前写入待回写记录，退出后将变化的块校验并写回原盘。异常中断后在下次启动、更新或同步前重试；两侧有冲突时保留两份并报告文件名。只读缓存只使用有效的静态资源，热更新走原盘。增强不可用时尝试基础加速，基础缓存过期且不可写时使用原盘。
- `--ssd-access` 检查可写性。`--sync-enhanced cn` / `os` 单次同步对应区服，不改配置；`--verify-enhanced cn` / `os` 创建并核对映射，可写时演练热更新会话，不启动游戏。

## 容器管理与运行日志

Linux、macOS 初始化时优先复用 SHA-256 校验通过的本地归档。Wine 下载通过 HTTP Range 探测分段支持，按 8 MiB 分段、最多 4 路并行。单段中断时从已写入的位置重试（最多 3 次请求），不支持分段或分段持续失败时退回单连接。下载界面显示并发数、已下载大小和平均速率。完整文件校验通过后才写入下载缓存并解压。可通过 `cargo test --release --locked wine_release_parallel -- --ignored --nocapture` 在临时文件中验证完整 macOS Wine 归档。

每个独立容器有自己的 Wine、Prefix、DXVK 状态缓存和游戏日志，下载归档可复用。第一个在 `runtime-v1`，后续在 `runtime-v1-2` 等目录。点击环境卡片切换。**环境 → 容器管理 → 删除** 会显示完整路径并要求再次确认；只允许删除带有效 `.ginshin-container` 创建标记的空闲容器。旧版无标记环境、手动添加的 Spritz 环境、macOS 原生产环境不提供删除操作。删除永久清理容器内文件，不跟随 SSD 视图链接。

点击左侧 **日志** 或 **环境 → 运行日志** 打开内嵌实时面板。默认双栏并排显示启动器与当前环境的 Wine 标准输出和错误（Windows 为游戏输出）。可在面板内启动游戏，单独查看启动器、Wine、DXGI、D3D11 或初始化 `wineboot.log`。每页最多 2,000 行（4 MiB），可点「更早」暂停并查看历史，「较新」向后翻页，「继续」返回实时输出。默认紧凑行距，可切换宽松。支持折叠连续重复行、暂停跟随、刷新、筛选警告与错误、复制和定位文件。暂停或切离面板时停止自动读取，日志仍会写入磁盘。

启动器操作按区服保存在启动器数据目录 `launcher-cn.log` / `launcher-os.log`，记录版本、同步、更新和游戏进程状态，超过 4 MiB 后在下一次操作时轮转为 `.log.old`。Wine 和图形日志沿用当前运行环境的原文件。

## 已有环境与检测日志

打开 **环境 → 检测日志** 查看本次检测的目录、软链接目标、Wine 和 Prefix 路径、缺失项及最终选择。可重新检测或复制日志。命令行 `ginshin --environments cn` / `ginshin --environments os` 输出相同信息。检测只检查文件和权限，不启动 Wine；DLL 存在不代表已验证 DXVK 版本。

Linux 自动检查 `~/ginshin/genshin-spritz`、从可执行文件所在目录起向上最多五层的 `genshin-spritz`、`~/.local/share/genshin-spritz`、`$XDG_DATA_HOME/genshin-spritz`、数据目录下的 `ginshin/legacy`，另检查启动器管理的 `ginshin/runtime-v1`。其他位置可点 **添加目录** 指向 Spritz 根目录（包含 `wine/bin/wine` 和 `prefix/`）。检测要求 Wine 有可执行位，且 Prefix 中有 `system.reg` 和 `drive_c/windows/system32/` 下的 `d3d11.dll`、`dxgi.dll`。

已有环境按真实根目录去重。没有固定选择时，只有一个可用的已有环境会自动使用，多个时请点击卡片选择。手动选择的 Linux 环境和添加的目录保存在 `settings.json`，两服共用；固定环境失效时需重新选择。macOS 按当前区服和 SSD 开关检测对应的已有环境以及独立容器。

## macOS 显示与性能

在「设置」或「环境」中打开「显示与性能」。垂直同步默认 **关闭 · Immediate** (`dxgi.syncInterval = 0`)；「跟随游戏」不注入同步设置，「开启」指定间隔 1。`DXVK_CONFIG_FILE`、`DXVK_CONFIG` 或游戏目录的 `dxvk.conf` 优先。`immediate.off` 或 `GENSHIN_IMMEDIATE=0` 恢复应用控制。此选项不改游戏帧率上限。

默认允许 DXVK 的 Immediate 延迟获取、驱动的兼容交换链直接呈现以及窗口尺寸纠正。关闭前两项分别设置 `DXVK_NVK_DEFER_ACQUIRE=0` 和 `NVMTL_PROCESS_ENV=1 NVK_METAL_DIRECT=0`，只影响本次启动的游戏进程。兼容 `GENSHIN_HUD=0`、`GENSHIN_WINDOW_GUARD=0`、`hud.off`、`window-guard.off`。检测日志显示启动参数和覆盖来源，实际呈现模式见游戏的 `*_d3d11.log`，生效的配置见 `*_dxgi.log`。

## 平台与更新实现

- 国服和国际服的游戏更新均使用 8 个工作线程。多文件和单个文件内的 Sophon 分块共用同一线程池，合计最多 8 路。先验证分块范围，再按偏移写入暂存文件；复用的本地块和下载的块均计入合成进度，最终校验整文件 MD5。
- macOS x86_64：已有环境位于 `~/.local/share/genshin-spritz-mac`，国服 SSD 复用 `cn-ssd-default/current/prefix` 和原状态缓存。独立容器使用 [macos-runtime-v1](https://github.com/guguguc/ginshin/releases/tag/macos-runtime-v1) 中的 Wine 11.19 及 DXVK 1.10.3 x64 配对 DLL，需系统 Vulkan 驱动。可启用 FPS 与 CPU/GPU HUD、动态窗口纠正。驱动不随启动器安装。
- Linux x86_64：识别仓库内 `genshin-spritz` 和 `genshin-update/paths.json`。优先使用 [linux-runtime-v1](https://github.com/guguguc/ginshin/releases/tag/linux-runtime-v1) 的 Spritz Wine 11.19-2 原包和已提取的 Twintail DXVK x64/x32 六个 DLL，合计约 90.8 MiB。镜像请求失败时沿用上游通用 x86_64 资产选择和原生提取逻辑；校验失败则停止。需要图形会话、Wine 系统依赖与 Vulkan 驱动。
- [运行库索引](https://github.com/guguguc/ginshin/tree/runtimes) 按 `linux/`、`macos/` 区分，安装只下载当前平台的 Wine 与 DXVK。源代码包单独提供。运行库校验值固定在启动器内。测试 `linux_runner_layout` 时加设 `GINSHIN_TEST_MIRROR` 指向 Linux Release 资产目录，可对比镜像与原包提取出的 DLL。
- 使用 `aagl-update/src/transaction.rs` 共享路径检查、同卷替换与回滚。按 `pkg_version` 校验 `globalgamemanagers` 内版本，查询 `getGameBranches` 与 `getBuild`，校验 zstd / protobuf 清单，跳过清单摘要及大小未变的文件。变化文件复用原位置 MD5 相同的块，下载缺失块并校验完整文件。不是 Linux 旧更新器的 hpatchz 差分包，所需下载量和暂存空间可能更大。更新完成后下次启动重新检查 SSD。

## 构建与验证

在此目录执行，保留相邻的 `../aagl-update` 与 `../macos` 源码。已使用 Rust 1.101.0；Linux 需要 GPUI 的 X11 / Wayland / xkbcommon / Vulkan 开发环境，Windows 可使用 MSVC 工具链。

```text
cargo build --locked --release -j 28
cargo test --locked --release
cargo test --locked --release official_chunk_roundtrip -- --ignored
target/release/ginshin --local cn
target/release/ginshin --check os
target/release/ginshin --verify-ssd cn
```

`--local`、`--check`、`--verify-ssd` 是只读检查。`official_chunk_roundtrip` 在临时目录合成官方版本标记和语音清单。可用 `cargo test --release --locked compare_chunk_concurrency -- --ignored --nocapture` 从国际服 CDN 下载同一大文件六次，在临时目录对比 1、4、8 路合成耗时。可选 `linux_runner_layout` 测试需要 `GINSHIN_TEST_ASSETS` 指向以 SHA-256 命名的 Linux 运行库归档目录。
