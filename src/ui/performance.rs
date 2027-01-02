//! The performance window never hooks into a game. The overlay is a separate,
//! click-through OS window and can also run while the main window is hidden.
mod charts;
mod dlss;
mod game;
mod hud;
mod preferences;
mod profiles;
mod screens;
use super::{App, Page, picker::Picker, theme::*};
use crate::performance::{Action, Change, Monitor, Report, Sample, system::Readings};
use crate::widgets::*;
pub(super) use screens::Geometry;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const INTERVAL: Duration = Duration::from_secs(1);
const HISTORY: usize = 60;

#[derive(Default)]
pub(super) struct State {
    monitor: Option<Monitor>,
    reading: bool,
    writing: bool,
    next: Option<Instant>,
    boards: Vec<Sample>,
    selected: String,
    last: Option<Instant>,
    history: VecDeque<Sample>,
    overlay: bool,
    /// The HUD stays on its own display while a game draws in-game.
    beside_game: bool,
    hud: hud::Layout,
    profiles: profiles::Profiles,
    /// The layout and the game chosen for it.
    link: Picker<(String, String)>,
    foreground: Option<(u32, PathBuf)>,
    /// The foreground game is in the library, not just in a game folder.
    listed: bool,
    burner: Option<u32>,
    system: Readings,
    last_system: Option<Instant>,
    screens: screens::Screens,
    game: game::Panel,
    dlss: dlss::Panel,
    preferences_error: Option<String>,
    unsaved: preferences::Unsaved,
    error: Option<String>,
    message: Option<Result<String, String>>,
    boost: Option<(String, Instant)>,
    undo: Option<(String, u32, u32)>,
    watts: Option<(u32, u32)>,
    review: Option<Change>,
}

impl App {
    /// The page stays selected and is still laid out while the window is in the
    /// tray or minimised. Nobody can see the readings then.
    fn page_visible(&self, ctx: &Context, page: Page) -> bool {
        self.page == page
            && !self.background.hidden
            && !ctx.input(|i| i.viewport().minimized.unwrap_or(false))
    }

    pub(super) fn reads_statistics(&self, ctx: &Context) -> bool {
        self.page_visible(ctx, Page::Performance)
            || self.preferences.shows_assistant() && self.page_visible(ctx, Page::Preferences)
            || self.overlay.reads_statistics()
    }

    /// Start reading now if a visible page needs it and nothing has so far.
    pub(super) fn wake_statistics(&self, ctx: &Context) {
        if self.performance.next.is_none() && self.reads_statistics(ctx) {
            ctx.request_repaint();
        }
    }

    pub(super) fn performance_tick(&mut self, ctx: &Context) {
        let visible = self.reads_statistics(ctx);
        let desktop = self.overlay.desktop_allowed();
        let in_game = self.overlay.in_game() || self.overlay.game_interrupted();
        let s = &mut self.performance;
        s.apply_picked();
        s.save_when_due(ctx);
        // Also while the HUD is off. A game can switch it on later in this update.
        s.place_hud(desktop, in_game);
        let foreground = s
            .foreground
            .as_ref()
            .map(|(pid, path)| (*pid, path.as_path()));
        s.game.tick(ctx, visible || s.overlay, foreground, s.listed);
        s.dlss.tick(
            ctx,
            &s.game,
            visible || s.overlay || self.overlay.busy() || s.game.monitoring(),
        );
        if !visible && !s.overlay && !s.reading && s.boost.is_none() {
            s.next = None;
            return;
        }
        if let Some(worker) = &s.monitor
            && s.reading
        {
            match worker.poll() {
                Ok(Some(report)) => s.accept(report),
                Ok(None) => {}
                Err(e) => {
                    s.monitor = None;
                    s.fail(e.to_string());
                }
            }
        }
        if !s.reading && s.next.is_none_or(|next| next <= Instant::now()) {
            s.request(None);
        }
        ctx.request_repaint_after(if s.reading {
            Duration::from_millis(60)
        } else {
            s.next
                .map(|next| next.saturating_duration_since(Instant::now()))
                .unwrap_or(INTERVAL)
        });
        if s.overlay && desktop && (!in_game || s.beside_game) && !self.overlay.clearing_display() {
            s.viewport(ctx, self.driver.app.hide_overlay_in_captures);
        }
    }

