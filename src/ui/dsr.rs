//! Desktop modes are available even when NVIDIA's protected factor table
//! isn't. No UI path treats a resolution ratio as proof that DL scaling is on.
use super::theme::*;
use crate::widgets::*;
use crate::{
    display::{Mode, Preview},
    game_modes::{self, Manager, Rule, Target},
    supersampling::{self, Output, factor},
};
use anyhow::{Context as _, Result, ensure};

struct Trial {
    preview: Preview,
    original: Mode,
    target: Target,
    game: Option<Rule>,
    save_rule: bool,
    backup_error: Option<anyhow::Error>,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Tab {
    #[default]
    Modes,
    Rules,
    Presets,
    Driver,
}

pub struct Panel {
    pub manager: Manager,
    outputs: Vec<Output>,
    selected: usize,
    tab: Tab,
    mode: Option<Mode>,
    game: Option<String>,
    loaded: bool,
    load_error: Option<String>,
    message: Option<(String, Tone)>,
    trial: Option<Trial>,
    last: Option<Target>,
    driver: super::factors::Panel,
}

fn label(m: Mode) -> String {
    format!("{}   ·   {} Hz", m.resolution(), m.hz)
}
fn factor_label(native: (u32, u32), m: Mode) -> String {
    if (m.width, m.height) == native {
        return "Native".into();
    }
    format!("{:.2}×", factor(native, m))
}

fn choices(out: &Output, game: bool) -> Vec<Mode> {
    let mut rows = vec![];
    let (w, h) = out.native;
    if !game
        && let Some(mode) = out
            .screen
            .modes
            .iter()
            .filter(|m| (m.width, m.height) == (w, h) && m.rotation == out.screen.current.rotation)
            .min_by_key(|m| m.hz.abs_diff(out.screen.current.hz))
    {
        rows.push(*mode);
    }
    for &m in &out.modes {
        if let Some(prev) = rows
            .iter_mut()
            .find(|r| r.width == m.width && r.height == m.height)
        {
            if m.hz.abs_diff(out.screen.current.hz) < prev.hz.abs_diff(out.screen.current.hz) {
                *prev = m;
            }
        } else {
            rows.push(m);
        }
    }
    rows
}

/// Start from the current mode. Without one in the list, globally that leaves
/// Native, and for a game the smallest size above it.
fn initial(list: &[Mode], above: &[Mode], now: Mode) -> Option<Mode> {
    if above.contains(&now) || list.contains(&now) {
        Some(now)
    } else {
        list.first().copied()
    }
}

impl Panel {
    pub fn new(ctx: &Context) -> Self {
        Self {
            manager: Manager::new(ctx),
            outputs: vec![],
            selected: 0,
            tab: Tab::Modes,
            mode: None,
            game: None,
            loaded: false,
            load_error: None,
            message: None,
            trial: None,
            last: None,
            driver: Default::default(),
        }
    }
    /// Read the display list again when it is next shown.
    pub fn invalidate(&mut self) {
        self.loaded = false;
    }
    /// Also forget the driver settings. Only for a refresh the user asked for.
    pub fn reset(&mut self) {
        self.loaded = false;
        if !self.driver.reviewing() {
            self.driver = Default::default();
        }
    }
    pub fn refresh(&mut self) {
        if self.previewing() {
            return;
        }
        // A game's rule can select another monitor. Return to the one with
        // driver settings in progress afterwards.
        let previous = self
            .driver
            .monitor()
            .filter(|_| self.game.is_none())
            .map(str::to_owned)
            .or_else(|| self.outputs.get(self.selected).map(|o| o.key.clone()));
        self.loaded = true;
        self.message = None;
        self.load_error = None;
        self.outputs = supersampling::detect().unwrap_or_else(|e| {
            self.load_error = Some(format!("{e:#}"));
            vec![]
        });
        self.selected = previous
            .and_then(|k| self.outputs.iter().position(|o| o.key == k))
            .unwrap_or(0);
        self.last = game_modes::last_desktop().unwrap_or_default();
        self.driver.follow(&self.outputs);
        self.reset_choice(true);
    }
    fn reset_choice(&mut self, restore_monitor: bool) {
        let saved = self
            .game
            .as_deref()
            .and_then(|s| self.manager.settings.rule(s));
        if restore_monitor
            && let Some(r) = saved
            && let Some(i) = self.outputs.iter().position(|o| o.key == r.target.monitor)
        {
            self.selected = i;
        }
        self.mode = self.outputs.get(self.selected).and_then(|out| {
            if let Some(rule) = saved
                && rule.target.monitor == out.key
                && out.modes.contains(&rule.target.mode)
            {
                return Some(rule.target.mode);
            }
            let list = choices(out, self.game.is_some());
            initial(&list, &out.modes, out.screen.current)
        });
    }

