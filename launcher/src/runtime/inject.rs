use super::*;
use std::io::Write;
#[cfg(unix)]
use std::path::Component;
use std::path::{Path, PathBuf};

#[cfg(windows)]
mod windows_native;

#[cfg(unix)]
const WINE_HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/wine_helper.exe"));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Inject,
    Unload,
}
impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Inject => "注入 DLL",
            Self::Unload => "卸载 DLL",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DllValidation {
    Unconfigured,
    Checking,
    Invalid(String),
    Valid {
        dll: PathBuf,
        hooks: PathBuf,
        has_config: bool,
        has_schema: bool,
    },
}
impl DllValidation {
    pub fn is_valid(&self) -> bool {
        matches!(self, Self::Valid { .. })
    }
    pub fn message(&self) -> String {
        match self {
            Self::Unconfigured => "尚未配置该区服 DLL".into(),
            Self::Checking => "正在校验 DLL 与 hooks.json…".into(),
            Self::Invalid(error) => format!("校验失败：{error}"),
            Self::Valid {
                dll,
                hooks,
                has_config,
                has_schema,
            } => format!(
                "校验通过 · {} · {} · config.json {} · packet_schema.json {}",
                dll.display(),
                hooks.display(),
                if *has_config { "存在" } else { "未创建" },
                if *has_schema { "存在" } else { "可选" }
            ),
        }
    }
}

/// Validate that the configured DLL and its sibling `hooks.json` exist, and
/// that `hooks.json` is valid JSON. The DLL itself locates its directory via
/// GetModuleFileNameA, so optional files must live beside it.
pub fn validate_dll(path: Option<&Path>) -> DllValidation {
    let Some(path) = path.filter(|p| !p.as_os_str().is_empty()) else {
        return DllValidation::Unconfigured;
    };
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => return DllValidation::Invalid(format!("DLL 不可用：{} ({error})", path.display())),
    };
    if !metadata.is_file() {
        return DllValidation::Invalid(format!("DLL 路径不是文件：{}", path.display()));
    }
    let real = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let directory = match real.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let hooks = directory.join("hooks.json");
    match fs::metadata(&hooks) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => {
            return DllValidation::Invalid(format!("hooks.json 不是文件：{}", hooks.display()));
        }
        Err(error) => {
            return DllValidation::Invalid(format!(
                "缺少同目录 hooks.json：{} ({error})",
                hooks.display()
            ));
        }
    }
    let file = match File::open(&hooks) {
        Ok(file) => file,
        Err(error) => {
            return DllValidation::Invalid(format!("无法读取 hooks.json：{} ({error})", hooks.display()));
        }
    };
    let reader = std::io::BufReader::with_capacity(256 * 1024, file);
    if let Err(error) = serde_json::from_reader::<_, serde::de::IgnoredAny>(reader) {
        return DllValidation::Invalid(format!("hooks.json JSON 无效：{} ({error})", hooks.display()));
    }
    let has_config = directory.join("config.json").is_file();
    let has_schema = directory.join("packet_schema.json").is_file();
    DllValidation::Valid {
        dll: real,
        hooks,
        has_config,
        has_schema,
    }
}

#[cfg(unix)]
fn lexical_absolute(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    normalized
}

#[cfg(unix)]
fn windows_path_for_drive(letter: char, remainder: &Path) -> String {
    let mut parts = Vec::new();
    for component in remainder.components() {
        if let Component::Normal(part) = component {
            parts.push(part.to_string_lossy().replace('/', "\\"));
        }
    }
    let drive = letter.to_ascii_uppercase();
    if parts.is_empty() {
        format!("{drive}:\\")
    } else {
        format!("{drive}:\\{}", parts.join("\\"))
    }
}

