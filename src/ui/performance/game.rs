use super::*;
use crate::performance::frames::{self, Game, Stats};
use std::path::{Path, PathBuf};

pub(super) struct Panel {
    pub(super) path: Option<PathBuf>,
    /// Forgotten by hand. Don't select an installed copy at the next start.
    pub(super) forgotten: bool,
    picker: Picker,
    /// The saved choice. It only takes effect once PresentMon is available.
    pub(super) automatic: bool,
    pub(super) reports: bool,
    background_report: bool,
    auto_pid: Option<u32>,
    /// Stopped by hand. Following leaves these processes alone until they close.
    stopped: Vec<Game>,
    saved: Option<frames::Saved>,
    games: Vec<Game>,
    selected: Option<Game>,
    monitor: Option<frames::Monitor>,
    /// Stopped monitors, whether each writes a report, and its game's name.
    /// Ending PresentMon and saving the report can take seconds, and another
    /// game may be monitored by then.
    finishing: Vec<(frames::Monitor, bool, String)>,
    stats: Option<Stats>,
    error: Option<String>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            path: None,
            forgotten: false,
            picker: Picker::default(),
            automatic: true,
            reports: false,
            background_report: false,
            auto_pid: None,
            stopped: Vec::new(),
            saved: None,
            games: Vec::new(),
            selected: None,
            monitor: None,
            finishing: Vec::new(),
            stats: None,
            error: None,
        }
    }
}

fn label(game: &Game) -> String {
    format!("{}  ·  PID {}", game.name, game.pid)
}

impl Panel {
    pub(super) fn following(&self) -> bool {
        self.automatic && self.path.is_some()
    }

    pub(super) fn selected_game(&self) -> Option<&Game> {
        self.selected
            .as_ref()
            .filter(|_| !self.following() || self.monitoring())
    }

    pub(super) fn monitoring(&self) -> bool {
        self.monitor.is_some()
    }

    pub(super) fn reporting(&self) -> Option<u32> {
        self.selected
            .as_ref()
            .filter(|_| self.background_report)
            .map(|game| game.pid)
    }

    pub(super) fn readings(&self) -> Option<(&str, &Stats)> {
        Some((
            &self.selected.as_ref()?.name,
            self.stats.as_ref().filter(|s| s.fresh())?,
        ))
    }

    pub(super) fn readings_for(&self, pid: u32) -> Option<(&str, &Stats)> {
        self.selected.as_ref().filter(|game| game.pid == pid)?;
        self.readings()
    }

