use super::*;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
    time::Instant,
};

mod containers;
mod discovery;
mod transfer;
pub use containers::{Container, LogKind, next_id};
mod presentation;
pub mod inject;
pub mod session;
pub use discovery::{Scan, scan};
use presentation::MacOptions;
pub use presentation::SyncMode;

struct Layout {
    root: PathBuf,
    wine: PathBuf,
    state: PathBuf,
}
impl Layout {
    fn managed(id: u32) -> Self {
        let root = containers::root(&base(), id);
        Self {
            wine: root.join("wine"),
            state: root.join("current"),
            root,
        }
    }
    fn existing(root: PathBuf, mac: bool) -> Self {
        if mac {
            Layout {
                wine: root.join("wine-sigsys"),
                state: root.join("current"),
                root,
            }
        } else {
            Layout {
                wine: root.join("wine"),
                state: root.clone(),
                root,
            }
        }
    }
}
struct Asset {
    url: String,
    sha: String,
}
fn mirror(mac: bool, dx: bool) -> Asset {
    let (platform, filename, sha) = match (mac, dx) {
        (true, false) => (
            "macos",
            "wine-macos-x86_64.tar.gz",
            "0f9b462f181b117009dcda28819041466ba2c890d58ed9e30dda4fe549f92594",
        ),
        (true, true) => (
            "macos",
            "dxvk-macos-x86_64.tar.gz",
            "a40124835de28cde5acefebe3f4ab02a7acd2dcf0abdfda076332da4fc26f016",
        ),
        (false, false) => (
            "linux",
            "wine-linux-x86_64.tar.xz",
            "5ec5b437299d393556b82d9852cd33a151e631964378a14b7ad6310672269cec",
        ),
        (false, true) => (
            "linux",
            "dxvk-linux-x86_64.tar.gz",
            "e72a593ee725f684df55526e70a54cc6994d3e2bbd609131b71819e89e01842f",
        ),
    };
    Asset {
        url: format!(
            "https://github.com/guguguc/ginshin/releases/download/{platform}-runtime-v1/{filename}"
        ),
        sha: sha.into(),
    }
}
fn linux_asset(c: &Client, tw: bool) -> Asset {
    let (repo, tag, name, sha) = if tw {
        (
            "TwintailTeam/proton-twintail",
            "twintail-11.0-20261016-slr",
            "proton-twintail-11.0-20261016-slr-x86_64.tar.xz",
            "bfb588d284dab8919546018b29672f47a9f92aeeb51ea73afb89d1085a73718e",
        )
    } else {
        (
            "NelloKudo/spritz-wine",
            "spritz-wine-11.19-2",
            "spritz-wine-tkg-staging-wow64-11.19-2-x86_64.tar.xz",
            "5ec5b437299d393556b82d9852cd33a151e631964378a14b7ad6310672269cec",
        )
    };
    if let Ok(v) = c
        .get(format!(
            "https://api.github.com/repos/{repo}/releases/latest"
        ))
        .send()
        .and_then(|r| r.error_for_status()?.json::<serde_json::Value>())
        && let Some(assets) = v["assets"].as_array()
    {
        for a in assets {
            let n = a["name"].as_str().unwrap_or_default();
            if n.ends_with("x86_64.tar.xz")
                && !n.contains("arm64")
                && !n.contains("_v3")
                && let Some(hash) = a["digest"].as_str().and_then(|s| s.strip_prefix("sha256:"))
                && let Some(url) = a["browser_download_url"].as_str()
            {
                return Asset {
                    url: url.into(),
                    sha: hash.into(),
                };
            }
        }
    }
    Asset {
        url: format!("https://github.com/{repo}/releases/download/{tag}/{name}"),
        sha: sha.into(),
    }
}
fn download(c: &Client, a: Asset, label: &str, progress: &Progress) -> Result<PathBuf> {
    let dir = base().join("downloads");
    fs::create_dir_all(&dir)?;
    ensure!(
        a.sha.len() == 64 && a.sha.bytes().all(|b| b.is_ascii_hexdigit()),
        "无效的 SHA-256"
    );
    let path = dir.join(&a.sha);
    if path.is_file() {
        let mut sha = Sha256::new();
        std::io::copy(&mut File::open(&path)?, &mut sha)?;
        if format!("{:x}", sha.finalize()) == a.sha {
            return Ok(path);
        }
    }
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    transfer::fetch(c, &a.url, label, &mut temp, progress)?;
    progress(format!("校验 {label} · SHA-256"), 1.);
    let mut sha = Sha256::new();
    std::io::copy(&mut temp.reopen()?, &mut sha)?;
    ensure!(
        format!("{:x}", sha.finalize()) == a.sha,
        "{label} SHA-256 不符"
    );
    temp.persist(&path)?;
    Ok(path)
}
fn unpack(path: &Path, root: &Path, gzip: bool, dx: bool) -> Result<()> {
    let f = File::open(path)?;
    if gzip {
        tar::Archive::new(flate2::read::GzDecoder::new(f)).unpack(root)?;
        return Ok(());
    }
    let mut archive =
        tar::Archive::new(lzma_rust2::XzReader::new(std::io::BufReader::new(f), true));
    if dx {
        for e in archive.entries()? {
            let mut e = e?;
            if !e.header().entry_type().is_file() {
                continue;
            }
            for (arch, folder) in [("x86_64-windows", "x64"), ("i386-windows", "x32")] {
                for dll in ["dxgi.dll", "d3d11.dll", "d3d10core.dll"] {
                    if e.path()?
                        .ends_with(format!("files/lib/wine/dxvk/{arch}/{dll}"))
                    {
                        let dest = root.join("dxvk").join(folder);
                        fs::create_dir_all(&dest)?;
                        e.unpack(dest.join(dll))?;
                    }
                }
            }
        }
    } else {
        let temp = tempfile::tempdir_in(root)?;
        archive.unpack(temp.path())?;
        let exe = walkdir::WalkDir::new(temp.path())
            .max_depth(4)
            .into_iter()
            .filter_map(Result::ok)
            .find(|e| e.path().ends_with("bin/wine"))
            .context("没有找到 Spritz Wine")?;
        fs::rename(
            exe.path().parent().unwrap().parent().unwrap(),
            root.join("wine"),
        )?;
    }
    Ok(())
}
fn wine(l: &Layout, bin: &str) -> Command {
    let mut cmd = Command::new(l.wine.join("bin").join(bin));
    for key in [
        "SteamGameId",
        "SteamAppId",
        "SteamOS",
        "PROTON_LOG",
        "PROTONFIXES_DISABLE",
        "WINE_ENABLE_STEAM_STUB",
    ] {
        cmd.env_remove(key);
    }
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("STEAM_COMPAT_") {
            cmd.env_remove(key);
        }
    }
    cmd.env("WINEPREFIX", l.state.join("prefix"))
        .env("WINEARCH", "win64")
        .env(
            "WINEDEBUG",
            if std::env::var("GENSHIN_LOG_LOADDLL").as_deref() == Ok("1") {
                "+loaddll".into()
            } else {
                std::env::var_os("WINEDEBUG")
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "err+all".into())
            },
        )
        .env("WINEDLLOVERRIDES", "mscoree,mshtml=d");
    if cfg!(target_os = "macos") {
        let deps = if l.wine.join("deps").is_dir() {
            l.wine.join("deps")
        } else {
            l.root.join("toolchain/lib")
        };
        cmd.env(
            "DYLD_FALLBACK_LIBRARY_PATH",
            format!(
                "/Library/GPUBundles/nvmtl:{}:/usr/local/lib:/usr/lib",
                deps.display()
            ),
        );
        let icd = Path::new("/Library/GPUBundles/nvmtl/nvk_icd.json");
        if icd.is_file()
            && !home()
                .join(".local/share/vulkan/icd.d/nullmoth_nvk_icd.json")
                .is_file()
            && !Path::new("/usr/local/share/vulkan/icd.d/nullmoth_nvk_icd.json").is_file()
            && ["VK_DRIVER_FILES", "VK_ICD_FILENAMES", "VK_ADD_DRIVER_FILES"]
                .iter()
                .all(|k| std::env::var_os(k).is_none())
        {
            cmd.env("VK_DRIVER_FILES", icd);
        }
    }
    cmd
}
pub fn init(id: u32, progress: &Progress) -> Result<Outcome> {
    ensure!(
        !cfg!(windows) && cfg!(target_arch = "x86_64"),
        "仅支持 Linux / macOS x86_64 容器"
    );
    let l = Layout::managed(id);
    fs::create_dir_all(base())?;
    let _lock = containers::setup_lock(&base())?;
    ensure!(
        !l.root.try_exists()?,
        "目录已存在，请重新检测 {}",
        l.root.display()
    );
    let c = client_builder().http1_only().build()?;
    let stage = tempfile::tempdir_in(base())?;
    let mac = cfg!(target_os = "macos");
    for dx in [false, true] {
        let name = if dx { "dxvk" } else { "wine" };
        let (path, gzip) = match download(&c, mirror(mac, dx), name, progress) {
            Ok(path) => (path, mac || dx),
            Err(e) if !mac && e.downcast_ref::<reqwest::Error>().is_some() => {
                progress(format!("镜像不可用，改从上游下载 {name}…"), 0.);
                (download(&c, linux_asset(&c, dx), name, progress)?, false)
            }
            Err(e) => return Err(e),
        };
        progress(format!("解压 {name}…"), 0.);
        unpack(&path, stage.path(), gzip, dx)?;
    }
    progress("创建 Wine 容器…".into(), 0.);
    let staged = Layout {
        root: stage.path().into(),
        wine: stage.path().join("wine"),
        state: stage.path().join("current"),
    };
    fs::create_dir_all(staged.state.join("prefix"))?;
    let setup_log = File::create(base().join("wineboot.log"))?;
    ensure!(
        wine(&staged, "wine")
            .args(["wineboot", "-u"])
            .stdout(Stdio::from(setup_log.try_clone()?))
            .stderr(Stdio::from(setup_log.try_clone()?))
            .status()?
            .success(),
        "wineboot 初始化失败"
    );
    ensure!(
        wine(&staged, "wineserver")
            .arg("-w")
            .stdout(Stdio::from(setup_log.try_clone()?))
            .stderr(Stdio::from(setup_log))
            .status()?
            .success(),
        "wineserver 异常"
    );
    for (arch, system) in [("x64", "system32"), ("x32", "syswow64")] {
        if mac && arch == "x32" {
            continue;
        }
        for dll in ["d3d11.dll", "dxgi.dll", "d3d10core.dll"] {
            if mac && dll == "d3d10core.dll" {
                continue;
            }
            let src = staged.root.join("dxvk").join(arch).join(dll);
            let dest = staged
                .state
                .join("prefix/drive_c/windows")
                .join(system)
                .join(dll);
            if dest.is_symlink() || dest.exists() {
                fs::remove_file(&dest)?;
            }
            fs::copy(&src, &dest).with_context(|| format!("安装 {arch}/{dll}"))?;
        }
    }
    staged.check()?;
    containers::mark(stage.path(), id)?;
    fs::rename(stage.path(), &l.root)?;
    Ok(Outcome::status(format!("独立容器 {id} 已就绪")))
}
fn guard(l: &Layout, cfg: &Config, pos: &mut u64, previous: &mut String) -> Result<bool> {
    use std::io::{Seek, SeekFrom};
    let path = l.state.join(format!(
        "{}_d3d11.log",
        cfg.region.exe().trim_end_matches(".exe")
    ));
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    if size <= *pos {
        *pos = size;
        previous.clear();
        return Ok(false);
    }
    f.seek(SeekFrom::Start((*pos).max(size.saturating_sub(32768))))?;
    let mut s = String::new();
    f.take(32768).read_to_string(&mut s)?;
    *pos = size;
    let sizes: Vec<_> = s
        .lines()
        .filter_map(|l| l.split_once("Buffer size:").map(|(_, v)| v.trim()))
        .collect();
    if sizes.len() < 8 || sizes.iter().any(|v| v != &sizes[0]) {
        previous.clear();
        return Ok(false);
    }
    if previous != sizes[0] {
        *previous = sizes[0].into();
        return Ok(false);
    }
    let (w, h) = previous.split_once('x').context("无效尺寸")?;
    for n in [w, h] {
        ensure!((100..=32768).contains(&n.parse::<u32>()?), "尺寸异常");
    }
    let mut cmd = wine(l, "wine");
    let helper = if l.wine.join("window-guard.exe").is_file() {
        l.wine.join("window-guard.exe")
    } else {
        mac_root().join("window-guard.exe")
    };
    let mut helper_process = cmd
        .env_remove("WINEDLLOVERRIDES")
        .env_remove("DXVK_HUD")
        .env("GS_CN", if cfg.region == Region::Cn { "1" } else { "0" })
        .env("GS_BUFFER_WIDTH", w)
        .env("GS_BUFFER_HEIGHT", h)
        .arg(helper)
        .spawn()?;
    std::thread::spawn(move || {
        let _ = helper_process.wait();
    });
    previous.clear();
    Ok(true)
}
pub fn launch(
    cfg: &Config,
    root: &Path,
    progress: &Progress,
    session: &session::Session,
) -> Result<Outcome> {
    let scan = scan(cfg);
    let l = scan
        .selected()
        .context("请在运行环境中重新检测并选择可用环境")?;
    ensure!(l.root == root, "运行环境已变化，请重新检测");
    let _in_use = if cfg.managed && !cfg!(windows) {
        Some(containers::usage_lock(&l.root)?)
    } else {
        None
    };
    fs::create_dir_all(&l.state)?;
    let mut game = cfg.game().to_owned();
    let mut mode = "原盘".to_owned();
    let mut hot = false;
    if cfg.ssd {
        let setup = || -> Result<(PathBuf, String, bool)> {
            let bundles = cache::sync(cfg, progress)?;
            let write = cache::writable(&cfg.ssd_root)?;
            let mut label = if write {
                "基础 SSD"
            } else {
                "基础 SSD · 只读"
            }
            .to_owned();
            if cfg.enhanced && !cfg!(windows) {
                match cache::enhanced::prepare(cfg, write, progress)
                    .and_then(|links| cache::enhanced::view(cfg, &l.root, &bundles, links, write))
                {
                    Ok((view, hot)) => {
                        return Ok((
                            view,
                            if write {
                                "增强 SSD"
                            } else {
                                "增强 SSD · 只读，热更新用原盘"
                            }
                            .into(),
                            hot,
                        ));
                    }
                    Err(e) => label.push_str(&format!(" · 增强不可用：{e}")),
                }
            }
            Ok((cache::view(cfg, &bundles, &l.root)?, label, false))
        };
        match setup() {
            Ok(v) => (game, mode, hot) = v,
            Err(e) => mode = format!("原盘 · SSD 不可用：{e}"),
        }
    }
    let exe = game.join(cfg.region.exe());
    let log = l.state.join(format!("ginshin-{}.log", cfg.region.key()));
    if log.metadata().is_ok_and(|m| m.len() > 50 << 20) {
        fs::rename(&log, log.with_extension("log.old"))?;
    }
    let mut file = File::options().create(true).append(true).open(&log)?;
    writeln!(
        file,
        "\n{:?} · {mode} · {}",
        std::time::SystemTime::now(),
        exe.display()
    )?;
    let mac = cfg!(target_os = "macos").then(|| MacOptions::resolve(cfg, l));
    let hud_enabled = mac.as_ref().map_or(cfg.hud, |m| m.hud);
    let mut cmd = if cfg!(windows) {
        Command::new(&exe)
    } else {
        let mut cmd = wine(l, "wine");
        let mesa = l.state.join("mesa-shader-cache");
        fs::create_dir_all(&mesa)?;
        cmd.env("MESA_SHADER_CACHE_DIR", mesa)
            .env("DXVK_LOG_PATH", &l.state)
            .env("DXVK_STATE_CACHE_PATH", format!("Z:{}", l.state.display()))
            .env("WINE_ENABLE_STEAM_STUB", "1")
            .env("WINE_ENABLE_TIMEOUT_FIX", "1")
            .env("WINEDLLOVERRIDES", "d3d11,dxgi,d3d10core=n,b");
        if hud_enabled {
            cmd.env(
                "DXVK_HUD",
                std::env::var_os("DXVK_HUD")
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "fps,compiler".into()),
            );
            if cfg!(target_os = "linux") {
                cmd.env("MANGOHUD", "1");
            }
        } else {
            cmd.env_remove("DXVK_HUD");
        }
        if let Some(options) = &mac {
            options.apply(&mut cmd, &base())?;
            writeln!(file, "{}", options.describe())?;
        }
        cmd.arg(format!("Z:{}", exe.to_string_lossy().replace('/', "\\")));
        cmd
    };
    if !cfg!(windows) {
        writeln!(
            file,
            "Wine: {}\nWINEPREFIX: {}",
            l.wine.join("bin/wine").display(),
            l.state.join("prefix").display()
        )?;
    }
    let mut child = cmd
        .current_dir(&game)
        .stdout(Stdio::from(file.try_clone()?))
        .stderr(Stdio::from(file.try_clone()?))
        .spawn()
        .inspect_err(|e| {
            let _ = writeln!(file, "启动失败: {e}");
        })?;
    let _ = writeln!(file, "PID: {}", child.id());
    progress(format!("正在等待游戏进程 · {mode}"), 0.);
    let mut hud = if hud_enabled && cfg!(target_os = "macos") {
        Command::new(if cfg.managed {
            l.wine.join("performance-hud")
        } else {
            l.root.join("performance-hud")
        })
        .spawn()
        .ok()
    } else {
        None
    };
    let mut prev = String::new();
    let mut pos = 0;
    let mut next = Instant::now();
    let result = session.supervise(cfg, l, &mut child, &exe, &mode, &mut file, || {
        if mac.as_ref().is_some_and(|m| m.guard) && Instant::now() >= next {
            let changed = guard(l, cfg, &mut pos, &mut prev).unwrap_or(false);
            next = Instant::now() + Duration::from_secs(if changed { 30 } else { 1 });
        }
    });
    if let Some(h) = hud.as_mut() {
        let _ = h.kill();
        let _ = h.wait();
    }
    if hot && child.try_wait()?.is_some() && session::exited(l, &exe)? {
        cache::enhanced::recover(cfg, progress).context("热更新未写回，将在下次启动前重试")?;
    }
    result.with_context(|| format!("运行日志：{}", log.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires the two downloaded Linux archives in GINSHIN_TEST_ASSETS"]
    fn linux_runner_layout() -> Result<()> {
        let src =
            PathBuf::from(std::env::var_os("GINSHIN_TEST_ASSETS").context("GINSHIN_TEST_ASSETS")?);
        let stage = tempfile::tempdir()?;
        for (name, dx) in [
            (
                "5ec5b437299d393556b82d9852cd33a151e631964378a14b7ad6310672269cec",
                false,
            ),
            (
                "2ade3d80341eed5a6d75dbbd9f12fea1ef96ce43dc4b20c886df47ec881dfd46",
                true,
            ),
        ] {
            unpack(&src.join(name), stage.path(), false, dx)?;
        }
        for name in [
            "wine/bin/wine",
            "wine/bin/wineserver",
            "dxvk/x64/d3d11.dll",
            "dxvk/x32/d3d11.dll",
            "dxvk/x64/dxgi.dll",
            "dxvk/x32/dxgi.dll",
            "dxvk/x64/d3d10core.dll",
            "dxvk/x32/d3d10core.dll",
        ] {
            ensure!(stage.path().join(name).is_file(), "missing {name}");
        }
        if let Some(p) = std::env::var_os("GINSHIN_TEST_MIRROR") {
            let p = PathBuf::from(p);
            let fast = tempfile::tempdir()?;
            for dx in [false, true] {
                let a = mirror(false, dx);
                let path = p.join(a.url.rsplit('/').next().unwrap());
                assert_eq!(format!("{:x}", Sha256::digest(fs::read(&path)?)), a.sha);
                unpack(&path, fast.path(), dx, dx)?;
            }
            for file in walkdir::WalkDir::new(stage.path().join("dxvk")) {
                let file = file?;
                if file.file_type().is_file() {
                    assert_eq!(
                        fs::read(file.path())?,
                        fs::read(fast.path().join(file.path().strip_prefix(stage.path())?))?
                    );
                }
            }
            assert!(fast.path().join("wine/bin/wine").is_file());
        }
        Ok(())
    }
}
