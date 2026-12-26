//! Compatible with genshin_ssd.py's five-field index on NTFS and exFAT.
use super::*;
use std::collections::BTreeMap;
use std::time::UNIX_EPOCH;
pub mod enhanced;
type Record = (u64, u64, Option<String>, u64, u64);
type Index = BTreeMap<String, Record>;
fn stat(p: &Path) -> Result<(u64, u64)> {
    let m = p.metadata()?;
    Ok((
        m.len(),
        m.modified()?
            .duration_since(UNIX_EPOCH)?
            .as_nanos()
            .try_into()?,
    ))
}
fn inventory(root: &Path) -> Result<BTreeMap<String, (u64, u64)>> {
    let mut paths = Vec::new();
    ensure!(
        root.is_dir() && !root.is_symlink(),
        "资源目录无效：{}",
        root.display()
    );
    for e in walkdir::WalkDir::new(root) {
        let e = e?;
        if e.file_type().is_dir() {
            continue;
        }
        ensure!(e.file_type().is_file(), "缓存中存在链接或特殊文件");
        let name = e
            .path()
            .strip_prefix(root)?
            .to_str()
            .context("资源名编码无效")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        ensure!(!name.contains('\\'), "无效资源名");
        paths.push((name, e.into_path()));
    }
    // Cold metadata requests on FUSE-T/NFS have substantial round-trip cost.
    // Keep directory traversal serial and overlap only independent stat calls.
    let inspect = |(name, path): (String, PathBuf)| -> Result<_> { Ok((name, stat(&path)?)) };
    if paths.len() < 128 {
        return paths.into_iter().map(inspect).collect();
    }
    use rayon::prelude::*;
    static META: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
    let pool = META.get_or_init(|| rayon::ThreadPoolBuilder::new().num_threads(8).build().ok());
    if let Some(pool) = pool {
        pool.install(|| paths.into_par_iter().map(inspect).collect())
    } else {
        paths.into_iter().map(inspect).collect()
    }
}
pub fn verify(cfg: &Config) -> Result<PathBuf> {
    process(cfg, false, &|_, _| {})
}
pub fn writable(root: &Path) -> Result<bool> {
    // The same NTFS volume may be mounted read-only by macOS or read-write
    // by a user-space driver. Probe the actual cache directory, not its name.
    ensure!(
        root.is_absolute() && root.is_dir() && !root.is_symlink(),
        "请选择已挂载的 SSD 缓存根目录"
    );
    match tempfile::Builder::new()
        .prefix(".ginshin-write-test-")
        .tempfile_in(root)
    {
        Ok(f) => {
            f.close()?;
            Ok(true)
        }
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::ReadOnlyFilesystem | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(e.into()),
    }
}
pub fn sync(cfg: &Config, progress: &Progress) -> Result<PathBuf> {
    let writable = writable(&cfg.ssd_root)?;
    if !writable {
        progress("SSD 当前只读，检查已有缓存…".into(), 0.);
    }
    process(cfg, writable, progress)
}
fn process(cfg: &Config, write: bool, progress: &Progress) -> Result<PathBuf> {
    progress("核对 SSD 缓存索引…".into(), 0.);
    let prefix = format!("{}/StreamingAssets/AssetBundles/", cfg.region.data());
    let src = cfg.game().join(&prefix);
    let root = &cfg.ssd_root;
    ensure!(
        root.is_absolute() && root.is_dir() && !root.is_symlink(),
        "请选择已挂载的 SSD 缓存根目录"
    );
    let folder = root.join(cfg.region.key());
    let index = folder.join("index.json");
    let dst = folder.join("AssetBundles");
    for p in [&folder, &index, &dst, &src] {
        ensure!(!p.is_symlink(), "拒绝重定向的缓存目录");
    }
    let game = cfg.game().canonicalize()?;
    let actual = root.canonicalize()?.join(cfg.region.key());
    ensure!(
        !actual.starts_with(&game) && !game.starts_with(&actual),
        "缓存与游戏目录重叠"
    );
    let mut old: Index = if index.is_file() {
        serde_json::from_slice(&fs::read(&index)?)?
    } else {
        ensure!(
            write && (!folder.try_exists()? || fs::read_dir(&folder)?.next().is_none()),
            "找不到可用的 SSD 索引"
        );
        BTreeMap::new()
    };
    let files = inventory(&src)?;
    let cached = if dst.try_exists()? {
        inventory(&dst)?
    } else {
        BTreeMap::new()
    };
    let mut sums = BTreeMap::new();
    for e in update::entries(&cfg.game().join("pkg_version"))? {
        if let Some(n) = e.name.strip_prefix(&prefix) {
            ensure!(
                files.get(n).is_some_and(|r| r.0 == e.size),
                "资源缺失或大小不符：{n}"
            );
            sums.insert(n.to_owned(), e.md5.to_ascii_lowercase());
        }
    }
    ensure!(!sums.is_empty(), "资源清单为空");
    let mut pending = Vec::new();
    let mut needed = 0u64;
    let mut largest = 0;
    for (n, &(size, time)) in &files {
        let (s, t) = cached.get(n).copied().unwrap_or_default();
        let record = (size, time, sums.get(n).cloned(), s, t);
        if !cached.contains_key(n) || size != s || old.get(n) != Some(&record) {
            ensure!(write, "只读缓存已过期：{n}");
            needed += size.saturating_sub(s);
            largest = largest.max(size);
            pending.push((n, record));
        }
    }
    let obsolete: Vec<_> = cached.keys().filter(|n| !files.contains_key(*n)).collect();
    for n in &obsolete {
        ensure!(
            write && old.get(*n).is_some_and(|v| (v.3, v.4) == cached[*n]),
            "缓存中存在多余或未知文件：{n}"
        );
    }
    if pending.is_empty() && obsolete.is_empty() {
        return Ok(dst);
    }
    ensure!(
        fs2::available_space(root)? >= needed + largest + (1 << 30),
        "SSD 剩余空间不足"
    );
    fs::create_dir_all(&dst)?;
    if !index.exists() {
        atomic_json(&index, &old)?;
    }
    let count = pending.len();
    let mut meter = enhanced::Meter::new(cfg, pending.iter().map(|(_, r)| r.0).sum(), progress);
    for (i, (n, mut record)) in pending.into_iter().enumerate() {
        transaction::validate(&dst, n)?;
        let to = dst.join(n);
        let digest = match &record.2 {
            Some(d) => d.clone(),
            None => update::hash(&src.join(n))?,
        };
        meter.copy(&src.join(n), &to, record.0, &digest, true)?;
        (record.3, record.4) = stat(&to)?;
        old.insert(n.clone(), record);
        if i % 32 == 31 {
            atomic_json(&index, &old)?;
        }
    }
    if count > 0 {
        meter.finish();
    }
    for n in obsolete {
        fs::remove_file(dst.join(n))?;
        old.remove(n);
    }
    atomic_json(&index, &old)?;
    Ok(dst)
}