    pub fn poll(&mut self) -> bool {
        let changed = self.manager.poll();
        if changed {
            self.invalidate();
        }
        changed
    }
    pub fn scaling_pending(&self) -> bool {
        self.driver.pending()
    }
    pub fn previewing(&self) -> bool {
        self.trial.is_some() || self.driver.reviewing()
    }
    fn prepare(&mut self, path: Option<&str>) {
        if path != self.game.as_deref() {
            self.game = path.map(str::to_owned);
            self.tab = Tab::Modes;
            self.loaded = false;
        }
        if !self.loaded {
            self.refresh();
        }
    }

    pub(super) fn display_picker(&mut self, ui: &mut Ui) {
        self.prepare(None);
        if self.tab != Tab::Rules {
            self.monitor(ui);
        }
    }

    fn monitor(&mut self, ui: &mut Ui) {
        let Some(out) = self.outputs.get(self.selected) else {
            return;
        };
        let mut index = self.selected;
        super::displays::monitor(
            ui,
            &mut index,
            &out.screen,
            self.outputs.iter().map(|s| &s.screen),
        );
        if index != self.selected {
            self.select(index);
        }
        let (width, height) = self.outputs[self.selected].native;
        ui.label(note(format!("Native   {width} × {height}")));
    }

    pub fn show_in_profile(&mut self, ui: &mut Ui, game: Option<(&str, &str)>) {
        // Both global and per-game profiles need a monitor selector here.
        self.show(ui, game, true);
    }

    pub fn show_on_displays(&mut self, ui: &mut Ui) {
        // Displays already has the monitor selector in its header.
        self.show(ui, None, false);
    }

    fn show(&mut self, ui: &mut Ui, game: Option<(&str, &str)>, inline_picker: bool) {
        let path = game.map(|(exe, _)| exe);
        self.prepare(path);
        if game.is_none() {
            ui.horizontal(|ui| {
                for (tab, name) in [
                    (Tab::Modes, "Resolutions"),
                    (Tab::Rules, "Game rules"),
                    (Tab::Presets, "Presets"),
                    (Tab::Driver, "Driver settings"),
                ] {
                    if segment(ui, name, self.tab == tab).clicked() {
                        self.tab = tab;
                        self.message = None;
                    }
                }
                right(ui, |ui| {
                    if self.manager.active.is_some() {
                        badge(ui, "Game active", Tone::Success);
                    } else if self.manager.settings.paused {
                        badge(ui, "Paused", Tone::Warning);
                    }
                });
            });
            ui.add_space(5.);
        }
        let target_id = ui.id().with(("dsr-content", self.tab as usize, path));
        ScrollArea::vertical()
            .id_salt(target_id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(e) = &self.manager.error {
                    status(ui, e, Tone::Error);
                }
                if self.manager.damaged {
                    self.recover(ui);
                }
                if let Some((msg, c)) = &self.message {
                    status(ui, msg, *c);
                }
                if self.tab == Tab::Rules {
                    self.rules(ui);
                    return;
                }
                if self.outputs.get(self.selected).is_none() {
                    status(
                        ui,
                        self.load_error.as_deref().unwrap_or(
                            "Could not identify a native resolution for an independent NVIDIA \
                            display. Check the connection and refresh.",
                        ),
                        Tone::Warning,
                    );
                    if regular(ui, "Refresh displays").clicked() {
                        self.reset();
                        self.refresh();
                    }
                    return;
                }
                if inline_picker {
                    ui.horizontal(|ui| self.monitor(ui));
                    ui.add_space(6.);
                }
                let result = match self.tab {
                    Tab::Modes => self.modes(ui, game),
                    Tab::Presets => self.presets(ui),
                    Tab::Driver => {
                        self.driver.show(ui, &self.outputs[self.selected]);
                        Ok(())
                    }
                    Tab::Rules => unreachable!(),
                };
                if let Err(e) = result {
                    self.message = Some((format!("{e:#}"), Tone::Error));
                }
            });
    }

