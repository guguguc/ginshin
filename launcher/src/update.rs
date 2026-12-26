// SPDX-License-Identifier: GPL-3.0-or-later
//! Same edition, version and installed-voice policy as aagl-update. Fetch
//! changed assets via Sophon chunks, so no platform-specific hpatchz is needed.
use super::*;
use md5::{Digest, Md5};
use prost::Message;
use rayon::prelude::*;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Seek, SeekFrom, Write},
    sync::Mutex,
};

const UPDATE_WORKERS: usize = 8;

#[derive(Deserialize)]
pub struct Entry {
    #[serde(rename = "remoteName")]
    pub name: String,
    #[serde(rename = "fileSize")]
    pub size: u64,
    pub md5: String,
}
pub fn entries(path: &Path) -> Result<Vec<Entry>> {
    fs::read_to_string(path)
        .with_context(|| format!("无法读取 {}", path.display()))?
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| Ok(serde_json::from_str(l)?))
        .collect()
}
pub fn hash(path: &Path) -> Result<String> {
    let mut h = Md5::new();
    std::io::copy(&mut File::open(path)?, &mut h)?;
    Ok(format!("{:x}", h.finalize()))
}
fn md5(data: &[u8]) -> String {
    format!("{:x}", Md5::digest(data))
}
fn version(s: &str) -> Result<[u32; 3]> {
    s.split('.')
        .map(str::parse)
        .collect::<Result<Vec<_>, _>>()?
        .try_into()
        .ok()
        .context("无效版本号")
}
fn local(root: &Path, region: Region) -> Result<String> {
    let name = format!("{}/globalgamemanagers", region.data());
    let file = root.join(&name);
    let record = entries(&root.join("pkg_version"))?
        .into_iter()
        .find(|e| e.name == name)
        .context("缺少本服版本记录")?;
    ensure!(
        file.metadata()?.len() == record.size && hash(&file)?.eq_ignore_ascii_case(&record.md5),
        "本地游戏版本校验失败"
    );
    let mut b = [0; 10000];
    let mut f = File::open(file)?;
    f.seek(SeekFrom::Start(4000))?;
    f.read_exact(&mut b)?;
    b.split(|v| *v == 0)
        .skip(1)
        .find_map(|s| {
            let (v, _) = s.split_at(s.iter().position(|v| *v == b'_')?);
            let v = std::str::from_utf8(v).ok()?;
            version(v).ok().map(|_| v.to_string())
        })
        .context("无法识别本地版本")
}
fn str_field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .with_context(|| format!("官方接口缺少 {key}"))
}
fn branch(c: &Client, r: Region) -> Result<Value> {
    let (host, id, game) = match r {
        Region::Cn => ("hyp-api.mihoyo.com", "jGHBHlcOq1", "1Z8W5NHUQb"),
        Region::Global => ("sg-hyp-api.hoyoverse.com", "VYTpXlbWo8", "gopR6Cufr3"),
    };
    let v: Value = c
        .get(format!(
            "https://{host}/hyp/hyp-connect/api/getGameBranches?launcher_id={id}"
        ))
        .send()?
        .error_for_status()?
        .json()?;
    v["data"]["game_branches"]
        .as_array()
        .context("版本服务不可用")?
        .iter()
        .filter(|g| g["game"]["id"] == game)
        .map(|g| g["main"].clone())
        .max_by_key(|m| version(m["tag"].as_str().unwrap_or_default()).ok())
        .context("未找到本服正式版")
}
fn packages(c: &Client, r: Region, m: &Value) -> Result<Vec<Value>> {
    let host = if r == Region::Cn {
        "api-takumi.mihoyo.com"
    } else {
        "sg-public-api.hoyoverse.com"
    };
    let mut params = vec![];
    for k in ["branch", "password", "package_id", "tag"] {
        params.push((k, str_field(m, k)?));
    }
    let v: Value = c
        .get(format!(
            "https://{host}/downloader/sophon_chunk/api/getBuild"
        ))
        .query(&params)
        .send()?
        .error_for_status()?
        .json()?;
    ensure!(v["data"]["tag"] == m["tag"], "更新版本已变化");
    Ok(v["data"]["manifests"]
        .as_array()
        .context("缺少资源列表")?
        .clone())
}
#[derive(Clone, Message)]
struct Manifest {
    #[prost(message, repeated, tag = "1")]
    files: Vec<Asset>,
}
#[derive(Clone, Message)]
struct Asset {
    #[prost(string, tag = "1")]
    name: String,
    #[prost(message, repeated, tag = "2")]
    chunks: Vec<Chunk>,
    #[prost(uint32, tag = "3")]
    kind: u32,
    #[prost(uint64, tag = "4")]
    size: u64,
    #[prost(string, tag = "5")]
    checksum: String,
}
#[derive(Clone, Message)]
struct Chunk {
    #[prost(string, tag = "1")]
    id: String,
    #[prost(string, tag = "2")]
    checksum: String,
    #[prost(uint64, tag = "3")]
    offset: u64,
    #[prost(uint64, tag = "4")]
    compressed: u64,
    #[prost(uint64, tag = "5")]
    size: u64,
}
fn fetch(
    c: &Client,
    prefix: &str,
    id: &str,
    compressed: u64,
    size: u64,
    sum: &str,
) -> Result<Vec<u8>> {
    ensure!(
        size <= 256 << 20
            && compressed <= 256 << 20
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        "异常分块信息"
    );
    let mut last = None;
    for _ in 0..3 {
        let attempt = (|| -> Result<Vec<u8>> {
            let response = c.get(format!("{prefix}/{id}")).send()?.error_for_status()?;
            let mut data = Vec::new();
            response.take(compressed + 1).read_to_end(&mut data)?;
            ensure!(data.len() as u64 == compressed, "下载不完整");
            let bytes = zstd::bulk::decompress(&data, size as usize)?;
            ensure!(
                bytes.len() as u64 == size && md5(&bytes).eq_ignore_ascii_case(sum),
                "分块校验失败"
            );
            Ok(bytes)
        })();
        match attempt {
            Ok(bytes) => return Ok(bytes),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap())
}
fn manifest(c: &Client, p: &Value) -> Result<Manifest> {
    let m = &p["manifest"];
    let raw = fetch(
        c,
        str_field(&p["manifest_download"], "url_prefix")?,
        str_field(m, "id")?,
        str_field(m, "compressed_size")?.parse()?,
        str_field(m, "uncompressed_size")?.parse()?,
        str_field(m, "checksum")?,
    )?;
    Ok(Manifest::decode(raw.as_slice())?)
}
fn reconstruct(
    c: &Client,
    a: &Asset,
    prefix: &str,
    old: &Path,
    dest: &Path,
    report: &(dyn Fn(u64) + Sync),
) -> Result<()> {
    // Validate the complete layout before allowing out-of-order writes.
    let mut offset = 0;
    for chunk in &a.chunks {
        ensure!(
            chunk.offset == offset && chunk.size <= 256 << 20 && chunk.size <= a.size - offset,
            "异常分块位置"
        );
        offset += chunk.size;
    }
    ensure!(offset == a.size, "分块总长度不匹配：{}", a.name);
    fs::create_dir_all(dest.parent().unwrap())?;
    let out = Mutex::new(File::create_new(dest)?);
    let source = File::open(old).ok().map(Mutex::new);

    // Nested Rayon iterators share the update pool. Lock only the seek + I/O
    // pair for each file cursor, never the network, decompression or hashing.
    a.chunks.par_iter().try_for_each(|chunk| -> Result<()> {
        let reused = source.as_ref().and_then(|source| {
            let mut buf = vec![0; chunk.size as usize];
            {
                let mut f = source.lock().unwrap();
                f.seek(SeekFrom::Start(chunk.offset)).ok()?;
                f.read_exact(&mut buf).ok()?;
            }
            md5(&buf)
                .eq_ignore_ascii_case(&chunk.checksum)
                .then_some(buf)
        });
        let buf = match reused {
            Some(buf) => buf,
            None => fetch(
                c,
                prefix,
                &chunk.id,
                chunk.compressed,
                chunk.size,
                &chunk.checksum,
            )?,
        };
        {
            let mut f = out.lock().unwrap();
            f.seek(SeekFrom::Start(chunk.offset))?;
            f.write_all(&buf)?;
        }
        report(chunk.size);
        Ok(())
    })?;
    out.into_inner().unwrap().sync_data()?;
    ensure!(
        hash(dest)?.eq_ignore_ascii_case(&a.checksum),
        "资源校验失败：{}",
        a.name
    );
    Ok(())
}
fn apply(cfg: &Config, c: &Client, m: &Value, current: &str, progress: &Progress) -> Result<()> {
    let root = cfg.game();
    ensure!(!root.is_symlink(), "请使用实际安装目录");
    let packages = packages(c, cfg.region, m)?;
    let mut wanted = vec![("game", String::from("pkg_version"))];
    for (locale, field) in [
        ("Chinese", "zh-cn"),
        ("Japanese", "ja-jp"),
        ("English", "en-us"),
        ("Korean", "ko-kr"),
    ] {
        let marker = format!("Audio_{locale}_pkg_version");
        let folder = root
            .join(cfg.region.data())
            .join("StreamingAssets/AudioAssets")
            .join(locale);
        if root.join(&marker).is_file() {
            ensure!(folder.is_dir(), "缺少 {locale} 语音目录");
            wanted.push((field, marker))
        } else if folder.is_dir() {
            ensure!(
                fs::read_dir(folder)?.next().is_none(),
                "缺少 {locale} 语音清单"
            );
        }
    }
    let mut outputs = BTreeMap::new();
    let mut retired = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut total = 0u64;
    for (field, marker) in wanted {
        progress(format!("正在读取更新清单 · {field}"), 0.);
        let package = packages
            .iter()
            .find(|p| p["matching_field"] == field)
            .context("缺少本服资源包")?;
        let url = str_field(&package["chunk_download"], "url_prefix")?;
        let mut old: BTreeMap<_, _> = entries(&root.join(&marker))?
            .into_iter()
            .map(|e| (e.name.clone(), e))
            .collect();
        for a in manifest(c, package)?.files {
            if a.kind == 64 {
                continue;
            }
            ensure!(
                a.kind == 0 && seen.insert(a.name.to_lowercase()),
                "重复或异常的资源：{}",
                a.name
            );
            transaction::validate(root, &a.name)?;
            let unchanged = old.remove(&a.name).is_some_and(|e| {
                e.md5.eq_ignore_ascii_case(&a.checksum)
                    && e.size == a.size
                    && root
                        .join(&a.name)
                        .metadata()
                        .is_ok_and(|v| v.len() == e.size)
            }) && a.name != format!("{}/globalgamemanagers", cfg.region.data())
                && a.name != marker;
            if !unchanged {
                total = total.checked_add(a.size).context("资源大小超限")?;
                outputs.insert(a.name.clone(), (a, url.to_owned()));
            }
        }
        ensure!(outputs.contains_key(&marker), "缺少新清单 {marker}");
        for (name, e) in old {
            transaction::validate(root, &name)?;
            let path = root.join(&name);
            if path.is_file() && hash(&path)?.eq_ignore_ascii_case(&e.md5) {
                retired.insert(name);
            }
        }
    }
    retired.retain(|s| !seen.contains(&s.to_lowercase()));
    ensure!(
        fs2::available_space(root)? >= total.saturating_add(2 << 30),
        "游戏盘暂存需要 {:.1} GiB 可用空间",
        total as f64 / 1073741824. + 2.
    );
    let stage = tempfile::Builder::new()
        .prefix(".genshin-stage-")
        .tempdir_in(root)?;
    let done = Mutex::new(0u64);
    let permille = |n: u64| n.saturating_mul(1000) / total.max(1);
    progress(format!("下载与合成 · 最多 {UPDATE_WORKERS} 路"), 0.);
    rayon::ThreadPoolBuilder::new()
        .num_threads(UPDATE_WORKERS)
        .build()?
        .install(|| {
            outputs.par_iter().try_for_each(|(name, (a, url))| {
                reconstruct(
                    c,
                    a,
                    url,
                    &root.join(name),
                    &stage.path().join(name),
                    &|bytes| {
                        let mut n = done.lock().unwrap();
                        let previous = permille(*n);
                        *n += bytes;
                        let pct = permille(*n);
                        if pct > previous {
                            progress(
                                format!(
                                    "下载与合成 · 最多 {UPDATE_WORKERS} 路 · {:.1} / {:.1} GiB",
                                    *n as f64 / 1073741824.,
                                    total as f64 / 1073741824.
                                ),
                                pct as f32 / 1000.,
                            )
                        }
                    },
                )
                .with_context(|| format!("更新 {name}"))
            })
        })?;
    ensure!(
        local(stage.path(), cfg.region)? == str_field(m, "tag")?
            && local(root, cfg.region)? == current,
        "版本不一致，已停止替换"
    );
    progress("正在提交已校验的资源，请保持窗口打开".into(), 1.);
    let backup = tempfile::Builder::new()
        .prefix(".genshin-backup-")
        .tempdir_in(root)?;
    transaction::publish(root, stage.path(), backup, &outputs, &retired)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parallel_reuse_and_layout_validation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let old = dir.path().join("old");
        let dst = dir.path().join("reconstructed");
        let mut data = Vec::new();
        let mut a = Asset::default();
        for i in 1..=64u8 {
            let bytes = vec![i; 1024 + i as usize];
            a.chunks.push(Chunk {
                offset: data.len() as u64,
                size: bytes.len() as u64,
                checksum: md5(&bytes),
                ..Default::default()
            });
            data.extend_from_slice(&bytes);
        }
        a.size = data.len() as u64;
        a.checksum = md5(&data);
        fs::write(&old, &data)?;
        let c = client()?;
        let done = Mutex::new(0u64);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(UPDATE_WORKERS)
            .build()?;
        pool.install(|| reconstruct(&c, &a, "", &old, &dst, &|n| *done.lock().unwrap() += n))?;
        assert_eq!(done.into_inner().unwrap(), a.size);
        assert_eq!(fs::read(dst)?, data);

        let bad = dir.path().join("overlap");
        a.chunks[1].offset -= 1;
        assert!(reconstruct(&c, &a, "", &old, &bad, &|_| panic!()).is_err());
        assert!(!bad.exists());
        Ok(())
    }

    #[test]
    #[ignore = "network benchmark: downloads one global asset six times into temporary storage"]
    fn compare_chunk_concurrency() -> Result<()> {
        let c = client()?;
        let m = branch(&c, Region::Global)?;
        let packages = packages(&c, Region::Global, &m)?;
        let package = packages
            .iter()
            .find(|p| p["matching_field"] == "game")
            .context("game")?;
        let url = str_field(&package["chunk_download"], "url_prefix")?;
        println!(
            "Global CDN: {}",
            reqwest::Url::parse(url)?.host_str().unwrap_or_default()
        );
        let a = manifest(&c, package)?
            .files
            .into_iter()
            .filter(|a| {
                a.name.starts_with("GenshinImpact_Data/")
                    && a.name.ends_with(".blk")
                    && a.size <= 160 << 20
                    && a.chunks.len() >= 40
            })
            .min_by_key(|a| a.size.abs_diff(128 << 20))
            .context("no suitable asset")?;
        let wire = a.chunks.iter().map(|ch| ch.compressed).sum::<u64>();
        println!(
            "{} {} size={} compressed={} chunks={} md5={}",
            m["tag"],
            a.name,
            a.size,
            wire,
            a.chunks.len(),
            a.checksum
        );
        for threads in [1, 4, 8, 8, 4, 1] {
            let stage = tempfile::tempdir()?;
            let dst = stage.path().join("asset.blk");
            let c = client()?;
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()?;
            let start = std::time::Instant::now();
            pool.install(|| reconstruct(&c, &a, url, &stage.path().join("absent"), &dst, &|_| {}))?;
            let seconds = start.elapsed().as_secs_f64();
            println!(
                "{threads} workers: {seconds:.3}s {:.2} MiB/s verified",
                wire as f64 / 1048576. / seconds
            );
        }
        Ok(())
    }
    #[test]
    fn rollback_after_missing_output() -> Result<()> {
        let root = tempfile::tempdir()?;
        let stage = tempfile::tempdir_in(root.path())?;
        for n in ["a", "b"] {
            fs::write(root.path().join(n), "original")?;
        }
        fs::write(stage.path().join("a"), "new")?;
        let outputs = BTreeMap::from([("a".to_owned(), ()), ("b".to_owned(), ())]);
        assert!(
            transaction::publish(
                root.path(),
                stage.path(),
                tempfile::tempdir_in(root.path())?,
                &outputs,
                &BTreeSet::new()
            )
            .is_err()
        );
        for n in ["a", "b"] {
            assert_eq!(fs::read_to_string(root.path().join(n))?, "original");
        }
        Ok(())
    }
    #[test]
    #[ignore = "official CDN: downloads manifest and reconstructs only metadata in a temporary directory"]
    fn official_chunk_roundtrip() -> Result<()> {
        let c = client()?;
        let r = Region::Cn;
        let m = branch(&c, r)?;
        let packages = packages(&c, r, &m)?;
        let stage = tempfile::tempdir()?;
        let old = tempfile::tempdir()?;
        for (key, name) in [
            ("game", "pkg_version"),
            ("game", "YuanShen_Data/globalgamemanagers"),
            ("zh-cn", "Audio_Chinese_pkg_version"),
        ] {
            let p = packages
                .iter()
                .find(|p| p["matching_field"] == key)
                .unwrap();
            let url = str_field(&p["chunk_download"], "url_prefix")?;
            let a = manifest(&c, p)?
                .files
                .into_iter()
                .find(|a| a.name == name)
                .unwrap();
            let dst = stage.path().join(name);
            reconstruct(&c, &a, url, &old.path().join(name), &dst, &|_| {})?;
            let copy = old.path().join(name);
            reconstruct(&c, &a, "https://invalid.invalid", &dst, &copy, &|_| {})?;
            assert_eq!(hash(&copy)?, hash(&dst)?);
        }
        assert_eq!(local(stage.path(), r)?, m["tag"]);
        Ok(())
    }
}
pub fn run(cfg: &Config, action: Action, progress: &Progress) -> Result<Outcome> {
    let current = local(cfg.game(), cfg.region)?;
    let mut out = Outcome {
        message: format!("本地版本 {current}"),
        version: Some(current.clone()),
        target: None,
    };
    if matches!(action, Action::Local) {
        return Ok(out);
    }
    progress("正在查询官方版本…".into(), 0.);
    let c = client()?;
    let m = branch(&c, cfg.region)?;
    let target = str_field(&m, "tag")?;
    ensure!(
        version(target)? >= version(&current)?,
        "本地版本较新，不执行降级"
    );
    if target == current {
        out.message = format!("{current} 已是最新版本");
    } else if let Action::Update(expected) = action {
        ensure!(expected == target, "目标版本已变化，请重新检查");
        apply(cfg, &c, &m, &current, progress)?;
        out.message = format!("游戏已更新至 {target}");
        if cfg.ssd {
            match cache::sync(cfg, progress).and_then(|_| {
                if cfg.enhanced && !cfg!(windows) {
                    cache::enhanced::prepare(cfg, cache::writable(&cfg.ssd_root)?, progress)?;
                }
                Ok(())
            }) {
                Ok(_) => out.message.push_str(" · SSD 缓存已就绪"),
                Err(e) => out
                    .message
                    .push_str(&format!(" · SSD 未同步：{e}，启动时将重试")),
            }
        }
        out.version = Some(target.into());
    } else {
        out.target = Some(target.into());
        out.message = format!("发现新版本 · {current} → {target}");
    }
    Ok(out)
}