    pub(super) fn performance_page(&mut self, ui: &mut Ui) {
        // The cards start the readings they show and ask for the next frame.
        // Out of sight, that would undo performance_tick and never settle.
        if !self.page_visible(ui.ctx(), Page::Performance) {
            return;
        }
        let s = &mut self.performance;
        title(ui, "Performance", "", |ui| {
            ui.add_enabled_ui(
                s.overlay || s.live() || s.game.monitoring() || s.system_readings().is_some(),
                |ui| {
                    if toggle(ui, &mut s.overlay, "Show overlay").changed() {
                        ui.ctx().request_repaint();
                    }
                },
            );
        });
        if s.next.is_none() {
            ui.ctx().request_repaint();
        }
        scroll(ui, "gpu-monitor", |ui| {
            ui.spacing_mut().item_spacing.y = 12.;
            s.game_card(ui);
            s.overlay_controls(ui);
            if s.overlay && s.overlay_contents().is_none() {
                ui.label(note(
                    "The overlay will appear when a selected field has live data.",
                ));
            }
            if let Some(error) = &s.error {
                status(ui, error, Tone::Error);
                if regular(ui, "Retry").clicked() {
                    s.next = None;
                    ui.ctx().request_repaint();
                }
            }
            if let Some(message) = &s.message {
                match message {
                    Ok(text) => status(ui, text, Tone::Success),
                    Err(text) => status(ui, text, Tone::Error),
                }
            }
            if s.boards.is_empty() {
                if s.error.is_none() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(note("Reading NVIDIA sensors…"));
                    });
                }
                return;
            }
            ui.horizontal(|ui| {
                if s.boards.len() > 1 {
                    let mut choice = s.selected.clone();
                    ui.add_enabled_ui(s.boost.is_none() && !s.writing, |ui| {
                        ComboBox::from_id_salt("performance-board")
                            .selected_text(
                                s.boards
                                    .iter()
                                    .find(|b| b.uuid == s.selected)
                                    .map(board_label)
                                    .unwrap_or_default(),
                            )
                            .width(310.)
                            .truncate()
                            .show_ui(ui, |ui| {
                                for board in &s.boards {
                                    ui.selectable_value(
                                        &mut choice,
                                        board.uuid.clone(),
                                        board_label(board),
                                    );
                                }
                            });
                    });
                    if s.selected != choice {
                        s.select(choice);
                    }
                } else {
                    ui.label(heading(&s.boards[0].name, 17.));
                }
                right(ui, |ui| {
                    if s.live() {
                        badge(ui, "Live", Tone::Success);
                    } else {
                        badge(ui, "No recent data", Tone::Warning);
                    }
                    ui.label(note("Last 60 samples"));
                });
            });
            let Some(board) = s.current().cloned() else {
                status(ui, "The selected GPU is unavailable.", Tone::Warning);
                return;
            };
            s.charts(ui, &board);
            ui.add_enabled_ui(s.live() && !s.writing, |ui| {
                ui.spacing_mut().item_spacing.y = 12.;
                s.power_card(ui, &board);
                s.fan_card(ui, &board);
            });
        });
        if s.review.is_some() {
            s.confirm(ui.ctx());
        }
    }
}

fn board_label(s: &Sample) -> String {
    format!(
        "{}  ·  {}",
        s.name,
        s.uuid.chars().skip(4).take(8).collect::<String>()
    )
}

impl State {
    pub(super) fn load() -> Self {
        if cfg!(feature = "ui-smoke-test") {
            return Self::default();
        }
        crate::updater::data_dir()
            .and_then(|dir| Self::load_from(&dir, crate::performance::frames::discover))
            .unwrap_or_else(|error| {
                let mut state = Self {
                    preferences_error: Some(format!(
                        "Cannot load performance preferences. Your next change keeps the old file as performance.json.bad. {error:#}"
                    )),
                    ..Self::default()
                };
                state.game.path = crate::performance::frames::discover();
                state
            })
    }

    pub(super) fn confirming(&self) -> bool {
        self.review.is_some()
    }

    pub(super) fn tuning_busy(&self) -> bool {
        self.review.is_some() || self.writing || self.boost.is_some()
    }

