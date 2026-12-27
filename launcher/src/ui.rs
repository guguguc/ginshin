use super::{Action, Config, Outcome, Region, base, client, execute, fs, runtime};
use anyhow::{Context, Result, ensure};
use gpui::{
    App, Bounds, Context as Cx, FontWeight, Image, ImageFormat, ObjectFit, PathPromptOptions,
    SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions, div, img,
    linear_color_stop as stop, linear_gradient, prelude::*, px, relative, rgb, rgba, size,
};
use runtime::inject::{DllValidation, Operation};
use runtime::session::{self, State, Stop};
mod logs;
use std::sync::mpsc::{self, Sender};
use std::{
    io::{Read, Write},
    sync::Arc,
};

fn art(bytes: Vec<u8>) -> Option<Arc<Image>> {
    let format = if bytes.starts_with(b"RIFF") {
        ImageFormat::Webp
    } else if bytes.starts_with(b"\x89PNG") {
        ImageFormat::Png
    } else if bytes.starts_with(&[255, 216]) {
        ImageFormat::Jpeg
    } else {
        return None;
    };
    Some(Arc::new(Image::from_bytes(format, bytes)))
}
fn artwork() -> Result<()> {
    let c = client()?;
    let data:serde_json::Value=c.get("https://sg-hyp-api.hoyoverse.com/hyp/hyp-connect/api/getGames?launcher_id=VYTpXlbWo8&language=zh-cn").send()?.error_for_status()?.json()?;
    let game = data["data"]["games"]
        .as_array()
        .context("游戏列表")?
        .iter()
        .find(|x| x["id"] == "gopR6Cufr3")
        .context("游戏信息")?;
    fs::create_dir_all(base())?;
    for key in ["background", "icon"] {
        let url = game["display"][key]["url"].as_str().context("缺少图片")?;
        let file = base().join(key);
        let stamp = base().join(format!("{key}.url"));
        if file.is_file() && fs::read_to_string(&stamp).as_deref().ok() == Some(url) {
            continue;
        }
        let mut bytes = Vec::new();
        c.get(url)
            .send()?
            .error_for_status()?
            .take(16 << 20)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() < 16 << 20 && art(bytes.clone()).is_some(),
            "图片格式不支持"
        );
        let mut f = tempfile::NamedTempFile::new_in(base())?;
        f.write_all(&bytes)?;
        f.persist(file)?;
        fs::write(stamp, url)?;
    }
    Ok(())
}
#[derive(Clone, Copy)]
enum Page {
    Home,
    Settings,
    Tools,
    Detection,
    Display,
    Containers,
    ConfirmDelete,
    ConfirmStop,
    Logs,
    Tasks,
}
#[derive(Clone, Copy)]
enum Pick {
    Cn,
    Global,
    Cache,
    Runtime,
    CnDll,
    OsDll,
}
struct Launcher {
    cfg: Config,
    environments: runtime::Scan,
    page: Page,
    busy: bool,
    inject_busy: bool,
    cn_dll_validation: DllValidation,
    os_dll_validation: DllValidation,
    dll_validation_gen: u64,
    game: Option<(State, Sender<Stop>)>,
    attached: bool,
    status: String,
    error: bool,
    fraction: f32,
    version: Option<String>,
    target: Option<String>,
    background: Option<Arc<Image>>,
    icon: Option<Arc<Image>>,
    history: Vec<String>,
    pending_delete: Option<runtime::Container>,
    logs: logs::Console,
}
enum Event {
    Progress(String, f32),
    Game(State, String),
    Version(String),
    Done(Result<Outcome>),
    InjectDone(Operation, std::result::Result<String, String>),
}
fn glass() -> gpui::Div {
    div()
        .bg(rgba(0x090c19b8))
        .border_1()
        .border_color(rgba(0xffffff26))
        .rounded(px(15.))
        .shadow_lg()
}
fn row() -> gpui::Div {
    div().flex().items_center()
}
fn column() -> gpui::Div {
    div().flex().flex_col()
}
fn hint(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_size(px(12.))
        .text_color(rgb(0xb9c2db))
        .child(text.into())
}
fn button(
    id: &'static str,
    label: impl Into<SharedString>,
    accent: bool,
    cx: &mut Cx<Launcher>,
    click: impl Fn(&mut Launcher, &mut Cx<Launcher>) + 'static,
) -> impl IntoElement {
    row()
        .id(id)
        .justify_center()
        .px_4()
        .h(px(38.))
        .rounded_full()
        .text_size(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .bg(if accent {
            rgba(0x7554edff)
        } else {
            rgba(0xffffff13)
        })
        .hover(move |s| {
            s.bg(if accent {
                rgba(0x926cfffe)
            } else {
                rgba(0xffffff28)
            })
        })
        .child(label.into())
        .on_click(cx.listener(move |s, _, _, cx| click(s, cx)))
}
impl Launcher {
    fn new(cfg: Config, cx: &mut Cx<Self>) -> Self {
        let mut state = Self {
            environments: runtime::scan(&cfg),
            cfg,
            page: Page::Home,
            busy: false,
            inject_busy: false,
            cn_dll_validation: DllValidation::Unconfigured,
            os_dll_validation: DllValidation::Unconfigured,
            dll_validation_gen: 0,
            game: None,
            attached: false,
            status: String::new(),
            error: false,
            fraction: 0.,
            version: None,
            target: None,
            background: None,
            icon: None,
            history: vec![],
            pending_delete: None,
            logs: logs::Console::default(),
        };
        state.images();
        let task = cx.background_executor().spawn(async {
            let _ = artwork();
        });
        cx.spawn(async move |this, cx| {
            task.await;
            let _ = this.update(cx, |s, cx| {
                s.images();
                cx.notify()
            });
        })
        .detach();
        state.refresh_dll_validation(cx);
        state.run(Action::Local, cx);
        state
    }
    fn dll_validation(&self, region: Region) -> &DllValidation {
        match region {
            Region::Cn => &self.cn_dll_validation,
            Region::Global => &self.os_dll_validation,
        }
    }
    fn refresh_dll_validation(&mut self, cx: &mut Cx<Self>) {
        self.dll_validation_gen = self.dll_validation_gen.wrapping_add(1);
        let token = self.dll_validation_gen;
        let cn = self.cfg.cn_dll.clone();
        let os = self.cfg.os_dll.clone();
        self.cn_dll_validation = if cn.is_some() {
            DllValidation::Checking
        } else {
            DllValidation::Unconfigured
        };
        self.os_dll_validation = if os.is_some() {
            DllValidation::Checking
        } else {
            DllValidation::Unconfigured
        };
        if cn.is_none() && os.is_none() {
            return;
        }
        let (tx, rx) = async_channel::unbounded();
        std::thread::spawn(move || {
            let cn_res = runtime::inject::validate_dll(cn.as_deref());
            let os_res = runtime::inject::validate_dll(os.as_deref());
            let _ = tx.try_send((cn_res, os_res));
        });
        cx.spawn(async move |this, cx| {
            if let Ok((cn_res, os_res)) = rx.recv().await {
                let _ = this.update(cx, |s, cx| {
                    if s.dll_validation_gen != token {
                        return;
                    }
                    s.cn_dll_validation = cn_res;
                    s.os_dll_validation = os_res;
                    cx.notify();
                });
            }
        })
        .detach();
    }
    fn images(&mut self) {
        self.background = fs::read(base().join("background")).ok().and_then(art);
        self.icon = fs::read(base().join("icon")).ok().and_then(art);
    }
    fn refresh(&mut self, cx: &mut Cx<Self>) {
        self.environments = runtime::scan(&self.cfg);
        if !self.busy {
            self.status = self.environments.summary.clone();
            self.error = false;
        }
        cx.notify();
    }
    fn show(&mut self, page: Page, cx: &mut Cx<Self>) {
        self.logs.stop();
        if matches!(page, Page::Tools) && !self.busy {
            self.environments = runtime::scan(&self.cfg);
        }
        self.page = page;
        if matches!(page, Page::Settings | Page::Tools) {
            self.refresh_dll_validation(cx);
        }
        if matches!(page, Page::Logs) {
            self.follow_logs(cx);
        }
        cx.notify()
    }
    fn change(&mut self, cx: &mut Cx<Self>, edit: impl FnOnce(&mut Config)) {
        if self.busy {
            return;
        }
        let mut cfg = self.cfg.clone();
        edit(&mut cfg);
        if let Err(e) = cfg.save() {
            self.status = format!("设置保存失败：{e}");
            self.error = true;
            cx.notify();
            return;
        }
        let reload = self.cfg.region != cfg.region || self.cfg.game() != cfg.game();
        let dll_changed = self.cfg.cn_dll != cfg.cn_dll || self.cfg.os_dll != cfg.os_dll;
        self.cfg = cfg;
        self.environments = runtime::scan(&self.cfg);
        if dll_changed {
            self.refresh_dll_validation(cx);
        }
        if reload {
            self.version = None;
            self.target = None;
            self.run(Action::Local, cx)
        } else {
            self.status = "设置已保存".into();
            self.error = false;
            cx.notify()
        }
    }
    fn pick(&mut self, kind: Pick, cx: &mut Cx<Self>) {
        if self.busy {
            return;
        }
        let is_dll = matches!(kind, Pick::CnDll | Pick::OsDll);
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: is_dll,
            directories: !is_dll,
            multiple: false,
            prompt: Some(if is_dll {
                "选择 DLL 文件".into()
            } else {
                "选择目录".into()
            }),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |s, cx| {
                    let exe = match kind {
                        Pick::Cn => Some(Region::Cn.exe()),
                        Pick::Global => Some(Region::Global.exe()),
                        Pick::Cache | Pick::Runtime | Pick::CnDll | Pick::OsDll => None,
                    };
                    if let Some(name) = exe
                        && (!path.join(name).is_file() || path.join(".spritz-source").exists())
                    {
                        s.error = true;
                        s.status = format!("请选择包含 {name} 的原始游戏目录");
                        cx.notify();
                        return;
                    }
                    s.change(cx, |c| match kind {
                        Pick::Cn => c.cn_dir = path,
                        Pick::Global => c.os_dir = path,
                        Pick::Cache => c.ssd_root = path,
                        Pick::Runtime => {
                            let path = path.canonicalize().unwrap_or(path);
                            if !c.extra_roots.contains(&path) {
                                c.extra_roots.push(path);
                            }
                        }
                        Pick::CnDll => c.cn_dll = Some(path),
                        Pick::OsDll => c.os_dll = Some(path),
                    });
                    if matches!(kind, Pick::Runtime) && !s.error {
                        s.status = "已加入检测范围，请选择可用环境或查看检测日志".into();
                    }
                });
            }
        })
        .detach();
    }
    fn stop_game(&mut self, cx: &mut Cx<Self>) {
        if let Some((state, tx)) = &mut self.game {
            let how = match state {
                State::Running => Stop::Request,
                State::CanForce => Stop::Force,
                _ => return,
            };
            if tx.send(how).is_ok() {
                *state = State::Stopping;
                self.status = "正在停止游戏…".into();
            }
        }
        self.show(Page::Home, cx);
    }
    fn inject_action(&mut self, operation: Operation, cx: &mut Cx<Self>) {
        if self.inject_busy {
            return;
        }
        self.inject_busy = true;
        self.error = false;
        self.status = format!("正在{}…", operation.label());
        let cfg = self.cfg.clone();
        let (tx, rx) = async_channel::unbounded();
        std::thread::spawn(move || {
            let mut sink = |line: &str| logs::append(cfg.region, line);
            let result = runtime::inject::perform(&cfg, operation, &mut sink)
                .map_err(|error| format!("{error:#}"));
            let _ = tx.try_send(Event::InjectDone(operation, result));
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Event::InjectDone(operation, result)) = rx.recv().await {
                let _ = this.update(cx, |s, cx| {
                    s.inject_busy = false;
                    match result {
                        Ok(message) => {
                            s.error = false;
                            s.status = format!("{}成功 · {message}", operation.label());
                        }
                        Err(message) => {
                            s.error = true;
                            s.status = format!("{}失败 · {message}", operation.label());
                        }
                    }
                    if matches!(s.page, Page::Logs) && !s.logs.paused {
                        s.follow_logs(cx);
                    }
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }
    fn run(&mut self, action: Action, cx: &mut Cx<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = false;
        self.fraction = 0.;
        self.status = match &action {
            Action::Play(_) => "正在启动…",
            Action::Local => "正在读取版本…",
            Action::Init(_) => "正在准备运行环境…",
            Action::Delete(_) => "正在删除独立容器…",
            _ => "正在检查…",
        }
        .into();
        let selection = match &action {
            Action::Init(id) => Some(Some(*id)),
            Action::Delete(c) if self.cfg.managed && self.cfg.container == c.id => Some(None),
            _ => None,
        };
        let local = matches!(action, Action::Local);
        let cfg = self.cfg.clone();
        let (tx, rx) = async_channel::unbounded();
        let (stop, requests) = mpsc::channel();
        std::thread::spawn(move || {
            let log = logs::Journal::start(&cfg, &action);
            let session = session::Session {
                requests,
                notify: &|state, msg| {
                    log.write(&msg);
                    let _ = tx.try_send(Event::Game(state, msg));
                },
            };
            let mut result = execute(
                &cfg,
                action,
                &|s, f| {
                    log.progress(&s, f);
                    let _ = tx.try_send(Event::Progress(s, f));
                },
                Some(&session),
            );
            if local {
                if let Some(version) = result.as_ref().ok().and_then(|out| out.version.clone()) {
                    log.write(&format!("本地版本 {version}"));
                    let _ = tx.try_send(Event::Version(version));
                }
                match session::attach(&cfg, &session) {
                    Ok(Some(out)) => result = Ok(out),
                    Ok(None) => {}
                    Err(e) => result = Err(e),
                }
            }
            match &result {
                Ok(out) if !local || out.version.is_none() => log.write(&out.message),
                Err(e) => log.write(&format!("ERROR · {e:#}")),
                _ => {}
            }
            let _ = tx.try_send(Event::Done(result));
        });
        cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                if this
                    .update(cx, |s, cx| {
                        match event {
                            Event::Version(v) => s.version = Some(v),
                            Event::Game(state, msg) => {
                                s.attached = local;
                                s.game = Some((state, stop.clone()));
                                s.status = msg;
                                s.fraction = 0.;
                                if state == State::Finishing && matches!(s.page, Page::ConfirmStop)
                                {
                                    s.page = Page::Home;
                                }
                            }
                            Event::Progress(text, f) => {
                                s.status = text;
                                s.fraction = f;
                            }
                            Event::InjectDone(..) => {}
                            Event::Done(result) => {
                                let was_game = s.game.take().is_some();
                                s.attached = false;
                                if matches!(s.page, Page::ConfirmStop) {
                                    s.page = Page::Home;
                                }
                                s.busy = false;
                                s.fraction = 0.;
                                match result {
                                    Ok(out) => {
                                        s.status = if local && !was_game {
                                            "游戏已安装".to_string()
                                        } else {
                                            out.message
                                        };
                                        if out.version.is_some() {
                                            s.version = out.version;
                                            s.target = out.target;
                                        }
                                        if let Some(id) = selection {
                                            s.cfg.managed = id.is_some();
                                            s.cfg.container = id.unwrap_or(1);
                                            if let Err(e) = s.cfg.save() {
                                                s.error = true;
                                                s.status = e.to_string()
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        s.error = true;
                                        s.status = format!("{e:#}");
                                    }
                                }
                                s.history.insert(
                                    0,
                                    format!("{}  ·  {}", s.cfg.region.title(), s.status),
                                );
                                s.history.truncate(6);
                                if !local {
                                    s.environments = runtime::scan(&s.cfg);
                                }
                                if matches!(s.page, Page::Logs) && !s.logs.paused {
                                    s.follow_logs(cx);
                                }
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }
    fn panel(&self, cx: &mut Cx<Self>) -> gpui::Div {
        let title = match self.page {
            Page::Settings => "游戏设置",
            Page::Tools => "运行环境",
            Page::Detection => "环境检测日志",
            Page::Display => "macOS 显示与性能",
            Page::Containers => "容器管理",
            Page::ConfirmDelete => "确认删除容器",
            Page::ConfirmStop => "停止游戏",
            Page::Logs => return self.log_panel(cx),
            Page::Tasks => "下载与更新",
            Page::Home => "",
        };
        let mut panel = column()
            .absolute()
            .top(px(22.))
            .bottom(px(22.))
            .right(px(24.))
            .w(px(530.))
            .rounded(px(20.))
            .bg(rgba(0x11131ffb))
            .border_1()
            .border_color(rgba(0xffffff23))
            .p_6()
            .gap_4()
            .shadow_lg()
            .child(
                row()
                    .justify_between()
                    .child(div().text_xl().font_weight(FontWeight::BOLD).child(title))
                    .child(button("close", "×", false, cx, |s, c| {
                        s.show(Page::Home, c)
                    })),
            );
        match self.page {
            Page::Containers => {
                let mut list = column()
                    .id("managed-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_2();
                for container in &self.environments.owned {
                    let container = container.clone();
                    let id = container.id;
                    let path = container.path();
                    let current = self.cfg.managed && self.cfg.container == id;
                    list = list.child(
                        column()
                            .flex_shrink_0()
                            .gap_1()
                            .rounded_lg()
                            .p_3()
                            .bg(rgba(0xffffff0e))
                            .child(
                                row()
                                    .justify_between()
                                    .child(format!(
                                        "独立容器 {id}{}",
                                        if current { " · 当前使用" } else { "" }
                                    ))
                                    .child(
                                        row()
                                            .id(("remove", id as usize))
                                            .cursor_pointer()
                                            .px_3()
                                            .py_2()
                                            .rounded_md()
                                            .text_color(rgb(0xffaea8))
                                            .hover(|s| s.bg(rgba(0xef635427)))
                                            .child("删除")
                                            .on_click(cx.listener(move |s, _, _, c| {
                                                if !s.busy {
                                                    s.pending_delete = Some(container.clone());
                                                    s.show(Page::ConfirmDelete, c)
                                                }
                                            })),
                                    ),
                            )
                            .child(hint(path.display().to_string())),
                    );
                }
                if self.environments.owned.is_empty() {
                    list = list.child(hint("暂无可删除的独立容器。"));
                }
                return panel
                    .child(hint(
                        "容器各自保存 Wine、Prefix、着色器缓存和日志。已有环境受保护。",
                    ))
                    .child(list)
                    .child(
                        row()
                            .gap_2()
                            .child(button(
                                "back-list",
                                "← 切换环境",
                                false,
                                cx,
                                |s, c| s.show(Page::Tools, c),
                            ))
                            .child(button(
                                "create",
                                "＋ 新建并初始化容器",
                                true,
                                cx,
                                |s, c| {
                                    if let Some(id) = runtime::next_id() {
                                        s.run(Action::Init(id), c)
                                    } else {
                                        s.status = "容器数量已达上限".into();
                                        c.notify()
                                    }
                                },
                            )),
                    )
                    .child(self.status_line());
            }
            Page::ConfirmStop => {
                let force = matches!(self.game, Some((State::CanForce, _)));
                let action = if force {
                    "强制结束"
                } else {
                    "停止游戏"
                };
                panel = panel
                    .child(format!(
                        "{} · {}",
                        self.cfg.region.title(),
                        self.cfg.region.exe()
                    ))
                    .child(if force {
                        "游戏未响应退出请求。强制结束可能丢失未保存的进度。"
                    } else {
                        "确定要停止本次游戏吗？"
                    })
                    .child(
                        row()
                            .gap_2()
                            .child(button("cancel-stop", "取消", false, cx, |s, c| {
                                s.show(Page::Home, c)
                            }))
                            .child(button("confirm-stop", action, true, cx, |s, c| {
                                s.stop_game(c)
                            })),
                    );
            }
            Page::ConfirmDelete => {
                if let Some(container) = &self.pending_delete {
                    panel = panel
                        .child(format!("永久删除独立容器 {}？", container.id))
                        .child(hint(container.path().display().to_string()))
                        .child("该容器的 Wine、Prefix、注册表、缓存和日志将一并删除，无法撤销。")
                        .child(hint("外部游戏目录、共享 SSD 资源和下载归档保留。"))
                        .child(
                            row()
                                .gap_2()
                                .child(button("cancel-delete", "取消", false, cx, |s, c| {
                                    s.pending_delete = None;
                                    s.show(Page::Containers, c)
                                }))
                                .child(button(
                                    "confirm-delete",
                                    "确认永久删除",
                                    true,
                                    cx,
                                    |s, c| {
                                        if !s.busy
                                            && let Some(container) = s.pending_delete.take()
                                        {
                                            s.show(Page::Containers, c);
                                            s.run(Action::Delete(container), c)
                                        }
                                    },
                                )),
                        );
                }
            }
            Page::Display => {
                use runtime::SyncMode::*;
                let mode = self.cfg.sync_mode;
                panel = panel
                    .child("垂直同步")
                    .child(
                        row()
                            .gap_2()
                            .child(button(
                                "immediate",
                                "关闭 · Immediate",
                                mode == Immediate,
                                cx,
                                |s, c| s.change(c, |v| v.sync_mode = Immediate),
                            ))
                            .child(button(
                                "game-sync",
                                "跟随游戏",
                                mode == Game,
                                cx,
                                |s, c| s.change(c, |v| v.sync_mode = Game),
                            ))
                            .child(button("vsync", "开启", mode == Vsync, cx, |s, c| {
                                s.change(c, |v| v.sync_mode = Vsync)
                            })),
                    )
                    .child(hint(
                        "下次启动时生效。自定义 DXVK 配置优先，实际参数见检测日志。",
                    ));
                let switches: [(&str, &str, bool, fn(&mut Config)); 3] = [
                    (
                        "defer",
                        "DXVK 延迟获取 · 仅 Immediate",
                        self.cfg.defer_acquire,
                        |v| v.defer_acquire = !v.defer_acquire,
                    ),
                    (
                        "direct",
                        "NVK 直接呈现 · 兼容时启用",
                        self.cfg.direct_present,
                        |v| v.direct_present = !v.direct_present,
                    ),
                    (
                        "guard",
                        "窗口尺寸自动纠正",
                        self.cfg.window_guard,
                        |v| v.window_guard = !v.window_guard,
                    ),
                ];
                for (id, title, on, toggle) in switches {
                    panel = panel.child(row().justify_between().child(title).child(button(
                        id,
                        if on { "已启用" } else { "已关闭" },
                        on,
                        cx,
                        move |s, c| s.change(c, toggle),
                    )));
                }
                panel = panel.child(
                    row()
                        .gap_2()
                        .child(button(
                            "back-settings",
                            "←  游戏设置",
                            false,
                            cx,
                            |s, c| s.show(Page::Settings, c),
                        ))
                        .child(button("show-env", "检测日志", false, cx, |s, c| {
                            s.show(Page::Detection, c)
                        })),
                );
            }
            Page::Detection => {
                let log = self.environments.log.clone();
                return panel
                    .child(
                        row()
                            .gap_2()
                            .child(button(
                                "back-tools",
                                "←  环境列表",
                                false,
                                cx,
                                |s, c| s.show(Page::Tools, c),
                            ))
                            .child(button("refresh-log", "重新检测", false, cx, |s, c| {
                                s.refresh(c)
                            }))
                            .child(button("copy-log", "复制日志", true, cx, move |s, c| {
                                c.write_to_clipboard(gpui::ClipboardItem::new_string(log.clone()));
                                if !s.busy {
                                    s.status = "环境检测日志已复制".into();
                                    s.error = false;
                                    c.notify();
                                }
                            })),
                    )
                    .child(
                        column()
                            .id("detection-log")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .rounded_lg()
                            .bg(rgba(0x060812aa))
                            .p_3()
                            .gap_1()
                            .children(self.environments.log.lines().map(|line| {
                                let color = if line.starts_with('[') {
                                    0xc9bcff
                                } else if line.contains("通过") {
                                    0x82e7c6
                                } else if line.contains("不可用") {
                                    0xffba9c
                                } else {
                                    0xc2cce2
                                };
                                hint(line.to_owned()).flex_shrink_0().text_color(rgb(color))
                            })),
                    )
                    .child(self.status_line());
            }
            Page::Settings => {
                let mut body = column()
                    .id("settings-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_4();
                for (id, title, path, kind) in [
                    ("cn-dir", "国服目录", &self.cfg.cn_dir, Pick::Cn),
                    ("os-dir", "国际服目录", &self.cfg.os_dir, Pick::Global),
                    (
                        "cache-dir",
                        "SSD 缓存根目录",
                        &self.cfg.ssd_root,
                        Pick::Cache,
                    ),
                ] {
                    body = body.child(
                        row()
                            .gap_3()
                            .child(
                                column()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(title)
                                    .child(hint(path.display().to_string()).truncate()),
                            )
                            .child(button(id, "选择目录", false, cx, move |s, c| {
                                s.pick(kind, c)
                            })),
                    );
                }
                body = body.child(
                    row()
                        .justify_between()
                        .child("SSD 资源加速")
                        .when(!cfg!(windows), |r| {
                            r.child(button(
                                "enhanced",
                                if self.cfg.enhanced {
                                    "增强模式"
                                } else {
                                    "基础模式"
                                },
                                self.cfg.enhanced,
                                cx,
                                |s, c| {
                                    s.change(c, |v| {
                                        v.enhanced = !v.enhanced;
                                        v.ssd = true;
                                    })
                                },
                            ))
                        })
                        .child(button(
                            "ssd",
                            if self.cfg.ssd {
                                "已启用"
                            } else {
                                "已关闭"
                            },
                            self.cfg.ssd,
                            cx,
                            |s, c| s.change(c, |v| v.ssd = !v.ssd),
                        )),
                );
                if !cfg!(windows) {
                    body = body.child(row().justify_between().child("性能显示").child(button(
                        "hud",
                        if self.cfg.hud {
                            "已启用"
                        } else {
                            "已关闭"
                        },
                        self.cfg.hud,
                        cx,
                        |s, c| s.change(c, |v| v.hud = !v.hud),
                    )));
                }
                body = body.child(
                    div()
                        .w_full()
                        .h_px()
                        .flex_shrink_0()
                        .bg(rgba(0xffffff20)),
                );
                body = body.child(
                    div()
                        .flex_shrink_0()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("注入设置"),
                );
                body = body.child(row().justify_between().child("启用 DLL 注入").child(
                    button(
                        "inject-enabled",
                        if self.cfg.inject {
                            "已启用"
                        } else {
                            "已关闭"
                        },
                        self.cfg.inject,
                        cx,
                        |s, c| {
                            s.change(c, |v| {
                                v.inject = !v.inject;
                                if !v.inject {
                                    v.auto_inject = false;
                                }
                            })
                        },
                    ),
                ));
                if self.cfg.inject {
                    body = body.child(
                        row()
                            .justify_between()
                            .child("启动游戏后自动注入")
                            .child(button(
                                "auto-inject",
                                if self.cfg.auto_inject {
                                    "已启用"
                                } else {
                                    "已关闭"
                                },
                                self.cfg.auto_inject,
                                cx,
                                |s, c| s.change(c, |v| v.auto_inject = !v.auto_inject),
                            )),
                    );
                }
                for (pick_id, clear_id, title, path, validation, kind) in [
                    (
                        "cn-dll-pick",
                        "cn-dll-clear",
                        "国服 DLL",
                        self.cfg.cn_dll.clone(),
                        self.dll_validation(Region::Cn).clone(),
                        Pick::CnDll,
                    ),
                    (
                        "os-dll-pick",
                        "os-dll-clear",
                        "国际服 DLL",
                        self.cfg.os_dll.clone(),
                        self.dll_validation(Region::Global).clone(),
                        Pick::OsDll,
                    ),
                ] {
                    let path_text = path
                        .as_ref()
                        .map_or_else(|| "未选择 DLL".to_owned(), |p| p.display().to_string());
                    let color = if validation.is_valid() {
                        0x86ead0
                    } else if matches!(
                        validation,
                        DllValidation::Unconfigured | DllValidation::Checking
                    ) {
                        0xb9c2db
                    } else {
                        0xffb2a8
                    };
                    let has_path = path.is_some();
                    body = body.child(
                        row()
                            .gap_2()
                            .child(
                                column()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child(title)
                                    .child(hint(path_text).truncate()),
                            )
                            .child(button(pick_id, "选择 DLL", false, cx, move |s, c| {
                                s.pick(kind, c)
                            }))
                            .when(has_path, |r| {
                                r.child(button(clear_id, "清除", false, cx, move |s, c| {
                                    s.change(c, |v| match kind {
                                        Pick::CnDll => v.cn_dll = None,
                                        Pick::OsDll => v.os_dll = None,
                                        _ => {}
                                    })
                                }))
                            }),
                    );
                    body = body.child(
                        hint(format!("{title}：{}", validation.message()))
                            .flex_shrink_0()
                            .text_color(rgb(color)),
                    );
                }
                body = body.child(
                    hint("hooks.json 必须与 DLL 位于同一目录；config.json 与 packet_schema.json 也由 DLL 从自身目录读取（config.json 缺失时自动创建，packet_schema.json 可选）。")
                        .flex_shrink_0(),
                );
                body = body.child(
                    row()
                        .gap_2()
                        .flex_shrink_0()
                        .child(button("sync", "检查并同步 SSD", false, cx, |s, c| {
                            s.run(Action::Sync, c)
                        }))
                        .child(button("runtime", "运行环境  →", false, cx, |s, c| {
                            s.show(Page::Tools, c)
                        }))
                        .when(cfg!(target_os = "macos"), |d| {
                            d.child(button("display", "显示与性能", false, cx, |s, c| {
                                s.show(Page::Display, c)
                            }))
                        }),
                );
                return panel.child(body).child(self.status_line());
            }
            Page::Tools => {
                if cfg!(windows) {
                    panel = panel
                        .child("Windows 原生运行")
                        .child(hint("直接启动游戏，使用系统 DirectX。"));
                } else {
                    let scan = &self.environments;
                    let mut list = column()
                        .id("candidates")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .gap_2();
                    for (i, entry) in scan.available.iter().enumerate() {
                        let active = scan.current == Some(i);
                        let managed = entry.managed;
                        let container_id = entry.id();
                        let path = entry.root().to_owned();
                        list = list.child(
                            column()
                                .id(("environment", i))
                                .flex_shrink_0()
                                .rounded_lg()
                                .gap_1()
                                .p_3()
                                .border_1()
                                .border_color(rgba(if active { 0x9f84ffbf } else { 0xffffff21 }))
                                .bg(rgba(if active { 0x7554ed29 } else { 0xffffff09 }))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(0x7554ed40)))
                                .child(
                                    row()
                                        .justify_between()
                                        .child(container_id.map_or_else(
                                            || entry.name.to_string(),
                                            |id| format!("独立容器 {id}"),
                                        ))
                                        .child(
                                            hint(if active {
                                                "●  当前使用"
                                            } else {
                                                "选择此环境  →"
                                            })
                                            .text_color(rgb(if active {
                                                0x86ead0
                                            } else {
                                                0xc9bcff
                                            })),
                                        ),
                                )
                                .child(hint(path.display().to_string()))
                                .child(hint(format!("Prefix: {}", entry.prefix().display())))
                                .on_click(cx.listener(move |s, _, _, c| {
                                    s.change(c, |cfg| {
                                        cfg.managed = managed;
                                        if let Some(id) = container_id {
                                            cfg.container = id;
                                        }
                                        if cfg!(target_os = "linux") && !managed {
                                            cfg.linux_root = Some(path.clone());
                                        }
                                    })
                                })),
                        );
                    }
                    panel = panel
                        .child(
                            row()
                                .gap_2()
                                .child(button("refresh", "重新检测", false, cx, |s, c| {
                                    s.refresh(c)
                                }))
                                .child(button("log", "检测日志", false, cx, |s, c| {
                                    s.show(Page::Detection, c)
                                }))
                                .when(cfg!(target_os = "macos"), |d| {
                                    d.child(button(
                                        "display-tools",
                                        "显示与性能",
                                        false,
                                        cx,
                                        |s, c| s.show(Page::Display, c),
                                    ))
                                })
                                .when(cfg!(target_os = "linux"), |d| {
                                    d.child(button(
                                        "add-root",
                                        "＋ 添加目录",
                                        false,
                                        cx,
                                        |s, c| s.pick(Pick::Runtime, c),
                                    ))
                                }),
                        )
                        .child(hint(format!(
                            "{}  ·  {} 个可用  ·  {}",
                            self.cfg.region.title(),
                            scan.available.len(),
                            scan.summary
                        )))
                        .child(list)
                        .child(hint(if cfg!(target_os = "macos") {
                            "Spritz Wine 11.19  /  DXVK 1.10.3  ·  macOS x86_64"
                        } else {
                            "添加包含 wine/ 和 prefix/ 的 Spritz 根目录。点击卡片固定环境。"
                        }))
                        .child(button(
                            "manage",
                            "容器管理 · 新建 / 删除",
                            true,
                            cx,
                            |s, c| s.show(Page::Containers, c),
                        ));
                }
                if self.cfg.inject {
                    let dll_text = self
                        .cfg
                        .dll()
                        .map_or_else(|| "未配置 DLL".to_owned(), |p| p.display().to_string());
                    let validation = self.dll_validation(self.cfg.region).clone();
                    let color = if validation.is_valid() {
                        0x86ead0
                    } else if matches!(
                        validation,
                        DllValidation::Unconfigured | DllValidation::Checking
                    ) {
                        0xb9c2db
                    } else {
                        0xffb2a8
                    };
                    panel = panel.child(
                        column()
                            .gap_2()
                            .flex_shrink_0()
                            .child(
                                hint(format!(
                                    "DLL 注入 · {} · {dll_text}",
                                    self.cfg.region.title()
                                ))
                                .truncate(),
                            )
                            .child(
                                hint(validation.message())
                                    .text_color(rgb(color))
                                    .truncate(),
                            )
                            .child(
                                row()
                                    .gap_2()
                                    .child(button(
                                        "tools-inject",
                                        if self.inject_busy {
                                            "处理中…"
                                        } else {
                                            "注入 DLL"
                                        },
                                        false,
                                        cx,
                                        |s, c| s.inject_action(Operation::Inject, c),
                                    ))
                                    .child(button(
                                        "tools-unload",
                                        if self.inject_busy {
                                            "处理中…"
                                        } else {
                                            "卸载 DLL"
                                        },
                                        false,
                                        cx,
                                        |s, c| s.inject_action(Operation::Unload, c),
                                    )),
                            ),
                    );
                }
                panel = panel.child(
                    row()
                        .gap_2()
                        .child(button("runtime-logs", "运行日志", false, cx, |s, c| {
                            s.show(Page::Logs, c)
                        }))
                        .child(button(
                            "go-settings",
                            "游戏目录与缓存  →",
                            false,
                            cx,
                            |s, c| s.show(Page::Settings, c),
                        )),
                );
            }
            Page::Tasks => {
                panel = panel
                    .child(format!("原神 · {}", self.cfg.region.title()))
                    .child(
                        row()
                            .gap_2()
                            .child(button("check", "检查游戏更新", true, cx, |s, c| {
                                s.run(Action::Check, c)
                            }))
                            .when_some(self.target.clone(), |d, target| {
                                d.child(button(
                                    "apply",
                                    format!("更新至 {target}"),
                                    true,
                                    cx,
                                    move |s, c| s.run(Action::Update(target.clone()), c),
                                ))
                            }),
                    )
                    .child(hint("仅更新已安装的游戏和语音包。更新时请保持游戏关闭。"))
                    .child("最近任务")
                    .children(
                        self.history
                            .iter()
                            .take(5)
                            .map(|s| hint(s.clone()).truncate()),
                    );
            }
            _ => {}
        }
        panel
            .when(!matches!(self.page, Page::Tools), |d| {
                d.child(div().flex_1())
            })
            .child(self.status_line())
    }
    fn status_line(&self) -> gpui::Div {
        column()
            .gap_2()
            .text_size(px(13.))
            .text_color(rgb(if self.error { 0xffb2a8 } else { 0xd5ddf4 }))
            .child(self.status.clone())
            .when(self.fraction > 0., |d| {
                d.child(
                    div().h(px(4.)).bg(rgba(0xffffff20)).rounded_full().child(
                        div()
                            .h_full()
                            .w(relative(self.fraction.min(1.)))
                            .bg(rgb(0xb292ff))
                            .rounded_full(),
                    ),
                )
            })
    }
}
impl Render for Launcher {
    fn render(&mut self, _: &mut Window, cx: &mut Cx<Self>) -> impl IntoElement {
        let mut rail = column()
            .absolute()
            .top_0()
            .bottom_0()
            .left_0()
            .w(px(68.))
            .items_center()
            .py_5()
            .gap_3()
            .bg(rgba(0x080a18ac))
            .border_r_1()
            .border_color(rgba(0xffffff20));
        rail = rail
            .child(div().text_3xl().text_color(rgb(0xd1c5ff)).child("✦"))
            .child(div().w(px(28.)).h_px().bg(rgba(0xffffff40)));
        for (reg, id, label) in [(Region::Cn, "cn", "CN"), (Region::Global, "os", "OS")] {
            let active = self.cfg.region == reg;
            rail = rail.child(
                row()
                    .id(id)
                    .size(px(46.))
                    .justify_center()
                    .rounded(px(14.))
                    .overflow_hidden()
                    .cursor_pointer()
                    .relative()
                    .border_2()
                    .border_color(if active {
                        rgba(0xc9bcffff)
                    } else {
                        rgba(0xffffff30)
                    })
                    .bg(rgb(0x302e4c))
                    .when(!active, |s| s.opacity(0.65))
                    .hover(|s| s.opacity(1.))
                    .when_some(self.icon.clone(), |d, icon| {
                        d.child(img(icon).size_full().object_fit(ObjectFit::Cover))
                    })
                    .child(
                        div()
                            .absolute()
                            .bottom_0()
                            .right_0()
                            .rounded_tl_md()
                            .bg(if active { rgb(0x7446eb) } else { rgb(0x222434) })
                            .px_1()
                            .text_size(px(10.))
                            .font_weight(FontWeight::BOLD)
                            .child(label),
                    )
                    .on_click(cx.listener(move |s, _, _, c| {
                        s.change(c, |v| v.region = reg);
                        s.show(Page::Home, c)
                    })),
            );
        }
        rail = rail.child(div().flex_1());
        for (id, symbol, name, page) in [
            ("live-logs", "≡", "日志", Page::Logs),
            ("downloads", "↓", "更新", Page::Tasks),
            ("tools", "◇", "环境", Page::Tools),
            ("settings", "⚙", "设置", Page::Settings),
        ] {
            rail = rail.child(
                column()
                    .id(id)
                    .w(px(52.))
                    .py_2()
                    .items_center()
                    .gap_1()
                    .rounded_lg()
                    .cursor_pointer()
                    .when(matches!((page, self.page), (Page::Logs, Page::Logs)), |d| {
                        d.bg(rgba(0x9778ff66))
                    })
                    .hover(|s| s.bg(rgba(0xffffff22)))
                    .child(div().text_2xl().child(symbol))
                    .child(div().text_size(px(11.)).child(name))
                    .on_click(cx.listener(move |s, _, _, cx| s.show(page, cx))),
            );
        }
        let mut stats = glass()
            .absolute()
            .right(px(28.))
            .top(px(22.))
            .flex()
            .items_center()
            .gap_5()
            .px_5()
            .py_3();
        for (k, v) in [
            (
                "运行环境",
                if cfg!(windows) {
                    "Windows"
                } else if self.environments.current.is_none() {
                    "待选择"
                } else if self.cfg.managed {
                    "独立容器"
                } else {
                    "Spritz Wine"
                },
            ),
            (
                "资源模式",
                if !self.cfg.ssd
                    || (self.game.is_some() && self.status.contains("游戏运行中 · 原盘"))
                {
                    "原盘"
                } else if self.game.is_some() && self.status.contains("游戏运行中 · 基础 SSD")
                {
                    "基础 SSD"
                } else if self.cfg.enhanced && !cfg!(windows) {
                    "增强 SSD"
                } else {
                    "基础 SSD"
                },
            ),
        ] {
            stats = stats.child(
                column()
                    .gap_1()
                    .child(hint(k))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(v)),
            );
        }
        let can_stop = matches!(self.game, Some((State::Running | State::CanForce, _)));
        let label = if let Some((state, _)) = &self.game {
            match state {
                State::Running => "■    停止游戏",
                State::Stopping => "正在停止…",
                State::CanForce => "强制结束",
                State::Finishing => "正在清理…",
            }
        } else if self.busy {
            "处理中…"
        } else if self.target.is_some() {
            "更新游戏"
        } else if !self.cfg.game().join(self.cfg.region.exe()).is_file() {
            "选择游戏目录"
        } else if self.environments.current.is_none() {
            "选择运行环境"
        } else {
            "▶    启动游戏"
        };
        let actions = row()
            .absolute()
            .bottom(px(44.))
            .right(px(42.))
            .gap_3()
            .when(self.game.is_none(), |d| {
                d.child(button("quick-check", "检查更新", false, cx, |s, c| {
                    s.run(Action::Check, c)
                }))
            })
            .child(
                row()
                    .id("primary")
                    .w(px(206.))
                    .h(px(56.))
                    .bg(linear_gradient(
                        110.,
                        stop(rgb(if can_stop { 0xb73955 } else { 0x7452ee }), 0.),
                        stop(rgb(if can_stop { 0xe75857 } else { 0x9e4aeb }), 1.),
                    ))
                    .rounded_full()
                    .shadow_lg()
                    .cursor_pointer()
                    .justify_center()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .hover(move |s| s.bg(rgb(if can_stop { 0xdb445b } else { 0x9964ff })))
                    .when(self.busy && !can_stop, |s| s.opacity(0.68))
                    .child(label)
                    .on_click(cx.listener(|s, _, _, cx| {
                        if matches!(s.game, Some((State::Running | State::CanForce, _))) {
                            s.show(Page::ConfirmStop, cx);
                            return;
                        }
                        if s.busy {
                            return;
                        }
                        if s.target.is_some() {
                            s.show(Page::Tasks, cx)
                        } else if !s.cfg.game().join(s.cfg.region.exe()).is_file() {
                            s.show(Page::Settings, cx)
                        } else if let Some(root) = s.environments.root() {
                            s.run(Action::Play(root), cx)
                        } else {
                            s.show(Page::Tools, cx)
                        }
                    })),
            );
        let card = glass()
            .absolute()
            .left(px(100.))
            .bottom(px(30.))
            .px_4()
            .py_3()
            .flex()
            .items_center()
            .gap_3()
            .max_w(px(395.))
            .when_some(self.icon.clone(), |d, icon| {
                d.child(img(icon).size(px(54.)).rounded(px(12.)).flex_shrink_0())
            })
            .child(
                column()
                    .gap_1()
                    .min_w_0()
                    .child(
                        row()
                            .gap_3()
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_lg()
                                    .child(format!("原神 · {}", self.cfg.region.title())),
                            )
                            .when_some(self.version.clone(), |d, v| d.child(hint(format!("v{v}")))),
                    )
                    .child(self.status_line()),
            );
        let inject_bar = self.cfg.inject.then(|| {
            glass()
                .absolute()
                .right(px(42.))
                .bottom(px(112.))
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .child(hint(format!("DLL · {}", self.cfg.region.title())))
                .child(button(
                    "home-inject",
                    if self.inject_busy {
                        "处理中…"
                    } else {
                        "注入 DLL"
                    },
                    false,
                    cx,
                    |s, c| s.inject_action(Operation::Inject, c),
                ))
                .child(button(
                    "home-unload",
                    if self.inject_busy {
                        "处理中…"
                    } else {
                        "卸载 DLL"
                    },
                    false,
                    cx,
                    |s, c| s.inject_action(Operation::Unload, c),
                ))
        });
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(linear_gradient(
                130.,
                stop(rgb(0x44598c), 0.),
                stop(rgb(0x17172e), 1.),
            ))
            .text_color(rgb(0xffffff))
            .when_some(self.background.clone(), |d, image| {
                d.child(
                    img(image)
                        .absolute()
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                )
            })
            .child(div().absolute().size_full().bg(linear_gradient(
                180.,
                stop(rgba(0x070a1800), 0.50),
                stop(rgba(0x050715bf), 1.),
            )))
            .when(matches!(self.page, Page::Home), |d| {
                d.child(stats)
                    .child(card)
                    .child(actions)
                    .when_some(inject_bar, |d, bar| d.child(bar))
            })
            .when(!matches!(self.page, Page::Home), |d| {
                d.child(div().absolute().size_full().bg(rgba(0x03061180)))
                    .child(self.panel(cx))
            })
            .child(rail)
    }
}
pub fn open(cfg: Config) {
    gpui_platform::application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1110.), px(640.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(900.), px(570.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Ginshin  ·  原神启动器".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| {
                let view = cx.new(|cx| Launcher::new(cfg, cx));
                let weak = view.downgrade();
                window.on_window_should_close(cx, move |_, cx| {
                    weak.update(cx, |s, cx| {
                        if s.busy && !s.attached {
                            if matches!(s.game, Some((State::Running | State::CanForce, _))) {
                                s.show(Page::ConfirmStop, cx);
                            } else if s.game.is_none() {
                                s.status = "任务进行中，请完成后关闭或最小化窗口".into();
                            }
                            cx.notify();
                            false
                        } else {
                            true
                        }
                    })
                    .unwrap_or(true)
                });
                view
            },
        )
        .detach_and_log_err(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        cx.activate(true);
    });
}
