// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared by the standalone Sophon patcher and the GPUI chunk updater.
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};
use tempfile::TempDir;

pub fn validate(root: &Path, name: &str) -> Result<()> {
    let mut path = root.to_owned();
    ensure!(!name.contains(['\\', ':', '\0']), "无效资源路径");
    for part in name.split('/') {
        ensure!(
            !part.is_empty() && !part.ends_with(['.', ' ']),
            "无效路径：{name}"
        );
        path.push(part);
        ensure!(!path.is_symlink(), "拒绝符号链接：{}", path.display());
        #[cfg(windows)]
        if let Ok(meta) = path.symlink_metadata() {
            use std::os::windows::fs::MetadataExt;
            ensure!(meta.file_attributes() & 0x400 == 0, "拒绝重解析点：{name}");
        }
    }
    ensure!(
        !path.try_exists()? || path.is_file(),
        "不是普通文件：{name}"
    );
    Ok(())
}

fn move_file(src: &Path, dest: &Path) -> io::Result<()> {
    fs::create_dir_all(dest.parent().unwrap())?;
    fs::rename(src, dest)
}

// Renames stay on the original volume. Keep the recovery directory if rollback fails.
pub fn publish<T>(
    root: &Path,
    stage: &Path,
    backup: TempDir,
    outputs: &BTreeMap<String, T>,
    retired: &BTreeSet<String>,
) -> Result<()> {
    let mut moves = Vec::new();
    let mut transfer = |src: PathBuf, dst: PathBuf| -> Result<()> {
        move_file(&src, &dst).with_context(|| format!("替换失败：{}", dst.display()))?;
        moves.push((src, dst));
        Ok(())
    };
    let result = (|| -> Result<()> {
        let obsolete = retired.iter().filter(|n| !outputs.contains_key(*n));
        for name in outputs.keys().chain(obsolete) {
            validate(root, name)?;
            let live = root.join(name);
            if live.try_exists()? {
                transfer(live.clone(), backup.path().join(name))?;
            }
            if outputs.contains_key(name) {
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
