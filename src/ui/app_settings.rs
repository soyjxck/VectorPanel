//! Application preferences share the live updater, library and theme state.
use super::{
    App, Page,
    downloads::Downloads,
    theme::{self, *},
};
use crate::widgets::*;
use crate::{drivers::Branch, startup, tray::Action};

mod overlay;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
enum Tab {
    #[default]
    General,
    Updates,
    Downloads,
    Detection,
    Automation,
}

const TABS: [(Tab, &str); 5] = [
    (Tab::General, "General"),
    (Tab::Updates, "Updates & notifications"),
    (Tab::Downloads, "Downloads"),
    (Tab::Detection, "Game detection"),
    (Tab::Automation, "Automation"),
];

#[derive(Default)]
pub(super) struct Settings {
    tab: Tab,
    pub downloads: Downloads,
    at_login: bool,
    startup_error: Option<String>,
    save_error: Option<String>,
    test_sent: Option<std::time::Instant>,
    copied: Option<std::time::Instant>,
    game_rules: overlay::Rules,
}

impl Settings {
    pub fn refresh(&mut self) {
        self.startup(None);
    }

    /// The Assistant is part of this tab and needs current readings.
    pub(super) fn shows_assistant(&self) -> bool {
        self.tab == Tab::Automation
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
        if let Some(error) = &self.driver.settings_error {
            status(ui, error, Tone::Warning);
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
                    Tab::Automation => self.automation_settings(ui),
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

    fn automation_settings(&mut self, ui: &mut Ui) {
        section(ui, '\u{e8bd}', "Assistant", |ui| self.assistant_panel(ui));
        section(ui, '\u{e9d9}', "Companion apps", |ui| {
            self.companion_controls(ui)
        });
        section(ui, '\u{e714}', "Broadcast", |ui| self.obs.show(ui));
        let Ok(exe) = std::env::current_exe() else {
            status(
                ui,
                "Windows could not locate this copy of VectorPanel.",
                Tone::Error,
            );
            return;
        };
        section(ui, '\u{e943}', "MCP server", |ui| {
            ui.label(note("Connect an assistant to local GPU readings, displays, driver profiles and game presets. It can see installed game names and request online update checks."));
            ui.label(note("Your MCP client starts VectorPanel over standard input and output. No network listener or Windows service is needed."));
            ui.add_space(5.);
            ui.horizontal_wrapped(|ui| {
                for (label, args) in [
                    ("Copy read-only setup", vec!["mcp"]),
                    ("Copy setup with review", vec!["mcp", "--review"]),
                ] {
                    if regular(ui, label).clicked() {
                        let config=serde_json::json!({"mcpServers":{"vectorpanel":{"command":exe,"args":args}}});
                        ui.ctx().copy_text(serde_json::to_string_pretty(&config).unwrap());
                        self.preferences.copied=Some(std::time::Instant::now());
                    }
                }
                if self.preferences.copied.is_some_and(|at|at.elapsed().as_secs()<4) {
                    ui.label(heading("Copied", 13.).color(palette(ui).green));
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs(4));
                }
            });
            ui.label(note("With review enabled, an assistant can propose game and driver changes, backups, restores and recording actions. You review capture requests in this window. The capture_status tool reports the active mode without exposing media."));
        });
        section(ui, '\u{e756}', "Command line", |ui| {
            ui.label(note(
                "Use PowerShell to list commands or take a GPU sample.",
            ));
            let quoted = exe.display().to_string().replace('\'', "''");
            for tool in ["tools", "gpu_metrics", "hud_metrics", "capture_status"] {
                let command = format!("& '{quoted}' cli {tool} | Out-String");
                ui.horizontal(|ui| {
                    if flat(ui, "Copy").clicked() {
                        ui.ctx().copy_text(command.clone());
                    }
                    ui.add(Label::new(note(&command)).truncate())
                        .on_hover_text(command);
                });
            }
        });
    }

    fn general_settings(&mut self, ui: &mut Ui, changed: &mut bool) {
        let ready = self.background.available();
        section(ui, '\u{e790}', "Appearance", |ui| {
            ui.horizontal(|ui| {
                ui.label("Style");
                right(ui, |ui| {
                    for (glass, label) in [(false, "Classic"), (true, "Liquid Glass")] {
                        let selected = self.driver.app.liquid_glass == glass;
                        if segment(ui, label, selected).clicked() && !selected {
                            self.driver.app.liquid_glass = glass;
                            self.backdrop =
                                theme::set_appearance(ui.ctx(), self.driver.light_mode, glass);
                            *changed = true;
                        }
                    }
                });
            });
            ui.horizontal(|ui| {
                ui.label("Mode");
                if let Some(light) = right(ui, theme::appearance) {
                    self.driver.light_mode = light;
                    self.backdrop = theme::set_mode(ui.ctx(), light);
                    *changed = true;
                }
            });
        });
        section(ui, '\u{e7fc}', "In-game overlay", |ui| {
            ui.horizontal(|ui| {
                let mut enabled = self.driver.app.alt_z;
                if toggle(ui, &mut enabled, "Open overlay with Alt+Z").changed() {
                    self.shortcuts.register(ui.ctx(), enabled);
                    self.driver.app.alt_z = enabled && self.shortcuts.registered();
                    *changed = true;
                }
                right(ui, |ui| {
                    if regular(ui, "Open overlay").clicked() {
                        self.overlay.toggle();
                    }
                });
            });
            if let Some(error) = self.shortcuts.registration_error() {
                status(ui, error, Tone::Warning);
            }
            ui.label(note("The desktop menu works in windowed and borderless games. You can also open it from the tray."));
            if toggle(
                ui,
                &mut self.driver.app.game_overlay,
                "Enable native in-game rendering",
            )
            .changed()
            {
                self.preferences.game_rules = Default::default();
                *changed = true;
            }
            ui.label(note("The game must include VectorPanel’s Direct3D 11 renderer. Other games use the desktop menu in windowed or borderless mode."));
            if self.driver.app.game_overlay || !self.driver.app.overlay_games.entries().is_empty() {
                if self.driver.app.game_overlay {
                    ui.label(note(self.overlay.game_status()));
                }
                *changed |= self.preferences.game_rules.show(
                    ui,
                    &mut self.programs,
                    &mut self.driver.app.overlay_games,
                );
                ui.label(note("Choosing a game here only grants permission. VectorPanel won’t install files or load code into a game."));
            }
            if self.driver.app.game_overlay {
                ui.label(note("Enable the Alt+Z shortcut above. While the overlay is open, Alt+1 through Alt+6 control capture and stats. Capture uses your chosen window or entire display and enabled audio."));
            }
            *changed |= toggle(
                ui,
                &mut self.driver.app.capture_indicator,
                "Show a recording and replay timer over games",
            )
            .changed();
            *changed |= self.overlay.capture_preferences(ui, &mut self.driver.app);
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
                    "Minimise to the system tray",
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
