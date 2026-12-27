//! In-app console. File reads run only while the console is visible; writing
//! the launcher's own journal is independent of the selected page.
use super::*;
use runtime::LogKind;
use std::{
    fs::File,
    io::{Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

fn open_log(region: Region) -> Result<File> {
    let path = LogKind::launcher_path(region);
    fs::create_dir_all(base())?;
    if let Ok(meta) = path.symlink_metadata() {
        ensure!(meta.is_file(), "启动器日志不是普通文件");
        if meta.len() > 4 << 20 {
            fs::rename(&path, path.with_extension("log.old"))?;
        }
    }
    Ok(File::options().create(true).append(true).open(&path)?)
}
fn write_line(file: &File, msg: &str) {
    let text = format!(
        "{}  {}\n",
        jiff::Zoned::now().strftime("%m-%d %H:%M:%S"),
        msg.replace(['\r', '\n'], " ")
    );
    let mut file = file;
    let _ = file.write_all(text.as_bytes());
}
pub(super) fn append(region: Region, msg: &str) {
    if let Ok(file) = open_log(region) {
        write_line(&file, msg);
    }
}

pub(super) struct Journal {
    file: Option<File>,
    last: Mutex<Option<Instant>>,
}
impl Journal {
    pub(super) fn start(cfg: &Config, action: &Action) -> Self {
        let log = Self {
            file: open_log(cfg.region).ok(),
            last: Mutex::new(None),
        };
        let label = match action {
            Action::Local => "检测游戏与运行环境",
            Action::Check => "检查游戏更新",
            Action::Update(_) => "更新游戏",
            Action::Init(_) => "初始化运行环境",
            Action::Delete(_) => "删除容器",
            Action::Sync => "同步 SSD 资源",
            Action::Play(_) => "准备启动游戏",
        };
        log.write(&format!("{} · {label}", cfg.region.title()));
        if matches!(action, Action::Local | Action::Play(_)) {
            log.write(&format!("游戏目录 · {}", cfg.game().display()));
            if cfg.ssd {
                log.write(&format!(
                    "{} SSD · {}",
                    if cfg.enhanced && !cfg!(windows) {
                        "增强"
                    } else {
                        "基础"
                    },
                    cfg.ssd_root.display()
                ));
            }
        }
        log
    }
    pub(super) fn write(&self, msg: &str) {
        if let Some(file) = self.file.as_ref() {
            write_line(file, msg);
        }
    }
    pub(super) fn progress(&self, msg: &str, fraction: f32) {
        // Parallel downloads can emit hundreds of updates per second.
        let Ok(mut last) = self.last.lock() else {
            return;
        };
        if fraction > 0.
            && fraction < 1.
            && last.is_some_and(|t| t.elapsed() < Duration::from_millis(500))
        {
            return;
        }
        *last = Some(Instant::now());
        self.write(msg);
    }
}

const LINES: usize = 2000;
const CHUNK: u64 = 64 << 10;
#[test]
fn pages_preserve_boundaries_and_partial_last_line() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let file = tmp.path().join("wine.log");
    let mut data = (0..4201)
        .map(|i| format!("{i:04}:warn: mixed 中文测试跨块日志内容\r\n"))
        .collect::<String>();
    for _ in 0..2 {
        fs::write(&file, &data)?;
        let newest = tail(&file, None)?;
        let middle = tail(&file, Some(newest.start))?;
        let oldest = tail(&file, Some(middle.start))?;
        assert_eq!(newest.text.lines().count(), LINES);
        assert_eq!(middle.text.lines().count(), LINES);
        assert_eq!(oldest.start, 0);
        assert_eq!(oldest.text + &middle.text + &newest.text, data);
        data.push_str("末行没有换行");
    }
    Ok(())
}
#[derive(Default, PartialEq)]
struct Snapshot {
    start: u64,
    end: u64,
    text: String,
}
fn tail(path: &Path, before: Option<u64>) -> Result<Snapshot> {
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Snapshot::default()),
        result => result?,
    };
    ensure!(meta.is_file(), "日志路径不是普通文件");
    let mut f = File::open(path)?;
    let end = before.unwrap_or(meta.len()).min(meta.len());
    let mut start = end;
    let mut remaining = LINES;
    let mut chunks = Vec::new();
    // Seek backwards to a line boundary. Keep memory bounded even if a
    // misbehaving runtime writes megabytes without a newline.
    while start > 0 && end - start < 4 << 20 {
        let len = start.min(CHUNK);
        start -= len;
        f.seek(SeekFrom::Start(start))?;
        let mut buf = vec![0; len as usize];
        f.read_exact(&mut buf)?;
        let mut skip = 0;
        for (i, &b) in buf.iter().enumerate().rev() {
            if b == b'\n' && start + i as u64 + 1 != end {
                remaining -= 1;
                if remaining == 0 {
                    skip = i + 1;
                    break;
                }
            }
        }
        start += skip as u64;
        chunks.push(buf.split_off(skip));
        if remaining == 0 {
            break;
        }
    }
    chunks.reverse();
    Ok(Snapshot {
        start,
        end,
        text: String::from_utf8_lossy(&chunks.concat()).into_owned(),
    })
}

