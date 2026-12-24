// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional dual-NVMe path. No privilege prompts, game launches or second
//! flock: the updater already holds the launcher lock throughout this module.
use super::*;
use crate::install::{Changes, Fingerprint, validate};
use std::os::unix::fs::MetadataExt;
use std::process::{Command, Stdio};
use tempfile::NamedTempFile;

const APP_UUID: &str = "624C052E4C04FF13";
const GIB: u64 = 1024 * 1024 * 1024;

fn probe() -> Result<Option<PathBuf>> {
    let result = Command::new("findmnt")
        .args(["-J", "-l", "-o", "TARGET,UUID,FSTYPE,FSROOT,VFS-OPTIONS"])
        .output()?;
    ensure!(result.status.success(), "无法检查挂载状态");
    let data: Value = serde_json::from_slice(&result.stdout)?;
    parse_mounts(&data)
}

fn parse_mounts(data: &Value) -> Result<Option<PathBuf>> {
    let mounts = data["filesystems"].as_array().context("无挂载数据")?;
    for fs in mounts {
        if fs["uuid"] != APP_UUID || fs["fsroot"] != "/" {
            continue;
        }
        ensure!(
            matches!(fs["fstype"].as_str(), Some("ntfs3" | "ntfs" | "fuseblk")),
            "App 文件系统不符"
        );
        ensure!(
            fs["vfs-options"]
                .as_str()
                .unwrap_or("")
                .split(',')
                .any(|s| s == "rw"),
            "App 分区只读"
        );
        return Ok(Some(fs["target"].as_str().context("无挂载路径")?.into()));
    }
    Ok(None)
}

// The local helper uses the same fixed mount point as the SSD launcher.
// Never hide existing data (or another mounted volume) behind a new mount.
fn prepare_mount_point(home: &Path) -> Result<()> {
    let parent = home.join(".local/share");
    let path = parent.join("genshin-app");
    fs::create_dir_all(&path)?;
    ensure!(
        path.canonicalize()? == path
            && path.metadata()?.dev() == parent.metadata()?.dev()
            && fs::read_dir(&path)?.next().is_none(),
        "App 挂载点不是可用的空目录：{}",
        path.display()
    );
    Ok(())
}

fn mount_app() -> Result<()> {
    println!("App 分区未挂载，尝试自动挂载…");
    // The frontend supplies its fixed local helper, never a path looked up
    // relative to an arbitrary working directory. The bare CLI uses UDisks.
    let mut command = if let Some(helper) = std::env::var_os("GENSHIN_APP_MOUNTER") {
        let file = fs::symlink_metadata(&helper)?;
        ensure!(
            Path::new(&helper).is_absolute()
                && Path::new(&helper).ends_with(".genshin-mount-app.local.sh")
                && file.is_file()
                && file.uid() == fs::metadata("/proc/self")?.uid()
                && file.mode() & 0o7777 == 0o700,
            "挂载助手必须是当前用户所有、权限 700 的普通文件"
        );
        let home = std::env::home_dir().context("无法确定用户主目录")?;
        prepare_mount_point(&home)?;
        let mut cmd = Command::new(helper);
        cmd.env_clear().env("PATH", "/usr/bin:/bin");
        cmd
    } else {
        let mut cmd = Command::new("udisksctl");
        cmd.args([
            "mount",
            "--no-user-interaction",
            "-b",
            &format!("/dev/disk/by-uuid/{APP_UUID}"),
        ]);
        cmd
    };
    let status = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    ensure!(status.success(), "App 自动挂载失败");
    Ok(())
}

fn mounted_app(
    mut lookup: impl FnMut() -> Result<Option<PathBuf>>,
    mount: impl FnOnce() -> Result<()>,
) -> Result<PathBuf> {
    if let Some(path) = lookup()? {
        return Ok(path);
    }
    mount()?;
    lookup()?.context("挂载后未找到正确的 App 分区")
}

fn nvme(path: &Path) -> Result<String> {
    let output = Command::new("findmnt")
        .args(["-n", "-o", "SOURCE,VFS-OPTIONS", "-T"])
        .arg(path)
        .output()?;
    let mut fields = std::str::from_utf8(&output.stdout)?.split_whitespace();
    let source = fields.next().unwrap_or("").split('[').next().unwrap();
    ensure!(
        output.status.success() && source.starts_with("/dev/nvme"),
        "路径不在 NVMe：{}",
        path.display()
    );
    ensure!(
        fields
            .next()
            .is_some_and(|opts| opts.split(',').any(|o| o == "rw")),
        "NVMe 不可写：{}",
        path.display()
    );
    Ok(source
        .rsplit_once('p')
        .map_or(source, |(disk, _)| disk)
        .to_owned())
}

