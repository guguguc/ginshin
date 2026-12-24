// SPDX-License-Identifier: GPL-3.0-or-later
//! Bounded, download-only measurement. Never opens a game installation.
use super::*;
use sophon::reqwest::{StatusCode, header::RANGE};
use std::os::unix::fs::MetadataExt;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

const MIB: u64 = 1024 * 1024;
const LIMIT: u64 = 1024 * MIB;

fn prepare_dir(dir: &Path) -> Result<()> {
    // Missing removable media must never redirect a benchmark to the root disk.
    // Only create the final directory, not a missing mount point.
    let exists = dir.try_exists()?;
    let base = if exists {
        dir
    } else {
        dir.parent().context("无效测速目录")?
    };
    let volume = base.metadata().context("未找到测速目录所在磁盘")?.dev();
    ensure!(
        base.canonicalize()? == base && volume != fs::metadata("/")?.dev(),
        "测速目录必须位于单独挂载的磁盘且不能经过符号链接：{}",
        dir.display()
    );
    if !exists {
        fs::create_dir(dir)?;
    }
    ensure!(
        dir.is_dir() && !dir.is_symlink() && dir.metadata()?.dev() == volume,
        "测速目录异常"
    );
    ensure!(
        fs2::available_space(dir)? > 2 * LIMIT,
        "测速盘可用空间需超过 2 GiB"
    );
    Ok(())
}

pub fn download(edition: GameEdition, workers: usize) -> Result<()> {
    let dir = configured_dir("GENSHIN_SPEED_DIR", "speed_dir")?;
    prepare_dir(&dir)?;
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .build()?;
    let server = edition.into();
    let branches = api::get_game_branches_info(&client, &server)
        .map_err(|_| anyhow::anyhow!("官方版本查询失败"))?;
    let main = branches
        .get_packages_by_id_or_biz(edition.game_id(), None, false)
        .max_by_key(|b| b.version())
        .context("没有正式版")?;
    let from = main
        .diff_tags
        .iter()
        .filter_map(Version::from_str)
        .max()
        .context("官方暂未提供可测速的增量包")?
        .to_string();
    let diffs = api::get_game_diffs_sophon_info(&client, main, &server)
        .map_err(|_| anyhow::anyhow!("官方增量清单查询失败"))?;
    let game = diffs.get_manifests_for("game").context("缺少游戏增量包")?;
    let manifest = api::get_patch_manifest(&client, game)
        .map_err(|_| anyhow::anyhow!("无法读取增量文件清单"))?;

    // Same CDN and Range requests as Sophon, but no assembly, preloading or
    // installation. Sample game data blocks, not voice or audio packages.
    let prefix = format!(
        "{}/StreamingAssets/AssetBundles/blocks/",
        edition.data_folder()
    );
    let mut jobs = Vec::new();
    let mut bytes = 0;
    for asset in manifest.patch_assets {
        if !asset.asset_name.starts_with(&prefix) || !asset.asset_name.ends_with(".blk") {
            continue;
        }
        let Some(chunk) = asset.asset_patch_chunks.get(&from) else {
            continue;
        };
        let mut left = chunk.patch_length.min(LIMIT - bytes);
        let mut start = chunk.patch_offset;
        while left != 0 {
            let size = left.min(8 * MIB);
            let end = start.checked_add(size).context("增量清单偏移无效")?;
            ensure!(end <= chunk.patch_size, "增量清单范围无效");
            jobs.push((
                game.diff_download.download_url(&chunk.patch_name),
                start,
                end,
            ));
            bytes += size;
            left -= size;
            start = end;
        }
        if bytes == LIMIT {
            break;
        }
    }
    ensure!(bytes > 0, "此版本没有可用的游戏数据块");
    let name = if edition == GameEdition::China {
        "国服"
    } else {
        "国际服"
    };
    println!(
        "{name} · {from} → {} · {workers} 并发 · {:.1} MiB · {}",
        main.tag,
        bytes as f64 / MIB as f64,
        dir.display()
    );
    let next = AtomicUsize::new(0);
    let written = AtomicU64::new(0);
    let last = AtomicU64::new(0);
    let started = Instant::now();
    std::thread::scope(|scope| -> Result<()> {
        let mut threads = Vec::new();
        for _ in 0..workers {
            threads.push(scope.spawn(|| -> Result<()> {
                // Anonymous files: never overwrite an existing path, even on Ctrl+C.
                let mut file = tempfile::tempfile_in(&dir)?;
                while let Some((url, start, end)) = jobs.get(next.fetch_add(1, Relaxed)) {
                    let mut response = client
                        .get(url)
                        .header(RANGE, format!("bytes={start}-{}", end - 1))
                        .send()
                        .map_err(|_| anyhow::anyhow!("测速连接失败，请检查网络"))?;
                    ensure!(
                        response.status() == StatusCode::PARTIAL_CONTENT,
                        "CDN 未返回分段数据（{}）",
                        response.status()
                    );
                    let size = end - start;
                    let count = io::copy(&mut io::Read::take(&mut response, size), &mut file)?;
                    ensure!(count == size, "下载数据不完整");
                    let total = written.fetch_add(size, Relaxed) + size;
                    let elapsed = started.elapsed();
                    if last.fetch_max(elapsed.as_secs(), Relaxed) < elapsed.as_secs() {
                        println!(
                            "{:5.1}%  {:.1} MiB  平均 {:.1} MiB/s",
                            total as f64 * 100. / bytes as f64,
                            total as f64 / MIB as f64,
                            total as f64 / MIB as f64 / elapsed.as_secs_f64()
                        );
                    }
                }
                file.sync_all()?;
                Ok(())
            }));
        }
        for worker in threads {
            worker
                .join()
                .map_err(|_| anyhow::anyhow!("测速线程异常"))??;
        }
        Ok(())
    })?;
    let seconds = started.elapsed().as_secs_f64();
    ensure!(written.load(Relaxed) == bytes, "测速样本不完整");
    println!(
        "{name} 完成 · {seconds:.2} 秒 · 含磁盘写入平均 {:.2} MiB/s · 临时文件已释放",
        bytes as f64 / MIB as f64 / seconds
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_root_missing_mount_and_redirected_speed_dir() -> Result<()> {
        assert!(prepare_dir(Path::new("/")).is_err());
        let tmp = tempfile::tempdir()?;
        let missing = tmp.path().join("missing");
        assert!(prepare_dir(&missing.join("test")).is_err());
        assert!(!missing.exists());
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(tmp.path(), &link)?;
        assert!(prepare_dir(&link.join("test")).is_err());
        assert!(!tmp.path().join("test").exists());
        Ok(())
    }
}
