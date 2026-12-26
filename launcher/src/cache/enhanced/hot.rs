//! A dirty marker is published before Wine starts. Compare both sides to the
//! last clean index; retries after a crash also accept already committed files.
use super::*;
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize)]
struct Session {
    source: PathBuf,
    baseline: Index,
}

fn journal(cfg: &Config) -> PathBuf {
    directory(cfg).join("pending.json")
}
pub(super) fn pending(cfg: &Config) -> Result<bool> {
    if !cfg.ssd_root.is_dir() {
        return Ok(false);
    }
    ensure!(!cfg.ssd_root.is_symlink(), "SSD 路径异常");
    transaction::validate(
        &cfg.ssd_root,
        &format!("{ROOT}/{}/pending.json", cfg.region.key()),
    )?;
    Ok(journal(cfg).try_exists()?)
}
pub(super) fn begin(cfg: &Config) -> Result<()> {
    ensure!(!pending(cfg)?, "上次游戏仍有待处理的热更新");
    let prefix = blocks(cfg) + "/";
    let baseline: Index = load(cfg)?
        .files
        .into_iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .collect();
    let live = inventory(&directory(cfg).join("blocks"))?;
    ensure!(
        live.len() == baseline.len()
            && live.iter().all(|(n, v)| block(n)
                && baseline
                    .get(&format!("{prefix}{n}"))
                    .is_some_and(|r| (r.3, r.4) == *v)),
        "SSD 热更新目录含未知文件"
    );
    atomic_json(
        &journal(cfg),
        &Session {
            source: cfg.game().canonicalize()?,
            baseline,
        },
    )
}

fn digest(
    path: &Path,
    stamp: Option<&(u64, u64)>,
    prior: Option<&Record>,
) -> Result<Option<String>> {
    let Some(stamp) = stamp else { return Ok(None) };
    if let Some(r) = prior
        && *stamp == (r.3, r.4)
    {
        return Ok(r.2.clone());
    }
    Ok(Some(update::hash(path)?))
}

pub fn recover(cfg: &Config, progress: &Progress) -> Result<()> {
    if !pending(cfg)? {
        return Ok(());
    }
    ensure!(
        writable(&cfg.ssd_root)?,
        "SSD 只读，请恢复读写后再同步上次热更新"
    );
    let prefix = blocks(cfg) + "/";
    let original = cfg.game().join(blocks(cfg));
    let cache = directory(cfg).join("blocks");
    let Session { source, baseline } = serde_json::from_slice(&fs::read(journal(cfg))?)?;
    ensure!(
        cfg.game().canonicalize()? == source,
        "热更新属于另一安装，请先在原路径恢复：{}",
        source.display()
    );
    let mut book = load(cfg)?;
    ensure!(
        baseline
            .iter()
            .all(|(n, r)| n.strip_prefix(&prefix).is_some_and(block)
                && r.2.as_deref().is_some_and(valid_hash)),
        "热更新恢复记录无效"
    );
    let src = inventory(&original)?;
    let dst = inventory(&cache)?;
    let names: BTreeSet<&str> = baseline
        .keys()
        .map(|n| &n[prefix.len()..])
        .chain(dst.keys().map(String::as_str))
        .collect();
    let mut outputs = BTreeMap::new();
    let mut retired = BTreeSet::new();
    let mut changed = BTreeMap::new();
    progress("检查游戏写入的热更新…".into(), 0.);
    for n in names {
        ensure!(block(n), "热更新含临时或未知文件，已保留：{n}");
        let name = format!("{prefix}{n}");
        transaction::validate(cfg.game(), &name)?;
        let old = baseline.get(&name);
        let before = old.and_then(|r| r.2.clone());
        let after = digest(&cache.join(n), dst.get(n), old)?;
        if after == before {
            continue;
        }
        // Only changed SSD files need a source read. Confirm the content even
        // on coarse-timestamp exFAT before replacing or deleting an original.
        let local = if src.contains_key(n) {
            Some(update::hash(&original.join(n))?)
        } else {
            None
        };
        ensure!(
            local == before || local == after,
            "热更新冲突，双份文件已保留：{n}"
        );
        if after != local {
            if let Some(sum) = &after {
                outputs.insert(n.to_owned(), sum.clone());
            } else {
                retired.insert(n.to_owned());
            }
        }
        changed.insert(n.to_owned(), after);
    }
    if !outputs.is_empty() || !retired.is_empty() {
        let total = outputs.keys().map(|k| dst[k].0).sum::<u64>();
        ensure!(
            fs2::available_space(&original)? > total + (64 << 20),
            "原盘空间不足，热更新保留在 SSD"
        );
        let stage = tempfile::tempdir_in(cfg.game())?;
        let backup = tempfile::tempdir_in(cfg.game())?;
        let mut meter = Meter::new(cfg, total, progress);
        for (n, sum) in &outputs {
            meter.copy(&cache.join(n), &stage.path().join(n), dst[n].0, sum, true)?;
        }
        ensure!(
            inventory(&original)? == src && inventory(&cache)? == dst,
            "回写过程中热更新已变化"
        );
        transaction::publish(&original, stage.path(), backup, &outputs, &retired)?;
    }
    for (n, hash) in changed {
        let key = format!("{prefix}{n}");
        if let Some(hash) = hash {
            let (size, time) = stat(&original.join(&n))?;
            let (s, t) = dst[&n];
            book.files.insert(key, (size, time, Some(hash), s, t));
        } else {
            book.files.remove(&key);
        }
    }
    if book != load(cfg)? {
        atomic_json(&index(cfg), &book)?;
    }
    fs::remove_file(journal(cfg))?;
    Ok(())
}
