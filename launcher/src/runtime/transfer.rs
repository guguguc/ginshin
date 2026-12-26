use super::*;
use rayon::prelude::*;
use reqwest::{
    StatusCode,
    blocking::Response,
    header::{ACCEPT_ENCODING, CONTENT_RANGE, RANGE},
};
use std::{
    io::{Seek, SeekFrom},
    sync::Mutex,
};
use tempfile::NamedTempFile;

const CHUNK: u64 = 8 << 20;
const WORKERS: usize = 4;

struct Meter<'a> {
    label: &'a str,
    progress: &'a Progress<'a>,
    size: u64,
    workers: usize,
    started: Instant,
    state: Mutex<(u64, Instant)>,
}
impl<'a> Meter<'a> {
    fn new(label: &'a str, progress: &'a Progress<'a>, size: u64, workers: usize) -> Self {
        let started = Instant::now();
        Self {
            label,
            progress,
            size,
            workers,
            started,
            state: Mutex::new((0, started)),
        }
    }
    fn advance(&self, n: u64) {
        let mut state = self.state.lock().unwrap();
        state.0 += n;
        if state.1.elapsed() < Duration::from_millis(200) && state.0 != self.size {
            return;
        }
        let mib = state.0 as f64 / 1048576.;
        let rate = mib / self.started.elapsed().as_secs_f64().max(0.001);
        let fraction = if self.size == 0 {
            0.
        } else {
            state.0 as f32 / self.size as f32
        };
        (self.progress)(
            format!(
                "下载 {} · {} 路 · {:.1} MiB · {:.1} MiB/s",
                self.label, self.workers, mib, rate
            ),
            fraction,
        );
        state.1 = Instant::now();
    }
}

fn range(c: &Client, url: &str, start: u64, end: u64) -> reqwest::Result<Response> {
    c.get(url)
        .header(ACCEPT_ENCODING, "identity")
        .header(RANGE, format!("bytes={start}-{end}"))
        .send()?
        .error_for_status()
}

fn piece(c: &Client, url: &str, tmp: &NamedTempFile, meter: &Meter<'_>, start: u64) -> Result<()> {
    let end = (start + CHUNK).min(meter.size) - 1;
    // reopen() gives each worker an independent seek position. A retry resumes
    // at the first unwritten byte, so the progress counter never double counts.
    let mut out = tmp.reopen()?;
    out.seek(SeekFrom::Start(start))?;
    let mut pos = start;
    let mut buf = vec![0; 256 << 10];
    for attempt in 0..3 {
        let mut response = match range(c, url, pos, end) {
            Ok(r) => r,
            Err(_) if attempt < 2 => continue,
            Err(e) => return Err(e.into()),
        };
        let expected = format!("bytes {pos}-{end}/{}", meter.size);
        ensure!(
            response.status() == StatusCode::PARTIAL_CONTENT
                && response
                    .headers()
                    .get(CONTENT_RANGE)
                    .is_some_and(|v| v == expected.as_str()),
            "服务器返回错误的分段位置"
        );
        while pos <= end {
            let len = buf.len().min((end - pos + 1) as usize);
            let n = match response.read(&mut buf[..len]) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            out.write_all(&buf[..n])?;
            pos += n as u64;
            meter.advance(n as u64);
        }
        if pos > end {
            return Ok(());
        }
    }
    bail!("分段下载中断")
}

fn parallel(
    c: &Client,
    mut probe: Response,
    tmp: &NamedTempFile,
    label: &str,
    progress: &Progress,
) -> Result<()> {
    let size = probe
        .headers()
        .get(CONTENT_RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes 0-0/"))
        .and_then(|s| s.parse::<u64>().ok())
        .context("服务器未提供分段大小")?;
    ensure!((2 * CHUNK..=4 << 30).contains(&size), "不使用分段下载");
    let mut byte = [0];
    probe.read_exact(&mut byte)?;
    // Reuse the CDN URL from the probe, avoiding a GitHub redirect per piece.
    let url = probe.url().clone();
    drop(probe);
    let count = size.div_ceil(CHUNK) as usize;
    let workers = count.min(WORKERS);
    let meter = Meter::new(label, progress, size, workers);
    rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .build()?
        .install(|| {
            (0..count)
                .into_par_iter()
                .try_for_each(|i| piece(c, url.as_str(), tmp, &meter, i as u64 * CHUNK))
        })
}

pub(super) fn fetch(
    c: &Client,
    url: &str,
    label: &str,
    tmp: &mut NamedTempFile,
    progress: &Progress,
) -> Result<()> {
    progress(format!("正在连接 {label}…"), 0.);
    let mut full = None;
    if label == "wine" {
        match range(c, url, 0, 0) {
            Ok(r) if r.status() == StatusCode::OK => full = Some(r),
            Ok(r) if r.status() == StatusCode::PARTIAL_CONTENT => {
                match parallel(c, r, tmp, label, progress) {
                    Ok(()) => return Ok(()),
                    Err(e) if e.downcast_ref::<std::io::Error>().is_some() => return Err(e),
                    Err(_) => {
                        progress("分段不可用，改为单连接下载…".into(), 0.);
                        tmp.as_file().set_len(0)?;
                        tmp.rewind()?;
                    }
                }
            }
            _ => {}
        }
    }
    let mut r = match full {
        Some(r) => r,
        None => c
            .get(url)
            .timeout(Duration::from_secs(1800))
            .send()?
            .error_for_status()?,
    };
    ensure!(r.status() == StatusCode::OK, "下载未返回完整文件");
    let meter = Meter::new(label, progress, r.content_length().unwrap_or(0), 1);
    let mut buf = vec![0; 256 << 10];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        tmp.write_all(&buf[..n])?;
        meter.advance(n as u64);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Downloads the macOS Wine release to a temporary file"]
    fn wine_release_parallel() -> Result<()> {
        let c = client_builder().http1_only().build()?;
        let a = mirror(true, false);
        let mut tmp = NamedTempFile::new()?;
        let messages = Mutex::new(Vec::new());
        fetch(&c, &a.url, "wine", &mut tmp, &|s, _| {
            messages.lock().unwrap().push(s)
        })?;
        let mut hash = Sha256::new();
        std::io::copy(&mut tmp.reopen()?, &mut hash)?;
        assert_eq!(format!("{:x}", hash.finalize()), a.sha);
        let messages = messages.into_inner().unwrap();
        println!("{:?}", messages.last());
        assert!(messages.last().unwrap().contains("4 路"));
        Ok(())
    }
    #[test]
    fn server_ignoring_ranges_reuses_full_response() -> Result<()> {
        use std::net::TcpListener;
        let socket = TcpListener::bind("127.0.0.1:0")?;
        let addr = socket.local_addr()?;
        let server = std::thread::spawn(move || -> Result<()> {
            let (mut stream, _) = socket.accept()?;
            let mut request = vec![];
            let mut buf = [0; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                let n = stream.read(&mut buf)?;
                ensure!(n > 0, "request truncated");
                request.extend_from_slice(&buf[..n]);
            }
            assert!(
                String::from_utf8_lossy(&request)
                    .to_lowercase()
                    .contains("range: bytes=0-0")
            );
            stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\ncomplete",
            )?;
            Ok(())
        });
        let mut tmp = NamedTempFile::new()?;
        fetch(
            &Client::builder().no_proxy().build()?,
            &format!("http://{addr}/wine"),
            "wine",
            &mut tmp,
            &|_, _| {},
        )?;
        server.join().unwrap()?;
        assert_eq!(fs::read(tmp.path())?, b"complete");
        Ok(())
    }
}