#[derive(Default)]
pub(super) struct Console {
    single: Option<LogKind>,
    streams: Vec<Stream>,
    pub(super) paused: bool,
    issues: bool,
    roomy: bool,
    task: Option<gpui::Task<()>>,
}
impl Console {
    pub(super) fn stop(&mut self) {
        self.task = None;
    }
}
struct Stream {
    kind: LogKind,
    path: Option<PathBuf>,
    snapshot: Snapshot,
    history: Vec<u64>,
    scroll: gpui::ListState,
    rows: Arc<Vec<(String, usize, u8)>>,
}
impl Stream {
    fn rebuild(&mut self, issues: bool) {
        self.rows = Arc::new(
            groups(&self.snapshot.text, issues)
                .into_iter()
                .map(|(line, count, level)| (line.to_owned(), count, level))
                .collect(),
        );
        self.scroll.reset(self.rows.len());
        self.scroll.scroll_to_end();
    }
}
fn title(kind: LogKind) -> &'static str {
    match kind {
        LogKind::Launcher => "启动器",
        LogKind::Launch => {
            if cfg!(windows) {
                "游戏"
            } else {
                "Wine"
            }
        }
        LogKind::Dxgi => "DXGI",
        LogKind::D3d11 => "D3D11",
        LogKind::Setup => "初始化",
    }
}

fn severity(line: &str) -> u8 {
    let lower = line.to_ascii_lowercase();
    if ["err:", "error:", "error ·", "fatal:", "失败", "异常"]
        .iter()
        .any(|s| lower.contains(s))
    {
        2
    } else if ["warn:", "warning:", "警告", "不可用", "过期"]
        .iter()
        .any(|s| lower.contains(s))
    {
        1
    } else {
        0
    }
}
fn groups(text: &str, issues: bool) -> Vec<(&str, usize, u8)> {
    let mut rows: Vec<(&str, usize, u8)> = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        if let Some((prev, count, _)) = rows.last_mut()
            && *prev == line
        {
            *count += 1;
            continue;
        }
        let level = severity(line);
        if !issues || level > 0 {
            rows.push((line, 1, level));
        }
    }
    rows
}

