//! Preferences are deliberately separate from runtime state. Loading a layout
//! never enumerates games, starts PresentMon, enables the HUD or selects a GPU.
use super::{State, hud::Layout, profiles::Profiles};
use crate::{performance::frames, settings, ui::pending::Pending, widgets::Context};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const FILE: &str = "performance.json";

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    layout: Layout,
    presentmon: Option<PathBuf>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    presentmon_forgotten: bool,
    #[serde(skip_serializing_if = "Profiles::empty")]
    profiles: Profiles,
    #[serde(skip_serializing_if = "Option::is_none")]
    rustburner: Option<u32>,
    // On by default, so always write these. Older files left both out when off.
    #[serde(default)]
    follow_games: Option<bool>,
    follow_dlss: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    auto_reports: bool,
}

// A setting missing from an older file gets the same value as on a first run.
impl Default for Preferences {
    fn default() -> Self {
        State::default().preferences()
    }
}

/// Changes that wait for the end of a drag. Dropped with the app, which saves
/// what is still waiting.
#[derive(Default)]
pub(super) struct Unsaved {
    pending: Pending,
    latest: Option<Preferences>,
}

impl Drop for Unsaved {
    fn drop(&mut self) {
        if let Some(latest) = self.latest.take() {
            let _ = write(&latest);
        }
    }
}

fn write(preferences: &Preferences) -> Result<()> {
    if cfg!(any(test, feature = "ui-smoke-test")) {
        return Ok(());
    }
    settings::save(&crate::updater::data_dir()?.join(FILE), preferences)
}

impl State {
    pub(super) fn load_from(
        dir: &Path,
        discover: impl FnOnce() -> Option<PathBuf>,
    ) -> Result<Self> {
        let saved: Preferences = settings::load(&dir.join(FILE))?.unwrap_or_default();
        let mut state = Self {
            hud: saved.layout,
            profiles: saved.profiles,
            burner: saved.rustburner.filter(|v| *v <= 31),
            ..Self::default()
        };
        // A remembered path is only a selection. The tracing worker still
        // reopens and verifies the executable on every explicit start.
        state.game.forgotten = saved.presentmon_forgotten;
        state.game.path = match saved.presentmon {
            _ if saved.presentmon_forgotten => None,
            Some(path) if path.is_file() => Some(path),
            moved => discover().or(moved),
        };
        // Reports without following were started by hand. Don't begin to record
        // every game just because an older file has no key for it.
        state.game.automatic = saved.follow_games.unwrap_or(!saved.auto_reports);
        state.dlss.follow = saved.follow_dlss;
        state.game.reports = saved.auto_reports;
        Ok(state)
    }

    fn preferences(&self) -> Preferences {
        Preferences {
            layout: self.hud.clone(),
            // Found again at every start, also after a portable copy moves.
            presentmon: self.game.path.clone().filter(|p| !frames::bundled(p)),
            presentmon_forgotten: self.game.forgotten,
            profiles: self.profiles.clone(),
            rustburner: self.burner,
            follow_games: Some(self.game.automatic),
            follow_dlss: self.dlss.follow,
            auto_reports: self.game.reports,
        }
    }

    pub(super) fn save_preferences(&mut self) {
        self.unsaved.pending.flush();
        self.unsaved.latest = None;
        self.preferences_error = write(&self.preferences())
            .err()
            .map(|error| format!("Cannot save performance preferences. {error:#}"));
    }

    pub(super) fn save_later(&mut self, ctx: &Context) {
        self.unsaved.pending.mark(ctx);
        self.unsaved.latest = Some(self.preferences());
    }

