//! Read-only probes. Discovery must never start Wine or create a prefix.
use super::*;
use std::fmt::Write;

pub struct Candidate {
    pub name: &'static str,
    pub managed: bool,
    layout: Layout,
}
impl Candidate {
    pub fn id(&self) -> Option<u32> {
        if !self.managed {
            return None;
        }
        match self.root().file_name()?.to_str()? {
            "runtime-v1" => Some(1),
            name => name.strip_prefix("runtime-v1-")?.parse().ok(),
        }
    }
    pub fn root(&self) -> &Path {
        &self.layout.root
    }
    pub fn prefix(&self) -> PathBuf {
        resolved(&self.layout.state.join("prefix"))
    }
}

#[derive(Default)]
pub struct Scan {
    pub owned: Vec<Container>,
    pub available: Vec<Candidate>,
    pub current: Option<usize>,
    pub log: String,
    pub summary: String,
}

fn resolved(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

impl Layout {
    pub(super) fn check(&self) -> Result<()> {
        let wine = self.wine.join("bin/wine");
        let prefix = self.state.join("prefix");
        let system = prefix.join("drive_c/windows/system32");
        let mut problems = vec![];
        for (name, path) in [
            ("Wine", &wine),
            ("system.reg", &prefix.join("system.reg")),
            ("d3d11.dll", &system.join("d3d11.dll")),
            ("dxgi.dll", &system.join("dxgi.dll")),
        ] {
            match path.metadata() {
                Ok(m) if m.is_file() => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        if name == "Wine" && m.permissions().mode() & 0o111 == 0 {
                            problems.push("Wine 无执行权限".to_owned());
                        }
                    }
                }
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    problems.push(format!("{name}: {e}"))
                }
                _ => problems.push(format!("缺少 {name}")),
            }
        }
        ensure!(problems.is_empty(), "{}", problems.join("、"));
        Ok(())
    }
}

impl Scan {
    pub fn only_managed(&self) -> bool {
        self.available.iter().all(|c| c.managed)
    }
    pub(super) fn selected(&self) -> Option<&Layout> {
        self.current.map(|i| &self.available[i].layout)
    }
    pub fn root(&self) -> Option<PathBuf> {
        self.selected().map(|l| l.root.clone())
    }

    fn probe(&mut self, name: &'static str, layout: Layout, managed: bool) {
        let _ = writeln!(self.log, "[{name}] {}", layout.root.display());
        if !layout.root.is_dir() {
            let _ = writeln!(self.log, "  跳过 · 目录不存在或无法访问");
            return;
        }
        let _ = writeln!(
            self.log,
            "  Wine: {}\n  Prefix: {}",
            resolved(&layout.wine.join("bin/wine")).display(),
            resolved(&layout.state.join("prefix")).display()
        );
        if let Err(e) = layout.check() {
            let _ = writeln!(self.log, "  不可用 · {e}");
            return;
        }
        self.log
            .push_str("  通过 · Wine / system.reg / d3d11.dll / dxgi.dll\n");
        self.available.push(Candidate {
            name,
            layout,
            managed,
        });
    }

    fn linux(&mut self, roots: Vec<PathBuf>) {
        let mut seen = std::collections::BTreeSet::new();
        for path in roots {
            if !path.is_absolute() {
                continue;
            }
            let real = resolved(&path);
            if real != path {
                let _ = writeln!(self.log, "[链接] {} → {}", path.display(), real.display());
            }
            if seen.insert(real.clone()) {
                self.probe("已有环境", Layout::existing(real, false), false);
            }
        }
    }

    fn select(&mut self, managed: bool, pinned: Option<&Path>) {
        let pinned = pinned.map(resolved);
        let mut matches = self.available.iter().enumerate().filter(|(_, c)| {
            c.managed == managed && pinned.as_deref().is_none_or(|p| p == c.root())
        });
        self.summary = match (matches.next(), matches.next()) {
            (Some((index, c)), None) => {
                self.current = Some(index);
                let _ = writeln!(self.log, "[当前] {} · {}", c.name, c.root().display());
                format!("当前使用 · {}", c.name)
            }
            (Some(_), Some(_)) => "检测到多个已有环境，请选择一个".into(),
            _ if managed => "独立容器未就绪，可选择已有环境或初始化".into(),
            _ if pinned.is_some() => "已选环境不可用，请重新选择".into(),
            _ => "未找到可用的已有环境".into(),
        };
        let _ = writeln!(
            self.log,
            "[结果] {} 个可用 · {}",
            self.available.len(),
            self.summary
        );
    }
}