fn cache_root(
    custom: Option<PathBuf>,
    app: impl FnOnce() -> Result<PathBuf>,
) -> Result<(PathBuf, u64)> {
    // Only automatic mode may mount the known App UUID. Never infer a device
    // or invoke a privileged helper from a user-supplied directory.
    if let Some(root) = custom {
        ensure!(
            root.is_absolute() && root.canonicalize()? == root && root.is_dir(),
            "自定义 SSD 缓存根目录无效"
        );
        let dev = root.metadata()?.dev();
        ensure!(
            dev != Path::new("/").metadata()?.dev(),
            "SSD 缓存未单独挂载"
        );
        return Ok((root, dev));
    }
    let mount = app()?;
    Ok((mount.join("GenshinSSD"), mount.metadata()?.dev()))
}

pub(super) struct Cache {
    dir: PathBuf,
    // Pin the mount for the lifetime of the update and reject a changed mount.
    handle: File,
    index: serde_json::Map<String, Value>,
}

impl Cache {
    pub fn discover(game: &Game, work: &Path, changes: &Changes, work_budget: u64) -> Result<Self> {
        let disk = nvme(work)?;
        ensure!(
            fs2::available_space(work)? >= changes.space.saturating_add(work_budget),
            "Linux NVMe 暂存空间不足"
        );
        let (root, dev) = cache_root(
            std::env::var_os("GENSHIN_UPDATE_SSD_ROOT").map(PathBuf::from),
            || mounted_app(probe, mount_app),
        )?;
        ensure!(
            nvme(&root)? != disk,
            "SSD 缓存和工作目录不在两块独立 NVMe 上"
        );
        if let Some(custom) = std::env::var_os("GENSHIN_SSD_ROOT") {
            ensure!(
                Path::new(&custom).canonicalize()? == root,
                "启动器使用了其他缓存目录"
            );
        }
        let dir = root.join(game.region());
        ensure!(
            dev != game.root.metadata()?.dev()
                && dev == dir.metadata()?.dev()
                && dev == dir.join("AssetBundles").metadata()?.dev(),
            "缓存卷与安装卷不匹配"
        );
        let cache = Self::open(dir)?;
        cache.check_space(game, changes)?;
        Ok(cache)
    }

    pub(super) fn open(dir: PathBuf) -> Result<Self> {
        ensure!(
            dir.canonicalize()? == dir
                && dir.join("AssetBundles").is_dir()
                && !dir.join("AssetBundles").is_symlink(),
            "本服 SSD 缓存不存在或路径异常"
        );
        let handle = File::open(&dir)?;
        let file = dir.join("index.json");
        ensure!(
            !file.is_symlink() && file.is_file(),
            "找不到受管理的 SSD 索引"
        );
        let index = serde_json::from_slice(&fs::read(file)?)?;
        Ok(Self { dir, handle, index })
    }

    fn check_space(&self, game: &Game, changes: &Changes) -> Result<()> {
        let prefix = game.bundles_prefix();
        let mut growth = 0u64;
        let mut largest = 0u64;
        for (name, expected) in &changes.outputs {
            if let Some(key) = name.strip_prefix(&prefix) {
                let existing = self
                    .dir
                    .join("AssetBundles")
                    .join(key)
                    .metadata()
                    .map_or(0, |s| s.len());
                growth = growth.saturating_add(expected.size.saturating_sub(existing));
                largest = largest.max(expected.size);
            }
        }
        ensure!(
            fs2::available_space(&self.dir)? >= growth.saturating_add(largest).saturating_add(GIB),
            "SSD 缓存空间不足"
        );
        Ok(())
    }

    pub fn copy_input(&self, key: &str, expected: &Fingerprint, dest: &Path) -> Result<()> {
        let relative = format!("AssetBundles/{key}");
        validate(&self.dir, &relative)?;
        let src = self.dir.join(relative);
        ensure!(src.metadata()?.len() == expected.size, "旧资源大小不符");
        // Check the actual staged bytes, not the (possibly stale) cache index.
        io::copy(&mut File::open(src)?, &mut File::create(dest)?)?;
        expected.verify(dest)
    }

