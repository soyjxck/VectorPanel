use super::theme::*;
use crate::{
    art,
    drivers::{self, Branch},
    updater::{Task, Updater},
};
use eframe::egui::*;
use std::cmp::Ordering;

pub fn show(ui: &mut Ui, u: &mut Updater, confirm: &mut bool) {
    title(ui, "Drivers", "", |ui| {
        ui.add_enabled_ui(u.task().is_none(), |ui| {
            let label = if u.task() == Some(Task::Lookup) {
                "Checking…"
            } else {
                "Check for updates"
            };
            if regular(ui, label).clicked() {
                u.check();
            }
        });
        if let Some(stamp) = &u.checked {
            ui.label(note(format!("Last checked {stamp}")));
        }
    });
    scroll(ui, "driver-body", |ui| {
        let panel = card(ui).inner_margin(Margin::symmetric(20, if compact(ui) { 14 } else { 20 }));
        ui.spacing_mut().item_spacing.y = 14.;
        hardware(ui, u, panel);
        panel.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.;
            channel(ui, u);
            ui.add_space(6.);
            rule(ui);
            ui.add_space(6.);
            package(ui, u, confirm);
            activity(ui, u);
        });
        panel.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.;
            ui.horizontal(|ui| {
                if toggle(
                    ui,
                    &mut u.automatic,
                    "Check for drivers at startup and daily",
                )
                .on_hover_text(
                    "Checks NVIDIA when VectorPanel opens and every 24 hours while running. \
                         You choose when to download and install a driver.",
                )
                .changed()
                {
                    u.save_preferences();
                }
                right(ui, |ui| {
                    ui.hyperlink_to(
                        heading("Manual driver search  ↗", 13.5).color(palette(ui).green),
                        "https://www.nvidia.com/en-us/drivers/",
                    );
                });
            });
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("\u{ea18}")
                        .font(symbols(15.))
                        .color(palette(ui).muted),
                );
                ui.label(note(
                    "VectorPanel verifies NVIDIA’s digital signature before opening the installer.",
                ));
            });
        });
    });
}

fn hardware(ui: &mut Ui, u: &Updater, panel: Frame) {
    let Some(gpu) = u.gpus.get(u.selected) else {
        status(
            ui,
            "No supported NVIDIA adapter found. Install a display driver, then check again.",
            Tone::Warning,
        );
        return;
    };
    let area = panel
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.;
            ui.horizontal(|ui| {
                ui.label(heading("Installed driver", 18.));
                if let Some(ord) = u
                    .release
                    .as_ref()
                    .and_then(|r| drivers::compare(&r.version, u.version.as_deref()?))
                {
                    let (label, color) = match ord {
                        Ordering::Greater => ("Update available", Tone::Warning),
                        Ordering::Equal => ("Up to date", Tone::Success),
                        Ordering::Less => ("Newer installed", Tone::Success),
                    };
                    badge(ui, label, color);
                }
            });
            ui.label(heading(
                u.version.as_deref().unwrap_or("Unknown"),
                if compact(ui) { 46. } else { 60. },
            ));
            ui.label(
                note(format!(
                    "{:.0} GB dedicated video memory",
                    gpu.memory as f64 / 1024_f64.powi(3)
                ))
                .color(palette(ui).dim),
            );
        })
        .response
        .rect;

    // Keep the illustration within the panel, independent of font metrics and DPI.
    let mut art_rect = area.shrink2(vec2(20., 8.));
    art_rect.min.x = area.center().x;
    art::graphics_card(ui.painter(), art_rect, ui.visuals().dark_mode);
}

fn channel(ui: &mut Ui, u: &mut Updater) {
    let (name, description) = match u.branch {
        Branch::GameReady => (
            "GeForce Game Ready Driver",
            "Frequent updates for new games, patches and DLC.",
        ),
        Branch::Studio => (
            "NVIDIA Studio Driver",
            "Releases tested with creative and production applications.",
        ),
    };
    ui.horizontal(|ui| {
        ui.label(heading(name, 18.));
        right(ui, |ui| {
            ui.add_enabled_ui(u.task().is_none(), |ui| {
                for (label, branch) in [
                    ("Studio", Branch::Studio),
                    ("Game Ready", Branch::GameReady),
                ] {
                    if segment(ui, label, u.branch == branch).clicked() && u.branch != branch {
                        u.branch = branch;
                        u.check();
                        u.save_preferences();
                    }
                }
            });
        });
    });
    ui.label(note(description));
}