    fn refresh(&mut self) {
        match frames::games() {
            Ok(games) => {
                self.error = None;
                self.games = games;
                self.selected = self.selected.take().filter(|g| self.games.contains(g));
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn stop(&mut self) {
        self.stats = None;
        if let Some(mut monitor) = self.monitor.take() {
            monitor.request_stop();
            let name = self.selected.as_ref().map(|game| game.name.clone());
            self.finishing
                .push((monitor, self.background_report, name.unwrap_or_default()));
        }
        self.background_report = false;
    }

    fn collect(&mut self, ctx: &Context) {
        while let Some(i) = self.finishing.iter().position(|(m, ..)| m.finished()) {
            let (mut monitor, report, name) = self.finishing.remove(i);
            match monitor.stop() {
                Ok(Some(saved)) => self.saved = Some(saved),
                Ok(None) if report => {
                    self.error = Some(format!(
                        "{name}: no valid frames were available for the benchmark."
                    ))
                }
                Ok(None) => {}
                Err(e) => self.error = Some(format!("{name}: {e:#}")),
            }
        }
        if !self.finishing.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    pub(super) fn start(&mut self, path: PathBuf, game: Game, report: bool) {
        self.error = None;
        self.selected = Some(game.clone());
        match frames::Monitor::start(path, game, report) {
            Ok(monitor) => {
                self.monitor = Some(monitor);
                self.background_report = report;
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn next_auto_pid(&self, visible: bool, foreground: Option<u32>, listed: bool) -> Option<u32> {
        // Unattended, only a library game is worth a file.
        let record = self.reports && (listed || self.background_report);
        if !self.automatic || !(visible || record) {
            return None;
        }
        // An active benchmark is pinned to a process. Alt-tabbing to a
        // non-game can happen even before PresentMon delivers the first row.
        // Let the worker see process exit or switch to another known game.
        foreground
            .filter(|_| !self.background_report || listed)
            .filter(|pid| self.stopped.iter().all(|game| game.pid != *pid))
            .or(self.auto_pid.filter(|_| self.background_report))
    }

    fn switch_monitor(&self, target: Option<u32>, listed: bool) -> bool {
        // Library discovery can finish after we started showing live readings
        // for a game folder. Start its requested report once identified, even
        // though the foreground PID hasn't changed. Never retry a failed start
        // on every tick or downgrade a report during a library rescan.
        self.auto_pid != target
            || (target.is_some()
                && self.monitoring()
                && self.reports
                && listed
                && !self.background_report)
    }

    pub(super) fn tick(
        &mut self,
        ctx: &Context,
        visible: bool,
        foreground: Option<(u32, &Path)>,
        listed: bool,
    ) {
        self.watch(ctx, visible, foreground, listed);
        self.collect(ctx);
    }

    fn watch(
        &mut self,
        ctx: &Context,
        visible: bool,
        foreground: Option<(u32, &Path)>,
        listed: bool,
    ) {
        self.stopped.retain(|game| game.image_path().is_some());
        // A failed start is retried only on a target change or explicit retry.
        let target = self.next_auto_pid(visible, foreground.map(|(pid, _)| pid), listed);
        if self.switch_monitor(target, listed) {
            if self.auto_pid.is_some() {
                self.stop();
            }
            self.auto_pid = target;
            if let (Some(path), Some(pid), Some((_, exe))) = (&self.path, target, foreground)
                && !self.monitoring()
                && let Some(game) = Game::known(pid, exe)
            {
                self.start(path.clone(), game, self.reports && listed)
            }
        }
        let Some(monitor) = &self.monitor else { return };
        if (!visible && !self.background_report) || monitor.finished() {
            self.stop();
            return;
        }
        self.stats = monitor.latest();
        ctx.request_repaint_after(Duration::from_millis(200));
    }

    fn select(&mut self, path: PathBuf) {
        self.path = Some(path);
        self.forgotten = false;
        // A game can have started while the file dialog was open. Keep its
        // worker attached to the right process until the next target change.
        if !self.monitoring() {
            self.auto_pid = None;
        }
    }

    fn forget(&mut self) {
        self.path = None;
        self.forgotten = true;
        self.selected = None;
        self.auto_pid = None;
        self.stopped.clear();
        self.saved = None;
        self.error = None;
    }

    /// The file chosen in the dialog. True if the selection must be saved.
    pub(super) fn picked(&mut self) -> bool {
        let Some(path) = self.picker.take() else {
            return false;
        };
        self.select(path);
        // A refresh can drop the game that is being measured.
        if !self.monitoring() {
            self.refresh();
        }
        true
    }

    fn choose(&mut self, ui: &mut Ui) {
        if self.monitoring() {
            if regular(
                ui,
                if self.background_report {
                    "Finish benchmark"
                } else {
                    "Stop monitoring"
                },
            )
            .clicked()
            {
                self.stop();
                self.stopped.extend(self.selected.clone());
                self.auto_pid = None;
            }
            return;
        }
        let action = if self.path.is_some() {
            "Change…"
        } else {
            "Choose PresentMon"
        };
        if ui
            .add_enabled_ui(!self.picker.busy(), |ui| regular(ui, action))
            .inner
            .clicked()
        {
            self.picker.open(ui.ctx(), || {
                rfd::FileDialog::new()
                    .set_title("Choose PresentMon-2.5.1-x64.exe")
                    .add_filter("PresentMon console", &["exe"])
                    .pick_file()
            });
        }
        if self.path.is_some() && flat(ui, "Forget").clicked() {
            self.forget();
        }
        if self.path.is_none() && flat(ui, "Find installed").clicked() {
            if let Some(path) = frames::discover() {
                self.select(path);
                self.error = None;
            } else {
                self.error =
                    Some("PresentMon not found next to VectorPanel or in RustBurner.".into());
            }
        }
    }

    fn target(&mut self, ui: &mut Ui) {
        if let Some(path) = &self.path {
            let display = path.display().to_string();
            ui.add(Label::new(note(&display)).truncate())
                .on_hover_text(display);
        }
        ui.horizontal_wrapped(|ui| {
            let selection = self
                .selected
                .as_ref()
                .map(label)
                .unwrap_or_else(|| "Select a running game".into());
            ComboBox::from_id_salt("game-fps-target")
                .selected_text(selection)
                .width((ui.available_width() - 112.).clamp(145., 255.))
                .truncate()
                .show_ui(ui, |ui| {
                    for game in &self.games {
                        ui.selectable_value(&mut self.selected, Some(game.clone()), label(game));
                    }
                });
            if regular(
                ui,
                if self.games.is_empty() {
                    "Find games"
                } else {
                    "Refresh"
                },
            )
            .clicked()
            {
                self.refresh();
            }
            let Some(path) = self.path.clone() else {
                return;
            };
            // Nested enabled scopes do not wrap their parent row automatically.
            if ui.available_size_before_wrap().x < 165. {
                ui.end_row();
            }
            let start = ui
                .add_enabled_ui(self.selected.is_some(), |ui| {
                    primary(
                        ui,
                        if self.reports {
                            "Start benchmark"
                        } else {
                            "Start monitoring"
                        },
                    )
                })
                .inner;
            let benchmark = !self.reports
                && ui
                    .add_enabled_ui(self.selected.is_some(), |ui| regular(ui, "Benchmark once"))
                    .inner
                    .clicked();
            if (start.clicked() || benchmark)
                && let Some(game) = self.selected.clone()
            {
                self.start(path, game, self.reports || benchmark);
                ui.ctx().request_repaint();
            }
        });
    }

    fn details(&self, ui: &mut Ui) {
        if let Some(game) = &self.selected {
            ui.add(Label::new(note(label(game))).truncate())
                .on_hover_text(label(game));
        }
        let Some((_, s)) = self.readings() else {
            ui.label(note("Waiting for recent presents from the selected game…"));
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(heading(format!("{:.1} FPS", s.fps), 19.));
            ui.label(heading(format!("{:.2} ms", s.mean_ms), 19.));
            if let Some(low) = s.low {
                ui.label(heading(format!("1% low   {low:.1} FPS"), 19.));
            } else {
                ui.label(note(format!("1% low   {} / 100 frames", s.samples)));
            }
            if let Some(low) = s.point_one_low {
                ui.label(heading(format!("0.1% low   {low:.1} FPS"), 19.));
            }
            if let Some(render) = s.render_ms {
                ui.label(note(format!("Present to render complete   {render:.2} ms")));
            }
            if let Some(display) = s.display_ms {
                ui.label(note(format!("Present to display   {display:.2} ms")));
            }
        });
        if let Some(kind) = s.reported_generation() {
            ui.label(
                note(format!(
                    "Frame generation · PresentMon reported {} in the last second.",
                    kind.label()
                ))
                .color(palette(ui).green),
            );
        } else {
            ui.label(note("PresentMon has no generated frame labels. See DLSS below for NVIDIA override activity."))
                .on_hover_text("Application is also the default for unmarked frames.");
        }
        let (peak, values) = charts::frame_graph(&s.recent_ms);
        ui.label(note(format!(
            "Frame time · last {} presents · peak {peak:.2} ms",
            values.len()
        )));
        let (graph, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::hover());
        let style = palette(ui);
        ui.painter().rect_filled(graph, 4., style.well);
        charts::spark(ui.painter(), graph.shrink(5.), &values, style.green);
        ui.label(note("FPS and frame time use the last second. Lows use up to 30 seconds and need 100 or 1,000 intervals. Latencies start at Present."));
    }

    fn options(&mut self, ui: &mut Ui) {
        if ui
            .checkbox(&mut self.automatic, "Follow foreground games")
            .changed()
        {
            self.stop();
            self.stopped.clear();
            self.auto_pid = None;
        }
        ui.add_enabled_ui(!self.monitoring(), |ui| {
            ui.checkbox(&mut self.reports, "Save reports for each session");
        });
        if self.reports || self.background_report {
            ui.label(note("Saves a RustCap frame CSV and JSON summary in VectorPanel’s Benchmarks folder. Reports include time spent tabbed out. Automatic reports cover games in your library and end when the game exits or another one takes focus."));
        }
        if !self.automatic || self.monitoring() {
            return;
        }
        // A target without a monitor is a failed start, which offers a retry.
        if self.auto_pid.is_none() && !self.stopped.is_empty() {
            let names: Vec<_> = self.stopped.iter().map(|g| g.name.as_str()).collect();
            ui.label(note(format!(
                "Stopped for {}. VectorPanel follows the next game you open.",
                names.join(", ")
            )));
            if flat(ui, "Resume").clicked() {
                self.stopped.clear();
            }
        } else {
            ui.label(note("Waiting for a recognised game. Open the HUD or enable session reports to monitor outside Performance. To pick a running game or benchmark once, turn off Follow foreground games."));
            if self.auto_pid.is_some() && flat(ui, "Retry").clicked() {
                self.auto_pid = None;
            }
        }
    }

    pub(super) fn card(&mut self, ui: &mut Ui) {
        card(ui)
            .inner_margin(Margin::symmetric(18, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 6.;
                ui.horizontal_wrapped(|ui| {
                    ui.label(heading("Game frame rate", 17.));
                    self.choose(ui);
                });
                if let Some(error) = &self.error {
                    status(ui, error, Tone::Error);
                }
                if self.finishing.iter().any(|(_, report, _)| *report) {
                    ui.label(note("Saving the benchmark report…"));
                }
                if let Some(report) = &self.saved {
                    ui.label(note(format!(
                        "Saved {} frames · {:.1} FPS",
                        report.count, report.fps
                    )));
                    let path = report.csv.display().to_string();
                    ui.add(Label::new(note(&path)).truncate())
                        .on_hover_text(path);
                    if let Some(warning) = &report.warning {
                        status(ui, warning, Tone::Warning);
                    }
                }
                if self.path.is_some() {
                    self.options(ui);
                }
                if self.monitoring() {
                    self.details(ui);
                } else if self.following() {
                    return;
                } else {
                    self.target(ui);
                    if self.path.is_none() {
                        ui.label(note("Frame timings require Intel PresentMon 2.5.1 x64. To choose a game here for DLSS feedback, turn off Follow foreground games for DLSS."));
                        return;
                    }
                }
                if !self.background_report && !self.reports {
                    ui.label(note(
                        "Keep Performance or the HUD open to continue monitoring.",
                    ));
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::{Context, Duration, Game, Panel};

    #[test]
    fn stopping_hands_the_monitor_over_and_collects_its_result_later() {
        let game = Game::known(std::process::id(), &std::env::current_exe().unwrap()).unwrap();
        let ctx = Context::default();
        let mut panel = Panel::default();
        // The worker refuses a relative path before it starts anything.
        panel.start("missing.exe".into(), game.clone(), false);
        assert!(panel.monitoring());
        panel.stop();
        assert!(!panel.monitoring() && panel.finishing.len() == 1);
        assert!(panel.error.is_none());
        // Another game is selected before the result arrives.
        panel.selected.as_mut().unwrap().name = "other.exe".into();
        for _ in 0..500 {
            panel.collect(&ctx);
            if panel.finishing.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(panel.finishing.is_empty());
        assert!(
            panel
                .error
                .unwrap()
                .starts_with(&format!("{}: ", game.name))
        );
    }

    #[test]
    fn forgetting_keeps_the_options_until_presentmon_is_chosen_again() {
        let mut panel = Panel {
            reports: true,
            auto_pid: Some(42),
            ..Panel::default()
        };
        panel.select("PresentMon-2.5.1-x64.exe".into());
        assert!(panel.following() && panel.auto_pid.is_none());
        panel.forget();
        assert!(panel.forgotten && panel.path.is_none() && !panel.following());
        assert!(panel.automatic && panel.reports);
        panel.select("PresentMon-2.5.1-x64.exe".into());
        assert!(!panel.forgotten && panel.following());
    }

    #[test]
    fn stopped_games_are_skipped_until_resumed() {
        let pid = std::process::id();
        let game = Game::known(pid, &std::env::current_exe().unwrap()).unwrap();
        let mut panel = Panel {
            stopped: vec![game],
            ..Panel::default()
        };
        assert!(panel.automatic);
        assert_eq!(panel.next_auto_pid(true, Some(pid), true), None);
        assert_eq!(
            panel.next_auto_pid(true, Some(pid + 1), true),
            Some(pid + 1)
        );
        panel.stopped.clear();
        assert_eq!(panel.next_auto_pid(true, Some(pid), true), Some(pid));
    }

    #[test]
    fn a_late_library_match_starts_one_report_for_a_live_monitor() {
        let pid = std::process::id();
        let game = Game::known(pid, &std::env::current_exe().unwrap()).unwrap();
        let mut panel = Panel {
            auto_pid: Some(pid),
            reports: true,
            ..Panel::default()
        };
        assert!(!panel.switch_monitor(Some(pid), true));
        // The worker rejects this path before launching any program.
        panel.start("missing.exe".into(), game, false);
        panel.select("replacement.exe".into());
        assert_eq!(panel.auto_pid, Some(pid));
        assert!(!panel.switch_monitor(Some(pid), false));
        assert!(panel.switch_monitor(Some(pid), true));
        panel.background_report = true;
        assert!(!panel.switch_monitor(Some(pid), true));
        assert!(!panel.switch_monitor(Some(pid), false));
    }

    #[test]
    fn automatic_reports_survive_non_game_focus_but_switch_between_games() {
        let mut panel = Panel {
            automatic: true,
            auto_pid: Some(42),
            reports: true,
            background_report: true,
            ..Panel::default()
        };
        assert_eq!(panel.next_auto_pid(false, None, false), Some(42));
        assert_eq!(panel.next_auto_pid(true, Some(55), false), Some(42));
        assert_eq!(panel.next_auto_pid(false, Some(55), true), Some(55));
        panel.background_report = false;
        assert_eq!(panel.next_auto_pid(false, None, false), None);
        // A tool in a game folder is only watched, never recorded.
        assert_eq!(panel.next_auto_pid(false, Some(55), false), None);
        assert_eq!(panel.next_auto_pid(false, Some(55), true), Some(55));
        panel.reports = false;
        assert_eq!(panel.next_auto_pid(false, Some(55), true), None);
        assert_eq!(panel.next_auto_pid(true, Some(55), false), Some(55));
        assert_eq!(panel.next_auto_pid(true, None, false), None);
        panel.automatic = false;
        assert_eq!(panel.next_auto_pid(true, Some(55), true), None);
    }
}
