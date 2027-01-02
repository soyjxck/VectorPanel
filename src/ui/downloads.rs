//! Driver downloads have their own cache. No app updates or backups live here.
use super::{picker::Picker, theme::*};
use crate::widgets::*;
use crate::{
    installer::{self, CachedInstaller},
    updater::{Updater, data_dir},
};
use anyhow::{Result, ensure};
use std::{fs, path::PathBuf};

#[derive(Default)]
pub(super) struct Downloads {
    folder: Option<PathBuf>,
    package: Option<PathBuf>,
    entries: Vec<CachedInstaller>,
    review: bool,
    picker: Picker,
    message: Option<(String, Tone)>,
}

fn total(entries: &[CachedInstaller]) -> String {
    let size = entries.iter().map(|entry| entry.size).sum::<u64>();
    if size >= 1_000_000_000 {
        format!("{:.2} GB", size as f64 / 1e9)
    } else {
        format!("{:.1} MB", size as f64 / 1e6)
    }
}

fn open_folder(driver: &Updater) -> Result<()> {
    let folder = driver.download_dir()?;
    if driver.app.download_folder.is_none() {
        fs::create_dir_all(&folder)?;
    }
    installer::check_directory(&folder)?;
    crate::explorer::open(&folder)
}

impl Downloads {
    fn load(&mut self, folder: PathBuf, driver: &Updater) {
        self.message = None;
        self.entries = match driver
            .download_dir()
            .and_then(|dir| installer::downloads(&dir))
        {
            Ok(entries) => entries,
            Err(err) => {
                self.message = Some((
                    format!("Could not list driver downloads. {err:#}"),
                    Tone::Warning,
                ));
                Vec::new()
            }
        };
        self.folder = Some(folder);
        self.package = driver.package.clone();
    }

    pub(super) fn show(&mut self, ui: &mut Ui, driver: &mut Updater) {
        let custom = driver.app.download_folder.is_some();
        let folder = match driver
            .app
            .download_folder
            .clone()
            .or_else(|| data_dir().ok().map(|p| p.join("downloads")))
        {
            Some(folder) => folder,
            None => {
                status(
                    ui,
                    "The default download folder is unavailable.",
                    Tone::Error,
                );
                return;
            }
        };
        let busy = driver.task().is_some();
        if !self.review && (self.folder.as_ref() != Some(&folder) || self.package != driver.package)
        {
            self.load(folder.clone(), driver);
        }
        let mut action = self
            .picker
            .take()
            .map(|dir| driver.set_download_dir(Some(dir)));
        ui.horizontal(|ui| {
            ui.label(heading("Driver download folder", 14.));
            right(ui, |ui| {
                ui.add_enabled_ui(!busy && !self.picker.busy(), |ui| {
                    if regular(ui, "Choose folder…").clicked() {
                        let folder = folder.clone();
                        self.picker.open(ui.ctx(), move || {
                            let mut dialog =
                                rfd::FileDialog::new().set_title("Choose a driver download folder");
                            if folder.is_dir() {
                                dialog = dialog.set_directory(&folder);
                            }
                            dialog.pick_folder()
                        });
                    }
                    if custom && flat(ui, "Use default").clicked() {
                        action = Some(driver.set_download_dir(None));
                    }
                });
                if flat(ui, "Open folder").clicked() {
                    action = Some(open_folder(driver));
                }
            });
        });
        let path = folder.display().to_string();
        ui.add(Label::new(note(&path)).truncate())
            .on_hover_text(&path);
        ui.label(note(
            "Changing folders affects future downloads. Existing files stay where they are.",
        ));
        rule(ui);
        ui.horizontal(|ui| {
            let label = match self.entries.len() {
                0 => "No tracked installers".into(),
                1 => format!("1 installer  ·  {}", total(&self.entries)),
                count => format!("{count} installers  ·  {}", total(&self.entries)),
            };
            ui.label(heading(label, 14.));
            right(ui, |ui| {
                if ui
                    .add_enabled_ui(!busy && !self.entries.is_empty(), |ui| {
                        regular(ui, "Clear downloads…")
                    })
                    .inner
                    .clicked()
                {
                    self.review = true;
                }
                if ui
                    .add_enabled_ui(!busy, |ui| flat(ui, "Refresh"))
                    .inner
                    .clicked()
                {
                    driver.refresh_package();
                    self.load(folder.clone(), driver);
                }
            });
        });
        ui.label(note("Cleanup includes only installers tracked by VectorPanel 0.8 or later. Older downloads and other files stay in place."));
        if let Some(result) = action {
            self.message = result.err().map(|err| (format!("{err:#}"), Tone::Error));
        }
        if let Some((text, tone)) = &self.message {
            status(ui, text, *tone);
        }
    }

    pub(super) fn confirming(&self) -> bool {
        self.review
    }

    fn clear(&self, driver: &Updater) -> Result<()> {
        ensure!(
            driver.task().is_none(),
            "Wait for the driver task to finish."
        );
        let folder = driver.download_dir()?;
        ensure!(
            self.folder.as_ref() == Some(&folder),
            "Download folder changed. Review it again."
        );
        installer::clear_downloads(&folder, &self.entries)
    }

    pub(super) fn confirm(&mut self, ctx: &Context, driver: &mut Updater) {
        if !self.review {
            return;
        }
        let mut cancel = false;
        let mut clear = false;
        let closed = modal(ctx, "clear-driver-downloads", |ui| {
            ui.label(heading("Clear driver downloads?", 22.));
            ui.label(format!(
                "Permanently delete the listed installers ({}) from this folder? Your installed driver will stay in place.",
                total(&self.entries)
            ));
            if let Some(folder) = &self.folder {
                ui.label(note(folder.display().to_string()));
            }
            ScrollArea::vertical().max_height(185.).show(ui, |ui| {
                for item in &self.entries {
                    ui.label(note(&item.name));
                }
            });
            ui.horizontal(|ui| {
                cancel = regular(ui, "Cancel").clicked();
                right(ui, |ui| {
                    clear = ui
                        .add_enabled_ui(driver.task().is_none(), |ui| {
                            primary(ui, "Delete installers")
                        })
                        .inner
                        .clicked();
                });
            });
        });
        if clear && !closed {
            let result = self.clear(driver);
            driver.refresh_package();
            if let Some(folder) = self.folder.clone() {
                self.load(folder, driver);
            }
            self.message = Some(match result {
                Ok(()) => ("Driver downloads cleared.".into(), Tone::Success),
                Err(err) => (
                    format!("Could not clear all downloads. {err:#}"),
                    Tone::Error,
                ),
            });
        }
        if cancel || clear || closed {
            self.review = false;
        }
    }
}
