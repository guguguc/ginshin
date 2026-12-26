use super::*;

const MARKER: &str = ".ginshin-container";
const LIMIT: u32 = 128;
pub(super) fn root(dir: &Path, id: u32) -> PathBuf {
    dir.join(if id == 1 {
        "runtime-v1".into()
    } else {
        format!("runtime-v1-{id}")
    })
}
pub(super) fn ids(dir: &Path) -> Vec<u32> {
    let mut ids = vec![1];
    if let Ok(files) = fs::read_dir(dir) {
        for entry in files.flatten() {
            if let Some(id) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.strip_prefix("runtime-v1-")?.parse::<u32>().ok())
                && (2..=LIMIT).contains(&id)
                && entry.path() == root(dir, id)
            {
                ids.push(id);
            }
        }
    }
    ids.sort_unstable();
    ids
}
pub fn next_id() -> Option<u32> {
    let dir = base();
    (1..=LIMIT).find(|&id|matches!(root(&dir,id).symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound))
}
fn lock(path: PathBuf) -> Result<File> {
    ensure!(!path.is_symlink(), "锁文件路径异常");
    let f = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    f.try_lock().context("容器正在使用或管理中，请稍后重试")?;
    Ok(f)
}
pub(super) fn setup_lock(dir: &Path) -> Result<File> {
    lock(dir.join("setup.lock"))
}
pub(super) fn usage_lock(dir: &Path) -> Result<File> {
    lock(dir.join(".in-use"))
}
pub(super) fn mark(dir: &Path, id: u32) -> Result<()> {
    ensure!((1..=LIMIT).contains(&id), "无效容器编号");
    let generation = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let mut file = File::create_new(dir.join(MARKER))?;
    write!(file, "ginshin-v1:{id}:{generation}")?;
    file.sync_all()?;
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Container {
    pub id: u32,
    generation: u128,
}
impl Container {
    pub(super) fn identify(dir: &Path, id: u32) -> Option<Self> {
        let path = root(dir, id);
        let marker = path.join(MARKER);
        if !(1..=LIMIT).contains(&id)
            || path.is_symlink()
            || !marker
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() < 100)
        {
            return None;
        }
        let generation = fs::read_to_string(marker)
            .ok()?
            .strip_prefix(&format!("ginshin-v1:{id}:"))?
            .parse()
            .ok()?;
        Some(Self { id, generation })
    }
    pub fn path(&self) -> PathBuf {
        root(&base(), self.id)
    }
    pub fn delete(&self, cfg: &Config) -> Result<Outcome> {
        ensure!(!cfg!(windows), "原生运行无需删除容器");
        let mut os = cfg.clone();
        os.region = Region::Global;
        let mut cn = cfg.clone();
        cn.region = Region::Cn;
        let _cn = cn.lock()?;
        let _os = os.lock()?;
        self.remove_from(&base(), cfg)?;
        Ok(Outcome::status(format!("已删除独立容器 {}", self.id)))
    }
    fn remove_from(&self, dir: &Path, cfg: &Config) -> Result<()> {
        let _setup = setup_lock(dir)?;
        let path = root(dir, self.id);
        ensure!(
            Self::identify(dir, self.id).as_ref() == Some(self),
            "容器已改变，拒绝删除"
        );
        let _usage = usage_lock(&path)?;
        let actual = path.canonicalize()?;
        ensure!(
            actual == root(&dir.canonicalize()?, self.id),
            "容器路径异常"
        );
        for p in [&cfg.cn_dir, &cfg.os_dir, &cfg.ssd_root]
            .into_iter()
            .chain(cfg.extra_roots.iter())
            .chain(cfg.linux_root.iter())
        {
            let resolved = p.canonicalize().unwrap_or_else(|_| p.clone());
            ensure!(
                !resolved.starts_with(&actual) && !actual.starts_with(&resolved),
                "容器与游戏、缓存或已有环境路径重叠"
            );
        }
        // Move the verified directory out of discovery before recursive cleanup.
        // Wine's dosdevices and SSD view contain links to files outside it.
        let tmp = tempfile::Builder::new()
            .prefix(".deleting-")
            .tempdir_in(dir)?;
        fs::rename(&path, tmp.path().join("runtime"))?;
        tmp.close().context("容器已移出列表，文件清理失败")?;
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LogKind {
    Launcher,
    Launch,
    Dxgi,
    D3d11,
    Setup,
}
impl LogKind {
    pub fn path(self, scan: &Scan, r: Region) -> Option<PathBuf> {
        let exe = r.exe().trim_end_matches(".exe");
        let file = match self {
            Self::Launcher => return Some(Self::launcher_path(r)),
            Self::Setup => return Some(base().join("wineboot.log")),
            Self::Launch => format!("ginshin-{}.log", r.key()),
            Self::Dxgi => format!("{exe}_dxgi.log"),
            Self::D3d11 => format!("{exe}_d3d11.log"),
        };
        Some(scan.selected()?.state.join(file))
    }
    pub fn launcher_path(r: Region) -> PathBuf {
        base().join(format!("launcher-{}.log", r.key()))
    }
}

#[cfg(all(unix, test))]
mod tests {
    use super::*;
    #[test]
    fn destructive_actions_are_limited_to_idle_owned_containers() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path();
        let cfg = Config::default();
        let external = dir.join("external");
        fs::create_dir(&external)?;
        fs::write(external.join("data"), b"keep")?;
        let path = root(dir, 2);
        std::os::unix::fs::symlink(&external, &path)?;
        assert!(Container::identify(dir, 2).is_none());
        fs::remove_file(&path)?;
        fs::create_dir(&path)?;
        assert!(Container::identify(dir, 2).is_none());
        mark(&path, 2)?;
        let c = Container::identify(dir, 2).unwrap();
        std::os::unix::fs::symlink(&external, path.join("ssd-view"))?;
        let lock = usage_lock(&path)?;
        assert!(c.remove_from(dir, &cfg).is_err());
        drop(lock);
        let mut overlap = cfg.clone();
        overlap.ssd_root = path.clone();
        assert!(c.remove_from(dir, &overlap).is_err());
        let stale = Container {
            id: 2,
            generation: 0,
        };
        assert!(stale.remove_from(dir, &cfg).is_err());
        c.remove_from(dir, &cfg)?;
        assert!(!path.exists());
        assert_eq!(fs::read(external.join("data"))?, b"keep");
        Ok(())
    }
}
