//! Checked in the background. Both the download and the restart require a click.
use super::{App, theme::*};
use crate::widgets::*;
use crate::{
    app_install::{self, Prepared},
    app_release::{self, Release},
    drivers::Branch,
    updater::{Task, Updater, check_interval},
};
use chrono::Local;
use std::{
    cmp::Ordering,
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Instant,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

enum Event {
    Checked(Option<Release>),
    Progress(u64, u64),
    Prepared(Prepared),
    Failed(String),
}

fn release_badge(has_release: bool, error: Option<&str>) -> Option<(&'static str, Tone)> {
    match (has_release, error) {
        (true, Some(_)) => Some(("Update failed", Tone::Warning)),
        (false, Some(_)) => Some(("Check failed", Tone::Warning)),
        (true, None) => Some(("Update available", Tone::Success)),
        (false, None) => None,
    }
}

#[derive(Default)]
pub(super) struct Updates {
    last_attempt: Option<Instant>,
    failed_checks: u32,
    checked: Option<String>,
    release: Option<Release>,
    prepared: Option<Prepared>,
    events: Option<Receiver<Event>>,
    progress: Option<(u64, u64)>,
    error: Option<String>,
    pub(super) confirm: bool,
    restarting: bool,
}

impl App {
    pub(super) fn update_blocker(&self) -> Option<&'static str> {
        if self.editor.saving() {
            Some("Wait for the driver settings to finish saving before restarting.")
        } else if !self.editor.changes.is_empty() || self.editor.review {
            Some("Apply or discard pending profile changes before restarting.")
        } else if self.overlay.saving() {
            Some("Wait for the screenshot to finish saving before restarting.")
        } else if self.gallery.exporting() {
            Some("Wait for the clip export to finish before restarting.")
        } else if self.capture_active() {
            Some("Stop recording or replay before restarting VectorPanel.")
        } else if self.performance.tuning_busy() {
            Some("Finish GPU tuning or fan boost before restarting VectorPanel.")
        } else if self.overlay.colour_preview()
            || self.layout_pending()
            || self.dsr.scaling_pending()
            || self.dsr.previewing()
            || self.displays.preview.is_some()
            || self.displays.color.previewing()
            || self.displays.desktop.previewing()
            || self.dsr.manager.active.is_some()
        {
            Some("Finish the active display change or game session before restarting.")
        } else if self.install || matches!(self.driver.task(), Some(Task::Download | Task::Launch))
        {
            Some("Finish the driver download or installer launch before restarting.")
        } else if self.quitting || self.want_close {
            Some("A close request is pending.")
        } else {
            None
        }
    }
}

impl Updates {
    pub(super) fn restarting(&self) -> bool {
        self.restarting
    }
    pub(super) fn busy(&self) -> bool {
        self.events.is_some()
    }
    pub(super) fn downloading(&self) -> bool {
        self.progress.is_some()
    }
    pub(super) fn available(&self) -> bool {
        self.release.is_some() && self.error.is_none()
    }
    pub(super) fn available_version(&self) -> Option<&str> {
        self.release
            .as_ref()
            .filter(|_| self.error.is_none())
            .map(|r| r.version.as_str())
    }
    pub(super) fn prepared(&self) -> bool {
        self.prepared.is_some()
    }
    pub(super) fn discard(&mut self) {
        self.events = None;
        self.progress = None;
        self.prepared = None;
        self.confirm = false;
    }

    fn due(&self, automatic: bool, now: Instant) -> bool {
        automatic
            && !self.busy()
            && self.prepared.is_none()
            && !self.restarting
            && !self.confirm
            && self.last_attempt.is_none_or(|t| {
                now.saturating_duration_since(t) >= check_interval(self.failed_checks)
            })
    }

    pub(super) fn check_if_due(&mut self, automatic: bool) {
        if self.due(automatic, Instant::now()) && !cfg!(feature = "ui-smoke-test") {
            self.check();
        }
    }

    fn start(
        &mut self,
        work: impl FnOnce(&mpsc::Sender<Event>) -> anyhow::Result<Event> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.error = None;
        self.events = Some(rx);
        thread::spawn(move || {
            let event = work(&tx).unwrap_or_else(|e| Event::Failed(format!("{e:#}")));
            let _ = tx.send(event);
        });
    }

    fn check(&mut self) {
        if self.busy() || self.prepared.is_some() || cfg!(feature = "ui-smoke-test") {
            return;
        }
        self.last_attempt = Some(Instant::now());
        // Counts as failed until an answer arrives.
        self.failed_checks = self.failed_checks.saturating_add(1);
        // Only a successful refresh can offer an asset again. A failed download
        // can still retry the release from the most recent successful check.
        self.release = None;
        self.start(|_| app_release::check().map(Event::Checked));
    }

    fn download(&mut self) {
        if self.busy() || self.prepared.is_some() || cfg!(feature = "ui-smoke-test") {
            return;
        }
        let Some(release) = self.release.clone() else {
            return;
        };
        self.progress = Some((0, release.size));
        self.start(move |tx| {
            let update = app_release::download(&release, |n, total| {
                let _ = tx.send(Event::Progress(n, total));
            })?;
            app_install::prepare(&update).map(Event::Prepared)
        });
    }