fn package(ui: &mut Ui, u: &mut Updater, confirm: &mut bool) {
    let Some(release) = &u.release else {
        if u.task() == Some(Task::Lookup) {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(note("Checking NVIDIA’s driver catalogue…"));
            });
        } else if u.error.is_none() {
            ui.label(note(
                "Check for updates to find the latest matching package.",
            ));
        }
        return;
    };
    debug_assert_eq!(release.branch, u.branch);
    let comparison = u
        .version
        .as_deref()
        .and_then(|v| drivers::compare(&release.version, v));
    let busy = u.task().is_some();
    let mut download = false;
    ui.horizontal(|ui| {
        let width = ((ui.available_width() - 365.) / 3.).clamp(95., 175.);
        for (i, (label, value)) in [
            ("Latest version", &release.version),
            ("Released", &release.date),
            ("Package size", &release.size),
        ]
        .into_iter()
        .enumerate()
        {
            if i > 0 {
                ui.separator();
            }
            ui.vertical(|ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 2.;
                ui.label(note(label));
                ui.add(Label::new(heading(value, 18.)).truncate())
                    .on_hover_text(value);
            });
        }
        right(ui, |ui| {
            ui.add_enabled_ui(!busy, |ui| {
                if u.package.is_some() {
                    let label = if comparison == Some(Ordering::Equal) {
                        "Reinstall…"
                    } else {
                        "Open installer"
                    };
                    if primary(ui, label).clicked() {
                        *confirm = true;
                    }
                } else if matches!(comparison, Some(Ordering::Equal | Ordering::Less)) {
                    download = regular(ui, "Download installer").clicked();
                } else {
                    download = primary(ui, "Download").clicked();
                }
            });
            if let Some(url) = &release.details_url {
                ui.hyperlink_to(
                    heading("Release details  ↗", 13.5).color(palette(ui).green),
                    url,
                );
            }
        });
    });
    match comparison {
        Some(Ordering::Equal) => {
            ui.label(note(if u.package.is_some() {
                "This version is already installed. You can reopen NVIDIA’s setup to reinstall it."
            } else {
                "This version is already installed. Download the installer only if you want to reinstall it."
            }));
        }
        Some(Ordering::Less) => {
            status(
                ui,
                "This package is older than your installed driver. Opening setup requires confirmation.",
                Tone::Warning,
            );
        }
        _ => {}
    }
    if let Some(path) = &u.package {
        ui.horizontal(|ui| {
            if flat(ui, "Show in folder").clicked() {
                let _ = std::process::Command::new("explorer.exe")
                    .arg(path.parent().unwrap_or(path))
                    .spawn();
            }
            ui.add_enabled_ui(!busy, |ui| {
                download = flat(ui, "Download again").clicked();
            });
        });
    }
    if download {
        u.download();
    }
}

fn activity(ui: &mut Ui, u: &Updater) {
    match u.task() {
        Some(Task::Download) => {
            let (done, total) = u.progress;
            let progress = total
                .filter(|&n| n > 0)
                .map_or(0., |n| done as f32 / n as f32);
            ui.add_space(6.);
            ui.horizontal(|ui| {
                let text = if u.cancelling() {
                    "Cancelling…".to_owned()
                } else if progress >= 1. {
                    "Checking NVIDIA signature…".to_owned()
                } else if done == 0 {
                    "Connecting to NVIDIA…".to_owned()
                } else {
                    format!("{:.0} MB downloaded", done as f64 / 1e6)
                };
                ui.label(note(text));
                right(ui, |ui| {
                    if flat(ui, "Cancel").clicked() {
                        u.cancel();
                    }
                });
            });
            ui.add(ProgressBar::new(progress).fill(ACCENT).desired_height(6.));
        }
        Some(Task::Launch) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(note("Verifying signature and opening installer…"));
            });
        }
        _ => {}
    }
    if let Some(s) = &u.message {
        status(ui, s, Tone::Info);
    }
    if let Some(e) = &u.error {
        status(ui, e, Tone::Error);
    }
}

pub fn confirm(ctx: &Context, u: &mut Updater, open: &mut bool) {
    let Some(r) = &u.release else {
        *open = false;
        return;
    };
    let mut launch = false;
    let closed = modal(ctx, "confirm-install", |ui| {
        ui.label(heading("Open NVIDIA installer?", 21.));
        ui.label(format!(
            "{} driver {} for {}.",
            if r.branch == Branch::Studio {
                "Studio"
            } else {
                "Game Ready"
            },
            r.version,
            u.gpus[u.selected].short_name()
        ));
        match u
            .version
            .as_deref()
            .and_then(|v| drivers::compare(&r.version, v))
        {
            Some(Ordering::Less) => status(
                ui,
                "This version is older than your installed driver.",
                Tone::Warning,
            ),
            Some(Ordering::Equal) => status(
                ui,
                "This version is already installed. Continue to reinstall it.",
                Tone::Info,
            ),
            _ => {}
        }
        ui.label(note("VectorPanel will recheck the publisher. Windows may ask for administrator permission. Choose components and confirm installation in NVIDIA’s setup window."));
        if let Some(package) = &u.package {
            ui.label(note(package.display().to_string()).size(12.));
        }
        ui.add_space(10.);
        ui.horizontal(|ui| {
            right(ui, |ui| {
                launch = primary(ui, "Open installer").clicked();
                if flat(ui, "Cancel").clicked() {
                    *open = false;
                }
            })
        });
    });
    if launch {
        u.launch();
    }
    if launch || closed {
        *open = false;
    }
}