    pub fn refresh(mut self, game: &Game, stage: &Path, changes: &Changes) -> Result<usize> {
        let here = self.dir.metadata()?;
        let pinned = self.handle.metadata()?;
        ensure!(
            (here.dev(), here.ino()) == (pinned.dev(), pinned.ino()),
            "缓存目录已变化"
        );
        self.check_space(game, changes)?;
        let prefix = game.bundles_prefix();
        let mut count = 0;
        for (name, expected) in &changes.outputs {
            let Some(key) = name.strip_prefix(&prefix) else {
                continue;
            };
            let relative = format!("AssetBundles/{key}");
            validate(&self.dir, &relative)?;
            let dest = self.dir.join(relative);
            ensure!(
                !dest.try_exists()? || self.index.contains_key(key),
                "拒绝覆盖未登记的缓存文件：{key}"
            );
            let parent = dest.parent().unwrap();
            fs::create_dir_all(parent)?;
            let mut tmp = NamedTempFile::new_in(&self.dir)?;
            io::copy(&mut File::open(stage.join(name))?, tmp.as_file_mut())?;
            expected.verify(tmp.path())?;
            tmp.persist(&dest)?;
            let src = game.root.join(name).metadata()?;
            let dst = dest.metadata()?;
            // Same five fields as genshin_ssd.sync, using final exFAT and NTFS
            // timestamps, NOT the timestamps of either staging file.
            let ns = |s: &fs::Metadata| s.mtime() * 1_000_000_000 + s.mtime_nsec();
            self.index.insert(
                key.into(),
                serde_json::json!([src.len(), ns(&src), expected.md5, dst.len(), ns(&dst)]),
            );
            count += 1;
            if count % 20 == 0 {
                println!("已刷新 {count} 个 SSD 资源文件…");
            }
        }
        for name in &changes.retired {
            let Some(key) = name.strip_prefix(&prefix) else {
                continue;
            };
            if changes.outputs.contains_key(name) || !self.index.contains_key(key) {
                continue;
            }
            validate(&self.dir, &format!("AssetBundles/{key}"))?;
            let old = self.dir.join("AssetBundles").join(key);
            if old.try_exists()? {
                validate(&self.dir, &format!("retired/{key}"))?;
                let retired = self.dir.join("retired").join(key);
                fs::create_dir_all(retired.parent().unwrap())?;
                fs::rename(old, retired)?;
            }
            self.index.remove(key);
        }
        let mut tmp = NamedTempFile::new_in(&self.dir)?;
        tmp.write_all(&serde_json::to_vec(&self.index)?)?;
        tmp.persist(self.dir.join("index.json"))?;
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_default_cache_can_trigger_mount() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let missing = tmp.path().join("other");
        assert!(cache_root(Some(missing.clone()), || panic!("custom root")).is_err());
        assert!(!missing.exists());
        let (root, dev) = cache_root(None, || Ok(tmp.path().to_owned()))?;
        assert_eq!(root, tmp.path().join("GenshinSSD"));
        assert_eq!(dev, tmp.path().metadata()?.dev());
        Ok(())
    }

    #[test]
    fn local_mount_point_must_be_empty_and_not_a_link() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path().canonicalize()?;
        prepare_mount_point(&home)?;
        prepare_mount_point(&home)?;
        let path = home.join(".local/share/genshin-app");
        fs::write(path.join("keep"), b"data")?;
        assert!(prepare_mount_point(&home).is_err());
        assert_eq!(fs::read(path.join("keep"))?, b"data");
        fs::rename(&path, home.join("saved"))?;
        let empty = home.join("empty");
        fs::create_dir(&empty)?;
        std::os::unix::fs::symlink(empty, &path)?;
        assert!(prepare_mount_point(&home).is_err());
        Ok(())
    }

    #[test]
    fn mount_once_only_when_absent_and_require_uuid_and_rw() -> Result<()> {
        let app = json!({"filesystems":[{"target":"/mnt/App", "uuid":APP_UUID, "fsroot":"/",
                                        "fstype":"ntfs3","vfs-options":"rw,noexec"}]});
        let mut other = app.clone();
        other["filesystems"][0]["uuid"] = json!("not-App");
        let path = PathBuf::from("/mnt/App");
        assert_eq!(
            mounted_app(|| parse_mounts(&app), || panic!("already mounted"))?,
            path
        );
        let mut replies = [&other, &app].into_iter();
        let mut calls = 0;
        assert_eq!(
            mounted_app(
                || parse_mounts(replies.next().unwrap()),
                || {
                    calls += 1;
                    Ok(())
                }
            )?,
            path
        );
        assert_eq!(calls, 1);
        assert!(mounted_app(|| parse_mounts(&other), || Ok(())).is_err());
        assert!(mounted_app(|| Ok(None), || bail!("mount failed")).is_err());
        let mut ro = app.clone();
        ro["filesystems"][0]["vfs-options"] = json!("ro,noexec");
        assert!(mounted_app(|| parse_mounts(&ro), || panic!("read-only")).is_err());
        Ok(())
    }

    #[test]
    fn requires_managed_cache() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        fs::create_dir(tmp.path().join("AssetBundles"))?;
        assert!(Cache::open(tmp.path().into()).is_err());
        fs::write(tmp.path().join("index.json"), "[]")?;
        assert!(Cache::open(tmp.path().into()).is_err());
        Ok(())
    }
}
