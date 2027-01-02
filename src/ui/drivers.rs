use super::theme::*;
use crate::widgets::*;
use crate::{
    art,
    drivers::{self, Branch, Release},
    updater::{Task, Updater},
};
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
        let glass = ui.visuals().liquid_glass;
        let short = compact(ui);
        let margin = Margin::symmetric(20, if short { 14 } else { 20 });
        let panel = if glass { Frame::NONE } else { card(ui) }.inner_margin(margin);
        ui.spacing_mut().item_spacing.y = if glass && short { 6. } else { 14. };
        hardware(ui, u, panel);
        if glass && !u.gpus.is_empty() {
            rule(ui);
        }
        panel.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = if glass { 9. } else { 6. };
            channel(ui, u);
            ui.add_space(6.);
            rule(ui);
            ui.add_space(6.);
            package(ui, u, confirm);
            activity(ui, u);
        });
        let dock = if glass {
            // Leave room for the switch and signature notice. When progress or
            // error messages need that space, let the dock flow below them.
            let spare = ui.available_height() - margin.sum().y - 90.;
            ui.add_space(spare.clamp(0., 24.));
            Frame::new()
                .glass(Glass::Dock, ui.visuals().dark_mode)
                .corner_radius(24)
                .inner_margin(margin)
        } else {
            panel
        };
        dock.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = if glass { 7. } else { 4. };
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
    let glass = ui.visuals().liquid_glass;
    let roomy = glass && !compact(ui);
    let area = panel
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = if roomy { 7. } else { 2. };
            ui.horizontal(|ui| {
                ui.label(heading("Installed driver", if glass { 19. } else { 18. }));
                if let Some(ord) = u.latest_comparison() {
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
                if compact(ui) {
                    46.
                } else if roomy {
                    64.
                } else {
                    60.
                },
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
    let mut art_rect = area.shrink2(vec2(20., if glass { 0. } else { 8. }));
    art_rect.min.x = area.center().x;
    art::graphics_card(ui.painter(), art_rect, ui.visuals().dark_mode, glass);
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
        ui.label(heading(
            name,
            if ui.visuals().liquid_glass { 20. } else { 18. },
        ));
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

fn release_label(release: &Release, latest: bool, installed: Option<&str>) -> String {
    let mut label = format!("{}   ·   {}", release.version, release.date);
    if latest {
        label.push_str("   ·   Latest");
    }
    match installed.and_then(|v| drivers::compare(&release.version, v)) {
        Some(Ordering::Equal) => label.push_str("   ·   Installed"),
        Some(Ordering::Less) => label.push_str("   ·   Rollback"),
        Some(Ordering::Greater) if !latest => label.push_str("   ·   Update"),
        _ => {}
    }
    label
}

fn history(ui: &mut Ui, u: &mut Updater) {
    let Some(selected) = u.selected_release() else {
        return;
    };
    let installed = u.version.as_deref();
    let latest = u
        .release
        .as_ref()
        .is_some_and(|r| r.version == selected.version);
    let rollback = u.rollback_index();
    let has_history = u.releases().nth(1).is_some();
    let mut choice = None;
    ui.horizontal(|ui| {
        ui.label(heading("Release history", 15.));
        ui.add_enabled_ui(u.task().is_none() && has_history, |ui| {
            ComboBox::from_id_salt("driver-release")
                .refractive()
                .width(315.)
                .selected_text(release_label(selected, latest, installed))
                .show_ui(ui, |ui| {
                    for (i, r) in u.releases().enumerate() {
                        if ui
                            .selectable_label(
                                r.version == selected.version,
                                release_label(r, i == 0, installed),
                            )
                            .clicked()
                        {
                            choice = Some(i);
                        }
                    }
                });
        });
        right(ui, |ui| {
            ui.add_enabled_ui(u.task().is_none(), |ui| {
                if !has_history {
                    ui.label(note("Only one release listed"));
                } else if !latest {
                    if regular(ui, "Use latest").clicked() {
                        choice = Some(0);
                    }
                } else if let Some(i) = rollback.filter(|&i| i != 0) {
                    if regular(ui, "Select rollback")
                        .on_hover_text(
                            "Select the newest release older than your installed driver.",
                        )
                        .clicked()
                    {
                        choice = Some(i);
                    }
                } else if rollback.is_none() && installed.is_some() {
                    ui.label(note("No older driver listed"));
                }
            });
        });
    });
    if let Some(index) = choice {
        u.select_release(index);
    }
}

fn package(ui: &mut Ui, u: &mut Updater, confirm: &mut bool) {
    history(ui, u);
    let Some(release) = u.selected_release() else {
        if u.task() == Some(Task::Lookup) {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(note("Checking NVIDIA’s driver catalogue…"));
            });
        } else if u.error.is_none() {
            ui.label(note(
                "Check for updates to see compatible releases and rollback options.",
            ));
        }
        return;
    };
    let comparison = u
        .version
        .as_deref()
        .and_then(|v| drivers::compare(&release.version, v));
    let busy = u.task().is_some();
    let mut download = false;
    ui.horizontal(|ui| {
        ui.label(note("Package size"));
        ui.label(heading(&release.size, 15.));
        if let Some(url) = &release.details_url {
            ui.separator();
            ui.hyperlink_to(
                heading("Release details  ↗", 13.5).color(palette(ui).green),
                url,
            );
        }
        right(ui, |ui| {
            ui.add_enabled_ui(!busy && comparison.is_some(), |ui| {
                if u.package.is_some() {
                    let label = match comparison {
                        Some(Ordering::Less) => "Roll back…",
                        Some(Ordering::Equal) => "Reinstall…",
                        _ => "Open installer",
                    };
                    if primary(ui, label).clicked() {
                        *confirm = true;
                    }
                } else if comparison == Some(Ordering::Less) {
                    download = regular(ui, "Download for rollback").clicked();
                } else if comparison == Some(Ordering::Equal) {
                    download = regular(ui, "Download installer").clicked();
                } else {
                    download = primary(ui, "Download").clicked();
                }
            });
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
                &format!(
                    "Rollback from {} to {}. Older drivers may lack fixes. You’ll confirm before NVIDIA setup opens.",
                    u.version.as_deref().unwrap_or_default(),
                    release.version
                ),
                Tone::Warning,
            );
        }
        None => status(
            ui,
            "Can’t verify the installed version. Check for updates again or use Manual driver search.",
            Tone::Warning,
        ),
        _ => {}
    }
    if let Some(path) = &u.package {
        ui.horizontal(|ui| {
            if flat(ui, "Show in folder").clicked() {
                let _ = crate::explorer::open(path.parent().unwrap_or(path));
            }
            ui.add_enabled_ui(!busy && comparison.is_some(), |ui| {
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
    let (Some(r), Some(installed), Some(package)) =
        (u.selected_release(), u.version.as_deref(), &u.package)
    else {
        *open = false;
        return;
    };
    let Some(order) = drivers::compare(&r.version, installed) else {
        *open = false;
        return;
    };
    let rollback = order.is_lt();
    let mut launch = false;
    let closed = modal(ctx, "confirm-install", |ui| {
        ui.label(heading(
            if rollback {
                "Open NVIDIA setup for rollback?"
            } else {
                "Open NVIDIA installer?"
            },
            21.,
        ));
        ui.label(format!(
            "{} driver {} for {}.",
            if r.branch == Branch::Studio {
                "Studio"
            } else {
                "Game Ready"
            },
            r.version,
            r.gpu
        ));
        match order {
            Ordering::Less => status(
                ui,
                &format!(
                    "You’re choosing to downgrade from {installed} to {}. Older drivers may lack security and compatibility fixes. Setup may reset preferences or require a restart.",
                    r.version
                ),
                Tone::Warning,
            ),
            Ordering::Equal => status(
                ui,
                "This version is already installed. Continue to reinstall it.",
                Tone::Info,
            ),
            _ => {}
        }
        ui.label(note("VectorPanel will recheck the publisher. Windows may ask for administrator permission. Choose components and confirm installation in NVIDIA’s setup window."));
        ui.label(note(package.display().to_string()).size(12.));
        ui.add_space(10.);
        ui.horizontal(|ui| {
            right(ui, |ui| {
                launch = primary(
                    ui,
                    if rollback {
                        "Open rollback installer"
                    } else {
                        "Open installer"
                    },
                )
                .clicked();
                if flat(ui, "Cancel").clicked() {
                    *open = false;
                }
            })
        });
    });
    if launch && !closed && *open {
        u.launch(rollback);
    }
    if launch || closed {
        *open = false;
    }
}
