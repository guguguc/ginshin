// SPDX-License-Identifier: GPL-3.0-or-later
//! A standalone updater. No Wine, launcher settings, preloads or full installs.
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anime_game_core::genshin::prelude::{GameEdition, VoiceLocale, get_voice_package_path};
use anime_game_core::prelude::Version;
use anime_game_core::sophon::reqwest::blocking::Client;
use anime_game_core::sophon::{self, api, api::schemas::sophon_diff::SophonDiff};
use anime_game_core::version_detect::get_version_from_game_files;
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;

mod cache;
mod install;
mod speed;

// The frontend supplies the selected paths. Keep the standalone binary usable
// without a config file, with the same defaults as the frontend.
fn configured_dir(variable: &str, key: &str) -> Result<PathBuf> {
    let path = match std::env::var_os(variable) {
        Some(value) => PathBuf::from(value),
        None => {
            let defaults: Value = serde_json::from_str(include_str!("../paths.default.json"))?;
            PathBuf::from(defaults[key].as_str().context("缺少默认目录")?)
        }
    };
    ensure!(path.is_absolute(), "{variable} 必须是绝对路径");
    Ok(path)
}

struct Game {
    root: PathBuf,
    edition: GameEdition,
}

impl Game {
    fn region(&self) -> &'static str {
        match self.edition {
            GameEdition::Global => "os",
            GameEdition::China => "cn",
        }
    }

    fn bundles_prefix(&self) -> String {
        format!(
            "{}/StreamingAssets/AssetBundles/",
            self.edition.data_folder()
        )
    }

    fn open(region: &str) -> Result<Self> {
        let (key, edition) = match region {
            "os" => ("os_dir", GameEdition::Global),
            "cn" => ("cn_dir", GameEdition::China),
            _ => bail!("请选择 os（国际服）或 cn（国服）"),
        };
        Ok(Self {
            root: configured_dir("GENSHIN_GAME_DIR", key)?,
            edition,
        })
    }

    fn managers(&self) -> String {
        format!("{}/globalgamemanagers", self.edition.data_folder())
    }

    fn version(&self) -> Result<Version> {
        // Windows can leave both config.ini and AAGL's .version stale. Require
        // the real data file and the matching entry from this edition's manifest.
        let name = self.managers();
        let file = self.root.join(&name);
        let manifest = fs::read_to_string(self.root.join("pkg_version"))
            .context("没有找到 pkg_version，请检查移动硬盘挂载和游戏目录")?;
        let mut valid = false;
        for line in manifest.lines().filter(|s| !s.trim().is_empty()) {
            let entry: Value = serde_json::from_str(line)?;
            if entry["remoteName"] == name {
                let size = entry["fileSize"].as_u64().context("资源大小无效")?;
                let md5 = entry["md5"].as_str().context("缺少校验值")?;
                valid = sophon::check_file(&file, size, &md5.to_ascii_lowercase())?;
                break;
            }
        }
        ensure!(
            valid,
            "globalgamemanagers 与本服 pkg_version 不符，请先修复游戏"
        );
        get_version_from_game_files::<4000, 10000>(&file, &None, 0..=0, b'_'..=b'_')?
            .context("无法从实际游戏文件识别版本，拒绝猜测版本")
    }

    fn packages(&self) -> Result<Vec<&'static str>> {
        let mut packages = vec!["game"];
        for locale in VoiceLocale::list() {
            let folder = get_voice_package_path(&self.root, self.edition, *locale);
            let manifest = self
                .root
                .join(format!("Audio_{}_pkg_version", locale.to_folder()));
            if manifest.is_file() {
                ensure!(folder.is_dir(), "缺少语音目录：{}", folder.display());
                packages.push(locale.to_code());
            } else if folder.is_dir() && fs::read_dir(&folder)?.next().is_some() {
                bail!("语音目录 {} 缺少清单，请先修复游戏", folder.display());
            }
        }
        Ok(packages)
    }
}

struct Plan {
    current: Version,
    target: Version,
    packages: Vec<SophonDiff>,
    bytes: u64,
}

