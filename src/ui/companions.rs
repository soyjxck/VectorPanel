use super::{App, theme::*};
use crate::widgets::*;
use std::{path::PathBuf, process::Command};

impl App {
    pub(super) fn companion_controls(&mut self, ui: &mut Ui) {
        ui.label(note(
            "Use RustBurner for tuning or open a saved frame report in RustCap.",
        ));
        let mut changed = false;
        let mut error = None;
        for (name, path) in [
            ("RustCap", &mut self.driver.app.rustcap),
            ("RustBurner", &mut self.driver.app.rustburner),
        ] {
            ui.horizontal_wrapped(|ui| {
                if regular(ui, &format!("Choose {name}")).clicked()
                    && let Some(exe) = rfd::FileDialog::new()
                        .set_title(format!("Choose {name}.exe"))
                        .add_filter("Windows app", &["exe"])
                        .pick_file()
                {
                    if exe
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                        && exe.is_absolute()
                        && exe.is_file()
                    {
                        *path = Some(exe);
                        changed = true;
                    } else {
                        error = Some("Choose an existing Windows executable.".to_owned());
                    }
                }
                if let Some(exe) = path.as_ref() {
                    let open = regular(ui, &format!("Open {name}"))
                        .on_hover_text(exe.display().to_string())
                        .clicked();
                    let report = name == "RustCap" && regular(ui, "Open benchmark…").clicked();
                    let compare = name == "RustCap" && regular(ui, "Compare benchmarks…").clicked();
                    if open || report || compare {
                        let mut launch = Command::new(exe);
                        if report || compare {
                            let title = if compare {
                                "Choose the baseline benchmark"
                            } else {
                                "Open benchmark in RustCap"
                            };
                            let Some(first) = pick_report(title) else {
                                return;
                            };
                            if compare {
                                let Some(second) = pick_report("Choose the comparison benchmark")
                                else {
                                    return;
                                };
                                if first == second {
                                    error =
                                        Some("Select two different benchmark files.".to_owned());
                                    return;
                                }
                                launch.arg("--compare").arg(first).arg(second);
                            } else {
                                launch.arg(first);
                            }
                        }
                        if let Err(e) = launch.spawn() {
                            error = Some(format!("Could not start {name}. {e}"));
                        }
                    }
                    if flat(ui, "Forget").clicked() {
                        *path = None;
                        changed = true;
                    }
                }
            });
        }
        if changed {
            self.driver.save_preferences();
            self.companion_error = None;
        }
        if let Some(error) = error {
            self.companion_error = Some(error);
        }
        if let Some(error) = &self.companion_error {
            status(ui, error, Tone::Warning);
        }
    }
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