impl Launcher {
    pub(super) fn follow_logs(&mut self, cx: &mut Cx<Self>) {
        self.logs.stop();
        let kinds = match self.logs.single {
            Some(kind) => vec![kind],
            None => vec![LogKind::Launcher, LogKind::Launch],
        };
        self.logs.streams = kinds
            .into_iter()
            .map(|kind| Stream {
                path: kind.path(&self.environments, self.cfg.region),
                kind,
                snapshot: Snapshot::default(),
                history: Vec::new(),
                rows: Arc::default(),
                scroll: gpui::ListState::new(0, gpui::ListAlignment::Top, px(120.)),
            })
            .collect();
        self.read_logs(cx);
    }
    fn read_logs(&mut self, cx: &mut Cx<Self>) {
        self.logs.stop();
        let paths: Vec<_> = self
            .logs
            .streams
            .iter()
            .map(|s| (s.path.clone(), s.history.last().copied()))
            .collect();
        let executor = cx.background_executor().clone();
        let once = self.logs.paused;
        self.logs.task = Some(cx.spawn(async move |this, cx| {
            loop {
                let sources = paths.clone();
                let snapshot = executor
                    .spawn(async move {
                        sources
                            .into_iter()
                            .map(|(p, before)| match p {
                                Some(path) => tail(&path, before).unwrap_or_else(|e| Snapshot {
                                    text: format!("读取日志失败 · {e}"),
                                    ..Default::default()
                                }),
                                None => Snapshot {
                                    text: "未选择运行环境".into(),
                                    ..Default::default()
                                },
                            })
                            .collect::<Vec<_>>()
                    })
                    .await;
                if this
                    .update(cx, |s, cx| {
                        let mut changed = false;
                        for (stream, data) in s.logs.streams.iter_mut().zip(snapshot) {
                            if stream.snapshot != data {
                                stream.snapshot = data;
                                stream.rebuild(s.logs.issues);
                                changed = true;
                            }
                        }
                        if changed {
                            cx.notify();
                        }
                    })
                    .is_err()
                    || once
                {
                    break;
                }
                executor.timer(Duration::from_millis(450)).await;
            }
        }));
        cx.notify();
    }