fn check(client: &Client, game: &Game, current: Version, fields: &[&str]) -> Result<Option<Plan>> {
    let edition = game.edition.into();
    let branches = api::get_game_branches_info(client, &edition)
        .map_err(|_| anyhow::anyhow!("无法查询官方版本服务，请检查网络"))?;
    let main = branches
        .get_packages_by_id_or_biz(game.edition.game_id(), None, false)
        .max_by_key(|b| b.version())
        .context("找不到本服正式版")?;
    let target: Version = main.version().context("官方版本号无效")?.into();
    ensure!(
        target >= current,
        "本地 {current} 高于正式版 {target}，不降级"
    );
    if current == target {
        return Ok(None);
    }
    ensure!(
        main.diff_tags.contains(&current.to_string()),
        "没有 {current} → {target} 的增量包，不执行全量重装"
    );
    let diffs = api::get_game_diffs_sophon_info(client, main, &edition)
        .map_err(|_| anyhow::anyhow!("查询官方增量包失败"))?;
    ensure!(diffs.tag == target, "增量包版本不匹配");
    let mut packages = Vec::new();
    let mut bytes = 0_u64;
    for &field in fields {
        let diff = diffs
            .get_manifests_for(field)
            .with_context(|| format!("缺少 {field} 更新包"))?;
        let stats = diff
            .stats
            .get(&current.to_string())
            .with_context(|| format!("缺少 {field} 增量信息"))?;
        bytes = bytes
            .checked_add(stats.compressed_size.parse()?)
            .context("更新大小无效")?;
        packages.push(diff.clone());
    }
    Ok(Some(Plan {
        current,
        target,
        packages,
        bytes,
    }))
}

fn idle(game: &Game) -> Result<File> {
    // Same flock as the SSD launcher. The updater never calls that launcher.
    fs::create_dir_all("genshin-spritz")?;
    let log = Path::new("genshin-spritz").join(format!("ssd-{}.log", game.region()));
    let lock = File::options().append(true).create(true).open(log)?;
    lock.try_lock()
        .context("本服正在运行、同步或更新，请稍后再试")?;
    let exe = game.edition.exe_name();
    for process in fs::read_dir("/proc")?.flatten() {
        if !process
            .file_name()
            .as_encoded_bytes()
            .iter()
            .all(u8::is_ascii_digit)
        {
            continue;
        }
        if let Ok(comm) = fs::read_to_string(process.path().join("comm")) {
            ensure!(
                comm.trim_end() != &exe[..exe.len().min(15)],
                "请先退出 {exe}"
            );
        }
    }
    Ok(lock)
}

fn concurrency(edition: GameEdition, value: Option<&str>) -> Result<usize> {
    // Standalone binary defaults match the desktop/CLI script.
    let count = match value {
        Some(n) => n.parse::<usize>().context("并行下载数应为 1～14")?,
        None => match edition {
            GameEdition::Global => 4,
            GameEdition::China => 8,
        },
    };
    ensure!((1..=14).contains(&count), "并行下载数应为 1～14");
    Ok(count)
}

fn auto_mode(args: &mut Vec<String>) -> Result<bool> {
    let Some(i) = args.iter().position(|s| s == "--mode") else {
        return Ok(true);
    };
    let auto = match args.get(i + 1).map(String::as_str) {
        Some("auto") => true,
        Some("a") => false,
        _ => bail!("--mode 请选择 auto（自动）或 a（原方案）"),
    };
    args.drain(i..i + 2);
    Ok(auto)
}

fn run() -> Result<()> {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    let auto = auto_mode(&mut args)?;
    ensure!(
        args.len() == 2 || (args.len() == 4 && args[2] == "--downloads"),
        "用法：genshin-update --local|--check|--update|--speed-test os|cn [--downloads 1..14] [--mode auto|a]"
    );
    let mode = args[0].as_str();
    ensure!(
        matches!(
            mode,
            "--local" | "--check" | "--update" | "--desktop" | "--speed-test"
        ),
        "不支持该操作"
    );
    let region = &args[1];
    let game = Game::open(region)?;
    let downloads = concurrency(game.edition, args.get(3).map(String::as_str))?;
    if mode == "--speed-test" {
        return speed::download(game.edition, downloads);
    }
    ensure!(
        game.root.canonicalize().as_ref().ok() == Some(&game.root)
            && game.root.join(game.edition.exe_name()).is_file(),
        "未找到本服游戏或目录已重定向：{}",
        game.root.display()
    );
    let current = game.version()?;
    let fields = game.packages()?;
    let name = if region == "os" {
        "国际服"
    } else {
        "国服"
    };
    println!(
        "原神 · {name}  {current}\n游戏目录：{}\n更新组件：{}",
        game.root.display(),
        fields.join("、")
    );
    if mode == "--local" {
        return Ok(());
    }

    let client = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .build()?;
    let Some(plan) = check(&client, &game, current, &fields)? else {
        println!("已是最新正式版，无需更新。");
        return Ok(());
    };
    println!(
        "正式版更新：{current} → {}，预计下载 {:.2} GiB",
        plan.target,
        plan.bytes as f64 / 1073741824.
    );
    if mode == "--check" {
        return Ok(());
    }

    println!("并发：{downloads} 下载 + {downloads} 合成与校验。请关闭游戏和其他更新程序。");
    if mode == "--desktop" {
        println!("CONFIRM\t{}", plan.target);
    } else {
        print!("输入 {} 确认更新游戏原目录，直接回车取消：", plan.target);
    }
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if answer.trim() != plan.target {
        println!("已取消，没有更新游戏。");
        return Ok(());
    }
    let _lock = idle(&game)?;
    ensure!(
        game.version()? == current && game.packages()? == fields,
        "版本或语音包已变化，请重新检查"
    );
    let status = install::apply(client, &game, &plan, downloads, auto)?;
    println!("主安装已更新到 {}。{status}", plan.target);
    Ok(())
}

