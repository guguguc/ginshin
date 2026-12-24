// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::cache::Cache;
use sophon::updater::{SophonPatcher, Update};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::MetadataExt;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use tempfile::TempDir;

// Both the asset names and the names of files retired by Sophon come from
// manifests. Only allow normal relative game paths, including on exFAT.
pub(super) fn validate(root: &Path, name: &str) -> Result<()> {
    let mut path = root.to_owned();
    ensure!(!name.contains(['\\', ':', '\0']), "无效资源路径");
    for part in name.split('/') {
        ensure!(
            !part.is_empty() && !part.ends_with(['.', ' ']),
            "无效路径：{name}"
        );
        path.push(part);
        ensure!(!path.is_symlink(), "拒绝符号链接：{}", path.display());
    }
    ensure!(
        !path.try_exists()? || path.is_file(),
        "不是普通文件：{name}"
    );
    Ok(())
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Fingerprint {
    pub size: u64,
    pub md5: String,
}

impl Fingerprint {
    pub fn verify(&self, path: &Path) -> Result<()> {
        ensure!(
            sophon::check_file(path, self.size, &self.md5)?,
            "资源校验失败：{}",
            path.display()
        );
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Changes {
    // Only changed inputs are copied, never the full ~150 GiB installation.
    inputs: BTreeMap<String, Fingerprint>,
    pub(super) outputs: BTreeMap<String, Fingerprint>,
    pub(super) retired: BTreeSet<String>,
    pub(super) space: u64,
}

impl Changes {
    pub(super) fn inspect(&mut self, game: &Game, patch: &SophonPatcher, from: &str) -> Result<()> {
        let manifest = &patch.patch_manifest;
        for asset in &manifest.patch_assets {
            let Some(chunk) = asset.asset_patch_chunks.get(from) else {
                continue;
            };
            let name = &asset.asset_name;
            validate(&game.root, name)?;
            let output = Fingerprint {
                size: asset.asset_size,
                md5: asset.asset_hash_md5.to_ascii_lowercase(),
            };
            ensure!(
                self.outputs.insert(name.clone(), output).is_none(),
                "重复的更新目标：{name}"
            );
            ensure!(
                !chunk.patch_name.contains(['/', '\\'])
                    && asset.asset_hash_md5.len() == 32
                    && asset.asset_hash_md5.bytes().all(|b| b.is_ascii_hexdigit()),
                "无效增量文件名称或校验值"
            );
            let original = &chunk.original_file_name;
            if !original.is_empty() {
                validate(&game.root, original)?;
                let input = Fingerprint {
                    size: chunk.original_file_length,
                    md5: chunk.original_file_md5.to_ascii_lowercase(),
                };
                let prev = self
                    .inputs
                    .entry(original.clone())
                    .or_insert_with(|| input.clone());
                ensure!(*prev == input, "差异包源文件版本冲突：{original}");
            }
            let needed = asset.asset_size.max(chunk.original_file_length);
            self.space = self.space.checked_add(needed).context("资源大小异常")?;
        }
        if let Some(unused) = manifest.unused_assets.get(from) {
            for asset in &unused.assets {
                validate(&game.root, &asset.file_name)?;
                // Never retire a user-modified file or a path absent on this machine.
                if sophon::check_file(
                    game.root.join(&asset.file_name),
                    asset.file_size,
                    &asset.file_md5,
                )? {
                    self.retired.insert(asset.file_name.clone());
                }
            }
        }
        Ok(())
    }
}

fn run_patch(patcher: &SophonPatcher, from: Version, stage: &Path, downloads: usize) -> Result<()> {
    let field = &patcher.diff_info.matching_field;
    println!("正在更新 {field}，检查差异文件…");
    let last = AtomicU64::new(0);
    let last_download = AtomicU64::new(0);
    // Sophon divides its total evenly between the download and patch pools.
    patcher
        .update(
            stage,
            from.into(),
            downloads * 2,
            Box::new(|event| match event {
                Update::DownloadingProgressBytes {
                    downloaded_bytes,
                    total_bytes,
                } if total_bytes > 0 => {
                    let pct = downloaded_bytes.saturating_mul(100) / total_bytes;
                    if last_download.fetch_max(pct, Relaxed) < pct {
                        println!(
                            "{field} 下载：{pct}%（{:.1} MiB）",
                            downloaded_bytes as f64 / 1048576.
                        );
                    }
                }
                Update::PatchingProgress {
                    patched_files,
                    total_files,
                } if total_files > 0 => {
                    let percent = patched_files * 100 / total_files;
                    if last.fetch_max(percent, Relaxed) < percent {
                        println!("{field} 合成与校验：{percent}%（{patched_files}/{total_files}）");
                    }
                }
                Update::DownloadingError(_) => {
                    eprintln!("{field}：源文件或增量下载异常，稍后将核对所有结果")
                }
                Update::PatchingError(_) | Update::FileHashCheckFailed(_) => {
                    eprintln!("{field}：合成或校验异常")
                }
                _ => {}
            }),
        )
        .map_err(|_| anyhow::anyhow!("{field} 更新失败，请检查网络和磁盘空间"))?;

    // Sophon 0.1.9 can return Ok even after a worker error. Require all
    // outputs (including those reported as skipped) to pass before publishing.
    let from = from.to_string();
    println!("校验 {field} 的更新文件…");
    for asset in &patcher.patch_manifest.patch_assets {
        if asset.asset_patch_chunks.contains_key(&from) {
            ensure!(
                sophon::check_file(
                    stage.join(&asset.asset_name),
                    asset.asset_size,
                    &asset.asset_hash_md5
                )?,
                "更新文件校验失败：{}，未替换原文件",
                asset.asset_name
            );
        }
    }
    Ok(())
}

fn move_file(src: &Path, dest: &Path) -> io::Result<()> {
    fs::create_dir_all(dest.parent().unwrap())?;
    fs::rename(src, dest)
}

// Renames stay on the original volume. Keep the old files until every rename
// succeeds, and keep the recovery directory if a rollback itself fails.
fn publish(root: &Path, stage: &Path, backup: TempDir, changes: &Changes) -> Result<()> {
    let mut moves = Vec::new();
    let mut transfer = |src: PathBuf, dst: PathBuf| -> Result<()> {
        move_file(&src, &dst).with_context(|| format!("替换失败：{}", dst.display()))?;
        moves.push((src, dst));
        Ok(())
    };
    let result = (|| -> Result<()> {
        let obsolete = changes
            .retired
            .iter()
            .filter(|n| !changes.outputs.contains_key(*n));
        for name in changes.outputs.keys().chain(obsolete) {
            validate(root, name)?;
            let live = root.join(name);
            if live.try_exists()? {
                transfer(live.clone(), backup.path().join(name))?;
            }
            if changes.outputs.contains_key(name) {
                transfer(stage.join(name), live)?;
            }
        }
        Ok(())
    })();
    if let Err(err) = result {
        for (src, dst) in moves.iter().rev() {
            if move_file(dst, src).is_err() {
                bail!("{err}；回滚未完成，请保留备份：{}", backup.keep().display());
            }
        }
        return Err(err.context("已回滚替换操作"));
    }
    Ok(())
}

pub fn apply(
    client: Client,
    game: &Game,
    plan: &Plan,
    downloads: usize,
    auto: bool,
) -> Result<String> {
    let mut changes = Changes::default();
    let mut patches = Vec::new();
    let work = match (std::env::var_os("TMPDIR"), std::env::var_os("HOME")) {
        (None, Some(home)) if Path::new(&home).join(".cache").is_dir() => {
            tempfile::tempdir_in(Path::new(&home).join(".cache"))?
        }
        _ => tempfile::tempdir()?,
    };
    for diff in &plan.packages {
        let patch = SophonPatcher::new(client.clone(), diff, work.path(), None)
            .map_err(|_| anyhow::anyhow!("下载 {} 增量清单失败", diff.matching_field))?;
        changes.inspect(game, &patch, &plan.current.to_string())?;
        patches.push(patch);
    }
    ensure!(
        changes.outputs.contains_key("pkg_version")
            && changes.outputs.contains_key(&game.managers()),
        "缺少新版本标记或资源清单，拒绝不完整更新"
    );
    let reserve = 2 * 1024 * 1024 * 1024;
    ensure!(
        fs2::available_space(&game.root)? >= changes.space.saturating_add(reserve),
        "游戏盘空间不足，安全暂存需要约 {:.1} GiB",
        changes.space as f64 / 1073741824. + 2.
    );
    // A custom work directory may share the installation volume. Budget for
    // the local publish stage there as well, even on the non-accelerated path.
    let mut work_budget = plan.bytes.saturating_add(reserve);
    if work.path().metadata()?.dev() == game.root.metadata()?.dev() {
        work_budget = work_budget.saturating_add(changes.space);
    }
    ensure!(
        fs2::available_space(work.path())? >= work_budget,
        "工作目录空间不足，请检查下载和游戏盘暂存所需空间"
    );
    let accelerated = if auto && std::env::var("GENSHIN_SSD").as_deref() != Ok("0") {
        println!("自动模式：检查工作目录空间和 SSD 缓存…");
        let result = Cache::discover(game, work.path(), &changes, work_budget)
            .and_then(|cache| Ok((cache, tempfile::tempdir_in(work.path())?)));
        match result {
            Ok(pair) => Some(pair),
            Err(err) => {
                println!("自动回退方案 A：{err:#}");
                None
            }
        }
    } else {
        None
    };
    let (cache, stage) = match accelerated {
        Some((cache, stage)) => {
            println!("方案 D：在 Linux NVMe 暂存，优先读取本服 SSD 资源。");
            (Some(cache), stage)
        }
        None => {
            println!("方案 A：在游戏盘暂存，下次启动同步 SSD。");
            (None, game_stage(game)?)
        }
    };
    prepare_inputs(game, &changes, stage.path(), cache.as_ref())?;
    for patch in &patches {
        run_patch(patch, plan.current, stage.path(), downloads)?;
    }
    let staged = Game {
        root: stage.path().to_owned(),
        edition: game.edition,
    };
    ensure!(staged.version()? == plan.target, "暂存版本与目标不符");
    for package in &plan.packages {
        let marker = if package.matching_field == "game" {
            PathBuf::from(".version")
        } else {
            let locale = VoiceLocale::from_str(&package.matching_field).context("未知语音包")?;
            let voice = get_voice_package_path("", game.edition, locale);
            voice.join(".version")
        };
        let file = stage.path().join(&marker);
        fs::create_dir_all(file.parent().unwrap())?;
        fs::write(&file, plan.target.to_string())?;
        changes.outputs.insert(
            marker.to_string_lossy().into_owned(),
            Fingerprint {
                size: file.metadata()?.len(),
                md5: sophon::file_md5_hash_str(&file)?,
            },
        );
    }
    finish(game, plan.current, &changes, stage.path(), cache)
}

fn game_stage(game: &Game) -> Result<TempDir> {
    Ok(tempfile::Builder::new()
        .prefix(".genshin-stage-")
        .tempdir_in(&game.root)?)
}

fn prepare_inputs(
    game: &Game,
    changes: &Changes,
    stage: &Path,
    cache: Option<&Cache>,
) -> Result<usize> {
    println!(
        "暂存 {} 个差异源文件，原文件暂不改动…",
        changes.inputs.len()
    );
    let mut hits = 0;
    let mut bundles = 0;
    let prefix = game.bundles_prefix();
    for (i, (name, expected)) in changes.inputs.iter().enumerate() {
        if i % 20 == 0 {
            println!("暂存：{i}/{}", changes.inputs.len());
        }
        let dst = stage.join(name);
        fs::create_dir_all(dst.parent().unwrap())?;
        if let (Some(cache), Some(relative)) = (cache, name.strip_prefix(&prefix)) {
            bundles += 1;
            if cache.copy_input(relative, expected, &dst).is_ok() {
                hits += 1;
                continue;
            }
        }
        fs::copy(game.root.join(name), &dst).with_context(|| format!("暂存失败：{name}"))?;
        if cache.is_some() {
            expected.verify(&dst)?;
        }
    }
    if cache.is_some() {
        println!("方案 D：SSD 旧资源校验通过 {hits}/{bundles}，其余源文件从主目录读取。");
    }
    Ok(hits)
}

fn finish(
    game: &Game,
    current: Version,
    changes: &Changes,
    stage: &Path,
    cache: Option<Cache>,
) -> Result<String> {
    // Never rename across volumes. The original rollback path sees a complete,
    // verified stage on the game disk. Keep the NVMe results for cache refresh.
    let local = if cache.is_some() {
        let local = game_stage(game)?;
        println!("将已合成的文件写回游戏盘暂存目录并校验…");
        for (i, (name, expected)) in changes.outputs.iter().enumerate() {
            if i % 20 == 0 {
                println!("写回：{i}/{}", changes.outputs.len());
            }
            let dst = local.path().join(name);
            fs::create_dir_all(dst.parent().unwrap())?;
            // Copy bytes only: Linux mode bits do not translate to exFAT.
            let mut out = File::create_new(&dst)?;
            io::copy(&mut File::open(stage.join(name))?, &mut out)?;
            out.sync_data()?;
            expected.verify(&dst)?;
        }
        Some(local)
    } else {
        None
    };
    ensure!(game.version()? == current, "暂存期间游戏版本发生变化");
    println!("校验通过，正在替换游戏文件，请不要拔出硬盘或关闭窗口…");
    let backup = tempfile::Builder::new()
        .prefix(".genshin-backup-")
        .tempdir_in(&game.root)?;
    publish(
        &game.root,
        local.as_ref().map_or(stage, TempDir::path),
        backup,
        changes,
    )?;
    let Some(cache) = cache else {
        return Ok("方案 A：下次启动时同步 SSD。".into());
    };
    println!("主安装已提交，正在从 Linux NVMe 刷新 SSD 缓存…");
    Ok(match cache.refresh(game, stage, changes) {
        Ok(n) => format!("方案 D：已刷新 {n} 个 SSD 资源文件。"),
        Err(err) => format!("SSD 刷新未完成：{err:#}。下次启动时重试。"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn rejects_unsafe_paths() -> Result<()> {
        let root = tempfile::tempdir()?;
        symlink("/tmp", root.path().join("redirect"))?;
        for name in [
            "/file",
            "../file",
            "a/../../file",
            "C:\\file",
            "redirect/file",
            "d//file",
        ] {
            assert!(validate(root.path(), name).is_err(), "{name}");
        }
        validate(root.path(), "directory with spaces/resource")?;
        Ok(())
    }

    #[test]
    fn publish_rolls_back_and_retries() -> Result<()> {
        let root = tempfile::tempdir()?;
        let stage = tempfile::tempdir()?;
        for name in ["a", "b", "old", "untouched"] {
            fs::write(root.path().join(name), b"old")?;
        }
        let changes = Changes {
            outputs: ["a", "b"]
                .map(|name| {
                    (
                        name.into(),
                        Fingerprint {
                            size: 3,
                            md5: String::new(),
                        },
                    )
                })
                .into(),
            retired: ["old".into()].into(),
            ..Default::default()
        };
        fs::write(stage.path().join("a"), b"new")?;
        assert!(publish(root.path(), stage.path(), tempfile::tempdir()?, &changes).is_err());
        for name in ["a", "b", "old", "untouched"] {
            assert_eq!(fs::read(root.path().join(name))?, b"old");
        }
        fs::write(stage.path().join("b"), b"new")?;
        publish(root.path(), stage.path(), tempfile::tempdir()?, &changes)?;
        assert_eq!(fs::read(root.path().join("a"))?, b"new");
        assert_eq!(fs::read(root.path().join("b"))?, b"new");
        assert_eq!(fs::read(root.path().join("untouched"))?, b"old");
        assert!(!root.path().join("old").exists());
        Ok(())
    }

    #[test]
    fn sophon_cached_asset_and_failed_worker() -> Result<()> {
        use sophon::protos::{SophonPatchAssetChunk, SophonPatchAssetProperty, SophonPatchProto};
        // A real Sophon update from a tiny, locally cached, uncompressed new file.
        let temp = tempfile::tempdir()?;
        let stage = tempfile::tempdir()?;
        let data = b"tiny fixture";
        let cache = temp.path().join("updating-game/patch_chunks");
        fs::create_dir_all(&cache)?;
        fs::write(cache.join("chunk.bin"), data)?;
        let hash = sophon::file_md5_hash_str(cache.join("chunk.bin"))?;
        let len = data.len() as u64;
        let from = Version::new(1, 0, 0);
        let chunk = SophonPatchAssetChunk {
            patch_name: "chunk".into(),
            patch_size: len,
            patch_length: len,
            patch_md5: hash.clone(),
            ..Default::default()
        };
        let asset = SophonPatchAssetProperty {
            asset_name: "data/file".into(),
            asset_size: len,
            asset_hash_md5: hash,
            asset_patch_chunks: [(from.to_string(), chunk)].into(),
        };
        let download = serde_json::json!({"encryption":0,"password":"","compression":0,
            "url_prefix":"", "url_suffix":""});
        let mut patcher = SophonPatcher {
            client: Client::new(),
            diff_info: serde_json::from_value(serde_json::json!({
                "category_id":"1","category_name":"test","matching_field":"game",
                "manifest":{"id":"","checksum":"","compressed_size":"0","uncompressed_size":"0"},
                "diff_download":download,"manifest_download":download,"stats":{}
            }))?,
            patch_manifest: SophonPatchProto {
                patch_assets: vec![asset],
                ..Default::default()
            },
            last_file_suffix: None,
            temp_folder: temp.path().into(),
            patch_function: None,
            check_free_space: false,
            patches_in_memory: false,
            patch_queue_mem_limit: None,
        };
        run_patch(&patcher, from, stage.path(), 4)?;
        assert_eq!(fs::read(stage.path().join("data/file"))?, data);
        patcher.patch_manifest.patch_assets[0].asset_hash_md5 = "0".repeat(32);
        assert!(run_patch(&patcher, from, stage.path(), 1).is_err());
        Ok(())
    }
}

#[cfg(test)]
mod dual_nvme_tests {
    use super::*;

    fn fixture() -> Result<(TempDir, Game, Cache)> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("game");
        let game = Game {
            root,
            edition: GameEdition::China,
        };
        let mut data = vec![0u8; 15000];
        data[4010..4016].copy_from_slice(b"7.3.0_");
        let managers = game.root.join(game.managers());
        fs::create_dir_all(game.root.join(game.bundles_prefix()))?;
        fs::write(&managers, &data)?;
        let entry = serde_json::json!({"remoteName":game.managers(),"fileSize":data.len(),
                                       "md5":sophon::file_md5_hash_str(&managers)?});
        fs::write(game.root.join("pkg_version"), entry.to_string())?;
        let dir = tmp.path().join("GenshinSSD/cn");
        fs::create_dir_all(dir.join("AssetBundles"))?;
        fs::write(dir.join("index.json"), r#"{"old":[0,0,null,0,0]}"#)?;
        fs::write(dir.join("AssetBundles/old"), "old")?;
        Ok((tmp, game, Cache::open(dir)?))
    }

    fn write(path: &Path, data: &str) -> Result<Fingerprint> {
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, data)?;
        Ok(Fingerprint {
            size: data.len() as u64,
            md5: sophon::file_md5_hash_str(path)?,
        })
    }

    #[test]
    fn mixed_inputs_verify_content_and_fallback_per_file() -> Result<()> {
        let (tmp, game, cache) = fixture()?;
        let prefix = game.bundles_prefix();
        let cached = tmp.path().join("GenshinSSD/cn/AssetBundles");
        let good = write(&cached.join("good"), "one")?;
        let mut changes = Changes::default();
        for name in ["good", "missing", "stale", "linked"] {
            changes
                .inputs
                .insert(format!("{prefix}{name}"), good.clone());
            if name != "good" {
                write(&game.root.join(&prefix).join(name), "one")?;
            }
        }
        fs::write(cached.join("stale"), "bad")?;
        std::os::unix::fs::symlink(cached.join("good"), cached.join("linked"))?;
        let stage = tmp.path().join("linux");
        assert_eq!(prepare_inputs(&game, &changes, &stage, Some(&cache))?, 1);
        for name in changes.inputs.keys() {
            assert_eq!(fs::read(stage.join(name))?, b"one");
        }
        fs::write(game.root.join(prefix).join("stale"), "bad")?;
        assert!(prepare_inputs(&game, &changes, &stage, Some(&cache)).is_err());
        Ok(())
    }

    #[test]
    fn publish_first_then_refresh_and_archive() -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        let (tmp, game, cache) = fixture()?;
        let stage = tmp.path().join("linux");
        let dir = tmp.path().join("GenshinSSD/cn");
        let mut changes = Changes::default();
        let name = game.bundles_prefix() + "blocks/new";
        let old = game.bundles_prefix() + "old";
        write(&game.root.join(&old), "old")?;
        changes.retired.insert(old.clone());
        let fp = write(&stage.join(&name), "new")?;
        changes.outputs.insert(name.clone(), fp.clone());
        let result = finish(&game, Version::new(7, 3, 0), &changes, &stage, Some(cache))?;
        assert!(result.contains("已刷新 1"));
        assert!(stage.join(&name).is_file());
        assert!(!game.root.join(old).exists());
        assert_eq!(fs::read(dir.join("retired/old"))?, b"old");
        let src = game.root.join(name);
        let dst = dir.join("AssetBundles/blocks/new");
        fp.verify(&src)?;
        fp.verify(&dst)?;
        let ns = |path: &Path| {
            let m = path.metadata().unwrap();
            m.mtime() * 1_000_000_000 + m.mtime_nsec()
        };
        let index: Value = serde_json::from_slice(&fs::read(dir.join("index.json"))?)?;
        assert_eq!(
            index,
            serde_json::json!({"blocks/new":[3,ns(&src),fp.md5,3,ns(&dst)]})
        );
        Ok(())
    }

    #[test]
    fn invalid_handoff_never_publishes_and_cache_failure_never_undoes_main() -> Result<()> {
        let (tmp, game, cache) = fixture()?;
        let dir = tmp.path().join("GenshinSSD/cn");
        let mut changes = Changes::default();
        let name = game.bundles_prefix() + "old";
        let stage = tmp.path().join("linux");
        let file = stage.join(&name);
        let live = game.root.join(&name);
        let version = Version::new(7, 3, 0);
        write(&live, "old")?;
        changes.outputs.insert(name, write(&file, "new")?);
        fs::write(&file, "bad")?;
        assert!(finish(&game, version, &changes, &stage, Some(cache)).is_err());
        assert_eq!(fs::read(&live)?, b"old");
        assert_eq!(fs::read(dir.join("AssetBundles/old"))?, b"old");
        fs::write(&file, "new")?;
        let cache = Cache::open(dir.clone())?;
        fs::rename(&dir, tmp.path().join("offline"))?;
        let status = finish(&game, version, &changes, &stage, Some(cache))?;
        assert!(status.contains("下次启动时重试"));
        assert_eq!(fs::read(live)?, b"new");
        Ok(())
    }
}
