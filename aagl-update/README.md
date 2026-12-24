# 原神更新器（Linux）

在仓库根目录运行 `./genshin-update`。它只对**已有安装**做正式版增量更新，
包含已安装的语音包，不启动游戏，不全量重装。国服是 `cn`，国际服是 `os`。

## 第一次使用

1. 挂好存放游戏的硬盘，运行 `./genshin-update` 打开窗口。
2. 点 **目录设置**，可直接输入路径，也可点文件夹图标选择目录。国服选包含
   `YuanShen.exe` 的那一级，国际服选包含 `GenshinImpact.exe` 的那一级。
   只装了一服就只改那一项。用原来的 App 分区加速时，**SSD 缓存根目录留空**。
3. 点 **保存**，选择要更新的服，核对显示的游戏目录，点 **检查更新**。
4. 确认版本、下载量和路径，退出游戏及其他更新程序，再点 **确认更新**。
   替换文件期间请勿拔盘、关机或强制退出。

保存只修改更新器配置，不移动游戏或缓存，也不改游戏启动器和已有快捷方式。
如果更换了实际安装或缓存位置，请确保启动器也指向相同位置。

## 命令行配置

图形界面和命令行共用 `~/.config/genshin-update/paths.json`；
设置了绝对路径 `XDG_CONFIG_HOME` 时使用该目录下的 `genshin-update/paths.json`。
优先级为 **本次参数 > 保存的配置 > 内置默认值**。请使用 `./genshin-update`
这个入口，不要绕过它直接运行 Rust 后端。

```bash
./genshin-update --show-config

# 示例：换成你的实际路径。保存时只改指定项，不影响其他目录。
./genshin-update --set-paths --cn-dir "/media/Games/Genshin Impact Game" --os-dir "/media/Games/Global"
./genshin-update --set-paths --work-dir "$HOME/.cache" --speed-dir "/media/Games/gs-speedtest"

# 不保存：只用另一个目录读取一次国服版本，不联网、不更新
./genshin-update --local cn --game-dir "/media/Backup/Genshin Impact Game"

# 单独恢复 SSD 自动挂载；或重置全部目录（不删除任何游戏文件）
./genshin-update --set-paths --ssd-root ""
./genshin-update --reset-paths
```

| 保存参数 | 默认值 | 选择方法 |
| --- | --- | --- |
| `--cn-dir` | `/mnt/gs-cn/Genshin Impact Game` | 国服安装根目录，包含程序和 `pkg_version` |
| `--os-dir` | `/mnt/gs` | 国际服安装根目录，包含程序和 `pkg_version` |
| `--work-dir` | `~/.cache` | 下载和合成的工作目录。自定义时须已存在、可写，所在分区允许执行程序，推荐 Linux NVMe |
| `--ssd-root` | 空，自动寻找 App 上的 `GenshinSSD` | 自定义时选已挂载的缓存根目录，例如 `/media/SSD/GenshinSSD`，不要选下一级 `cn`、`os` 或 `AssetBundles` |
| `--speed-dir` | `/mnt/gs-speedtest` | 单独挂载的磁盘上用于测速的目录；父目录须存在，可用空间须大于 2 GiB |

路径用绝对路径或 `~/` 开头，带空格请加引号，不要用符号链接。
保存时允许移动硬盘离线，运行时再验证目录。单项留空恢复默认。
临时覆盖游戏目录用 `--game-dir`；其他三项沿用表中的参数，不加 `--set-paths`。

## 日常命令

| 操作 | 国服 | 国际服 |
| --- | --- | --- |
| 离线读版本 | `./genshin-update --local cn` | `./genshin-update --local os` |
| 联网检查，不安装 | `./genshin-update --check cn` | `./genshin-update --check os` |
| 确认后更新 | `./genshin-update --update cn` | `./genshin-update --update os` |
| 强制方案 A | `./genshin-update --update cn --mode a` | `./genshin-update --update os --mode a` |
| 仅测速 | `./genshin-update --speed-test cn` | `./genshin-update --speed-test os` |

命令行更新时输入提示中的目标版本号才会继续，直接回车取消。
更新或测速可加 `--downloads 8` 调整下载并发（1～14，国服默认 8、国际服默认 4）。
更新时另有同等数量的合成与校验线程。测速从官方 CDN 下载最多 1 GiB 样本，
速度包含写盘时间；只写临时文件，结束后释放，不安装或预下载游戏。

## 自动加速和故障处理

- **自动（默认）**：确认有更新并通过空间检查之后才会尝试使用 SSD。缓存根目录留空时，
  复用已挂载的 App，未挂载则尝试自动挂载并复核分区 UUID 和读写状态。
  自定义缓存根目录时不自动挂载，请先挂好相应磁盘。仅检查、取消、测速都不会挂载 App。
- **方案 D**：工作目录和缓存须在两块独立 NVMe 上，缓存卷与游戏卷不同，
  且本服已有受管理的 `index.json` 和 `AssetBundles/`。优先复用通过校验的 SSD 旧资源，
  在工作盘合成，写回游戏盘并校验，替换成功后再刷新 SSD。游戏盘仍需要暂存空间。
- **自动回退方案 A**：加速条件不满足时，在游戏盘暂存并更新，下次用 SSD 启动器时再同步。
  这不是更新失败。关闭窗口里的「双 NVMe 自动加速」或加 `--mode a` 可直接使用方案 A。
- **主安装已更新，但 SSD 刷新未完成**：不用重装。检查缓存盘后用对应的 SSD 启动器同步。
  原有默认路径下可运行 `./genshin-spritz-cn-ssd.sh --sync-only`（国服）或
  `./genshin-spritz-ssd.sh --sync-only`（国际服）。自定义路径时，这两个脚本需另设
  `GENSHIN_GAME_DIR` 和 `GENSHIN_SSD_ROOT`，它们不读取更新器配置。
- **目录或版本不匹配**：先用 `--show-config` 和 `--local cn` 或 `--local os`
  检查实际路径、挂载和服别。不要靠手改版本号跳过校验。若提示回滚未完成，请保留提示中的备份目录。

## 构建与桌面入口

已有编译结果时不必重编。首次构建需要 Rust/Cargo 和网络获取依赖；
依赖已缓存时可加 `--offline`。命令行只需要 Python 3 和编译好的后端，
窗口还需要 PyGObject、GTK 4.10+ 和 libadwaita 1.4+。

```bash
cargo build --locked --release --manifest-path aagl-update/Cargo.toml
./genshin-update --help
```

可选：在仓库根目录用 `desktop-file-utils` 安装「原神更新器」到应用菜单。
这会把当前脚本位置写入用户自己的桌面入口；移动仓库后重新执行即可。

```bash
desktop-file-install --dir="${XDG_DATA_HOME:-$HOME/.local/share}/applications" \
  --set-key=Exec --set-value="\"$PWD/genshin-update\"" aagl-update/genshin-update.desktop
```