    fn apply_picked(&mut self) {
        let mut changed = self.game.picked();
        if let Some((layout, game)) = self.link.take() {
            changed |= self.profiles.link(layout, game);
        }
        if changed {
            self.save_preferences();
        }
    }

    fn game_card(&mut self, ui: &mut Ui) {
        let old_path = self.game.path.clone();
        let options = (self.game.automatic, self.game.reports, self.dlss.follow);
        self.game.card(ui);
        self.dlss.show(
            ui,
            &self.game,
            self.foreground.as_ref().map(|(_, p)| p.as_path()),
        );
        if old_path != self.game.path
            || options != (self.game.automatic, self.game.reports, self.dlss.follow)
        {
            self.save_preferences();
        }
    }

    pub(super) fn game_controls(&mut self, ui: &mut Ui) {
        let running = self.game.monitoring();
        let following = self.game.automatic;
        self.game_card(ui);
        let started = (!running && self.game.monitoring()) || (!following && self.game.automatic);
        if started && !self.overlay {
            self.toggle_overlay();
            ui.ctx().request_repaint();
        }
    }

    pub(super) fn overlay_controls(&mut self, ui: &mut Ui) {
        self.screens.refresh();
        let game = self.foreground.as_ref().map(|(_, p)| p.as_path());
        let mut changed = self
            .profiles
            .controls(ui, game, &mut self.hud, &mut self.link);
        let current = self.profiles.edit(game, &mut self.hud);
        let before = current.clone();
        current.controls(ui, &self.screens, self.burner.is_some());
        let mut dragged = current.restyled(&before);
        changed |= *current != before && !dragged;
        let burner = self.burner;
        self.system_controls(ui);
        if burner != self.burner {
            let index = burner.is_some() && self.burner.is_some();
            dragged |= index;
            changed |= !index;
        }
        if changed {
            self.save_preferences();
        } else if dragged {
            self.save_later(ui.ctx());
        }
        if changed || dragged {
            ui.ctx().request_repaint_of(ViewportId::ROOT);
        }
        if let Some(error) = &self.preferences_error {
            status(ui, error, Tone::Error);
        }
    }

    /// Following is on by default. Watch the foreground only while the readings
    /// are visible or recorded, so an idle app in the tray stays asleep.
    pub(super) fn follows_games(&self, visible: bool) -> bool {
        let frames = self.game.following();
        let layouts = !self.profiles.bindings.is_empty();
        (visible || self.overlay) && (frames || self.dlss.follow || layouts)
            || frames && self.game.reports
    }

    pub(super) fn linked_games(&self) -> impl Iterator<Item = &String> {
        self.profiles.bindings.keys()
    }

    /// The process a report is being written for.
    pub(super) fn reporting(&self) -> Option<u32> {
        self.game.reporting()
    }

    pub(super) fn foreground(&mut self, game: Option<(u32, &Path)>, listed: bool) {
        self.listed = listed;
        if self.foreground.as_ref().map(|(pid, p)| (*pid, p.as_path())) != game {
            self.foreground = game.map(|(pid, p)| (pid, p.to_owned()));
            self.dlss.foreground =
                game.and_then(|(pid, p)| crate::performance::frames::Game::known(pid, p));
        }
    }

