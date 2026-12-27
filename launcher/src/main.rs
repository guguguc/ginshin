#![cfg_attr(windows, windows_subsystem = "windows")]
mod cache;
mod runtime;
#[path = "../../aagl-update/src/transaction.rs"]
mod transaction;
mod ui;
mod update;

use anyhow::{Context, Result, bail, ensure};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Region {
    Cn,
    Global,
}
impl Region {
    fn key(self) -> &'static str {
        match self {
            Self::Cn => "cn",
            Self::Global => "os",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Cn => "国服",
            Self::Global => "国际服",
        }
    }
    fn exe(self) -> &'static str {
        match self {
            Self::Cn => "YuanShen.exe",
            Self::Global => "GenshinImpact.exe",
        }
    }
    fn data(self) -> String {
        format!("{}_Data", self.exe().trim_end_matches(".exe"))
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Config {
    region: Region,
    cn_dir: PathBuf,
    os_dir: PathBuf,
    ssd_root: PathBuf,
    ssd: bool,
    enhanced: bool,
    hud: bool,
    sync_mode: runtime::SyncMode,
    window_guard: bool,
    defer_acquire: bool,
    direct_present: bool,
    managed: bool,
    container: u32,
    linux_root: Option<PathBuf>,
    extra_roots: Vec<PathBuf>,
    #[serde(default)]
    inject: bool,
    #[serde(default)]
    auto_inject: bool,
    #[serde(default)]
    cn_dll: Option<PathBuf>,
    #[serde(default)]
    os_dll: Option<PathBuf>,
}
fn home() -> PathBuf {
    dirs::home_dir().expect("没有用户目录")
}
fn base() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(home).join("ginshin")
}
fn mac_root() -> PathBuf {
    home().join(".local/share/genshin-spritz-mac")
}
fn linux_repo_roots() -> Vec<PathBuf> {
    let mut roots = vec![home().join("ginshin/genshin-spritz")];
    if let Ok(bin) = std::env::current_exe() {
        for p in bin.ancestors().skip(1).take(5) {
            roots.push(p.join("genshin-spritz"));
        }
    }
    roots
}
impl Default for Config {
    fn default() -> Self {
        let (cn, os, ssd) = if cfg!(target_os = "macos") {
            (
                "/Volumes/data/gs-cn/Genshin Impact Game",
                "/Volumes/data/gs",
                PathBuf::from("/Volumes/App/GenshinSSD"),
            )
        } else if cfg!(windows) {
            (
                r"D:\gs-cn\Genshin Impact Game",
                r"D:\gs",
                PathBuf::from(r"D:\GenshinSSD"),
            )
        } else {
            (
                "/mnt/gs-cn/Genshin Impact Game",
                "/mnt/gs",
                home().join(".local/share/genshin-app/GenshinSSD"),
            )
        };
        let mut cfg = Self {
            region: Region::Cn,
            cn_dir: cn.into(),
            os_dir: os.into(),
            ssd: ssd.join("cn/index.json").is_file(),
            enhanced: false,
            ssd_root: ssd,
            hud: true,
            sync_mode: runtime::SyncMode::Immediate,
            window_guard: true,
            defer_acquire: true,
            direct_present: true,
            managed: false,
            container: 1,
            linux_root: None,
            extra_roots: vec![],
            inject: false,
            auto_inject: false,
            cn_dll: None,
            os_dll: None,
        };
        if cfg!(target_os = "linux")
            && let Ok(b) = fs::read(
                dirs::config_dir()
                    .unwrap_or_else(home)
                    .join("genshin-update/paths.json"),
            )
            && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&b)
        {
            for (key, path) in [
                ("cn_dir", &mut cfg.cn_dir),
                ("os_dir", &mut cfg.os_dir),
                ("ssd_root", &mut cfg.ssd_root),
            ] {
                if let Some(s) = v[key].as_str().filter(|s| Path::new(s).is_absolute()) {
                    *path = s.into()
                }
            }
        }
        cfg.managed = !cfg!(windows) && runtime::scan(&cfg).only_managed();
        cfg
    }
}
impl Config {
    fn game(&self) -> &Path {
        match self.region {
            Region::Cn => &self.cn_dir,
            Region::Global => &self.os_dir,
        }
    }
    fn dll(&self) -> Option<&Path> {
        match self.region {
            Region::Cn => self.cn_dll.as_deref(),
            Region::Global => self.os_dll.as_deref(),
        }
    }
    fn load() -> Result<Self> {
        match fs::read(base().join("settings.json")) {
            Ok(b) => Ok(serde_json::from_slice(&b)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
    fn save(&self) -> Result<()> {
        atomic_json(&base().join("settings.json"), self)
    }
    fn lock(&self) -> Result<File> {
        // Share the original script's lock independently of the selected Wine root.
        let root = if cfg!(target_os = "linux") {
            linux_repo_roots()
                .into_iter()
                .find(|p| p.join("prefix").is_dir())
                .unwrap_or_else(base)
        } else if cfg!(target_os = "macos") {
            mac_root()
        } else {
            base()
        };
        fs::create_dir_all(&root)?;
        let f = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join(format!("ssd-{}.log", self.region.key())))?;
        f.try_lock().context("本服正在运行、同步或更新")?;
        let exe = self.region.exe().to_ascii_lowercase();
        let mut sys = sysinfo::System::new();
        sys.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::All,
            true,
            sysinfo::ProcessRefreshKind::nothing().with_cmd(sysinfo::UpdateKind::Always),
        );
        for p in sys.processes().values() {
            let name = p.name().to_string_lossy().to_ascii_lowercase();
            let matches = |s: &str| {
                s.rsplit(['/', '\\'])
                    .next()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&exe))
            };
            ensure!(
                !matches(&name)
                    && name != exe[..exe.len().min(15)]
                    && !p
                        .cmd()
                        .iter()
                        .take(2)
                        .any(|s| matches(&s.to_string_lossy())),
                "请先退出 {}",
                self.region.exe()
            );
        }
        Ok(f)
    }
}
fn atomic_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let dir = path.parent().context("路径无效")?;
    fs::create_dir_all(dir)?;
    let mut f = tempfile::NamedTempFile::new_in(dir)?;
    // Coalesce serde's tiny writes before crossing the FUSE/NFS boundary.
    // Flush explicitly so an I/O error cannot publish an incomplete journal.
    {
        use std::io::{BufWriter, Write};
        let mut out = BufWriter::with_capacity(128 << 10, f.as_file_mut());
        serde_json::to_writer(&mut out, value)?;
        out.flush()?;
    }
    f.as_file().sync_all()?;
    f.into_temp_path().persist(path)?;
    Ok(())
}
fn client_builder() -> reqwest::blocking::ClientBuilder {
    Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(180))
        .user_agent("Ginshin/0.1")
}
fn client() -> Result<Client> {
    Ok(client_builder().build()?)
}
type Progress<'a> = dyn Fn(String, f32) + Sync + 'a;
#[derive(Clone, Debug)]
enum Action {
    Local,
    Check,
    Update(String),
    Sync,
    Init(u32),
    Delete(runtime::Container),
    Play(PathBuf),
}
struct Outcome {
    message: String,
    version: Option<String>,
    target: Option<String>,
}
impl Outcome {
    fn status(m: impl Into<String>) -> Self {
        Self {
            message: m.into(),
            version: None,
            target: None,
        }
    }
}
fn execute(
    cfg: &Config,
    action: Action,
    progress: &Progress,
    session: Option<&runtime::session::Session>,
) -> Result<Outcome> {
    if let Action::Init(id) = action {
        return runtime::init(id, progress);
    }
    if let Action::Delete(container) = action {
        return container.delete(cfg);
    }
    ensure!(
        cfg.game().is_absolute() && cfg.game().join(cfg.region.exe()).is_file(),
        "请在设置中选择包含 {} 的{}目录",
        cfg.region.exe(),
        cfg.region.title()
    );
    if matches!(action, Action::Local | Action::Check) {
        return update::run(cfg, action, progress);
    }
    let _lock = cfg.lock()?;
    if !cfg!(windows) && cfg.ssd_root.is_dir() {
        cache::enhanced::recover(cfg, progress).context("上次热更新待恢复")?;
    }
    match action {
        Action::Update(_) => update::run(cfg, action, progress),
        Action::Sync => {
            cache::sync(cfg, progress)?;
            let write = cache::writable(&cfg.ssd_root)?;
            if cfg.enhanced && !cfg!(windows) {
                cache::enhanced::prepare(cfg, write, progress)?;
                return Ok(Outcome::status(if write {
                    "增强 SSD 已同步"
                } else {
                    "增强 SSD 只读 · 热更新使用原盘"
                }));
            }
            Ok(Outcome::status(if write {
                "SSD 资源已同步"
            } else {
                "SSD 只读 · 现有缓存校验通过，无法同步新资源"
            }))
        }
        Action::Play(root) => {
            runtime::launch(cfg, &root, progress, session.context("缺少游戏会话")?)
        }
        _ => unreachable!(),
    }
}
fn main() -> Result<()> {
    let mut cfg = Config::load()?;
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let Some(arg) = args.first().filter(|s| s.starts_with("--")) {
        cfg.region = match args.get(1).map(String::as_str) {
            Some("os") => Region::Global,
            Some("cn") | None => Region::Cn,
            _ => bail!("cn | os"),
        };
        let action = match arg.as_str() {
            "--verify-enhanced" => {
                ensure!(!cfg!(windows), "增强模式仅支持 macOS / Linux");
                cfg.ssd = true;
                cfg.enhanced = true;
                let _lock = cfg.lock()?;
                let bundles = cache::verify(&cfg)?;
                let root = runtime::scan(&cfg).root().context("未选择运行环境")?;
                let progress = |s: String, _: f32| println!("{s}");
                let write = cache::writable(&cfg.ssd_root)?;
                let links = cache::enhanced::prepare(&cfg, false, &progress)?;
                let (view, hot) = cache::enhanced::view(&cfg, &root, &bundles, links, write)?;
                if hot {
                    cache::enhanced::recover(&cfg, &progress)?;
                }
                println!(
                    "{} · 增强视图 OK · 热更新映射 {hot} · {}",
                    cfg.region.title(),
                    view.display()
                );
                return Ok(());
            }
            "--sync-enhanced" => {
                ensure!(!cfg!(windows), "增强模式仅支持 macOS / Linux");
                cfg.enhanced = true;
                Action::Sync
            }
            "--game-status" => {
                println!("{}", runtime::session::status(&cfg)?);
                return Ok(());
            }
            "--check" => Action::Check,
            "--local" => Action::Local,
            "--sync-ssd" => Action::Sync,
            "--ssd-access" => {
                println!(
                    "{} · {}",
                    cfg.ssd_root.display(),
                    if cache::writable(&cfg.ssd_root)? {
                        "可读写"
                    } else {
                        "只读"
                    }
                );
                return Ok(());
            }
            "--verify-ssd" => {
                cache::verify(&cfg)?;
                println!("SSD OK");
                return Ok(());
            }
            "--environments" => {
                println!("{}", runtime::scan(&cfg).log);
                return Ok(());
            }
            _ => bail!(
                "--local | --check | --verify-ssd | --sync-ssd | --sync-enhanced | --verify-enhanced | --ssd-access | --environments | --game-status [cn|os]"
            ),
        };
        println!(
            "{}",
            execute(&cfg, action, &|s, _| println!("{s}"), None)?.message
        );
        return Ok(());
    }
    ui::open(cfg);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_serde_backward_compatible_with_injection_fields() -> Result<()> {
        let old = r#"{
            "region": "Global",
            "cn_dir": "/tmp/cn",
            "os_dir": "/tmp/os",
            "ssd_root": "/tmp/ssd",
            "ssd": false,
            "enhanced": false,
            "hud": true,
            "sync_mode": "Immediate",
            "window_guard": true,
            "defer_acquire": true,
            "direct_present": true,
            "managed": false,
            "container": 1,
            "linux_root": null,
            "extra_roots": []
        }"#;
        let old_cfg: Config = serde_json::from_str(old)?;
        assert!(!old_cfg.inject);
        assert!(!old_cfg.auto_inject);
        assert!(old_cfg.cn_dll.is_none());
        assert!(old_cfg.os_dll.is_none());
        assert!(old_cfg.dll().is_none());

        let new = r#"{
            "region": "Cn",
            "inject": true,
            "auto_inject": true,
            "cn_dll": "/tmp/cn/Dragon.dll",
            "os_dll": "/tmp/os/Dragon.dll"
        }"#;
        let new_cfg: Config = serde_json::from_str(new)?;
        assert!(new_cfg.inject && new_cfg.auto_inject);
        assert_eq!(new_cfg.dll(), Some(Path::new("/tmp/cn/Dragon.dll")));
        let encoded = serde_json::to_value(&new_cfg)?;
        let roundtrip: Config = serde_json::from_value(encoded)?;
        assert!(roundtrip.inject && roundtrip.auto_inject);
        assert_eq!(roundtrip.cn_dll, new_cfg.cn_dll);
        assert_eq!(roundtrip.os_dll, new_cfg.os_dll);
        Ok(())
    }
}
