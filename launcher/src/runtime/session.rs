//! Wine may start steam.exe and reparent the actual game to launchd/init.
//! Never send a signal based on the wrapper PID or a game name alone.
use super::*;
use std::{
    process::Child,
    sync::mpsc::{Receiver, RecvTimeoutError},
};
use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    Stopping,
    CanForce,
    Finishing,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Request,
    Force,
}
pub struct Session<'a> {
    pub requests: Receiver<Stop>,
    pub notify: &'a dyn Fn(State, String),
}

#[derive(Debug, PartialEq, Eq)]
struct Game {
    pid: Pid,
    start: u64,
    exe: PathBuf,
    loader: PathBuf,
}

fn snapshot(pids: ProcessesToUpdate<'_>) -> System {
    let mut sys = System::new();
    sys.refresh_processes_specifics(
        pids,
        true,
        ProcessRefreshKind::nothing()
            .without_tasks()
            .with_cmd(UpdateKind::Always)
            .with_user(UpdateKind::Always)
            .with_exe(UpdateKind::Always),
    );
    sys
}

fn identity(sys: &System, p: &Process, exe: &Path, wine: &Path) -> Option<Game> {
    let me = sys.process(sysinfo::get_current_pid().ok()?)?;
    if p.start_time() == 0 || me.user_id()? != p.user_id()? {
        return None;
    }
    #[cfg(unix)]
    {
        // steam.exe has this same path in argv[1], never in argv[0].
        let arg = p.cmd().first()?.to_str()?;
        if arg != exe.to_str()? && arg != format!("Z:{}", exe.to_str()?.replace('/', "\\")) {
            return None;
        }
    }
    let loader = p.exe()?.canonicalize().ok()?;
    if cfg!(windows) {
        if loader != exe.canonicalize().ok()? {
            return None;
        }
    } else if !loader.starts_with(wine.canonicalize().ok()?)
        || !matches!(
            loader.file_name()?.to_str()?,
            "wine" | "wine64" | "wine-preloader" | "wine64-preloader"
        )
    {
        return None;
    }
    Some(Game {
        pid: p.pid(),
        start: p.start_time(),
        exe: exe.to_owned(),
        loader,
    })
}

fn find(paths: &[PathBuf], l: &Layout) -> Result<Option<Game>> {
    let sys = snapshot(ProcessesToUpdate::All);
    let mut games = sys.processes().values().filter_map(|p| {
        paths
            .iter()
            .find_map(|path| identity(&sys, p, path, &l.wine))
    });
    let first = games.next();
    ensure!(games.next().is_none(), "匹配到多个游戏进程，无法安全选择");
    Ok(first)
}

impl Game {
    fn alive(&self) -> bool {
        let mut sys = System::new();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[self.pid]),
            true,
            ProcessRefreshKind::nothing(),
        );
        sys.process(self.pid).is_some_and(|p| {
            p.start_time() == self.start && p.status() != sysinfo::ProcessStatus::Zombie
        })
    }
    fn stop(&self, l: &Layout, how: Stop) -> Result<()> {
        let sys = snapshot(ProcessesToUpdate::Some(&[
            self.pid,
            sysinfo::get_current_pid().map_err(anyhow::Error::msg)?,
        ]));
        let p = sys.process(self.pid).context("游戏已退出")?;
        ensure!(
            identity(&sys, p, &self.exe, &l.wine).as_ref() == Some(self),
            "游戏进程身份已变化，未发送退出请求"
        );
        let sent = match how {
            Stop::Force => p.kill(),
            #[cfg(unix)]
            Stop::Request => p.kill_with(sysinfo::Signal::Term) == Some(true),
            #[cfg(windows)]
            Stop::Request => close_windows(self.pid.as_u32()),
        };
        ensure!(sent, "未能请求游戏退出");
        Ok(())
    }
}

#[cfg(windows)]
fn close_windows(pid: u32) -> bool {
    use windows_sys::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};
    unsafe extern "system" fn close(hwnd: HWND, target: isize) -> i32 {
        let mut owner = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut owner);
            if owner == target as u32 && IsWindowVisible(hwnd) != 0 {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
        1
    }
    unsafe { EnumWindows(Some(close), pid as isize) != 0 }
}

fn candidates(cfg: &Config, l: &Layout) -> Vec<PathBuf> {
    let mut paths = vec![cfg.game().join(cfg.region.exe())];
    if cfg.ssd {
        for view in [
            cache::view_path(cfg, &l.root),
            cache::enhanced::view_path(cfg, &l.root),
        ] {
            if fs::read_to_string(view.join(".spritz-source"))
                .is_ok_and(|p| p == cfg.game().to_string_lossy())
            {
                paths.push(view.join(cfg.region.exe()));
            }
        }
    }
    paths
}

