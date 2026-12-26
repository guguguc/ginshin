use super::*;
mod hot;
pub use hot::recover;
use std::{
    io::{Read, Write},
    time::Instant,
};

pub(super) struct Meter<'a> {
    region: Region,
    total: u64,
    done: u64,
    last: u64,
    at: Instant,
    shown: Instant,
    speed: f64,
    progress: &'a Progress<'a>,
    buf: Vec<u8>,
}
impl<'a> Meter<'a> {
    pub(super) fn new(cfg: &Config, total: u64, progress: &'a Progress<'a>) -> Self {
        Self {
            region: cfg.region,
            total,
            done: 0,
            last: 0,
            at: Instant::now(),
            shown: Instant::now(),
            speed: 0.,
            progress,
            buf: vec![0; 2 << 20],
        }
    }
    fn show(&mut self, phase: &str, path: &Path, force: bool) {
        let dt = self.at.elapsed().as_secs_f64();
        if self.shown.elapsed().as_secs_f64() < 0.25 && !force {
            return;
        }
        self.shown = Instant::now();
        if dt >= 0.5 {
            self.speed = (self.done - self.last) as f64 / dt / 1048576.;
            self.at = Instant::now();
            self.last = self.done;
        }
        let ratio = (self.done as f64 / self.total.max(1) as f64).min(0.999);
        (self.progress)(
            format!(
                "{} · {phase} {:.1}% · {:.2}/{:.2} GiB · {:.1} MiB/s · {}",
                self.region.title(),
                ratio * 100.,
                self.done as f64 / 1073741824.,
                self.total as f64 / 1073741824.,
                self.speed,
                path.file_name().unwrap_or_default().to_string_lossy()
            ),
            ratio as f32,
        );
    }
    pub(super) fn finish(&self) {
        (self.progress)(
            format!(
                "{} · 同步校验完成 100% · {:.2} GiB",
                self.region.title(),
                self.total as f64 / 1073741824.
            ),
            1.,
        );
    }
    pub(super) fn copy(
        &mut self,
        src: &Path,
        to: &Path,
        size: u64,
        digest: &str,
        replace: bool,
    ) -> Result<()> {
        let parent = to.parent().context("缓存路径无效")?;
        fs::create_dir_all(parent)?;
        let mut f = File::open(src)?;
        let mut temp = tempfile::Builder::new()
            .prefix(".ginshin-part-")
            .tempfile_in(parent)?;
        let mut written = 0;
        self.show("复制", src, self.done == 0);
        loop {
            let n = f.read(&mut self.buf)?;
            if n == 0 {
                break;
            }
            written += n as u64;
            ensure!(written <= size, "源文件已变化");
            temp.write_all(&self.buf[..n])?;
            self.done += n as u64;
            self.show("复制", src, false);
        }
        temp.as_file().sync_all()?;
        // FUSE-T/NFS can report a short final extent to another descriptor
        // until the writer closes, even after fsync. Verify through a fresh open.
        let temp = temp.into_temp_path();
        self.show("校验", src, size >= 32 << 20);
        let actual = update::hash(&temp)?;
        ensure!(
            written == size && actual == digest,
            "复制校验失败：{} · {written}/{size} · {actual} ≠ {digest}",
            src.display()
        );
        if replace {
            temp.persist(to)?;
        } else {
            // macOS renamex_np(RENAME_EXCL) is unsupported on FUSE-T. A hard
            // link publishes the complete file without replacing a concurrent writer.
            match fs::hard_link(&temp, to) {
                Ok(()) => temp.close()?,
                Err(e)
                    if e.kind() == std::io::ErrorKind::AlreadyExists
                        && !to.is_symlink()
                        && update::hash(to)? == digest => {}
                Err(e) if e.kind() == std::io::ErrorKind::Unsupported => {
                    temp.persist_noclobber(to)?
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}

const ROOT: &str = "Enhanced-v1";
pub type Links = BTreeMap<PathBuf, PathBuf>;
#[derive(Default, Serialize, Deserialize, PartialEq)]
struct Book {
    files: Index,
}
struct Item {
    name: String,
    object: String,
    record: Record,
    copy: bool,
}

fn audio(name: &str) -> bool {
    name == "Minimum.pck"
        || ["Banks", "Streamed"].iter().any(|prefix| {
            name.strip_prefix(prefix)
                .and_then(|s| s.strip_suffix(".pck"))
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        })
}
fn core(cfg: &Config, name: &str) -> bool {
    if name == cfg.region.exe()
        || matches!(name, "mhypbase.dll" | "rtlbase.dll" | "HoYoKProtect.sys")
    {
        return true;
    }
    let Some(rel) = name.strip_prefix(&format!("{}/", cfg.region.data())) else {
        return false;
    };
    if !rel.contains('/') {
        return !matches!(rel, "boot.config" | "upload_crash.exe" | "app.info");
    }
    matches!(
        rel.split('/').next(),
        Some("Plugins" | "Native" | "Managed" | "Resources")
    ) || rel == "StreamingAssets/ctable_streaming.dat"
        || rel.starts_with("StreamingAssets/MiHoYoSDKRes/")
        || rel.starts_with("StreamingAssets/Chroma/")
}
fn valid_hash(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}
fn block(n: &str) -> bool {
    let Some((folder, file)) = n.split_once('/') else {
        return false;
    };
    folder.len() == 2
        && folder.bytes().all(|b| b.is_ascii_digit())
        && file
            .strip_suffix(".blk")
            .is_some_and(|stem| stem.len() == 8 && stem.bytes().all(|b| b.is_ascii_digit()))
}
fn blocks(cfg: &Config) -> String {
    format!("{}/Persistent/AssetBundles/blocks", cfg.region.data())
}
fn directory(cfg: &Config) -> PathBuf {
    cfg.ssd_root.join(ROOT).join(cfg.region.key())
}
fn index(cfg: &Config) -> PathBuf {
    directory(cfg).join("index.json")
}
fn load(cfg: &Config) -> Result<Book> {
    transaction::validate(
        &cfg.ssd_root,
        &format!("{ROOT}/{}/index.json", cfg.region.key()),
    )?;
    if !index(cfg).try_exists()? {
        return Ok(Book::default());
    }
    Ok(serde_json::from_slice(&fs::read(index(cfg))?)?)
}

pub fn prepare(cfg: &Config, write: bool, progress: &Progress) -> Result<Links> {
    let root = cfg.ssd_root.join(ROOT);
    let region = cfg.region.key();
    ensure!(
        cfg.ssd_root.is_absolute()
            && cfg.ssd_root.is_dir()
            && !cfg.ssd_root.is_symlink()
            && !root.is_symlink(),
        "增强缓存目录无效"
    );
    let actual = cfg.ssd_root.canonicalize()?;
    for dir in [&cfg.cn_dir, &cfg.os_dir] {
        if let Ok(game) = dir.canonicalize() {
            ensure!(
                !actual.starts_with(&game) && !game.starts_with(&actual.join(ROOT)),
                "缓存和游戏目录重叠"
            );
        }
    }
    ensure!(!hot::pending(cfg)?, "上次热更新尚未写回");
    let old = load(cfg)?;
    let entries = update::entries(&cfg.game().join("pkg_version"))?;
    let prefix = format!("{}/StreamingAssets/AudioAssets/", cfg.region.data());
    let audio_count = entries
        .iter()
        .filter(|e| e.name.strip_prefix(&prefix).is_some_and(audio))
        .count();
    let mut checked_audio = 0;
    let mut book = Book::default();
    let mut items = Vec::new();
    let mut links = Links::new();
    let hot = blocks(cfg);
    progress(
        format!("{} · 核对核心、音频和热更新资源…", cfg.region.title()),
        0.,
    );
    let mut plan = |name: String, object: String, expected: Option<(u64, String)>| -> Result<()> {
        transaction::validate(cfg.game(), &name)?;
        transaction::validate(&root, &object)?;
        let src = cfg.game().join(&name);
        if !src.try_exists()? {
            return Ok(());
        }
        let to = root.join(&object);
        let (size, time) = stat(&src)?;
        let prev = old.files.get(&name);
        let digest = if let Some((len, sum)) = expected {
            ensure!(valid_hash(&sum), "无效摘要");
            if size != len {
                return Ok(());
            }
            sum
        } else if let Some(r) = prev.filter(|r| (r.0, r.1) == (size, time)) {
            r.2.clone().context("热更新索引不完整")?
        } else {
            update::hash(&src)?
        };
        let exists = to.try_exists()?;
        let (s, t) = if exists { stat(&to)? } else { (0, 0) };
        let record = (size, time, Some(digest.clone()), s, t);
        let hit = exists && s == size && prev == Some(&record);
        let mut copy = !hit;
        if !hit {
            // The installation, including any deliberate local edits, has priority.
            if !object.starts_with("audio/")
                && !name.starts_with(&format!("{hot}/"))
                && update::hash(&src)? != digest
            {
                return Ok(());
            }
            if object.starts_with("audio/") && exists {
                checked_audio += 1;
                progress(
                    format!(
                        "{} · 校验共享音频 {checked_audio}/{audio_count} · {}",
                        cfg.region.title(),
                        src.file_name().unwrap().to_string_lossy()
                    ),
                    checked_audio as f32 / audio_count.max(1) as f32,
                );
                if update::hash(&src)? != digest {
                    return Ok(());
                }
            }
            if exists && size == s && update::hash(&to)? == digest {
                copy = false;
            }
            if copy {
                ensure!(write, "增强缓存只读或已过期：{name}");
                ensure!(
                    !exists
                        || (!object.starts_with("audio/")
                            && prev.is_some_and(|r| (r.3, r.4) == (s, t))),
                    "保留未知或已修改的缓存：{name}"
                );
            }
        }
        if !name.starts_with(&format!("{hot}/")) {
            links.insert(PathBuf::from(&name), to);
        }
        items.push(Item {
            name,
            object,
            record,
            copy,
        });
        Ok(())
    };
    for e in entries {
        let sum = e.md5.to_ascii_lowercase();
        let object = if e.name.strip_prefix(&prefix).is_some_and(audio) {
            ensure!(valid_hash(&sum), "音频摘要无效");
            format!("audio/{}-{sum}.pck", e.size)
        } else if core(cfg, &e.name) {
            format!("{region}/core/{}", e.name)
        } else {
            continue;
        };
        plan(e.name, object, Some((e.size, sum)))?;
    }
    let src = cfg.game().join(&hot);
    if write && src.is_dir() {
        let files = inventory(&src)?;
        for (i, n) in files.keys().enumerate() {
            if i % 16 == 0 {
                progress(
                    format!(
                        "{} · 检查热更新 {}/{}",
                        cfg.region.title(),
                        i + 1,
                        files.len()
                    ),
                    (i + 1) as f32 / files.len() as f32,
                );
            }
            ensure!(block(n), "热更新含未识别文件：{n}");
            plan(format!("{hot}/{n}"), format!("{region}/blocks/{n}"), None)?;
        }
    }
    let total = items
        .iter()
        .filter(|i| i.copy)
        .map(|i| i.record.0)
        .sum::<u64>();
    ensure!(
        total == 0 || fs2::available_space(&cfg.ssd_root)? >= total + (1 << 30),
        "增强缓存空间不足，需 {:.2} GiB",
        total as f64 / 1073741824. + 1.
    );
    let mut meter = Meter::new(cfg, total, progress);
    let mut shared = 0;
    for mut item in items {
        let to = root.join(&item.object);
        if item.copy {
            let src = cfg.game().join(&item.name);
            let hash = item.record.2.as_deref().unwrap();
            ensure!(
                stat(&src)? == (item.record.0, item.record.1),
                "同步时原文件已变化"
            );
            if !to.exists() || update::hash(&to)? != hash {
                meter.copy(
                    &src,
                    &to,
                    item.record.0,
                    hash,
                    !item.object.starts_with("audio/") && old.files.contains_key(&item.name),
                )?;
            }
            (item.record.3, item.record.4) = stat(&to)?;
        } else if item.object.starts_with("audio/") {
            shared += item.record.0;
        }
        book.files.insert(item.name, item.record);
    }
    if write {
        // Game repairs and updates can also retire hot blocks on the original
        // disk. Only retire indexed, unmodified copies; never sweep unknowns.
        let prefix = format!("{hot}/");
        for (name, r) in &old.files {
            if let Some(n) = name.strip_prefix(&prefix)
                && !book.files.contains_key(name)
            {
                ensure!(block(n), "热更新索引异常");
                transaction::validate(&root, &format!("{region}/blocks/{n}"))?;
                let to = directory(cfg).join("blocks").join(n);
                if to.try_exists()? {
                    ensure!(
                        src.is_dir()
                            && !cfg.game().join(name).try_exists()?
                            && stat(&to)? == (r.3, r.4)
                            && Some(update::hash(&to)?) == r.2,
                        "热更新文件状态不符，已保留：{n}"
                    );
                    fs::remove_file(to)?;
                }
            }
        }
    }
    if write && book != old {
        atomic_json(&index(cfg), &book)?;
    }
    if total > 0 {
        meter.finish();
    }
    progress(
        format!(
            "{} · 增强资源 {} 项 · 复用音频 {:.2} GiB",
            cfg.region.title(),
            book.files.len(),
            shared as f64 / 1073741824.
        ),
        1.,
    );
    Ok(links)
}

pub fn view_path(cfg: &Config, root: &Path) -> PathBuf {
    use sha2::{Digest, Sha256};
    root.join("ssd-enhanced-view").join(format!(
        "{}-{:x}",
        cfg.region.key(),
        Sha256::digest(cfg.game().as_os_str().as_encoded_bytes())
    ))
}

// Only split directories that contain an override. All other subtrees (in
// particular voice data, screenshots and DXVK state) stay on their source.
fn overlay(game: &Path, view: &Path, rel: &Path, links: &Links) -> Result<()> {
    let dir = view.join(rel);
    ensure!(!dir.is_symlink(), "增强视图目录异常");
    fs::create_dir_all(&dir)?;
    let mut remaining = std::collections::BTreeSet::new();
    for e in fs::read_dir(&dir)? {
        let e = e?;
        if e.file_type()?.is_symlink() {
            remaining.insert(e.file_name());
        }
    }
    for e in fs::read_dir(game.join(rel))? {
        let e = e?;
        remaining.remove(&e.file_name());
        let name = rel.join(e.file_name());
        let dst = view.join(&name);
        let src = links.get(&name).cloned().unwrap_or_else(|| e.path());
        let split = e.file_type()?.is_dir()
            && !links.contains_key(&name)
            && (links.keys().any(|p| p.starts_with(&name)) || (dst.is_dir() && !dst.is_symlink()));
        if dst.is_symlink() {
            if !split && dst.read_link()? == src {
                continue;
            }
            remove_link(&dst)?;
        }
        if split {
            overlay(game, view, &name, links)?;
        } else {
            ensure!(
                !dst.try_exists()?,
                "增强视图有本地文件，已保留：{}",
                name.display()
            );
            link(&src, &dst)?;
        }
    }
    // The directory listing already confirmed every matching entry. Only
    // consult the original disk again for links that appear to be obsolete.
    for name in remaining {
        let path = dir.join(&name);
        if path.is_symlink() && !game.join(rel).join(name).try_exists()? {
            remove_link(&path)?;
        }
    }
    Ok(())
}

pub fn view(
    cfg: &Config,
    root: &Path,
    bundles: &Path,
    mut links: Links,
    write: bool,
) -> Result<(PathBuf, bool)> {
    let view = view_path(cfg, root);
    ensure!(
        !view.is_symlink() && !view.parent().unwrap().is_symlink(),
        "启动目录异常"
    );
    fs::create_dir_all(&view)?;
    let actual = view.canonicalize()?;
    for dir in [cfg.game(), &cfg.ssd_root] {
        let dir = dir.canonicalize()?;
        ensure!(
            !actual.starts_with(&dir) && !dir.starts_with(&actual),
            "启动目录重叠"
        );
    }
    let marker = view.join(".spritz-source");
    if fs::read_dir(&view)?.next().is_none() {
        fs::write(&marker, cfg.game().as_os_str().as_encoded_bytes())?;
    }
    ensure!(
        !marker.is_symlink() && fs::read(&marker)? == cfg.game().as_os_str().as_encoded_bytes(),
        "增强视图来源不符"
    );
    links.insert(
        PathBuf::from(cfg.region.data()).join("StreamingAssets/AssetBundles"),
        bundles.to_owned(),
    );
    let hot =
        write && cfg.game().join(blocks(cfg)).is_dir() && directory(cfg).join("blocks").is_dir();
    if hot {
        links.insert(blocks(cfg).into(), directory(cfg).join("blocks"));
    }
    overlay(cfg.game(), &view, Path::new(""), &links)?;
    for (name, target) in &links {
        ensure!(
            view.join(name).read_link()? == *target && target.try_exists()?,
            "增强映射失败：{}",
            name.display()
        );
    }
    if hot {
        hot::begin(cfg)?;
    }
    Ok((view, hot))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setup(tmp: &Path, region: Region, audio: &str) -> Result<Config> {
        let cfg = Config {
            region,
            cn_dir: tmp.join("cn"),
            os_dir: tmp.join("os"),
            ssd_root: tmp.join("ssd"),
            ssd: true,
            enhanced: true,
            ..Config::default()
        };
        fs::create_dir_all(&cfg.ssd_root)?;
        let mut manifest = Vec::new();
        let data = region.data();
        for (name, content) in [
            (region.exe().to_owned(), "game"),
            (
                format!("{data}/StreamingAssets/AudioAssets/Banks0.pck"),
                audio,
            ),
            (
                format!("{data}/StreamingAssets/AudioAssets/Music1.pck"),
                "music",
            ),
            (format!("{data}/Plugins/vulkan-1.dll"), "dll"),
            (
                format!("{data}/StreamingAssets/AssetBundles/test.blk"),
                "bundle",
            ),
        ] {
            let path = cfg.game().join(&name);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(&path, content)?;
            manifest.push(serde_json::json!({"remoteName":name,"md5":update::hash(&path)?,"fileSize":content.len()}).to_string());
            if name.ends_with(".dll") {
                fs::rename(&path, path.with_extension("dll.bak"))?;
            }
        }
        fs::write(cfg.game().join("pkg_version"), manifest.join("\n"))?;
        let dir = cfg.game().join(blocks(&cfg)).join("01");
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("01111111.blk"), "hot")?;
        Ok(cfg)
    }
    #[test]
    #[cfg(unix)]
    fn hot_writeback_recovery_and_conflict() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let cfg = setup(tmp.path(), Region::Cn, "pack")?;
        let root = tmp.path().join("runtime");
        let progress = |_: String, _: f32| {};
        let bundles = super::super::sync(&cfg, &progress)?;
        let launch = || -> Result<PathBuf> {
            let links = prepare(&cfg, true, &progress)?;
            let (dir, hot) = view(&cfg, &root, &bundles, links, true)?;
            assert!(hot);
            Ok(dir)
        };
        let dir = launch()?;
        let mut other = cfg.clone();
        other.cn_dir = tmp.path().join("second-install");
        fs::create_dir_all(other.game().join(blocks(&other)))?;
        assert!(recover(&other, &progress).is_err());
        assert!(
            dir.join(cfg.region.exe())
                .canonicalize()?
                .starts_with(cfg.ssd_root.canonicalize()?)
        );
        assert!(!dir.join("YuanShen_Data/Plugins/vulkan-1.dll").exists());
        assert!(dir.join("YuanShen_Data/Plugins/vulkan-1.dll.bak").is_file());
        assert!(
            dir.join("YuanShen_Data/StreamingAssets/AudioAssets/Music1.pck")
                .canonicalize()?
                .starts_with(cfg.game().canonicalize()?)
        );
        let hot = dir.join(blocks(&cfg)).join("01");
        let src = cfg.game().join(blocks(&cfg)).join("01");
        fs::write(hot.join("01111111.blk"), "updated")?;
        fs::write(hot.join("01111112.blk"), "new")?;
        assert!(prepare(&cfg, true, &progress).is_err());
        recover(&cfg, &progress)?;
        assert_eq!(fs::read(src.join("01111111.blk"))?, b"updated");
        assert_eq!(fs::read(src.join("01111112.blk"))?, b"new");
        launch()?;
        fs::remove_file(hot.join("01111112.blk"))?;
        fs::write(src.join("01111111.blk"), "original edit")?;
        fs::write(hot.join("01111111.blk"), "another edit")?;
        assert!(recover(&cfg, &progress).is_err());
        assert_eq!(fs::read(src.join("01111111.blk"))?, b"original edit");
        assert_eq!(fs::read(src.join("01111112.blk"))?, b"new");
        fs::write(src.join("01111111.blk"), "another edit")?;
        recover(&cfg, &progress)?;
        assert!(!src.join("01111112.blk").exists());
        let links = prepare(&cfg, false, &progress)?;
        let (ro, hot) = view(&cfg, &root, &bundles, links, false)?;
        assert!(!hot);
        assert_eq!(
            ro.join(blocks(&cfg)).canonicalize()?,
            cfg.game().join(blocks(&cfg)).canonicalize()?
        );
        Ok(())
    }
    #[test]
    fn share_only_matching_audio_and_keep_local_edits() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let cn = setup(tmp.path(), Region::Cn, "pack")?;
        let os = setup(tmp.path(), Region::Global, "pack")?;
        let run = |cfg: &Config, w| prepare(cfg, w, &|_, _| {});
        let a = run(&cn, true)?;
        let b = run(&os, true)?;
        assert_eq!(a.len(), 2);
        let audio = |cfg: &Config| {
            PathBuf::from(format!(
                "{}/StreamingAssets/AudioAssets/Banks0.pck",
                cfg.region.data()
            ))
        };
        assert_eq!(a[&audio(&cn)], b[&audio(&os)]);
        assert_eq!(run(&cn, false)?, a);
        setup(tmp.path(), Region::Global, "next")?;
        assert!(run(&os, false).is_err());
        let c = run(&os, true)?;
        assert_ne!(a[&audio(&cn)], c[&audio(&os)]);
        assert_eq!(fs::read(&a[&audio(&cn)])?, b"pack");
        fs::write(cn.game().join(cn.region.exe()), "local change")?;
        assert!(!run(&cn, true)?.contains_key(Path::new(cn.region.exe())));
        Ok(())
    }
}
