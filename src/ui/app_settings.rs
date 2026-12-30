//! Application preferences share the live updater, library and theme state.
use super::{
    App, Page,
    downloads::Downloads,
    theme::{self, *},
};
use crate::{drivers::Branch, startup, tray::Action};
use eframe::egui::*;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
enum Tab {
    #[default]
    General,
    Updates,
    Downloads,
    Detection,
}

const TABS: [(Tab, &str); 4] = [
    (Tab::General, "General"),
    (Tab::Updates, "Updates & notifications"),
    (Tab::Downloads, "Downloads"),
    (Tab::Detection, "Game detection"),
];

#[derive(Default)]
pub(super) struct Settings {
    tab: Tab,
    pub downloads: Downloads,
    at_login: bool,
    startup_error: Option<String>,
    save_error: Option<String>,
    test_sent: Option<std::time::Instant>,
}

impl Settings {
    pub fn refresh(&mut self) {
        self.startup(None);
    }

    fn startup(&mut self, change: Option<bool>) {
        match startup::shortcut(change) {
            Ok(enabled) => {
                self.at_login = enabled;
                self.startup_error = None;
            }
            Err(error) => {
                self.startup_error =
                    Some(format!("Could not access the Startup shortcut. {error:#}"));
            }
        }
    }
    #[cfg(feature = "ui-smoke-test")]
    pub fn smoke_name(&self) -> String {
        format!("Preferences{:?}", self.tab)
    }
    #[cfg(feature = "ui-smoke-test")]
    pub fn next_smoke_tab(&mut self) -> bool {
        let i = TABS.iter().position(|(tab, _)| *tab == self.tab).unwrap();
        if let Some((next, _)) = TABS.get(i + 1) {
            self.tab = *next;
            true
        } else {
            false
        }
    }
}

fn section(ui: &mut Ui, glyph: char, title: &str, content: impl FnOnce(&mut Ui)) {
    card(ui)
        .inner_margin(Margin::symmetric(20, if compact(ui) { 12 } else { 17 }))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(glyph)
                        .font(symbols(18.))
                        .color(palette(ui).green),
                );
                ui.label(heading(title, 18.));
            });
            content(ui);
        });
}