    pub(super) fn poll(&mut self) {
        while let Some(rx) = &self.events {
            let event = match rx.try_recv() {
                Ok(e) => e,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    Event::Failed("The update request stopped. Try again.".into())
                }
            };
            match event {
                Event::Checked(release) => {
                    self.failed_checks = 0;
                    self.checked = Some(Local::now().format("%d %b %Y at %H:%M").to_string());
                    self.release = release;
                }
                Event::Progress(n, total) => {
                    self.progress = Some((n, total));
                    continue;
                }
                Event::Prepared(p) => self.prepared = Some(p),
                Event::Failed(message) => self.error = Some(message),
            }
            self.events = None;
            self.progress = None;
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        driver: &mut Updater,
        blocked: Option<&str>,
    ) -> bool {
        let mut go_drivers = false;
        title(
            ui,
            "Updates",
            "Choose when to download and install each update.",
            |ui| {
                let can_check = !self.busy() && self.prepared.is_none() && driver.task().is_none();
                ui.add_enabled_ui(can_check, |ui| {
                    if regular(ui, "Check both").clicked() {
                        self.check();
                        driver.check();
                    }
                });
            },
        );
        scroll(ui, "updates-body", |ui| {
            let panel =
                card(ui).inner_margin(Margin::symmetric(20, if compact(ui) { 14 } else { 20 }));
            ui.spacing_mut().item_spacing.y = 14.;
            panel.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.;
                ui.horizontal(|ui| {
                    ui.label(heading("VectorPanel", 20.));
                    if self.downloading() {
                        badge(ui, "Downloading", Tone::Info);
                    } else if self.busy() {
                        badge(ui, "Checking…", Tone::Info);
                    } else if self.prepared.is_some() {
                        badge(ui, "Signature verified", Tone::Success);
                    } else if let Some((label, tone)) =
                        release_badge(self.release.is_some(), self.error.as_deref())
                    {
                        badge(ui, label, tone);
                    } else if self.checked.is_some() {
                        badge(ui, "Up to date", Tone::Success);
                    }
                    right(ui, |ui| {
                        if self.prepared.is_some() {
                            ui.add_enabled_ui(blocked.is_none(), |ui| {
                                if primary(ui, "Update and restart").clicked() {
                                    self.confirm = true;
                                }
                            });
                            if flat(ui, "Discard").clicked() {
                                self.discard();
                                self.error = None;
                            }
                        } else if !self.busy() {
                            let label = if self.error.is_some() {
                                "Retry download"
                            } else {
                                "Download update"
                            };
                            if self.release.is_some() && primary(ui, label).clicked() {
                                self.download();
                            }
                            if regular(ui, "Check now").clicked() {
                                self.check();
                            }
                        } else {
                            ui.spinner();
                        }
                    });
                });
                let installed = format!("Installed  {VERSION}");
                ui.label(
                    note(match &self.release {
                        Some(r) => format!(
                            "{installed}     ·     Available  {}     ·     {:.1} MB",
                            r.version,
                            r.size as f64 / 1e6
                        ),
                        None => installed,
                    })
                    .size(14.)
                    .color(palette(ui).dim),
                );
                if let Some((n, total)) = self.progress {
                    let ratio = if total == 0 {
                        0.
                    } else {
                        (n as f32 / total as f32).clamp(0., 1.)
                    };
                    ui.add(ProgressBar::new(ratio).fill(ACCENT).desired_height(6.));
                    ui.label(note(if n >= total && total > 0 {
                        "Verifying the VectorPanel signature and package…".to_owned()
                    } else {
                        format!("{:.1} of {:.1} MB", n as f64 / 1e6, total as f64 / 1e6)
                    }));
                }
                if let Some(message) = &self.error {
                    status(ui, message, Tone::Error);
                } else {
                    ui.label(note(
                        "VectorPanel verifies the project signature on every app update.",
                    ));
                }
                if let Some(reason) = blocked.filter(|_| self.prepared.is_some()) {
                    status(ui, reason, Tone::Warning);
                }
                ui.horizontal(|ui| {
                    if let Some(t) = &self.checked {
                        ui.label(note(format!("Last checked {t}")));
                    }
                    right(ui, |ui| {
                        ui.hyperlink_to(
                            "Release notes",
                            "https://github.com/soyjxck/vectorpanel/releases",
                        );
                    });
                });
                rule(ui);
                if toggle(
                    ui,
                    &mut driver.automatic_app,
                    "Check for app updates at startup and daily",
                )
                .changed()
                {
                    driver.save_preferences();
                }
            });
            panel.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.;
                ui.horizontal(|ui| {
                    ui.label(heading("NVIDIA driver", 20.));
                    match driver.task() {
                        Some(Task::Lookup) => badge(ui, "Checking…", Tone::Info),
                        Some(Task::Download) => badge(ui, "Downloading", Tone::Info),
                        Some(Task::Launch) => badge(ui, "Opening installer", Tone::Info),
                        None if driver.error.is_some() => {
                            badge(ui, "Needs attention", Tone::Warning)
                        }
                        None => match driver.latest_comparison() {
                            Some(Ordering::Greater) => badge(ui, "Update available", Tone::Success),
                            Some(Ordering::Less) => badge(ui, "Newer installed", Tone::Success),
                            Some(Ordering::Equal) => badge(ui, "Up to date", Tone::Success),
                            None => {}
                        },
                    }
                    right(ui, |ui| {
                        if regular(ui, "View drivers").clicked() {
                            go_drivers = true;
                        }
                        if driver.task().is_none() && flat(ui, "Check now").clicked() {
                            driver.check();
                        }
                    });
                });
                let channel = match driver.branch {
                    Branch::GameReady => "Game Ready",
                    Branch::Studio => "Studio",
                };
                let mut detail = format!(
                    "{channel}     ·     Installed  {}",
                    driver.version.as_deref().unwrap_or("Unknown")
                );
                if let Some(r) = &driver.release {
                    detail.push_str(&format!("     ·     Latest  {}", r.version));
                }
                ui.label(note(detail).size(14.).color(palette(ui).dim));
                if let Some(r) = driver.selected_release()
                    && driver
                        .release
                        .as_ref()
                        .is_some_and(|latest| latest.version != r.version)
                    && let Some(installed) = driver.version.as_deref()
                    && crate::drivers::compare(&r.version, installed)
                        .is_some_and(|order| order.is_lt())
                {
                    ui.label(
                        note(format!("Rollback to {} selected on Drivers.", r.version))
                            .color(palette(ui).amber),
                    );
                }
                if let Some(error) = &driver.error {
                    status(ui, error, Tone::Error);
                }
                if let Some(t) = &driver.checked {
                    ui.label(note(format!("Last checked {t}")));
                }
                rule(ui);
                if toggle(
                    ui,
                    &mut driver.automatic,
                    "Check for drivers at startup and daily",
                )
                .changed()
                {
                    driver.save_preferences();
                }
            });
            ui.label(note(
                "Automatic checks continue while VectorPanel is in the system tray.",
            ));
        });
        go_drivers
    }

    pub(super) fn confirm_restart(&mut self, ctx: &Context, blocked: Option<&str>) {
        let mut install = false;
        let Some(release) = self.release.as_ref() else {
            self.confirm = false;
            return;
        };
        let closed = modal(ctx, "restart-for-update", |ui| {
            ui.label(heading(
                format!("Install VectorPanel {}?", release.version),
                22.,
            ));
            ui.label("VectorPanel will close, replace the app files and reopen. Your settings and backups will be kept.");
            if let Some(reason) = blocked {
                status(ui, reason, Tone::Warning);
            }
            ui.add_space(8.);
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    ui.add_enabled_ui(blocked.is_none(), |ui| {
                        install = primary(ui, "Update and restart").clicked();
                    });
                    if flat(ui, "Cancel").clicked() {
                        self.confirm = false;
                    }
                })
            });
        });
        if closed {
            self.confirm = false;
        }
        if install
            && !closed
            && blocked.is_none()
            && !cfg!(feature = "ui-smoke-test")
            && let Some(p) = self.prepared.as_mut()
        {
            self.confirm = false;
            match p.launch() {
                Ok(()) => self.restarting = true,
                Err(e) => {
                    self.error = Some(format!("Could not start the update. {e:#}"));
                    self.prepared = None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn update_failure_takes_priority_over_a_retryable_release() {
        let failure = Some("Invalid project signature");
        assert!(matches!(
            release_badge(true, failure),
            Some(("Update failed", Tone::Warning))
        ));
        assert!(matches!(
            release_badge(false, failure),
            Some(("Check failed", Tone::Warning))
        ));
        assert!(matches!(
            release_badge(true, None),
            Some(("Update available", Tone::Success))
        ));
        assert!(release_badge(false, None).is_none());
    }

    #[test]
    fn checks_require_opt_in_and_preserve_an_active_job() {
        let now = Instant::now();
        let day = check_interval(0);
        let mut app = Updates::default();
        assert!(!app.due(false, now));
        assert!(app.due(true, now));
        app.last_attempt = Some(now);
        assert!(!app.due(true, now + day - Duration::from_millis(1)));
        assert!(app.due(true, now + day));
        app.failed_checks = 1;
        assert!(!app.due(true, now + Duration::from_secs(59)));
        assert!(app.due(true, now + Duration::from_secs(60)));
        let (tx, rx) = mpsc::channel();
        app.events = Some(rx);
        assert!(!app.due(true, now + day));
        tx.send(Event::Checked(None)).unwrap();
        app.poll();
        assert!(!app.busy() && app.checked.is_some());
        assert!(!app.due(true, now + Duration::from_secs(60)));
        assert!(!app.confirm && !app.restarting());
    }
    #[test]
    fn background_failure_never_restarts_or_claims_success() {
        let (tx, rx) = mpsc::channel();
        let mut app = Updates {
            events: Some(rx),
            ..Default::default()
        };
        drop(tx);
        app.poll();
        assert!(app.error.is_some() && app.checked.is_none() && !app.busy() && !app.restarting());
    }
}
