use super::{App, picker::Picker, theme::*};
use crate::widgets::*;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Default)]
pub(super) struct Panel {
    dialog: Picker<Choice>,
    error: Option<String>,
}

enum Choice {
    App(&'static str, PathBuf),
    /// One report to open in RustCap, or two to compare.
    Reports(Vec<PathBuf>),
}

impl App {
    /// Every frame, so a choice counts even after leaving the page.
    pub(super) fn finish_companion_dialog(&mut self) {
        let Some(choice) = self.companions.dialog.take() else {
            return;
        };
        let app = &mut self.driver.app;
        let result = match choice {
            Choice::App(name, exe) => {
                if exe
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                    && exe.is_absolute()
                    && exe.is_file()
                {
                    *(if name == "RustCap" {
                        &mut app.rustcap
                    } else {
                        &mut app.rustburner
                    }) = Some(exe);
                    self.driver.save_preferences();
                    Ok(())
                } else {
                    Err("Choose an existing Windows executable.".to_owned())
                }
            }
            Choice::Reports(files) => match (&files[..], &app.rustcap) {
                ([first, second], _) if first == second => {
                    Err("Select two different benchmark files.".to_owned())
                }
                (_, Some(exe)) => launch("RustCap", exe, &files),
                (_, None) => Ok(()),
            },
        };
        self.companions.error = result.err();
    }

    pub(super) fn companion_controls(&mut self, ui: &mut Ui) {
        ui.label(note(
            "Use RustBurner for tuning or open a saved frame report in RustCap.",
        ));
        let panel = &mut self.companions;
        let mut changed = false;
        ui.add_enabled_ui(!panel.dialog.busy(), |ui| {
            for (name, path) in [
                ("RustCap", &mut self.driver.app.rustcap),
                ("RustBurner", &mut self.driver.app.rustburner),
            ] {
                ui.horizontal_wrapped(|ui| {
                    if regular(ui, &format!("Choose {name}")).clicked() {
                        panel.dialog.open(ui.ctx(), move || {
                            rfd::FileDialog::new()
                                .set_title(format!("Choose {name}.exe"))
                                .add_filter("Windows app", &["exe"])
                                .pick_file()
                                .map(|exe| Choice::App(name, exe))
                        });
                    }
                    let Some(exe) = path.as_ref() else { return };
                    if regular(ui, &format!("Open {name}"))
                        .on_hover_text(exe.display().to_string())
                        .clicked()
                        && let Err(error) = launch(name, exe, &[])
                    {
                        panel.error = Some(error);
                    }
                    if name == "RustCap" {
                        if regular(ui, "Open benchmark…").clicked() {
                            panel.dialog.open(ui.ctx(), || {
                                let file = pick_report("Open benchmark in RustCap")?;
                                Some(Choice::Reports(vec![file]))
                            });
                        }
                        if regular(ui, "Compare benchmarks…").clicked() {
                            panel.dialog.open(ui.ctx(), || {
                                let first = pick_report("Choose the baseline benchmark")?;
                                let second = pick_report("Choose the comparison benchmark")?;
                                Some(Choice::Reports(vec![first, second]))
                            });
                        }
                    }
                    if flat(ui, "Forget").clicked() {
                        *path = None;
                        changed = true;
                    }
                });
            }
        });
        if changed {
            self.driver.save_preferences();
            panel.error = None;
        }
        if let Some(error) = &panel.error {
            status(ui, error, Tone::Warning);
        }
    }
}

fn launch(name: &str, exe: &Path, files: &[PathBuf]) -> Result<(), String> {
    let mut command = Command::new(exe);
    if files.len() == 2 {
        command.arg("--compare");
    }
    command.args(files);
    crate::library::shelf::start(command).map_err(|e| format!("Could not start {name}. {e}"))
}

fn pick_report(title: &str) -> Option<PathBuf> {
    let mut picker = rfd::FileDialog::new()
        .set_title(title)
        .add_filter("PresentMon frame data", &["csv"]);
    if let Ok(dir) = crate::performance::frames::reports_dir()
        && dir.is_dir()
    {
        picker = picker.set_directory(dir);
    }
    picker.pick_file()
}