    /// Why the Assistant has no frame rate.
    pub(super) fn missing_frames(&self) -> Option<&'static str> {
        if self.game.readings().is_some() {
            None
        } else if self.game.monitoring() {
            Some("No recent frames from the monitored game. Return to the game to measure its FPS.")
        } else if self.game.following() {
            Some("No FPS reading yet. It starts when a recognised game runs.")
        } else {
            Some("No FPS reading. Start game monitoring in Performance.")
        }
    }

    pub(super) fn assistant_stats(&self) -> serde_json::Value {
        let frames = self.game.readings().map(|(_, s)| s);
        let dlss = self.dlss.reading().map(|(_, r)| r);
        let board = self.current().filter(|_| self.live());
        let system = self.system_readings();
        serde_json::json!({
            "fps":frames.map(|s|s.fps),
            "frame_ms":frames.map(|s|s.mean_ms),
            "one_percent_low_fps":frames.and_then(|s|s.low),
            "point_one_percent_low_fps":frames.and_then(|s|s.point_one_low),
            "present_to_render_ms":frames.and_then(|s|s.render_ms),
            "present_to_display_ms":frames.and_then(|s|s.display_ms),
            "dlss_sr_evaluated":dlss.and_then(|v|v.sr.evaluated()),
            "dlss_rr_evaluated":dlss.and_then(|v|v.rr.evaluated()),
            "dlss_fg_evaluated":dlss.and_then(|v|v.fg.evaluated()),
            "dlss_sr_rr_preset":dlss.and_then(|v|v.preset),
            "dlss_mode":dlss.and_then(|v|v.mode),
            "dlss_scale":dlss.and_then(|v|v.scale),
            "dlss_fg_preset":dlss.and_then(|v|v.fg_preset),
            "dlss_fg_mode":dlss.and_then(|v|v.fg_mode),
            "dlss_fg_count_target":dlss.and_then(|v|v.fg_count_target),
            "cpu_percent":system.and_then(|s|s.load),
            "cpu_mhz":system.and_then(|s|s.mhz),
            "cpu_temp_c":system.and_then(|s|s.temperature),
            "cpu_power_w":system.and_then(|s|s.power),
            "ram_used_gib":system.and_then(|s|s.ram_gib),
            "gpu_percent":board.and_then(|b|b.gpu_percent),
            "gpu_temp_c":board.and_then(|b|b.temperature_c),
            "gpu_power_w":board.and_then(|b|b.power_mw).map(|v|f64::from(v)/1000.),
            "vram_used_gib":board.and_then(|b|b.memory_used_bytes).map(|v|v as f64/1_073_741_824.),
            "gpu_mhz":board.and_then(|b|b.graphics_mhz),
        })
    }

    fn active_hud(&self) -> &hud::Layout {
        let game = self.foreground.as_ref().map(|(_, path)| path.as_path());
        self.profiles.active(game).unwrap_or(&self.hud)
    }

    fn system_readings(&self) -> Option<&Readings> {
        self.last_system
            .filter(|stamp| stamp.elapsed() < Duration::from_secs(6))
            .map(|_| &self.system)
    }

    fn system_controls(&mut self, ui: &mut Ui) {
        let previous = self.burner;
        card(ui)
            .inner_margin(Margin::symmetric(18, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(heading("CPU & RAM", 17.));
                if let Some(readings) = self.system_readings() {
                    ui.horizontal_wrapped(|ui| {
                        for (key, value) in readings.labels() {
                            if let Some(value) = value {
                                ui.label(format!("{key}   {value}"));
                            }
                        }
                    });
                }
                let mut enabled = self.burner.is_some();
                if ui
                    .checkbox(&mut enabled, "Read RustBurner CPU sensors")
                    .changed()
                {
                    self.burner = enabled.then_some(0);
                }
                if let Some(index) = &mut self.burner {
                    ui.horizontal(|ui| {
                        ui.label("RustBurner GPU");
                        ui.add(DragValue::new(index).range(0..=31));
                    });
                    if self.system.feed == self.burner
                        && let Some(error) = self.system.feed_error
                    {
                        ui.label(note(error));
                    } else {
                        ui.label(note(
                            "Temperature and package power use the shared RustBurner feed.",
                        ));
                    }
                }
            });
        if previous != self.burner {
            self.next = None;
            self.system.power = None;
            self.system.temperature = None;
        }
    }

    pub(super) fn primary_display(&mut self) -> Geometry {
        self.screens.refresh();
        self.screens.geometry(None)
    }

    pub(super) fn overlay_menu_margins(&self, display_origin: Pos2) -> (f32, f32) {
        if self.overlay
            && self
                .screens
                .geometry(self.active_hud().display.as_deref())
                .pixels
                .min
                == display_origin
        {
            self.active_hud()
                .menu_margins(self.overlay_contents().as_ref())
        } else {
            (18., 18.)
        }
    }

    pub(super) fn overlay_active(&self) -> bool {
        self.overlay
    }

    fn place_hud(&mut self, desktop: bool, in_game: bool) {
        self.beside_game = desktop && in_game && {
            self.screens.refresh();
            !self.hud_covers_game()
        };
    }

    fn hud_covers_game(&self) -> bool {
        self.screens
            .covers_game(self.active_hud().display.as_deref(), || {
                Geometry::foreground().map(|game| game.pixels)
            })
    }

    pub(super) fn toggle_overlay(&mut self) {
        self.overlay = !self.overlay;
        self.next = None;
    }

    fn select(&mut self, uuid: String) {
        self.selected = uuid;
        self.history.clear();
        self.watts = None;
        self.review = None;
    }

    fn current(&self) -> Option<&Sample> {
        self.boards.iter().find(|s| s.uuid == self.selected)
    }

    fn live(&self) -> bool {
        self.error.is_none()
            && self.current().is_some()
            && self.last.is_some_and(|last| last.elapsed() < INTERVAL * 4)
    }

    fn fail(&mut self, message: String) {
        self.error = Some(message);
        self.reading = false;
        self.writing = false;
        self.next = Some(Instant::now() + Duration::from_secs(5));
        self.history.clear();
        self.boards.clear();
    }

    fn request(&mut self, change: Option<Change>) {
        if self.monitor.is_none() {
            match Monitor::start() {
                Ok(m) => self.monitor = Some(m),
                Err(e) => {
                    self.fail(e.to_string());
                    return;
                }
            }
        }
        self.writing = change.is_some();
        if let Err(e) = self.monitor.as_ref().unwrap().request(change, self.burner) {
            self.fail(e.to_string());
            return;
        }
        self.reading = true;
        self.next = Some(Instant::now() + INTERVAL);
    }

    fn accept(&mut self, report: Report) {
        self.system = report.system;
        if self.system.feed != self.burner {
            self.system.temperature = None;
            self.system.power = None;
        }
        self.last_system = Some(Instant::now());
        self.reading = false;
        self.writing = false;
        self.boost = report.boost;
        self.undo = report.undo;
        if report.result.is_some() {
            self.message = report.result;
            self.watts = None;
        }
        let boards = match report.samples {
            Ok(boards) => boards,
            Err(e) => {
                self.fail(e);
                return;
            }
        };
        self.error = None;
        self.boards = boards;
        if self.current().is_none()
            && self.boost.is_none()
            && let Some(first) = self.boards.first()
        {
            self.select(first.uuid.clone());
        }
        if !self.live() {
            self.history.clear();
        }
        self.last = Some(Instant::now());
        if let Some(board) = self.current().cloned() {
            if self.history.len() == HISTORY {
                self.history.pop_front();
            }
            self.history.push_back(board);
        }
    }

    fn power_card(&mut self, ui: &mut Ui, board: &Sample) {
        card(ui)
            .inner_margin(Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.;
                ui.horizontal(|ui| {
                    ui.label(heading("Power limit", 17.));
                    right(ui, |ui| {
                        if let Some(current) = board.power_limit_mw {
                            ui.label(heading(format!("Current  {}", watts(current)), 14.));
                        }
                    });
                });
                let (Some(previous), Some(range)) = (board.power_limit_mw, board.power_range)
                else {
                    ui.label(note(
                        "This driver does not report an adjustable power range.",
                    ));
                    return;
                };
                let lo = range.min_mw.div_ceil(1000);
                let hi = range.default_mw / 1000;
                if lo >= hi {
                    ui.label(note(
                        "This GPU has no adjustable whole-watt range below the factory limit.",
                    ));
                    return;
                }
                if self.watts.is_none_or(|(old, _)| old != previous) {
                    self.watts = Some((previous, (previous / 1000).clamp(lo, hi)));
                }
                let proposed = &mut self.watts.as_mut().unwrap().1;
                slider(ui, "New limit", proposed, lo..=hi, " W");
                let target = *proposed * 1000;
                let make = |target| {
                    Change::new(
                        board,
                        Action::Power {
                            previous,
                            target,
                            range,
                        },
                    )
                };
                ui.add_enabled_ui(self.boost.is_none(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(note(format!("Factory limit  {}", watts(range.default_mw))));
                        right(ui, |ui| {
                            if ui
                                .add_enabled_ui(previous != target, |ui| {
                                    primary(ui, "Review change")
                                })
                                .inner
                                .clicked()
                            {
                                self.review = Some(make(target));
                            }
                            if let Some((id, last, old)) = &self.undo
                                && *id == board.uuid
                                && *last == previous
                                && regular(ui, &format!("Undo to {}", watts(*old))).clicked()
                            {
                                self.review = Some(make(*old));
                            }
                            if previous != range.default_mw
                                && regular(ui, "Restore factory limit").clicked()
                            {
                                self.review = Some(make(range.default_mw));
                            }
                        });
                    });
                });
                rights(ui);
            });
    }

    fn fan_card(&mut self, ui: &mut Ui, board: &Sample) {
        card(ui).inner_margin(Margin::symmetric(18,14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 5.;
            ui.horizontal(|ui| {
                ui.label(heading("Fan control",17.));
                right(ui, |ui| {
                    if let Some((id,deadline)) = self.boost.clone() {
                        if id == board.uuid && ui.add_enabled_ui(!self.reading, |ui| regular(ui, "Restore automatic control")).inner.clicked() {
                            self.request(Some(Change::new(board, Action::Automatic)));
                        }
                        ui.label(note(format!("{} s remaining", deadline.saturating_duration_since(Instant::now()).as_secs())));
                    } else if board.boost_left {
                        if ui.add_enabled_ui(!self.reading, |ui| regular(ui, "Restore automatic control")).inner.clicked() {
                            self.request(Some(Change::new(board, Action::Automatic)));
                        }
                    } else if board.automatic_fans == Some(true) && regular(ui, "Boost for 30 seconds").clicked() {
                        self.review = Some(Change::new(board, Action::Boost { fans: board.fan_percent.len() }));
                    }
                });
            });
            let label = match (self.boost.is_some(),board.automatic_fans) {
                (true,_) => "All fans requested at 100%. VectorPanel restores automatic control after the timer or on normal exit.",
                _ if board.boost_left => "VectorPanel closed before it could end its last boost. Fans are still at 100%.",
                (_,Some(true)) => "Automatic control is active. A temporary boost runs every fan at 100%.",
                (_,Some(false)) => "A fan is already under manual control. Restore automatic control in the other tool first.",
                (_,None) => "This GPU or driver does not report support for a verified full-speed boost.",
            };
            ui.label(note(label));
            if self.boost.is_none() && board.automatic_fans == Some(true) {
                rights(ui);
            }
        });
    }

    fn confirm(&mut self, ctx: &Context) {
        let Some(change) = self.review.clone() else {
            return;
        };
        let closed = modal(ctx, "gpu-tuning", |ui| {
            ui.label(heading("Review GPU tuning", 22.));
            ui.label(heading(&change.name, 16.));
            ui.label(note(&change.uuid));
            ui.add_space(4.);
            match change.action {
                Action::Power {
                    previous,
                    target,
                    range,
                } => {
                    ui.label(heading(
                        format!("Power limit    {}   →   {}", watts(previous), watts(target)),
                        17.,
                    ));
                    if target > range.default_mw {
                        ui.label(note("Your previous limit exceeds the factory setting. Restoring it can increase heat and power draw.").color(palette(ui).amber));
                    }
                    ui.label("This affects all applications and can reduce performance or change power draw. The limit can remain active after VectorPanel exits. Undo is available for the last edited GPU during this session.");
                }
                Action::Boost { fans } => {
                    ui.label(heading(
                        format!("{fans} fan(s)    ·    100% for 30 seconds"),
                        17.,
                    ));
                    ui.label("This temporarily switches automatic cooling to manual full speed. Expect more noise. If the app crashes, check the fan policy and restore automatic control.");
                }
                Action::Automatic => return,
            }
            ui.label(note("The driver may deny this operation. VectorPanel will stay at its current permission level."));
            ui.add_space(8.);
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    if ui
                        .add_enabled_ui(!self.reading && self.live(), |ui| {
                            primary(ui, "Apply change")
                        })
                        .inner
                        .clicked()
                    {
                        self.review = None;
                        self.message = None;
                        self.request(Some(change));
                        ctx.request_repaint();
                    }
                    if flat(ui, "Cancel").clicked() {
                        self.review = None;
                    }
                });
            });
        });
        if closed {
            self.review = None;
        }
    }
}