#[cfg(unix)]
fn link(src: &Path, dst: &Path) -> Result<()> {
    std::os::unix::fs::symlink(src, dst)?;
    Ok(())
}
#[cfg(windows)]
fn link(src: &Path, dst: &Path) -> Result<()> {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    if src.is_dir() {
        symlink_dir(src, dst)
    } else {
        symlink_file(src, dst)
    }
    .context("Windows 需要启用开发者模式才能创建 SSD 视图")?;
    Ok(())
}
pub fn view_path(cfg: &Config, root: &Path) -> PathBuf {
    let game = cfg.game();
    let mut view = root.join("ssd-view").join(cfg.region.key());
    // A new installation path gets a separate view; keep the legacy launcher’s
    // links and files created by the game at the old location intact.
    if view.is_dir()
        && fs::read_to_string(view.join(".spritz-source"))
            .ok()
            .as_deref()
            != Some(game.to_string_lossy().as_ref())
    {
        use sha2::{Digest, Sha256};
        view = base().join("views").join(format!(
            "{}-{:x}",
            cfg.region.key(),
            Sha256::digest(game.as_os_str().as_encoded_bytes())
        ));
    }
    view
}
pub fn view(cfg: &Config, target: &Path, root: &Path) -> Result<PathBuf> {
    let game = cfg.game();
    let data = cfg.region.data();
    let view = view_path(cfg, root);
    ensure!(
        !view.is_symlink() && !view.parent().unwrap().is_symlink(),
        "SSD 启动目录异常"
    );
    fs::create_dir_all(&view)?;
    let actual = view.canonicalize()?;
    for p in [game, target] {
        let path = p.canonicalize()?;
        ensure!(
            !actual.starts_with(&path) && !path.starts_with(&actual),
            "启动目录重叠"
        );
    }
    let marker = view.join(".spritz-source");
    if fs::read_dir(&view)?.next().is_none() {
        fs::write(&marker, game.to_string_lossy().as_bytes())?;
    }
    ensure!(
        !marker.is_symlink() && fs::read_to_string(&marker)? == game.to_string_lossy(),
        "已有视图属于其他游戏目录"
    );
    let mut relative = PathBuf::new();
    for branch in [data.as_str(), "StreamingAssets", "AssetBundles"] {
        let dir = view.join(&relative);
        ensure!(!dir.is_symlink(), "视图目录异常");
        fs::create_dir_all(&dir)?;
        for e in fs::read_dir(&dir)? {
            let e = e?;
            if e.path().is_symlink() {
                let original = game.join(&relative).join(e.file_name());
                let old = e.path().read_link()?;
                if old == original && !original.try_exists()? {
                    remove_link(&e.path())?;
                }
            }
        }
        for entry in fs::read_dir(game.join(&relative))? {
            let entry = entry?;
            let mut src = entry.path();
            let dst = dir.join(entry.file_name());
            let bundle = entry.file_name() == branch && branch == "AssetBundles";
            if entry.file_name() == branch {
                if !bundle {
                    continue;
                }
                src = target.to_owned();
            }
            if dst.is_symlink() {
                if dst.read_link()? == src {
                    continue;
                }
                ensure!(bundle, "意外的启动链接");
                remove_link(&dst)?;
            }
            link(&src, &dst)?;
        }
        relative.push(branch);
    }
    ensure!(
        view.join(relative).canonicalize()? == target.canonicalize()?,
        "SSD 映射失败"
    );
    Ok(view)
}
fn remove_link(p: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if p.symlink_metadata()?.file_type().is_symlink_dir() {
            fs::remove_dir(p)?;
            return Ok(());
        }
    }
    fs::remove_file(p)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incremental_and_read_only_cache() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let cfg = Config {
            cn_dir: tmp.path().join("game"),
            ssd_root: tmp.path().join("cache"),
            ..Config::default()
        };
        let rel = "YuanShen_Data/StreamingAssets/AssetBundles/asset.blk";
        let src = cfg.game().join(rel);
        fs::create_dir_all(src.parent().unwrap())?;
        fs::create_dir_all(&cfg.ssd_root)?;
        let set = |data: &str| -> Result<()> {
            fs::write(&src, data)?;
            atomic_json(
                &cfg.game().join("pkg_version"),
                &serde_json::json!({"remoteName":rel,"fileSize":data.len(),"md5":update::hash(&src)?}),
            )
        };
        set("old")?;
        let target = sync(&cfg, &|_, _| {})?;
        verify(&cfg)?;
        set("new")?;
        assert!(verify(&cfg).is_err());
        assert_eq!(fs::read(target.join("asset.blk"))?, b"old");
        sync(&cfg, &|_, _| {})?;
        #[cfg(unix)]
        {
            let game = view(&cfg, &target, &tmp.path().join("view"))?;
            assert_eq!(
                game.join(rel).canonicalize()?,
                target.join("asset.blk").canonicalize()?
            );
        }
        fs::write(target.join("unowned"), "keep")?;
        assert!(sync(&cfg, &|_, _| {}).is_err());
        assert!(target.join("unowned").is_file());
        Ok(())
    }
}