    #[cfg(feature = "ui-smoke-test")]
    pub(super) fn next_smoke_tab(&mut self) -> bool {
        self.tab = match self.tab {
            Tab::Modes => Tab::Rules,
            Tab::Rules => Tab::Presets,
            Tab::Presets => Tab::Driver,
            Tab::Driver => return self.driver.next_smoke_panel(),
        };
        true
    }

    #[cfg(feature = "ui-smoke-test")]
    pub(super) fn smoke_name(&self) -> &'static str {
        match self.tab {
            Tab::Modes => "DSR",
            Tab::Rules => "GameRules",
            Tab::Presets => "Presets",
            Tab::Driver => self.driver.smoke_name(),
        }
    }

    fn select(&mut self, idx: usize) {
        self.selected = idx;
        self.message = None;
        // A game's monitor says nothing about the one with driver settings open.
        if self.game.is_none() {
            self.driver = Default::default();
        }
        self.reset_choice(false);
    }

    fn modes(&mut self, ui: &mut Ui, game: Option<(&str, &str)>) -> Result<()> {
        let out = &self.outputs[self.selected];
        let now = out.screen.current;
        let list = choices(out, game.is_some());
        let saved = game.and_then(|(exe, _)| self.manager.settings.rule(exe));
        if let Some(rule) = saved {
            let available = self
                .outputs
                .iter()
                .any(|o| o.key == rule.target.monitor && o.modes.contains(&rule.target.mode));
            ui.horizontal(|ui| {
                badge(
                    ui,
                    if !available {
                        "Unavailable"
                    } else if self.manager.settings.paused {
                        "Paused"
                    } else {
                        "Saved rule"
                    },
                    if available && !self.manager.settings.paused {
                        Tone::Success
                    } else {
                        Tone::Warning
                    },
                );
                ui.label(note(label(rule.target.mode)));
                right(ui, |ui| {
                    if flat(ui, "Remove rule").clicked() {
                        let mut next = self.manager.settings.clone();
                        next.remove(&rule.exe);
                        Some(next)
                    } else {
                        None
                    }
                })
            })
            .inner
            .map(|next| self.manager.change(next))
            .transpose()?;
        } else if game.is_some() {
            ui.label(note("No rule saved for this game."));
        }
        if out.modes.is_empty() {
            status(
                ui,
                "The driver reports no above-native resolutions for this display. \
                    Check DLDSR factors under Displays → DSR / DLDSR → Driver settings.",
                Tone::Warning,
            );
        }
        if list.is_empty() {
            return Ok(());
        }
        let mut preview = false;
        let mut save_preset = false;
        card(ui).inner_margin(16).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let title = if game.is_some() {
                    "Game resolution"
                } else {
                    "Render resolution"
                };
                ui.label(heading(title, 17.));
                right(ui, |ui| {
                    ui.label(note(format!("Current   {}", label(now))));
                });
            });
            ui.add_space(5.);
            let width = ui.available_width();
            let columns = list.len().min(if width >= 530. { 3 } else { 2 });
            let gap = ui.spacing().item_spacing.x;
            let tile_width = (width - gap * (columns - 1) as f32) / columns as f32;
            for row in list.chunks(columns) {
                ui.horizontal(|ui| {
                    for &option in row {
                        let selected = self
                            .mode
                            .is_some_and(|m| m.width == option.width && m.height == option.height);
                        if tile(
                            ui,
                            tile_width,
                            &factor_label(out.native, option),
                            &option.resolution(),
                            selected,
                        ) {
                            self.mode = Some(option);
                        }
                    }
                });
            }
            ui.add_space(6.);
            let Some(next) = self.mode.as_mut() else {
                return;
            };
            let mut rates: Vec<_> = out
                .screen
                .modes
                .iter()
                .filter(|m| {
                    m.width == next.width && m.height == next.height && m.rotation == next.rotation
                })
                .copied()
                .collect();
            rates.sort_by_key(|m| std::cmp::Reverse(m.hz));
            ui.horizontal(|ui| {
                ui.label(heading("Refresh rate", 14.));
                ComboBox::from_id_salt("dsr-rate")
                    .width(102.)
                    .selected_text(format!("{} Hz", next.hz))
                    .show_ui(ui, |ui| {
                        for m in rates {
                            ui.selectable_value(next, m, format!("{} Hz", m.hz));
                        }
                    });
                right(ui, |ui| {
                    let unchanged = game.is_some_and(|(exe, _)| {
                        self.manager
                            .settings
                            .rule(exe)
                            .is_some_and(|r| r.target == Target::new(out, *next))
                    });
                    let action = if game.is_none() {
                        "Preview mode"
                    } else if now == *next {
                        "Save rule"
                    } else {
                        "Test & save"
                    };
                    let enabled = if game.is_none() {
                        now != *next
                    } else {
                        !unchanged && self.manager.active.is_none()
                    };
                    preview = ui
                        .add_enabled_ui(enabled, |ui| primary(ui, action))
                        .inner
                        .clicked();
                    if game.is_none() {
                        save_preset = flat(ui, "Save preset").clicked();
                    }
                });
            });
            ui.add_space(4.);
            rule(ui);
            ui.add_space(4.);
            if game.is_some() {
                ui.label(note(
                    "Switches the desktop at the next game launch and restores it on \
                    exit. Keep VectorPanel open or minimised. Borderless mode usually \
                    follows the desktop.",
                ));
                if self.manager.settings.paused {
                    ui.label(
                        note("Resume switching under Displays → DSR / DLDSR → Game rules.")
                            .color(palette(ui).amber),
                    );
                }
            } else {
                ui.label(note(
                    "Preview for 15 seconds or select the resolution inside a game. \
                    The multiplier measures pixel count. Windows does not identify \
                    the DSR or DLDSR filter.",
                ));
            }
        });
        if let Some(mode) = self.mode {
            let target = Target::new(out, mode);
            if save_preset {
                let mut next = self.manager.settings.clone();
                if !next.presets.contains(&target) {
                    next.presets.push(target.clone());
                }
                self.manager.change(next)?;
                self.message = Some((
                    "Resolution and refresh rate saved to Presets.".into(),
                    Tone::Success,
                ));
            }
            if preview {
                let rule = game.map(|(exe, name)| Rule {
                    exe: exe.into(),
                    name: name.into(),
                    target: target.clone(),
                });
                self.begin(target, rule)?;
            }
        }
        Ok(())
    }

    fn begin(&mut self, target: Target, game: Option<Rule>) -> Result<()> {
        let out = target.resolve()?;
        let original = out.screen.current;
        if let Some(rule) = &game {
            ensure!(
                out.modes.contains(&target.mode),
                "This supersampling mode has disappeared."
            );
            ensure!(
                std::path::Path::new(&rule.exe).is_file(),
                "This executable has moved or is missing."
            );
            if original == target.mode {
                return self.save_rule(rule.clone());
            }
        }
        ensure!(original != target.mode, "This is already the desktop mode.");
        let preview = Preview::begin(&out.screen, target.mode)?;
        self.message = None;
        self.trial = Some(Trial {
            preview,
            original,
            target,
            game,
            save_rule: false,
            backup_error: None,
        });
        Ok(())
    }

    fn save_rule(&mut self, rule: Rule) -> Result<()> {
        let mut settings = self.manager.settings.clone();
        settings.upsert(rule);
        self.manager.change(settings)?;
        self.message = Some((
            "Rule saved. It applies on the next launch while switching is enabled.".into(),
            Tone::Success,
        ));
        Ok(())
    }

    pub fn confirm(&mut self, ctx: &Context) {
        let Some(t) = &mut self.trial else {
            if let Some(out) = self.driver.confirm(ctx)
                && self
                    .outputs
                    .get(self.selected)
                    .is_some_and(|old| old.key == out.key && old.edid == out.edid)
            {
                self.outputs[self.selected] = out;
                self.reset_choice(false);
            }
            return;
        };
        let mut decision = None;
        let closed = modal(ctx, "dsr-test", |ui| {
            let Some(seconds) = super::displays::seconds(ui, &t.preview) else {
                return;
            };
            ui.label(heading(
                if t.game.is_some() {
                    "Save this game rule?"
                } else {
                    "Keep this resolution?"
                },
                22.,
            ));
            ui.label(heading(label(t.target.mode), 17.));
            if let Some(rule) = &t.game {
                ui.add(Label::new(note(&rule.name)).truncate())
                    .on_hover_text(&rule.exe);
                ui.label(
                    "Saving ends the test and restores the desktop now. This mode will \
                    be used when the game next starts.",
                );
            }
            ui.label(format!("Reverting in {seconds} seconds."));
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    if primary(
                        ui,
                        if t.game.is_some() {
                            "Save rule"
                        } else {
                            "Keep changes"
                        },
                    )
                    .clicked()
                    {
                        decision = Some(true);
                    }
                    if regular(ui, "Revert").clicked() {
                        decision = Some(false);
                    }
                })
            });
        });
        if (closed || decision.is_some()) && !t.save_rule {
            let accept = decision == Some(true) && !closed && t.preview.deadline().is_some();
            let permanent = accept && t.game.is_none();
            if permanent {
                // Back up the original mode before allowing a permanent change.
                let mut original = t.target.clone();
                original.mode = t.original;
                t.backup_error = game_modes::save_desktop(&original)
                    .context("Could not save the prior desktop. Reverting.")
                    .err();
            }
            t.save_rule = accept && t.game.is_some();
            t.preview.decide(permanent && t.backup_error.is_none());
        }
        if let Some(outcome) = t.preview.result() {
            let test = self.trial.take().unwrap();
            let result = outcome.and_then(|kept| self.finish(test, kept));
            ctx.request_repaint();
            let message = match result {
                Ok(msg) => (msg, Tone::Success),
                Err(e) => (format!("{e:#}"), Tone::Error),
            };
            self.refresh();
            self.message = Some(message);
        }
    }

    fn finish(&mut self, t: Trial, kept: bool) -> Result<String> {
        if let Some(error) = t.backup_error {
            return Err(error);
        }
        if t.save_rule
            && let Some(rule) = t.game
        {
            ensure!(
                t.target.resolve()?.screen.current == t.original,
                "Desktop restoration could not be verified. No rule was saved."
            );
            self.save_rule(rule)?;
            return Ok("Desktop restored. Rule saved for the next game launch.".into());
        }
        Ok(if kept {
            "Desktop mode saved. The prior mode is in Presets."
        } else {
            "Previous desktop mode restored."
        }
        .into())
    }

    fn recover(&mut self, ui: &mut Ui) {
        ui.label(note(
            "Rules and presets can't be saved until the unreadable file is replaced. It is kept as settings.json.bad.",
        ));
        let mut choice = None;
        ui.horizontal(|ui| {
            if self.manager.previous.is_some() && regular(ui, "Restore previous rules").clicked() {
                choice = Some(true);
            }
            if regular(ui, "Start without rules").clicked() {
                choice = Some(false);
            }
        });
        if let Some(previous) = choice {
            self.message = Some(match self.manager.recover(previous) {
                Ok(()) => {
                    self.manager.error = None;
                    ("Display rules replaced.".into(), Tone::Success)
                }
                Err(e) => (format!("{e:#}"), Tone::Error),
            });
        }
    }

    fn rules(&mut self, ui: &mut Ui) {
        let mut next = self.manager.settings.clone();
        let mut undo = false;
        let mut reload = false;
        card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(heading("Automatic switching", 17.));
                right(ui, |ui| {
                    let text = if next.paused {
                        "Resume switching"
                    } else {
                        "Pause switching"
                    };
                    if regular(ui, text).clicked() {
                        next.paused = !next.paused;
                    }
                });
            });
            ui.label(note(
                "Add a rule in Games & apps → select a program → DSR. A rule \
                    watches that exact executable while VectorPanel is running. \
                    Pausing restores the previous desktop.",
            ));
            if let Some(active) = &self.manager.active {
                ui.label(
                    heading(
                        format!(
                            "Active   ·   {}   ·   {}",
                            active.name,
                            label(active.target.mode)
                        ),
                        14.,
                    )
                    .color(palette(ui).green),
                );
            }
            ui.add_space(8.);
            if next.rules.is_empty() {
                ui.label(heading("No game rules yet", 15.));
            }
            rule(ui);
            let mut delete = None;
            for (i, rule_item) in next.rules.iter().enumerate() {
                ui.push_id(i, |ui| {
                    ui.horizontal(|ui| {
                        let width = ui.available_width() - 106.;
                        ui.allocate_ui_with_layout(
                            vec2(width, 46.),
                            Layout::top_down(Align::Min),
                            |ui| {
                                let target = &rule_item.target;
                                let available = self.outputs.iter().any(|o| {
                                    o.key == target.monitor && o.modes.contains(&target.mode)
                                });
                                ui.add(Label::new(heading(&rule_item.name, 15.)).truncate())
                                    .on_hover_text(&rule_item.exe);
                                let factor = factor_label(target.native, target.mode);
                                let mode = label(target.mode);
                                let suffix = if available { "" } else { "   ·   Unavailable" };
                                ui.label(note(format!("{factor}   ·   {mode}{suffix}")));
                            },
                        );
                        right(ui, |ui| {
                            if flat(ui, "Remove").clicked() {
                                delete = Some(i);
                            }
                        });
                    })
                });
                rule(ui);
            }
            if let Some(index) = delete {
                next.rules.remove(index);
            }
            ui.horizontal(|ui| {
                reload = flat(ui, "Reload").clicked();
                right(ui, |ui| {
                    undo = ui
                        .add_enabled_ui(self.manager.previous.is_some(), |ui| {
                            regular(ui, "Undo last edit")
                        })
                        .inner
                        .on_hover_text("Restore rules, pause state and presets.")
                        .clicked();
                });
            });
        });
        let result = if undo {
            self.manager.undo()
        } else if reload {
            self.manager.reload()
        } else if next != self.manager.settings {
            self.manager.change(next)
        } else {
            return;
        };
        match result {
            Ok(()) => {
                self.manager.error = None;
                self.message = Some(("Switching preferences updated.".into(), Tone::Success));
            }
            Err(e) => self.message = Some((format!("{e:#}"), Tone::Error)),
        }
    }
    fn presets(&mut self, ui: &mut Ui) -> Result<()> {
        let out = &self.outputs[self.selected];
        let mut next = self.manager.settings.clone();
        let mut candidate = None;
        let mut remove = None;
        let mut add = false;
        card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(heading("Saved display modes", 17.));
                right(ui, |ui| add = regular(ui, "Save current desktop").clicked());
            });
            ui.label(note(
                "Presets remember a resolution and refresh rate for this monitor. \
                    They can be previewed only when the driver lists that mode.",
            ));
            ui.add_space(8.);
            let mut row = |name: &str, target: &Target, idx: Option<usize>| {
                if target.monitor != out.key {
                    return;
                }
                let available = out.screen.modes.contains(&target.mode)
                    && target.native == out.native
                    && target.mode.rotation == out.screen.current.rotation;
                ui.push_id((name, idx), |ui| {
                    rule(ui);
                    ui.horizontal(|ui| {
                        ui.label(heading(name, 14.));
                        ui.label(note(label(target.mode)));
                        right(ui, |ui| {
                            if let Some(i) = idx
                                && flat(ui, "Remove").clicked()
                            {
                                remove = Some(i);
                            }
                            let current = out.screen.current == target.mode;
                            if ui
                                .add_enabled_ui(available && !current, |ui| {
                                    regular(
                                        ui,
                                        if !available {
                                            "Unavailable"
                                        } else if current {
                                            "Current"
                                        } else {
                                            "Preview"
                                        },
                                    )
                                })
                                .inner
                                .clicked()
                            {
                                candidate = Some(target.clone());
                            }
                        });
                    });
                });
            };
            if let Some(last) = &self.last {
                row("Previous desktop", last, None);
            }
            for (i, t) in next.presets.iter().enumerate() {
                row("Preset", t, Some(i));
            }
        });
        if add {
            let target = Target::new(out, out.screen.current);
            if !next.presets.contains(&target) {
                next.presets.push(target);
            }
        }
        if let Some(i) = remove {
            next.presets.remove(i);
        }
        if next != self.manager.settings {
            self.manager.change(next)?;
        }
        if let Some(target) = candidate {
            self.begin(target, None)?;
        }
        Ok(())
    }
}