/// Convert a host path to a Windows path using the prefix's `dosdevices`
/// symlinks (longest canonical target wins), falling back to `Z:\`.
#[cfg(unix)]
pub(crate) fn wine_windows_path(prefix: &Path, path: &Path) -> String {
    let lexical = lexical_absolute(path);
    let input = lexical.canonicalize().unwrap_or(lexical);
    let dosdevices = prefix.join("dosdevices");
    let mut best: Option<(usize, char, PathBuf)> = None;
    if let Ok(entries) = fs::read_dir(&dosdevices) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let bytes = name.as_bytes();
            if bytes.len() != 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
                continue;
            }
            let Ok(target) = entry.path().canonicalize() else {
                continue;
            };
            if !input.starts_with(&target) {
                continue;
            }
            let length = target.as_os_str().len();
            if best.as_ref().is_none_or(|(best_len, _, _)| length > *best_len) {
                best = Some((length, bytes[0] as char, target));
            }
        }
    }
    if let Some((_, letter, target)) = best {
        let remainder = input.strip_prefix(&target).unwrap_or_else(|_| Path::new(""));
        return windows_path_for_drive(letter, remainder);
    }
    let fallback = input.strip_prefix("/").unwrap_or(&input);
    windows_path_for_drive('Z', fallback)
}

pub(super) struct Reporter<'a> {
    file: &'a mut File,
    sink: &'a mut dyn FnMut(&str),
}
impl Reporter<'_> {
    pub(super) fn line(&mut self, message: &str) {
        let stamp = jiff::Zoned::now().strftime("%m-%d %H:%M:%S");
        let _ = writeln!(self.file, "{stamp}  {message}");
        (self.sink)(message);
    }
}

pub fn perform(cfg: &Config, operation: Operation, sink: &mut dyn FnMut(&str)) -> Result<String> {
    let scan = scan(cfg);
    let l = scan.selected().context("未选择运行环境")?;
    fs::create_dir_all(&l.state)?;
    let log_path = l
        .state
        .join(format!("ginshin-{}.log", cfg.region.key()));
    let mut file = File::options()
        .create(true)
        .append(true)
        .open(&log_path)
        .with_context(|| format!("无法打开运行日志：{}", log_path.display()))?;
    let mut reporter = Reporter {
        file: &mut file,
        sink,
    };
    reporter.line(&format!("{} · {}", operation.label(), cfg.region.exe()));
    let result = perform_inner(cfg, operation, l, &mut reporter);
    match &result {
        Ok(message) => reporter.line(&format!("{}成功 · {message}", operation.label())),
        Err(error) => reporter.line(&format!("{}失败 · {error:#}", operation.label())),
    }
    result
}

fn perform_inner(
    cfg: &Config,
    operation: Operation,
    l: &Layout,
    reporter: &mut Reporter<'_>,
) -> Result<String> {
    let dll = cfg
        .dll()
        .context(format!("未配置{} DLL", cfg.region.title()))?
        .to_path_buf();
    match operation {
        Operation::Inject => {
            let validation = validate_dll(Some(&dll));
            if !validation.is_valid() {
                let message = validation.message();
                reporter.line(&format!("[!] {message}"));
                bail!("{message}");
            }
            let game_dir = session::active_game_dir(cfg, l)?
                .unwrap_or_else(|| cfg.game().to_path_buf());
            ensure!(
                game_dir.is_dir(),
                "游戏目录不存在：{}",
                game_dir.display()
            );
            #[cfg(unix)]
            {
                let prefix = l.state.join("prefix");
                ensure!(prefix.is_dir(), "Wine Prefix 不存在：{}", prefix.display());
                let dll_win = wine_windows_path(&prefix, &dll);
                let game_win = wine_windows_path(&prefix, &game_dir);
                let args = vec![
                    "--inject".to_owned(),
                    "--process".to_owned(),
                    cfg.region.exe().to_owned(),
                    "--dll".to_owned(),
                    dll_win.clone(),
                    "--game-dir".to_owned(),
                    game_win.clone(),
                ];
                reporter.line(&format!("[*] DLL Windows 路径 = {dll_win}"));
                reporter.line(&format!("[*] 游戏目录 Windows 路径 = {game_win}"));
                run_wine_helper(l, &prefix, args, reporter)
            }
            #[cfg(windows)]
            {
                windows_native::execute(cfg, operation, l, &dll, &game_dir, reporter)
            }
        }
        Operation::Unload => {
            #[cfg(unix)]
            {
                let name = dll
                    .file_name()
                    .and_then(|name| name.to_str())
                    .filter(|name| !name.is_empty())
                    .context("DLL 路径缺少文件名")?
                    .to_owned();
                let prefix = l.state.join("prefix");
                ensure!(prefix.is_dir(), "Wine Prefix 不存在：{}", prefix.display());
                let args = vec![
                    "--unload".to_owned(),
                    "--process".to_owned(),
                    cfg.region.exe().to_owned(),
                    "--dll-name".to_owned(),
                    name,
                ];
                run_wine_helper(l, &prefix, args, reporter)
            }
            #[cfg(windows)]
            {
                windows_native::execute(cfg, operation, l, &dll, cfg.game(), reporter)
            }
        }
    }
}

