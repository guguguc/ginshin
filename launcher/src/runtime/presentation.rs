use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncMode {
    Immediate,
    Game,
    Vsync,
}

pub(super) struct MacOptions {
    sync: SyncMode,
    source: &'static str,
    pub hud: bool,
    pub guard: bool,
    defer: bool,
    direct: bool,
}

impl MacOptions {
    pub fn resolve(cfg: &Config, l: &Layout) -> Self {
        let base = mac_root();
        Self::from_inputs(
            cfg,
            |name| std::env::var(name).ok().filter(|s| !s.is_empty()),
            |name| base.join(name).exists() || l.root.join(name).exists(),
            cfg.game().join("dxvk.conf").is_file(),
        )
    }

    fn from_inputs(
        cfg: &Config,
        env: impl Fn(&str) -> Option<String>,
        off: impl Fn(&str) -> bool,
        local: bool,
    ) -> Self {
        let (sync, source) = if env("DXVK_CONFIG_FILE").is_some() || env("DXVK_CONFIG").is_some() {
            (SyncMode::Game, "外部 DXVK 配置")
        } else if local {
            (SyncMode::Game, "游戏目录 dxvk.conf")
        } else if off("immediate.off") {
            (SyncMode::Game, "immediate.off")
        } else {
            match env("GENSHIN_IMMEDIATE").as_deref() {
                Some("0") => (SyncMode::Game, "GENSHIN_IMMEDIATE=0"),
                Some("1") => (SyncMode::Immediate, "GENSHIN_IMMEDIATE=1"),
                _ => (cfg.sync_mode, "启动器设置"),
            }
        };
        Self {
            sync,
            source,
            hud: cfg.hud && !off("hud.off") && env("GENSHIN_HUD").as_deref() != Some("0"),
            guard: cfg.window_guard
                && !off("window-guard.off")
                && env("GENSHIN_WINDOW_GUARD").as_deref() != Some("0"),
            defer: cfg.defer_acquire && env("DXVK_NVK_DEFER_ACQUIRE").as_deref() != Some("0"),
            direct: cfg.direct_present
                && !(env("NVMTL_PROCESS_ENV").as_deref() == Some("1")
                    && env("NVK_METAL_DIRECT").as_deref() == Some("0")),
        }
    }

    pub fn describe(&self) -> String {
        let sync = match self.sync {
            SyncMode::Immediate => "关闭垂直同步 · dxgi.syncInterval = 0",
            SyncMode::Game => "不强制垂直同步",
            SyncMode::Vsync => "开启垂直同步 · dxgi.syncInterval = 1",
        };
        format!(
            "{sync}（{}）\nHUD: {} · 窗口纠正: {}\n{}\n{}",
            self.source,
            if self.hud { "开" } else { "关" },
            if self.guard { "开" } else { "关" },
            if self.defer {
                "延迟获取: DXVK 默认（仅 Immediate）"
            } else {
                "DXVK_NVK_DEFER_ACQUIRE=0"
            },
            if self.direct {
                "直接呈现: 驱动默认（兼容时启用）"
            } else {
                "NVMTL_PROCESS_ENV=1 NVK_METAL_DIRECT=0"
            }
        )
    }

    pub fn apply(&self, cmd: &mut Command, dir: &Path) -> Result<()> {
        if !self.defer {
            cmd.env("DXVK_NVK_DEFER_ACQUIRE", "0");
        }
        if !self.direct {
            cmd.env("NVMTL_PROCESS_ENV", "1")
                .env("NVK_METAL_DIRECT", "0");
        }
        let (name, contents) = match self.sync {
            SyncMode::Game => return Ok(()),
            SyncMode::Immediate => (
                "dxvk-immediate.conf",
                include_str!("../../../macos/dxvk-immediate.conf"),
            ),
            SyncMode::Vsync => (
                "dxvk-vsync.conf",
                "[YuanShen.exe]\ndxgi.syncInterval = 1\n\n[GenshinImpact.exe]\ndxgi.syncInterval = 1\n",
            ),
        };
        fs::create_dir_all(dir)?;
        let path = dir.join(name);
        if fs::read_to_string(&path).ok().as_deref() != Some(contents) {
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            tmp.write_all(contents.as_bytes())?;
            tmp.persist(&path)?;
        }
        cmd.env("DXVK_CONFIG_FILE", path);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn user_config_and_legacy_controls_take_precedence() -> Result<()> {
        let cfg: Config = serde_json::from_str(r#"{"managed":false,"ssd":true}"#)?;
        let dir = tempfile::tempdir()?;
        for (key, local, off) in [
            ("DXVK_CONFIG_FILE", false, false),
            ("DXVK_CONFIG", false, false),
            ("GENSHIN_IMMEDIATE", false, false),
            ("", true, false),
            ("", false, true),
        ] {
            let options = MacOptions::from_inputs(
                &cfg,
                |k| (k == key).then(|| "0".to_string()),
                |_| off,
                local,
            );
            let mut cmd = Command::new("wine");
            options.apply(&mut cmd, dir.path())?;
            assert_eq!(cmd.get_envs().count(), 0);
        }
        assert_eq!(fs::read_dir(dir.path())?.count(), 0);
        for (mode, value) in [(SyncMode::Immediate, 0), (SyncMode::Vsync, 1)] {
            let mut cfg = cfg.clone();
            cfg.sync_mode = mode;
            cfg.direct_present = false;
            cfg.defer_acquire = false;
            let mut cmd = Command::new("wine");
            MacOptions::from_inputs(&cfg, |_| None, |_| false, false)
                .apply(&mut cmd, dir.path())?;
            let vars: std::collections::HashMap<_, _> = cmd
                .get_envs()
                .map(|(k, v)| (k.to_str().unwrap(), v.unwrap().to_str().unwrap()))
                .collect();
            assert_eq!(vars["NVMTL_PROCESS_ENV"], "1");
            assert_eq!(vars["NVK_METAL_DIRECT"], "0");
            assert_eq!(vars["DXVK_NVK_DEFER_ACQUIRE"], "0");
            assert_eq!(
                fs::read_to_string(vars["DXVK_CONFIG_FILE"])?
                    .matches(&format!("dxgi.syncInterval = {value}"))
                    .count(),
                2
            );
        }
        Ok(())
    }
}