fn rights(ui: &mut Ui) {
    if !crate::performance::elevated() {
        ui.label(note("NVIDIA normally requires administrator rights for this change. VectorPanel is running without them, so the driver may refuse."));
    }
}

fn watts(mw: u32) -> String {
    format!("{} W", mw as f64 / 1000.)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(uuid: &str) -> Report {
        Report {
            system: Default::default(),
            samples: Ok(vec![Sample {
                name: "GeForce".into(),
                uuid: uuid.into(),
                gpu_percent: Some(30),
                ..Default::default()
            }]),
            result: None,
            boost: None,
            undo: None,
        }
    }

    #[test]
    fn graphs_bound_history_and_never_mix_board_identities() {
        let mut state = State::default();
        for _ in 0..HISTORY + 2 {
            state.accept(report("GPU-A"));
        }
        assert_eq!(state.history.len(), HISTORY);
        state.accept(report("GPU-B"));
        assert_eq!(state.history.len(), 1);
        assert_eq!(state.history[0].uuid, "GPU-B");
        state.fail("Unavailable".into());
        assert!(state.history.is_empty());
        assert!(!state.live());
    }

    #[test]
    fn assistant_has_only_fresh_numerical_telemetry() {
        let mut state = State::default();
        let mut snapshot = report("GPU-sensitive");
        snapshot.system.load = Some(12.5);
        state.accept(snapshot);
        let stats = state.assistant_stats();
        assert_eq!(stats["cpu_percent"], 12.5);
        assert_eq!(stats["gpu_percent"], 30);
        assert!(
            stats
                .as_object()
                .unwrap()
                .values()
                .all(|v| v.is_number() || v.is_null())
        );
        state.last = None;
        state.last_system = None;
        let empty = state.assistant_stats();
        assert!(empty.as_object().unwrap().values().all(|v| v.is_null()));
    }

    #[test]
    fn following_waits_until_statistics_are_visible_or_recorded() {
        let mut state = State::default();
        assert!(!state.follows_games(false));
        // DLSS feedback doesn't need PresentMon.
        assert!(state.follows_games(true) && !state.game.following());
        state.game.path = Some("PresentMon-2.5.1-x64.exe".into());
        assert!(state.game.following() && !state.follows_games(false));
        state.toggle_overlay();
        assert!(state.follows_games(false));
        state.toggle_overlay();
        state.game.reports = true;
        assert!(state.follows_games(false));
        state.game.automatic = false;
        state.dlss.follow = false;
        assert!(!state.follows_games(false) && !state.follows_games(true));
    }

    #[test]
    fn the_assistant_says_why_it_has_no_frame_rate() {
        let mut state = State::default();
        assert!(state.missing_frames().unwrap().contains("Performance"));
        state.game.path = Some("PresentMon-2.5.1-x64.exe".into());
        assert!(state.missing_frames().unwrap().contains("recognised game"));
        // Monitoring without recent frames, followed or started by hand.
        let exe = std::env::current_exe().unwrap();
        let game = crate::performance::frames::Game::known(std::process::id(), &exe).unwrap();
        // The worker refuses a relative path before it starts anything.
        state.game.start("missing.exe".into(), game, false);
        assert!(state.missing_frames().unwrap().contains("Return to"));
        state.game.automatic = false;
        assert!(state.missing_frames().unwrap().contains("Return to"));
    }

    #[test]
    fn overlay_is_a_pass_through_window_without_focus_or_taskbar_presence() {
        let ctx = Context::default();
        let mut state = State::default();
        state.accept(report("GPU-A"));
        let output = ctx.run(Default::default(), |ctx| state.viewport(ctx, false));
        let id = ViewportId::from_hash_of("vectorpanel-performance-overlay");
        let viewport = &output.viewport_output[&id];
        assert!(viewport.class == ViewportClass::Deferred);
        assert_eq!(viewport.builder.mouse_passthrough, Some(true));
        assert_eq!(viewport.builder.active, Some(false));
        assert_eq!(viewport.builder.taskbar, Some(false));
        assert_eq!(
            viewport.builder.window_level,
            Some(WindowLevel::AlwaysOnTop)
        );
        state.fail("No sensors".into());
        let output = ctx.run(Default::default(), |ctx| state.viewport(ctx, false));
        assert!(!output.viewport_output.contains_key(&id));
    }
}