#[cfg(unix)]
fn run_wine_helper(
    l: &Layout,
    prefix: &Path,
    args: Vec<String>,
    reporter: &mut Reporter<'_>,
) -> Result<String> {
    let mut temp = tempfile::Builder::new()
        .prefix("ginshin-helper-")
        .suffix(".exe")
        .tempfile_in(&l.state)
        .context("无法创建临时 helper")?;
    temp.write_all(WINE_HELPER)
        .context("无法写入临时 helper")?;
    temp.flush()?;
    let helper_win = wine_windows_path(prefix, temp.path());
    let mut cmd = super::wine(l, "wine");
    cmd.env("WINEDEBUG", "-all").arg(&helper_win).args(&args);
    reporter.line(&format!("[*] helper = {helper_win}"));
    let output = cmd.output().with_context(|| {
        format!(
            "无法启动 Wine：{}",
            l.wine.join("bin/wine").display()
        )
    })?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut lines = Vec::new();
    for line in stdout.lines().chain(stderr.lines()) {
        if !line.trim().is_empty() {
            let line = line.trim_end_matches('\r').to_owned();
            reporter.line(&line);
            lines.push(line);
        }
    }
    if !output.status.success() {
        let code = output
            .status
            .code()
            .map_or_else(|| "signal".to_owned(), |code| code.to_string());
        let detail = lines
            .iter()
            .rev()
            .find(|line| line.trim_start().starts_with("[!]"))
            .or_else(|| lines.last())
            .map(String::as_str)
            .unwrap_or("helper 未输出诊断");
        bail!("Wine helper 退出码 {code}：{detail}");
    }
    Ok(lines
        .iter()
        .rev()
        .find(|line| line.trim_start().starts_with("[ok]"))
        .cloned()
        .unwrap_or_else(|| "操作完成".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn dosdevices_conversion_prefers_longest_match_and_normalizes() -> Result<()> {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir()?;
        let prefix = tmp.path().join("prefix");
        let drive_c = prefix.join("drive_c");
        let games = drive_c.join("Games");
        fs::create_dir_all(games.join("My Game"))?;
        fs::create_dir_all(prefix.join("dosdevices"))?;
        symlink("../drive_c", prefix.join("dosdevices/c:"))?;
        symlink(&games, prefix.join("dosdevices/d:"))?;
        symlink("/", prefix.join("dosdevices/z:"))?;
        assert_eq!(
            wine_windows_path(&prefix, &drive_c.join("Windows")),
            r"C:\Windows"
        );
        assert_eq!(
            wine_windows_path(&prefix, &games.join("My Game")),
            r"D:\My Game"
        );
        let alias = tmp.path().join("games-alias");
        symlink(&games, &alias)?;
        assert_eq!(
            wine_windows_path(&prefix, &alias.join("My Game")),
            r"D:\My Game"
        );
        assert_eq!(wine_windows_path(&prefix, Path::new("/")), "Z:\\");
        let plain = tmp.path().join("plain-prefix");
        assert_eq!(
            wine_windows_path(&plain, Path::new("/nonexistent_ginshin/a//b/./c/")),
            r"Z:\nonexistent_ginshin\a\b\c"
        );
        Ok(())
    }

    #[test]
    fn dll_validation_checks_file_siblings_and_json() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dll = tmp.path().join("Dragon.dll");
        assert!(matches!(
            validate_dll(Some(&dll)),
            DllValidation::Invalid(_)
        ));
        fs::write(&dll, b"MZ")?;
        assert!(matches!(
            validate_dll(Some(&dll)),
            DllValidation::Invalid(_)
        ));
        fs::write(tmp.path().join("hooks.json"), b"{not json")?;
        assert!(matches!(
            validate_dll(Some(&dll)),
            DllValidation::Invalid(_)
        ));
        fs::write(tmp.path().join("hooks.json"), br#"{"hooks": []}"#)?;
        let valid = validate_dll(Some(&dll));
        assert!(valid.is_valid(), "{}", valid.message());
        assert!(matches!(validate_dll(None), DllValidation::Unconfigured));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn embedded_helper_is_win64_without_mingw_runtime_dlls() -> Result<()> {
        let bytes = WINE_HELPER;
        ensure!(bytes.starts_with(b"MZ"), "missing MZ header");
        let pe = u32::from_le_bytes(bytes[0x3c..0x40].try_into()?) as usize;
        ensure!(&bytes[pe..pe + 4] == b"PE\0\0", "missing PE header");
        ensure!(
            u16::from_le_bytes(bytes[pe + 4..pe + 6].try_into()?) == 0x8664,
            "helper is not AMD64"
        );
        let sections = u16::from_le_bytes(bytes[pe + 6..pe + 8].try_into()?) as usize;
        let optional_size = u16::from_le_bytes(bytes[pe + 20..pe + 22].try_into()?) as usize;
        let optional = pe + 24;
        ensure!(
            u16::from_le_bytes(bytes[optional..optional + 2].try_into()?) == 0x20b,
            "helper is not PE32+"
        );
        let import_rva =
            u32::from_le_bytes(bytes[optional + 120..optional + 124].try_into()?) as usize;
        ensure!(import_rva != 0, "helper has no import directory");
        let section_header = optional + optional_size;
        let rva_to_offset = |rva: usize| -> Option<usize> {
            for index in 0..sections {
                let base = section_header + index * 40;
                let virtual_size =
                    u32::from_le_bytes(bytes[base + 8..base + 12].try_into().ok()?) as usize;
                let virtual_address =
                    u32::from_le_bytes(bytes[base + 12..base + 16].try_into().ok()?) as usize;
                let raw_size =
                    u32::from_le_bytes(bytes[base + 16..base + 20].try_into().ok()?) as usize;
                let raw_pointer =
                    u32::from_le_bytes(bytes[base + 20..base + 24].try_into().ok()?) as usize;
                let extent = virtual_size.max(raw_size);
                if rva >= virtual_address && rva < virtual_address + extent {
                    return Some(raw_pointer + (rva - virtual_address));
                }
            }
            None
        };
        let mut offset = rva_to_offset(import_rva).context("import RVA unmapped")?;
        let mut imports = Vec::new();
        loop {
            ensure!(offset + 20 <= bytes.len(), "truncated import descriptor");
            let descriptor = &bytes[offset..offset + 20];
            if descriptor.iter().all(|&byte| byte == 0) {
                break;
            }
            let name_rva = u32::from_le_bytes(descriptor[12..16].try_into()?) as usize;
            if name_rva != 0
                && let Some(name_offset) = rva_to_offset(name_rva)
            {
                let end = bytes[name_offset..]
                    .iter()
                    .position(|&byte| byte == 0)
                    .context("unterminated import name")?;
                imports.push(
                    String::from_utf8_lossy(&bytes[name_offset..name_offset + end])
                        .to_ascii_lowercase(),
                );
            }
            offset += 20;
        }
        ensure!(
            imports.iter().any(|name| name == "kernel32.dll"),
            "kernel32.dll import missing: {imports:?}"
        );
        for name in &imports {
            ensure!(
                !name.contains("libstdc++")
                    && !name.contains("libgcc")
                    && !name.contains("libwinpthread"),
                "mingw runtime DLL import found: {name}"
            );
        }
        Ok(())
    }
}