pub(super) fn active_game_dir(cfg: &Config, l: &Layout) -> Result<Option<PathBuf>> {
    if let Some(game) = find(&candidates(cfg, l), l)? {
        return Ok(game.exe.parent().map(Path::to_path_buf));
    }
    if cfg.ssd {
        let mut views = Vec::new();
        if cfg.enhanced && !cfg!(windows) {
            views.push(cache::enhanced::view_path(cfg, &l.root));
        }
        views.push(cache::view_path(cfg, &l.root));
        for view in views {
            if fs::read_to_string(view.join(".spritz-source"))
                .is_ok_and(|p| p == cfg.game().to_string_lossy())
                && view.is_dir()
            {
                return Ok(Some(view));
            }
        }
    }
    Ok(Some(cfg.game().to_path_buf()))
}

pub fn status(cfg: &Config) -> Result<String> {
    let scan = scan(cfg);
    let l = scan.selected().context("未选择运行环境")?;
    Ok(match find(&candidates(cfg, l), l)? {
        Some(game) => format!(
            "{} · PID {} · {}",
            cfg.region.title(),
            game.pid,
            game.exe.display()
        ),
        None => "当前环境未检测到游戏主进程".into(),
    })
}
pub(super) fn exited(l: &Layout, exe: &Path) -> Result<bool> {
    Ok(find(&[exe.to_owned()], l)?.is_none())
}

pub fn attach(cfg: &Config, session: &Session) -> Result<Option<Outcome>> {
    let scan = scan(cfg);
    let Some(l) = scan.selected() else {
        return Ok(None);
    };
    let Some(game) = find(&candidates(cfg, l), l)? else {
        return Ok(None);
    };
    let mut file = File::options()
        .create(true)
        .append(true)
        .open(l.state.join(format!("ginshin-{}.log", cfg.region.key())))?;
    let _ = writeln!(file, "接管游戏 PID {} · {}", game.pid, game.exe.display());
    let mode = if game.exe == cfg.game().join(cfg.region.exe()) {
        "原盘"
    } else if game
        .exe
        .starts_with(cache::enhanced::view_path(cfg, &l.root))
    {
        "增强 SSD"
    } else {
        "基础 SSD"
    };
    session.watch(cfg, l, Some(game), None, mode, &mut file, || {})
}

