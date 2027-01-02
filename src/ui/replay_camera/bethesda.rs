//! These PC games interpret .txt presets in their own console. We only
//! generate built-in photo commands. No Windows commands or simulated input.
use super::super::picker::Picker;
use super::{Game, Tone, Ui, flat, heading, note, regular, rule, status, toggle};
use anyhow::{Context as _, Result, ensure};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

const FILE: &str = "vpPhoto.txt";

fn executable(game: Game) -> Option<&'static str> {
    match game {
        Game::Skyrim => Some("SkyrimSE.exe"),
        Game::Fallout3 => Some("Fallout3.exe"),
        Game::NewVegas => Some("FalloutNV.exe"),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Panel {
    freeze: bool,
    hide: bool,
    message: Option<(String, Tone)>,
    // Changing the game resets the panel, so a choice always fits the game.
    picker: Picker,
}

impl Panel {
    fn commands(&self) -> String {
        let fly = if self.freeze { "tfc 1" } else { "tfc" };
        format!("{fly}\r\n{}", if self.hide { "tm\r\n" } else { "" })
    }

    fn export(&self, game: Game, exe: &Path) -> Result<PathBuf> {
        let expected = executable(game).context("Unsupported game.")?;
        ensure!(
            exe.is_absolute()
                && exe
                    .file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case(expected))
                && exe.symlink_metadata().is_ok_and(|m| m.is_file()),
            "Select {expected} in your game folder."
        );
        let dir = exe.parent().context("Game folder unavailable.")?;
        crate::capture::storage::check_directory(dir)?;
        let path = dir.join(FILE);
        let mut tmp = tempfile::NamedTempFile::new_in(dir)
            .context("Cannot create a preset in this folder.")?;
        tmp.write_all(self.commands().as_bytes())?;
        tmp.as_file().sync_all()?;
        tmp.persist_noclobber(&path)
            .map_err(|e| e.error)
            .context("Cannot save vpPhoto.txt. An existing preset will never be overwritten.")?;
        Ok(path)
    }

    pub(super) fn finish_dialog(&mut self, game: Game) {
        if let Some(path) = self.picker.take() {
            self.message = Some(match self.export(game, &path) {
                Ok(path) => (
                    format!(
                        "Saved {}. Remove that text file to uninstall.",
                        path.display()
                    ),
                    Tone::Success,
                ),
                Err(err) => (format!("{err:#}"), Tone::Error),
            });
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, game: Game) {
        let Some(exe) = executable(game) else { return };
        ui.label(heading("Free camera", 18.));
        ui.label(note("Use the PC game console in single player. Make a separate save first. Console use can affect achievements."));
        ui.label(note("Switch to third person, open the game console with ~ and enter the command below. Press Enter and close the console to move the camera."));
        toggle(ui, &mut self.freeze, "Freeze action while framing");
        let command = if self.freeze { "tfc 1" } else { "tfc" };
        ui.horizontal_wrapped(|ui| {
            ui.monospace(command);
            if flat(ui, "Copy command").clicked() {
                ui.ctx().copy_text(command.into());
            }
        });
        ui.label(note("Enter tfc again to return to your character. Use Alt+F2 for a photo if that shortcut is enabled."));
        rule(ui);
        ui.label(heading("Optional photo preset", 16.));
        toggle(ui, &mut self.hide, "Toggle the game HUD too");
        if self.hide {
            ui.label(note("tm also hides the console text. Open the console and enter tm again to recover the HUD if needed."));
        }
        ui.monospace(self.commands().trim());
        ui.label(note(format!("Select {exe} to create vpPhoto.txt beside it. Type bat vpPhoto in the game console once to enter and again to exit. Only use this preset from the normal camera and HUD.")));
        let save = ui.add_enabled_ui(!self.picker.busy(), |ui| {
            regular(ui, "Save preset beside game…").clicked()
        });
        if save.inner {
            self.picker.open(ui.ctx(), move || {
                rfd::FileDialog::new()
                    .set_title(format!("Select {exe} to save vpPhoto.txt"))
                    .add_filter("Game", &["exe"])
                    .pick_file()
            });
        }
        if let Some((s, t)) = &self.message {
            status(ui, s, *t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn presets_have_only_camera_commands_and_are_never_overwritten() -> Result<()> {
        let root = std::path::absolute("target")?;
        for game in [Game::Fallout3, Game::NewVegas, Game::Skyrim] {
            let dir = tempfile::tempdir_in(&root)?;
            let path = dir.path().join(executable(game).unwrap());
            std::fs::write(&path, b"fixture")?;
            let mut panel = Panel::default();
            assert_eq!(panel.commands(), "tfc\r\n");
            panel.freeze = true;
            panel.hide = true;
            assert!(panel.export(Game::League, &path).is_err());
            let saved = panel.export(game, &path)?;
            assert_eq!(std::fs::read_to_string(&saved)?, "tfc 1\r\ntm\r\n");
            panel.hide = false;
            assert!(panel.export(game, &path).is_err());
            assert_eq!(std::fs::read_to_string(saved)?, "tfc 1\r\ntm\r\n");
            assert_eq!(std::fs::read(&path)?, b"fixture");
        }
        Ok(())
    }
}