fn main() {
    if let Err(err) = run() {
        eprintln!("更新器：{err:#}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_unless_explicitly_disabled() {
        let mut args = vec!["--update".into(), "cn".into()];
        assert!(auto_mode(&mut args).unwrap());
        args.extend([
            "--mode".into(),
            "a".into(),
            "--downloads".into(),
            "8".into(),
        ]);
        assert!(!auto_mode(&mut args).unwrap());
        assert_eq!(args, ["--update", "cn", "--downloads", "8"]);
        args.push("--mode".into());
        assert!(auto_mode(&mut args).is_err());
    }

    #[test]
    fn bounded_concurrency() {
        assert_eq!(concurrency(GameEdition::Global, None).unwrap(), 4);
        assert_eq!(concurrency(GameEdition::China, None).unwrap(), 8);
        for edition in [GameEdition::Global, GameEdition::China] {
            assert_eq!(concurrency(edition, Some("14")).unwrap(), 14);
            for value in ["0", "15", "-1", "xx"] {
                assert!(concurrency(edition, Some(value)).is_err());
            }
        }
    }

    #[test]
    fn real_data_beats_stale_markers_and_requires_matching_manifest() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let game = Game {
            root: tmp.path().into(),
            edition: GameEdition::China,
        };
        let mut data = vec![0u8; 15000];
        data[4010..4016].copy_from_slice(b"7.3.0_");
        let file = tmp.path().join(game.managers());
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(&file, &data)?;
        fs::write(tmp.path().join(".version"), "7.1.0")?;
        let entry = serde_json::json!({
            "remoteName": game.managers(), "fileSize": data.len(),
            "md5": sophon::file_md5_hash_str(&file)?
        });
        fs::write(tmp.path().join("pkg_version"), entry.to_string())?;
        assert_eq!(game.version()?, Version::new(7, 3, 0));
        fs::write(file, b"broken")?;
        assert!(game.version().is_err());
        assert_eq!(fs::read_to_string(tmp.path().join(".version"))?, "7.1.0");
        Ok(())
    }

    #[test]
    fn match_existing_voice_packages_only() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let game = Game {
            root: tmp.path().into(),
            edition: GameEdition::Global,
        };
        assert_eq!(game.packages()?, ["game"]);
        fs::write(tmp.path().join("Audio_Chinese_pkg_version"), b"entry")?;
        assert!(game.packages().is_err());
        fs::create_dir_all(get_voice_package_path(
            tmp.path(),
            game.edition,
            VoiceLocale::Chinese,
        ))?;
        assert_eq!(game.packages()?, ["game", "zh-cn"]);
        Ok(())
    }

    #[test]
    #[ignore = "online metadata only: inspect a previous supported release, never install"]
    fn official_metadata() -> Result<()> {
        let client = Client::builder().timeout(Duration::from_secs(30)).build()?;
        for region in ["os", "cn"] {
            let game = Game::open(region)?;
            let branches = api::get_game_branches_info(&client, &game.edition.into())?;
            let main = branches
                .get_package_by_id_or_biz_latest(game.edition.game_id(), false)
                .unwrap();
            let old = main
                .diff_tags
                .iter()
                .filter_map(Version::from_str)
                .max()
                .context("无增量包")?;
            let plan = check(&client, &game, old, &["game", "zh-cn"])?.unwrap();
            println!("{region}: {old} → {} ({} bytes)", plan.target, plan.bytes);
            let tmp = tempfile::tempdir()?;
            let mut changes = install::Changes::default();
            for diff in &plan.packages {
                let patch =
                    sophon::updater::SophonPatcher::new(client.clone(), diff, tmp.path(), None)
                        .map_err(|_| anyhow::anyhow!("清单请求失败"))?;
                changes.inspect(
                    &Game {
                        root: tmp.path().into(),
                        edition: game.edition,
                    },
                    &patch,
                    &old.to_string(),
                )?;
                println!(
                    "{}: {} total files, stage {} bytes, manifests: {:?}",
                    diff.matching_field,
                    changes.outputs.len(),
                    changes.space,
                    changes
                        .outputs
                        .keys()
                        .filter(|n| n.ends_with("pkg_version") || n.ends_with("globalgamemanagers"))
                        .collect::<Vec<_>>()
                );
            }
            assert!(changes.outputs.contains_key(&game.managers()));
            assert!(changes.outputs.contains_key("pkg_version"));
        }
        Ok(())
    }
}