impl Session<'_> {
    pub(super) fn supervise(
        &self,
        cfg: &Config,
        l: &Layout,
        child: &mut Child,
        exe: &Path,
        mode: &str,
        file: &mut File,
        tick: impl FnMut(),
    ) -> Result<Outcome> {
        self.watch(cfg, l, None, Some((child, exe)), mode, file, tick)?
            .context("游戏监控结束")
    }
    fn watch(
        &self,
        cfg: &Config,
        l: &Layout,
        mut game: Option<Game>,
        mut launch: Option<(&mut Child, &Path)>,
        mode: &str,
        file: &mut File,
        mut tick: impl FnMut(),
    ) -> Result<Option<Outcome>> {
        let mut deadline = None;
        let mut state = None;
        let mut stopped = false;
        let mut exit = None;
        let mut connected = true;
        let mut auto_inject_attempts = 0u8;
        let mut next_auto_inject: Option<Instant> = None;
        let mut auto_inject_done = false;
        loop {
            if let Some((child, exe)) = &mut launch {
                if exit.is_none() {
                    exit = child.try_wait()?;
                }
                if game.is_none() && state.is_none() {
                    game = find(&[exe.to_path_buf()], l)?;
                }
            }
            if let Some(g) = &game {
                let pid = g.pid;
                if !g.alive() {
                    game = None;
                    state = Some(State::Finishing);
                    (self.notify)(State::Finishing, "游戏已退出，正在清理…".into());
                } else {
                    if state.is_none() {
                        state = Some(State::Running);
                        (self.notify)(
                            State::Running,
                            format!("游戏运行中 · {mode} · PID {pid}"),
                        );
                    } else if deadline.is_some_and(|t| Instant::now() >= t) {
                        deadline = None;
                        state = Some(State::CanForce);
                        (self.notify)(State::CanForce, "游戏仍未退出，可选择强制结束".into());
                    }
                    if state == Some(State::Running)
                        && launch.is_some()
                        && cfg.inject
                        && cfg.auto_inject
                        && !auto_inject_done
                        && next_auto_inject.is_none_or(|t| Instant::now() >= t)
                    {
                        auto_inject_attempts += 1;
                        if auto_inject_attempts == 1 {
                            let _ = writeln!(file, "自动注入 DLL · {}", cfg.region.exe());
                            (self.notify)(
                                State::Running,
                                format!("游戏运行中 · {mode} · PID {pid} · 正在自动注入 DLL…"),
                            );
                        }
                        match super::inject::perform(
                            cfg,
                            super::inject::Operation::Inject,
                            &mut |_| {},
                        ) {
                            Ok(message) => {
                                auto_inject_done = true;
                                next_auto_inject = None;
                                let text = format!(
                                    "游戏运行中 · {mode} · PID {pid} · 自动注入成功：{message}"
                                );
                                let _ = writeln!(file, "{text}");
                                (self.notify)(State::Running, text);
                            }
                            Err(error)
                                if auto_inject_attempts < 5
                                    && format!("{error:#}").contains("退出码 3") =>
                            {
                                next_auto_inject = Some(Instant::now() + Duration::from_secs(1));
                            }
                            Err(error) => {
                                auto_inject_done = true;
                                next_auto_inject = None;
                                let text = format!(
                                    "游戏运行中 · {mode} · PID {pid} · 自动注入失败：{error:#}"
                                );
                                let _ = writeln!(file, "{text}");
                                (self.notify)(State::Running, text);
                            }
                        }
                    }
                }
            }
            if game.is_none() && (exit.is_some() || launch.is_none()) {
                break;
            }
            if state == Some(State::Running) {
                tick();
            }
            let delay = Duration::from_millis(500);
            if !connected {
                std::thread::sleep(delay);
                continue;
            }
            let how = match self.requests.recv_timeout(delay) {
                Ok(how) => how,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) if launch.is_none() => return Ok(None),
                Err(RecvTimeoutError::Disconnected) => {
                    connected = false;
                    continue;
                }
            };
            let Some(g) = &game else { continue };
            if !matches!(
                (state, how),
                (Some(State::Running), Stop::Request) | (Some(State::CanForce), Stop::Force)
            ) {
                continue;
            }
            let result = g.stop(l, how);
            let _ = writeln!(
                file,
                "PID {} · {} · {result:?}",
                g.pid,
                if how == Stop::Request {
                    "请求退出"
                } else {
                    "强制结束"
                }
            );
            match result {
                Ok(()) => {
                    stopped = true;
                    deadline = Some(Instant::now() + Duration::from_secs(10));
                    state = Some(State::Stopping);
                    (self.notify)(State::Stopping, "正在等待游戏退出…".into());
                }
                Err(e) => {
                    (self.notify)(state.unwrap(), e.to_string());
                }
            }
        }
        if let Some(status) = exit {
            writeln!(file, "exit: {status}")?;
            ensure!(stopped || status.success(), "游戏退出异常，请查看运行日志");
        }
        Ok(Some(Outcome::status(if stopped {
            "游戏已停止"
        } else {
            "游戏已退出"
        })))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    #[test]
    fn stop_targets_only_the_verified_game() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let l = Layout::managed(1);
        let l = Layout {
            wine: temp.path().to_owned(),
            ..l
        };
        let loader = l.wine.join("wine");
        fs::copy("/bin/sleep", &loader)?;
        let exe = temp.path().join("Game Dir/YuanShen.exe");
        let arg = format!("Z:{}", exe.display().to_string().replace('/', "\\"));
        let mut child = Command::new(&loader).arg0(&arg).arg("5").spawn()?;
        let mut wrapper = Command::new(&loader).arg0("steam.exe").arg("5").spawn()?;
        let result = (|| -> Result<()> {
            let mut game = find(std::slice::from_ref(&exe), &l)?.context("test game not found")?;
            assert_eq!(game.pid.as_u32(), child.id());
            assert!(game.alive());
            game.start -= 1;
            assert!(game.stop(&l, Stop::Force).is_err());
            assert!(child.try_wait()?.is_none());
            let (tx, requests) = std::sync::mpsc::channel();
            let session = Session {
                requests,
                notify: &|s, _| {
                    if s == State::Running {
                        tx.send(Stop::Request).unwrap()
                    }
                },
            };
            let out = session.supervise(
                &Config::default(),
                &l,
                &mut child,
                &exe,
                "test",
                &mut tempfile::tempfile()?,
                || {},
            )?;
            assert_eq!(out.message, "游戏已停止");
            assert!(wrapper.try_wait()?.is_none());
            Ok(())
        })();
        for p in [&mut child, &mut wrapper] {
            let _ = p.kill();
            let _ = p.wait();
        }
        result
    }
}