    fn log_stream(&self, stream: &Stream, cx: &mut Cx<Self>) -> gpui::Div {
        let kind = stream.kind;
        let first = kind == LogKind::Launcher;
        let color = if first { 0xbba5ff } else { 0x76d5ff };
        let rows = stream.rows.clone();
        let roomy = self.logs.roomy;
        let header = row()
            .gap_2()
            .px_4()
            .h(px(46.))
            .flex_shrink_0()
            .bg(rgba(0xffffff08))
            .child(div().size(px(8.)).rounded_full().bg(rgb(color)))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title(kind)),
            )
            .child(hint(format!("{} 行", stream.snapshot.text.lines().count())))
            .child(div().flex_1())
            .when(stream.snapshot.start > 0, |d| {
                d.child(log_button(
                    if first { "prev-l" } else { "prev-r" },
                    "更早",
                    false,
                    cx,
                    move |s, c| {
                        if let Some(v) = s.logs.streams.iter_mut().find(|v| v.kind == kind) {
                            v.history.push(v.snapshot.start);
                            s.logs.paused = true;
                            s.read_logs(c);
                        }
                    },
                ))
            })
            .when(!stream.history.is_empty(), |d| {
                d.child(log_button(
                    if first { "next-l" } else { "next-r" },
                    "较新",
                    false,
                    cx,
                    move |s, c| {
                        if let Some(v) = s.logs.streams.iter_mut().find(|v| v.kind == kind) {
                            v.history.pop();
                            s.read_logs(c);
                        }
                    },
                ))
            })
            .child(log_button(
                if first {
                    "copy-launcher"
                } else {
                    "copy-runtime"
                },
                "复制",
                false,
                cx,
                move |s, c| {
                    if let Some(stream) = s.logs.streams.iter().find(|v| v.kind == kind) {
                        let text = if s.logs.issues {
                            stream
                                .snapshot
                                .text
                                .lines()
                                .filter(|l| severity(l) > 0)
                                .collect::<Vec<_>>()
                                .join("\n")
                        } else {
                            stream.snapshot.text.clone()
                        };
                        c.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    }
                },
            ))
            .child(log_button(
                if first {
                    "locate-launcher"
                } else {
                    "locate-runtime"
                },
                "定位文件",
                false,
                cx,
                move |s, c| {
                    if let Some(path) = s
                        .logs
                        .streams
                        .iter()
                        .find(|v| v.kind == kind)
                        .and_then(|v| v.path.as_ref())
                    {
                        if path.is_file() {
                            c.reveal_path(path)
                        } else if let Some(dir) = path.parent() {
                            c.reveal_path(dir)
                        }
                    }
                },
            ));
        let body = column()
            .id(if first {
                "launcher-output"
            } else {
                "runtime-output"
            })
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .px_3()
            .py_2()
            .when(rows.is_empty(), |d| {
                d.child(
                    column()
                        .flex_1()
                        .justify_center()
                        .items_center()
                        .gap_2()
                        .child(div().text_2xl().text_color(rgb(color)).child("◇"))
                        .child(hint(if stream.snapshot.text.is_empty() {
                            "等待日志输出…"
                        } else {
                            "没有警告或错误"
                        })),
                )
            })
            .when(!rows.is_empty(), |d| {
                d.child(
                    gpui::list(stream.scroll.clone(), move |i, _, _| {
                        let Some((line, count, level)) = rows.get(i) else {
                            return div().into_any_element();
                        };
                        let tint = match *level {
                            2 => 0xff959f,
                            1 => 0xffcc83,
                            _ if line.contains(":fixme:") => 0x98a4bf,
                            _ => 0xd3dcf2,
                        };
                        let label = if *count > 1 {
                            format!("×{count}  {line}")
                        } else {
                            line.to_string()
                        };
                        div()
                            .w_full()
                            .flex_shrink_0()
                            .px_2()
                            .py(px(if roomy { 3. } else { 0. }))
                            .rounded_sm()
                            .text_size(px(12.))
                            .line_height(px(if roomy { 19. } else { 16. }))
                            .font_family(if cfg!(target_os = "macos") {
                                "Menlo"
                            } else if cfg!(windows) {
                                "Consolas"
                            } else {
                                "monospace"
                            })
                            .text_color(rgb(tint))
                            .when(*level > 0, |d| {
                                d.bg(rgba(if *level == 2 { 0xf156721a } else { 0xf9b96012 }))
                            })
                            .child(label)
                            .into_any_element()
                    })
                    .size_full(),
                )
            });
        column()
            .min_w_0()
            .min_h_0()
            .flex_1()
            .rounded(px(13.))
            .border_1()
            .border_color(rgba(0xffffff18))
            .bg(rgb(0x0b0e1b))
            .overflow_hidden()
            .child(header)
            .child(body)
            .when_some(stream.path.as_ref(), |d, p| {
                d.child(
                    hint(p.display().to_string())
                        .text_size(px(11.))
                        .px_4()
                        .py_2()
                        .truncate()
                        .bg(rgba(0xffffff06)),
                )
            })
    }

    pub(super) fn log_panel(&self, cx: &mut Cx<Self>) -> gpui::Div {
        let paused = self.logs.paused;
        let head = row()
            .gap_3()
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .child("运行日志"),
            )
            .child(hint(format!("原神  /  {}", self.cfg.region.title())))
            .child(div().flex_1())
            .child(
                row()
                    .gap_2()
                    .text_size(px(12.))
                    .text_color(rgb(if paused { 0xffce8f } else { 0x73e6c0 }))
                    .child(
                        div()
                            .size(px(7.))
                            .bg(rgb(if paused { 0xffce8f } else { 0x73e6c0 }))
                            .rounded_full(),
                    )
                    .child(if paused { "已暂停" } else { "实时跟随" }),
            )
            .child(log_button(
                "pause-log",
                if paused { "继续" } else { "暂停" },
                paused,
                cx,
                |s, c| {
                    s.logs.paused = !s.logs.paused;
                    if s.logs.paused {
                        s.logs.stop();
                        c.notify()
                    } else {
                        s.follow_logs(c)
                    }
                },
            ))
            .child(log_button("refresh-log", "刷新", false, cx, |s, c| {
                s.follow_logs(c)
            }))
            .child(button("close-logs", "×", false, cx, |s, c| {
                s.show(Page::Home, c)
            }));
        let mut tabs = row().gap_1();
        for (id, kind) in [
            ("both", None),
            ("launcher", Some(LogKind::Launcher)),
            ("wine", Some(LogKind::Launch)),
            ("dxgi", Some(LogKind::Dxgi)),
            ("d3d", Some(LogKind::D3d11)),
            ("boot", Some(LogKind::Setup)),
        ] {
            if cfg!(windows)
                && matches!(kind, Some(LogKind::Dxgi | LogKind::D3d11 | LogKind::Setup))
            {
                continue;
            }
            tabs = tabs.child(log_button(
                id,
                kind.map(title).unwrap_or("双栏"),
                self.logs.single == kind,
                cx,
                move |s, c| {
                    s.logs.single = kind;
                    s.follow_logs(c)
                },
            ));
        }
        tabs = tabs
            .child(div().flex_1())
            .child(log_button(
                "spacing",
                if self.logs.roomy { "宽松" } else { "紧凑" },
                false,
                cx,
                |s, c| {
                    s.logs.roomy = !s.logs.roomy;
                    for v in &s.logs.streams {
                        v.scroll.remeasure();
                        if !s.logs.paused {
                            v.scroll.scroll_to_end();
                        }
                    }
                    c.notify();
                },
            ))
            .child(log_button(
                "warnings",
                "仅警告与错误",
                self.logs.issues,
                cx,
                |s, c| {
                    s.logs.issues = !s.logs.issues;
                    for v in &mut s.logs.streams {
                        v.rebuild(s.logs.issues);
                    }
                    c.notify()
                },
            ));
        let content = div()
            .flex()
            .flex_1()
            .min_h_0()
            .gap_3()
            .children(self.logs.streams.iter().map(|v| self.log_stream(v, cx)));
        let foot = row()
            .gap_3()
            .child(hint("每页最多 2,000 行 · 重复行已折叠"))
            .child(div().flex_1())
            .child(hint(self.status.clone()).min_w_0().truncate())
            .when(
                !self.busy
                    && self.target.is_none()
                    && self.environments.current.is_some()
                    && self.cfg.game().join(self.cfg.region.exe()).is_file(),
                |d| {
                    d.child(button("launch-logs", "启动游戏", true, cx, |s, c| {
                        if let Some(root) = s.environments.root() {
                            s.run(Action::Play(root), c)
                        }
                    }))
                },
            );
        column()
            .absolute()
            .top(px(20.))
            .bottom(px(20.))
            .left(px(90.))
            .right(px(22.))
            .rounded(px(20.))
            .border_1()
            .border_color(rgba(0xffffff29))
            .bg(linear_gradient(
                130.,
                stop(rgb(0x211e39), 0.),
                stop(rgb(0x101422), 0.83),
            ))
            .shadow_lg()
            .p_5()
            .gap_3()
            .child(head)
            .child(tabs)
            .child(content)
            .child(foot)
    }
}

fn log_button(
    id: &'static str,
    label: &'static str,
    active: bool,
    cx: &mut Cx<Launcher>,
    click: impl Fn(&mut Launcher, &mut Cx<Launcher>) + 'static,
) -> impl IntoElement {
    row()
        .id(id)
        .px_3()
        .h(px(30.))
        .rounded_lg()
        .text_size(px(13.))
        .cursor_pointer()
        .bg(rgba(if active { 0x7757eaff } else { 0xffffff09 }))
        .text_color(rgb(if active { 0xffffff } else { 0xc4cbe2 }))
        .hover(|d| d.bg(rgba(0x9b86ff55)))
        .child(label)
        .on_click(cx.listener(move |s, _, _, c| click(s, c)))
}