impl App {
    pub(super) fn show_app_settings(&mut self, ui: &mut Ui) {
        title(ui, "Settings", "", |ui| {
            if regular(ui, "Exit VectorPanel")
                .on_hover_text("Close VectorPanel and remove its tray icon")
                .clicked()
            {
                self.background.exit_requested = true;
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 7.;
            for (tab, label) in TABS {
                if segment(ui, label, self.preferences.tab == tab).clicked() {
                    self.preferences.tab = tab;
                }
            }
        });
        ui.add_space(6.);
        if let Some(error) = &self.preferences.save_error {
            status(ui, error, Tone::Error);
        }
        if let Some(error) = &self.background.error {
            status(ui, error, Tone::Warning);
        }
        let mut changed = false;
        let tab = self.preferences.tab;
        ui.push_id(format!("app-{tab:?}"), |ui| {
            scroll(ui, "settings-body", |ui| {
                ui.spacing_mut().item_spacing.y = 12.;
                match tab {
                    Tab::General => self.general_settings(ui, &mut changed),
                    Tab::Updates => self.update_settings(ui, &mut changed),
                    Tab::Downloads => {
                        section(ui, '\u{e896}', "NVIDIA installers", |ui| {
                            self.preferences.downloads.show(ui, &mut self.driver);
                        });
                        section(ui, '\u{e895}', "App updates", |ui| {
                            ui.label(note("VectorPanel verifies the signed update and prepares it beside the app. Discarding an update removes its temporary files."));
                            if regular(ui, "View updates").clicked() { self.go(Page::Updates); }
                        });
                    }
                    Tab::Detection => {
                        section(ui, '\u{e7c3}', "Scan sources", |ui| {
                            changed |= self.programs.detection(ui, &mut self.driver.app.sources);
                        });
                        section(ui, '\u{e7fc}', "Games & apps", |ui| {
                            ui.label(note("Use Add program to include a missing game or app. You can remove a manual entry from its right-click menu."));
                            if regular(ui, "Open Games & apps").clicked() { self.go(Page::Programs); }
                        });
                    }
                }
            });
        });
        if changed && !cfg!(feature = "ui-smoke-test") {
            self.preferences.save_error = self
                .driver
                .try_save_preferences()
                .err()
                .map(|e| format!("Could not save settings. {e:#}"));
        }
    }

    fn general_settings(&mut self, ui: &mut Ui, changed: &mut bool) {
        let ready = self.background.available();
        section(ui, '\u{e790}', "Appearance", |ui| {
            ui.horizontal(|ui| {
                ui.label(note("Choose the theme for VectorPanel."));
                if let Some(light) = right(ui, theme::appearance) {
                    self.driver.light_mode = light;
                    self.backdrop = theme::set_mode(ui.ctx(), light);
                    *changed = true;
                }
            });
        });
        section(ui, '\u{e7e8}', "Windows startup", |ui| {
            let mut sign_in = self.preferences.at_login;
            if toggle(ui, &mut sign_in, "Launch VectorPanel at sign-in").changed()
                && !cfg!(feature = "ui-smoke-test")
            {
                self.preferences.startup(Some(sign_in));
            }
            if let Some(error) = &self.preferences.startup_error {
                status(ui, error, Tone::Error);
            }
            ui.add_enabled_ui(ready && self.preferences.at_login, |ui| {
                *changed |= toggle(
                    ui,
                    &mut self.driver.app.start_in_tray,
                    "Start in the tray at sign-in",
                )
                .on_disabled_hover_text("Enable sign-in launch to start in the tray.")
                .changed();
            });
        });
        section(ui, '\u{e7f4}', "System tray", |ui| {
            ui.add_enabled_ui(ready, |ui| {
                *changed |= toggle(
                    ui,
                    &mut self.driver.app.close_to_tray,
                    "Close to the system tray",
                )
                .changed();
                *changed |= toggle(
                    ui,
                    &mut self.driver.app.minimize_to_tray,
                    "Minimize to the system tray",
                )
                .changed();
            });
            ui.label(note("Updates and game display rules keep running in the tray. Click the icon to reopen VectorPanel or right-click it to exit."));
        });
    }

    fn update_settings(&mut self, ui: &mut Ui, changed: &mut bool) {
        section(ui, '\u{e895}', "Automatic checks", |ui| {
            ui.label(note(
                "Check at launch and every 24 hours. You choose when to download and install.",
            ));
            ui.horizontal_wrapped(|ui| {
                *changed |=
                    toggle(ui, &mut self.driver.automatic_app, "VectorPanel updates").changed();
                ui.add_space(22.);
                *changed |=
                    toggle(ui, &mut self.driver.automatic, "NVIDIA driver updates").changed();
            });
            rule(ui);
            ui.horizontal(|ui| {
                ui.label(heading("Driver channel", 14.));
                right(ui, |ui| {
                    ui.add_enabled_ui(self.driver.task().is_none(), |ui| {
                        for (name, branch) in [
                            ("Studio", Branch::Studio),
                            ("Game Ready", Branch::GameReady),
                        ] {
                            if segment(ui, name, self.driver.branch == branch).clicked()
                                && self.driver.branch != branch
                            {
                                self.driver.branch = branch;
                                self.driver.check();
                                *changed = true;
                            }
                        }
                    });
                });
            });
        });
        section(ui, '\u{ea8f}', "Windows notifications", |ui| {
            ui.add_enabled_ui(self.background.available(), |ui| {
                *changed |= toggle(
                    ui,
                    &mut self.driver.app.notify_app,
                    "New VectorPanel versions",
                )
                .changed();
                *changed |=
                    toggle(ui, &mut self.driver.app.notify_driver, "New NVIDIA drivers").changed();
                *changed |= toggle(
                    ui,
                    &mut self.driver.app.notify_downloads,
                    "Completed or failed downloads",
                )
                .changed();
                rule(ui);
                ui.horizontal(|ui| {
                    let recent = self.preferences.test_sent.is_some_and(|t| t.elapsed().as_secs() < 5);
                    if recent {
                        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
                        ui.label(note("Test sent to Windows. Check your notification settings if it stays hidden."));
                    } else {
                        ui.label(note("Windows controls when notifications appear."));
                    }
                    right(ui, |ui| {
                        if regular(ui, "Send test").clicked() {
                            self.background.notify(
                                "VectorPanel",
                                "Notifications are working. Click to open Settings.",
                                Action::Settings,
                            );
                            self.preferences.test_sent = self.background.error.is_none().then(std::time::Instant::now);
                        }
                    });
                });
            });
        });
    }
}