pub fn scan(cfg: &Config) -> Scan {
    let mut scan = Scan::default();
    if cfg!(windows) {
        scan.available.push(Candidate {
            name: "Windows",
            managed: false,
            layout: Layout::managed(1),
        });
        scan.current = Some(0);
        scan.log = "Windows 原生运行，无需 Wine".into();
        return scan;
    }
    let _ = writeln!(
        scan.log,
        "{} · {} · {}",
        std::env::consts::OS,
        cfg.region.title(),
        if cfg.ssd { "SSD" } else { "原盘" }
    );
    let pinned = if cfg!(target_os = "macos") {
        let root = mac_root();
        let ssd = root.join("cn-ssd-default");
        if cfg.region == Region::Cn && cfg.ssd && ssd.symlink_metadata().is_ok() {
            let _ = writeln!(
                scan.log,
                "[国服 SSD] {} → {}",
                ssd.display(),
                resolved(&ssd).display()
            );
            scan.probe("国服 SSD", Layout::existing(resolved(&ssd), true), false);
        } else {
            scan.probe("标准环境", Layout::existing(root, true), false);
        }
        None
    } else {
        let mut roots = linux_repo_roots();
        roots.push(home().join(".local/share/genshin-spritz"));
        if let Some(data) = dirs::data_local_dir() {
            roots.push(data.join("genshin-spritz"));
        }
        roots.push(base().join("legacy"));
        roots.extend(cfg.extra_roots.iter().cloned());
        if let Some(path) = &cfg.linux_root {
            let _ = writeln!(scan.log, "[已固定] {}", path.display());
            roots.push(path.clone());
        }
        scan.linux(roots);
        cfg.linux_root.as_deref()
    };
    let dir = base();
    for id in containers::ids(&dir) {
        let l = Layout::managed(id);
        if let Some(container) = Container::identify(&dir, id) {
            scan.owned.push(container);
        } else if id != 1 || l.root.is_symlink() {
            continue;
        }
        scan.probe("独立容器", l, true);
    }
    let selected = containers::root(&dir, cfg.container);
    scan.select(
        cfg.managed,
        if cfg.managed { Some(&selected) } else { pinned },
    );
    if cfg!(target_os = "macos")
        && let Some(l) = scan.selected()
    {
        let options = MacOptions::resolve(cfg, l);
        let _ = writeln!(scan.log, "[macOS 启动参数]\n{}", options.describe());
    }
    scan
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn install(root: &Path) -> Result<()> {
        for name in [
            "wine/bin/wine",
            "prefix/system.reg",
            "prefix/drive_c/windows/system32/d3d11.dll",
            "prefix/drive_c/windows/system32/dxgi.dll",
        ] {
            let path = root.join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path, b"fixture")?;
        }
        fs::set_permissions(
            root.join("wine/bin/wine"),
            fs::Permissions::from_mode(0o755),
        )?;
        Ok(())
    }

    #[test]
    fn skip_broken_and_merge_aliases() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let good = tmp.path().join("ok");
        let alias = tmp.path().join("alias");
        let broken = tmp.path().join("broken");
        install(&good)?;
        symlink(&good, &alias)?;
        fs::create_dir_all(broken.join("prefix"))?;
        let mut s = Scan::default();
        s.linux(vec![broken, alias, good.clone()]);
        s.select(false, None);
        assert_eq!(s.available.len(), 1);
        assert_eq!(s.root(), Some(good.canonicalize()?));
        assert!(s.log.contains("缺少 dxgi.dll") && s.log.contains("[链接]"));
        Ok(())
    }

    #[test]
    fn multiple_need_selection_and_missing_pin_never_falls_back() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let a = tmp.path().join("a");
        let b = tmp.path().join("b");
        install(&a)?;
        install(&b)?;
        let probe = |pin: Option<&Path>| {
            let mut s = Scan::default();
            s.linux(vec![a.clone(), b.clone()]);
            s.select(false, pin);
            s.root()
        };
        assert_eq!(probe(None), None);
        let cfg = Config {
            linux_root: Some(b.clone()),
            extra_roots: vec![b.clone()],
            ..Default::default()
        };
        let saved: Config = serde_json::from_slice(&serde_json::to_vec(&cfg)?)?;
        assert_eq!(probe(saved.linux_root.as_deref()), Some(b.canonicalize()?));
        fs::remove_file(b.join("prefix/system.reg"))?;
        assert_eq!(probe(saved.linux_root.as_deref()), None);
        Ok(())
    }
}