fn tile(ui: &mut Ui, width: f32, title: &str, resolution: &str, selected: bool) -> bool {
    let (r, response) = ui.allocate_exact_size(vec2(width, 74.), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            true,
            selected,
            format!("{title} {resolution}"),
        )
    });
    let p = ui.painter();
    let hot = response.hovered() || response.has_focus();
    let c = palette(ui);
    let ink = if selected { c.green } else { c.text };
    p.rect_filled(
        r,
        18,
        if selected {
            c.selected
        } else if hot {
            c.hover
        } else {
            c.tile
        },
    );
    if selected {
        p.rect_stroke(r, 18, Stroke::new(1.5_f32, ACCENT), StrokeKind::Inside);
    }
    if response.has_focus() {
        p.rect_stroke(
            r.expand(2.),
            20,
            Stroke::new(1_f32, palette(ui).dim),
            StrokeKind::Outside,
        );
    }
    p.text(
        r.left_top() + vec2(17., 11.),
        Align2::LEFT_TOP,
        title,
        bold(19.),
        ink,
    );
    p.text(
        r.left_bottom() + vec2(17., -11.),
        Align2::LEFT_BOTTOM,
        resolution,
        FontId::proportional(14.),
        if selected { c.text } else { palette(ui).dim },
    );
    let center = r.right_center() - vec2(23., 0.);
    p.circle_stroke(
        center,
        7.,
        Stroke::new(1.5_f32, if selected { c.green } else { c.muted }),
    );
    if selected {
        p.circle_filled(center, 4., c.green);
    }
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_current_mode_is_preselected() {
        let mode = |width, height| Mode {
            width,
            height,
            hz: 120,
            rotation: None,
        };
        let (native, small, large) = (mode(3840, 2160), mode(5120, 2880), mode(5760, 3240));
        let (above, all) = ([small, large], [native, small, large]);
        for current in all {
            assert_eq!(initial(&all, &above, current), Some(current));
        }
        // Below native, suggest Native rather than a DSR size.
        assert_eq!(initial(&all, &above, mode(1920, 1080)), Some(native));
        // A game can only use the sizes above native.
        assert_eq!(initial(&above, &above, native), Some(small));
        assert_eq!(initial(&above, &above, large), Some(large));
        assert_eq!(initial(&[], &[], native), None);
    }

    #[test]
    #[ignore = "Read-only resolution choices from the Windows desktop"]
    fn choices_match_reported_modes() -> Result<()> {
        for out in supersampling::detect()? {
            let entries = choices(&out, true);
            for m in &entries {
                assert!(out.modes.contains(m));
                assert_eq!(
                    entries
                        .iter()
                        .filter(|item| item.width == m.width && item.height == m.height)
                        .count(),
                    1
                );
                assert!(!out.modes.iter().any(|item| item.width == m.width
                    && item.height == m.height
                    && item.hz.abs_diff(out.screen.current.hz)
                        < m.hz.abs_diff(out.screen.current.hz)));
                println!("{} {}", factor_label(out.native, *m), label(*m));
            }
        }
        Ok(())
    }
}