    pub(super) fn save_when_due(&mut self, ctx: &Context) {
        if self.unsaved.pending.due(ctx) {
            self.save_preferences();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    impl State {
        fn save_to(&self, dir: &Path) -> Result<()> {
            settings::save(&dir.join(FILE), &self.preferences())
        }
    }

    fn test_dir() -> Result<tempfile::TempDir> {
        Ok(tempfile::tempdir_in(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("target"),
        )?)
    }

    #[test]
    fn restores_only_layout_and_path_and_can_forget_them_independently() -> Result<()> {
        let dir = test_dir()?;
        let path = dir.path().join("PresentMon-2.5.1-x64.exe");
        fs::write(&path, b"")?;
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
        let keys: Vec<_> = json.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            ["layout", "presentmon", "follow_games", "follow_dlss"]
        );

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
        assert_eq!(fs::read_dir(dir.path())?.count(), 2);
        Ok(())
    }

    #[test]
    fn a_moved_presentmon_is_found_again_but_a_forgotten_one_is_not() -> Result<()> {
        let dir = test_dir()?;
        let old = dir.path().join("old.exe");
        let new = dir.path().join("new.exe");
        let mut state = State::default();
        state.game.path = Some(old.clone());
        state.save_to(dir.path())?;
        let moved = State::load_from(dir.path(), || Some(new.clone()))?;
        assert_eq!(moved.game.path, Some(new.clone()));
        let missing = State::load_from(dir.path(), || None)?;
        assert_eq!(missing.game.path, Some(old));

        let bundled = std::env::current_exe()?.with_file_name("PresentMon-2.5.1-x64.exe");
        state.game.path = Some(bundled);
        assert!(state.preferences().presentmon.is_none());

        state.game.path = None;
        state.game.forgotten = true;
        state.save_to(dir.path())?;
        let forgotten = State::load_from(dir.path(), || Some(new))?;
        assert!(forgotten.game.forgotten && forgotten.game.path.is_none());
        Ok(())
    }

    #[test]
    fn a_drag_is_saved_later_and_any_save_covers_it() {
        let ctx = Context::default();
        let mut state = State::default();
        state.save_later(&ctx);
        state.save_when_due(&ctx);
        assert!(state.unsaved.latest.is_some());
        state.save_preferences();
        assert!(state.unsaved.latest.is_none() && !state.unsaved.pending.flush());
    }

    #[test]
    fn follows_games_from_the_first_run_until_switched_off() -> Result<()> {
        let dir = test_dir()?;
        let helper = dir.path().join("PresentMon-2.5.1-x64.exe");
        let discover = || Some(helper.clone());
        let first = State::load_from(dir.path(), discover)?;
        assert_eq!(first.game.path.as_ref(), Some(&helper));
        assert!(first.game.following() && first.dlss.follow && !first.game.monitoring());

        // 0.15.1 and earlier left the key out when following was off.
        fs::write(dir.path().join(FILE), r#"{"layout":{}}"#)?;
        let mut upgraded = State::load_from(dir.path(), discover)?;
        assert!(upgraded.game.following() && upgraded.dlss.follow);
        fs::write(dir.path().join(FILE), r#"{"auto_reports":true}"#)?;
        let by_hand = State::load_from(dir.path(), discover)?;
        assert!(by_hand.game.reports && !by_hand.game.following() && by_hand.dlss.follow);

        upgraded.game.automatic = false;
        upgraded.dlss.follow = false;
        upgraded.save_to(dir.path())?;
        let off = State::load_from(dir.path(), discover)?;
        assert!(!off.game.following() && !off.dlss.follow);
        Ok(())
    }

    #[test]
    fn saving_without_presentmon_keeps_following_for_later() -> Result<()> {
        let dir = test_dir()?;
        let absent = State::load_from(dir.path(), || None)?;
        assert!(absent.game.automatic && !absent.game.following());
        absent.save_to(dir.path())?;
        let helper = dir.path().join("PresentMon-2.5.1-x64.exe");
        let installed = State::load_from(dir.path(), || Some(helper))?;
        assert!(installed.game.following() && !installed.game.monitoring());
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
        assert_eq!(fs::read(&file)?, b"{");
        State::default().save_to(dir.path())?;
        assert_eq!(fs::read(dir.path().join("performance.json.bad"))?, b"{");
        assert!(State::load_from(dir.path(), || None).is_ok());
        Ok(())
    }
}
