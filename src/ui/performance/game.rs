use super::*;
use crate::performance::frames::{self, Game, Stats};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub(super) struct Panel {
    pub(super) path: Option<PathBuf>,
    pub(super) automatic: bool,
    pub(super) reports: bool,
    background_report: bool,
    auto_pid: Option<u32>,
    saved: Option<frames::Saved>,
    games: Vec<Game>,
    selected: Option<Game>,
    monitor: Option<frames::Monitor>,
    stats: Option<Stats>,
    error: Option<String>,
}

fn label(game: &Game) -> String {
    format!("{}  ·  PID {}", game.name, game.pid)
}

impl Panel {
    pub(super) fn selected_game(&self) -> Option<&Game> {
        self.selected
            .as_ref()
            .filter(|_| !self.automatic || self.monitoring())
    }

    pub(super) fn monitoring(&self) -> bool {
        self.monitor.is_some()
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
            match monitor.stop() {
                Ok(Some(saved)) => self.saved = Some(saved),
                Ok(None) if self.background_report => {
                    self.error = Some("No valid frames were available for the benchmark.".into())
                }
                Ok(None) => {}
                Err(e) => self.error = Some(format!("{e:#}")),
            }
        }
        self.background_report = false;
    }

    fn start(&mut self, path: PathBuf, game: Game, report: bool) {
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

    fn next_auto_pid(&self, visible: bool, foreground: Option<u32>) -> Option<u32> {
        if !self.automatic || !(visible || self.reports) {
            return None;
        }
        // An active benchmark is pinned to a process. Alt-tabbing to a
        // non-game can happen even before PresentMon delivers the first row.
        // Let the worker see process exit or switch to another known game.
        foreground.or(self.auto_pid.filter(|_| self.background_report))
    }

    pub(super) fn tick(&mut self, ctx: &Context, visible: bool, foreground: Option<(u32, &Path)>) {
        // A failed start is retried only on a target change or explicit retry.
        let target = self.next_auto_pid(visible, foreground.map(|(pid, _)| pid));
        if self.auto_pid != target {
            if self.auto_pid.is_some() {
                self.stop();
            }
            self.auto_pid = target;
            if let (Some(path), Some(pid), Some((_, exe))) = (&self.path, target, foreground)
                && !self.monitoring()
                && let Some(game) = Game::known(pid, exe)
            {
                self.start(path.clone(), game, self.reports)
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
                self.automatic = false;
                self.auto_pid = None;
            }
            return;
        }
        let action = if self.path.is_some() {
            "Change…"
        } else {
            "Choose PresentMon"
        };
        if regular(ui, action).clicked()
            && let Some(path) = rfd::FileDialog::new()
                .set_title("Choose PresentMon-2.5.1-x64.exe")
                .add_filter("PresentMon console", &["exe"])
                .pick_file()
        {
            self.path = Some(path);
            self.auto_pid = None;
            self.refresh();
        }
        if self.path.is_some() && flat(ui, "Forget").clicked() {
            *self = Self::default();
        }
        if self.path.is_none() && flat(ui, "Find installed").clicked() {
            self.path = frames::discover();
            if self.path.is_none() {
                self.error =
                    Some("PresentMon not found next to VectorPanel or in RustBurner.".into());
            } else {
                self.error = None;
                self.auto_pid = None;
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
            self.auto_pid = None;
        }
        ui.add_enabled_ui(!self.monitoring(), |ui| {
            ui.checkbox(&mut self.reports, "Save reports for each session");
        });
        if self.reports || self.background_report {
            ui.label(note("Saves a RustCap frame CSV and JSON summary in VectorPanel’s Benchmarks folder. Reports include time spent tabbed out. Automatic reports end when the game exits or another recognised game takes focus."));
        }
        if self.automatic && !self.monitoring() {
            ui.label(note("Waiting for a known game. Open the HUD or enable session reports to monitor outside Performance."));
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
                if let Some(report) = &self.saved {
                    ui.label(note(format!(
                        "Saved {} frames · {:.1} FPS",
                        report.count, report.fps
                    )));
                    let path = report.csv.display().to_string();
                    ui.add(Label::new(note(&path)).truncate())
                        .on_hover_text(path);
                }
                if self.path.is_some() {
                    self.options(ui);
                }
                if self.monitoring() {
                    self.details(ui);
                } else if self.automatic {
                    return;
                } else {
                    self.target(ui);
                    if self.path.is_none() {
                        ui.label(note("Choose a game for DLSS feedback. Frame timings also require Intel PresentMon 2.5.1 x64."));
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
    use super::Panel;

    #[test]
    fn automatic_reports_survive_non_game_focus_but_switch_between_games() {
        let mut panel = Panel {
            automatic: true,
            auto_pid: Some(42),
            reports: true,
            background_report: true,
            ..Panel::default()
        };
        assert_eq!(panel.next_auto_pid(false, None), Some(42));
        assert_eq!(panel.next_auto_pid(false, Some(55)), Some(55));
        panel.background_report = false;
        assert_eq!(panel.next_auto_pid(false, None), None);
        panel.reports = false;
        assert_eq!(panel.next_auto_pid(false, Some(55)), None);
        assert_eq!(panel.next_auto_pid(true, Some(55)), Some(55));
        assert_eq!(panel.next_auto_pid(true, None), None);
        panel.automatic = false;
        assert_eq!(panel.next_auto_pid(true, Some(55)), None);
    }
}
