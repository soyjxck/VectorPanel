//! Preferences are deliberately separate from runtime state. Loading a layout
//! never enumerates games, starts PresentMon, enables the HUD or selects a GPU.
use super::{State, hud::Layout, profiles::Profiles};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

const FILE: &str = "performance.json";

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    layout: Layout,
    presentmon: Option<PathBuf>,
    #[serde(skip_serializing_if = "Profiles::empty")]
    profiles: Profiles,
    #[serde(skip_serializing_if = "Option::is_none")]
    rustburner: Option<u32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    follow_games: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    follow_dlss: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    auto_reports: bool,
}

impl State {
    pub(super) fn load_from(
        dir: &Path,
        discover: impl FnOnce() -> Option<PathBuf>,
    ) -> Result<Self> {
        let saved: Preferences = match fs::read(dir.join(FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == ErrorKind::NotFound => Preferences::default(),
            Err(error) => return Err(error.into()),
        };
        let mut state = Self {
            hud: saved.layout,
            profiles: saved.profiles,
            burner: saved.rustburner.filter(|v| *v <= 31),
            ..Self::default()
        };
        // A remembered path is only a selection. The tracing worker still
        // reopens and verifies the executable on every explicit start.
        state.game.path = saved.presentmon.or_else(discover);
        state.game.automatic = saved.follow_games && state.game.path.is_some();
        state.dlss.follow = saved.follow_dlss;
        state.game.reports = saved.auto_reports;
        Ok(state)
    }

    fn save_to(&self, dir: &Path) -> Result<()> {
        let saved = Preferences {
            layout: self.hud.clone(),
            presentmon: self.game.path.clone(),
            profiles: self.profiles.clone(),
            rustburner: self.burner,
            follow_games: self.game.automatic,
            follow_dlss: self.dlss.follow,
            auto_reports: self.game.reports,
        };
        fs::create_dir_all(dir)?;
        let file = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer_pretty(&file, &saved)?;
        file.as_file().sync_all()?;
        file.persist(dir.join(FILE))?;
        Ok(())
    }

    pub(super) fn save_preferences(&mut self) {
        if cfg!(feature = "ui-smoke-test") {
            return;
        }
        self.preferences_error = crate::updater::data_dir()
            .and_then(|dir| self.save_to(&dir))
            .err()
            .map(|error| format!("Cannot save performance preferences. {error:#}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir() -> Result<tempfile::TempDir> {
        Ok(tempfile::tempdir_in(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target"),
        )?)
    }

    #[test]
    fn restores_only_layout_and_path_and_can_forget_them_independently() -> Result<()> {
        let dir = test_dir()?;
        let path = dir.path().join("PresentMon-2.5.1-x64.exe");
        let mut state = State::load_from(dir.path(), || None)?;
        assert!(!dir.path().join(FILE).exists());
        assert!(state.hud == Layout::default());
        state.hud = serde_json::from_str(
            r#"{"display":"panel-2","corner":"bottom_right","graph":false,"frames":[true,false,true]}"#,
        )?;
        state.game.path = Some(path.clone());
        state.overlay = true;
        state.selected = "GPU-A".to_owned();
        state.save_to(dir.path())?;
        let json: serde_json::Value = serde_json::from_slice(&fs::read(dir.path().join(FILE))?)?;
        let object = json.as_object().unwrap();
        assert_eq!(object.len(), 2);
        assert!(object.contains_key("layout") && object.contains_key("presentmon"));

        let mut restored = State::load_from(dir.path(), || panic!("saved path takes precedence"))?;
        assert!(restored.hud == state.hud);
        assert_eq!(restored.hud.display.as_deref(), Some("panel-2"));
        assert_eq!(restored.game.path.as_ref(), Some(&path));
        assert!(!restored.game.monitoring() && !restored.overlay);
        assert!(restored.selected.is_empty() && restored.monitor.is_none());
        restored.game.path = None;
        restored.save_to(dir.path())?;
        let after = State::load_from(dir.path(), || None)?;
        assert!(after.game.path.is_none() && after.hud == state.hud);
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn discovers_the_packaged_helper_before_restoring_opt_in_tracking() -> Result<()> {
        let dir = test_dir()?;
        let helper = dir.path().join("PresentMon-2.5.1-x64.exe");
        let discover = || Some(helper.clone());
        let first = State::load_from(dir.path(), discover)?;
        assert_eq!(first.game.path.as_ref(), Some(&helper));
        assert!(!first.game.automatic && !first.game.monitoring());
        fs::write(dir.path().join(FILE), r#"{"follow_games":true}"#)?;
        let followed = State::load_from(dir.path(), discover)?;
        assert!(followed.game.automatic && !followed.game.monitoring());
        let absent = State::load_from(dir.path(), || None)?;
        assert!(!absent.game.automatic && !absent.game.monitoring());
        Ok(())
    }

    #[test]
    fn partial_or_damaged_files_never_enable_runtime_state_or_trigger_writes() -> Result<()> {
        let dir = test_dir()?;
        let file = dir.path().join(FILE);
        fs::write(
            &file,
            r#"{"layout":{},"pid":123,"overlay":true,"selected":"GPU-A"}"#,
        )?;
        let state = State::load_from(dir.path(), || None)?;
        assert!(state.hud == Layout::default());
        assert!(!state.overlay && !state.game.monitoring() && state.selected.is_empty());
        fs::write(&file, b"{")?;
        assert!(State::load_from(dir.path(), || None).is_err());
        assert_eq!(fs::read(file)?, b"{");
        Ok(())
    }
}
