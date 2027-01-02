mod calibration;

use super::theme::*;
use crate::display::Preview;
use crate::layout::{
    self, AdaptiveSync, CustomMode, Monitor, Region, Scaling, ScalingState, Signal, Timing,
};
use crate::widgets::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Arrange,
    Custom,
    Scaling,
    Calibration,
    Sync,
}

#[derive(Default)]
pub(super) struct State {
    loaded: bool,
    screens: Vec<Monitor>,
    selected: usize,
    anchor: usize,
    draft: Vec<Region>,
    drag: Option<Drag>,
    tab: Tab,
    scaling: Option<Result<(ScalingState, Scaling), String>>,
    signal: Option<Signal>,
    calibration: calibration::Panel,
    sync: Option<Result<(AdaptiveSync, bool), String>>,
    custom: Option<CustomMode>,
    checked: Option<String>,
    message: Option<(String, Tone)>,
    preview: Option<Preview>,
}

struct Drag {
    start: Region,
    pointer: Pos2,
    origin: Pos2,
    scale: f32,
}

impl super::App {
    pub(super) fn layout_pending(&self) -> bool {
        self.layout.preview.is_some()
    }

    pub(super) fn layout_page(&mut self, ui: &mut Ui) {
        let blocked = self.dsr.manager.active.is_some()
            || self.displays.reading()
            || self.dsr.previewing()
            || self.dsr.scaling_pending()
            || self.displays.preview.is_some()
            || self.displays.desktop.previewing()
            || self.displays.color.previewing();
        self.layout.show(ui, blocked);
    }

    pub(super) fn layout_tick(&mut self, ctx: &Context) {
        if self.layout.confirm(ctx) {
            self.displays.refresh();
            self.dsr.invalidate();
        }
    }
}

impl State {
    #[cfg(feature = "ui-smoke-test")]
    pub(super) fn next_smoke_tab(&mut self) -> bool {
        self.tab = match self.tab {
            Tab::Arrange => Tab::Custom,
            Tab::Custom => Tab::Scaling,
            Tab::Scaling => Tab::Sync,
            Tab::Sync => Tab::Calibration,
            Tab::Calibration => return false,
        };
        true
    }

    #[cfg(feature = "ui-smoke-test")]
    pub(super) fn smoke_name(&self) -> String {
        format!("Layout{:?}", self.tab)
    }

    pub(super) fn refresh(&mut self) {
        if self.preview.is_some() {
            return;
        }
        let previous = self.screens.get(self.selected).cloned();
        self.message = None;
        self.screens = layout::monitors().unwrap_or_else(|e| {
            self.message = Some((format!("{e:#}"), Tone::Error));
            vec![]
        });
        self.draft = self.screens.iter().map(|s| s.rect).collect();
        self.anchor = self.draft.iter().position(|r| r.primary()).unwrap_or(0);
        self.selected = self
            .screens
            .iter()
            .position(|s| previous.as_ref().is_some_and(|old| old.device == s.device))
            .unwrap_or(self.anchor);
        if !self.loaded && self.screens.len() == 1 {
            self.tab = Tab::Custom;
        }
        self.loaded = true;
        self.drag = None;
        self.reset_mode();
    }

    fn reset_mode(&mut self) {
        self.scaling = None;
        self.sync = None;
        self.calibration.reset();
        self.signal = self
            .screens
            .get(self.selected)
            .and_then(|s| Signal::read(s).ok());
        self.custom = self.screens.get(self.selected).map(|s| CustomMode {
            width: (s.rect.width as u32).clamp(640, 8192),
            height: (s.rect.height as u32).clamp(360, 8192),
            hz: if s.hz() == 0 {
                60
            } else {
                s.hz().clamp(24, 500)
            },
            timing: Timing::Automatic,
        });
        self.checked = None;
    }

    fn show(&mut self, ui: &mut Ui, blocked: bool) {
        if !self.loaded {
            self.refresh();
        }
        title(ui, "Display layout", "", |ui| {
            if regular(ui, "Refresh").clicked() {
                self.refresh();
            }
            if !self.screens.is_empty() {
                let was = self.selected;
                ComboBox::from_id_salt("layout-display")
                    .width(260.)
                    .truncate()
                    .selected_text(monitor_name(&self.screens[self.selected]))
                    .show_ui(ui, |ui| {
                        for (i, screen) in self.screens.iter().enumerate() {
                            ui.selectable_value(&mut self.selected, i, monitor_name(screen));
                        }
                    });
                if was != self.selected {
                    self.message = None;
                    self.reset_mode();
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for (tab, name) in [
                (Tab::Arrange, "Arrange displays"),
                (Tab::Custom, "Custom resolution"),
                (Tab::Scaling, "Scaling"),
                (Tab::Sync, "Adaptive Sync"),
                (Tab::Calibration, "Calibration"),
            ] {
                if segment(ui, name, tab == self.tab).clicked() && self.tab != tab {
                    self.tab = tab;
                    self.scaling = None;
                    self.sync = None;
                    self.calibration.reset();
                    self.drag = None;
                    if !self.screens.is_empty() {
                        self.message = None;
                    }
                }
            }
        });
        ui.add_space(6.);
        // Above the scroll area, so a result is in view at every window size.
        let shown = self.message.clone().map(|(text, tone)| {
            status(ui, &text, tone);
            ui.add_space(6.);
            text
        });
        scroll(
            ui,
            match self.tab {
                Tab::Arrange => "layout-arrange",
                Tab::Custom => "layout-custom",
                Tab::Scaling => "layout-scaling",
                Tab::Calibration => "layout-calibration",
                Tab::Sync => "layout-adaptive-sync",
            },
            |ui| {
                if blocked {
                    status(
                        ui,
                        "Finish the current display change or pause game switching before previewing.",
                        Tone::Warning,
                    );
                }
                if !self.screens.is_empty() {
                    if let Some(signal) = self.signal {
                        ui.label(note(format!(
                            "{}   ·   {} × {} signal   ·   {} bpc   ·   {}",
                            signal.connector,
                            signal.size.0,
                            signal.size.1,
                            signal.bits,
                            if signal.advanced {
                                "Advanced colour active"
                            } else {
                                "SDR"
                            }
                        )));
                        ui.add_space(5.);
                    }
                    ui.add_enabled_ui(!blocked && self.preview.is_none(), |ui| match self.tab {
                        Tab::Arrange => self.arrange(ui),
                        Tab::Custom => self.custom(ui),
                        Tab::Scaling => self.scaling(ui),
                        Tab::Sync => self.sync(ui),
                        Tab::Calibration => {
                            if let Some(result) = self.calibration.show(
                                ui,
                                &self.screens[self.selected],
                                &mut self.message,
                            ) {
                                self.begin(result);
                            }
                        }
                    });
                }
            },
        );
        if self.message.as_ref().map(|(text, _)| text) != shown.as_ref() {
            ui.ctx().request_repaint();
        }
    }

    fn arrange(&mut self, ui: &mut Ui) {
        card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(heading("Extended desktop", 17.));
            ui.label(note(if self.screens.len() == 1 {
                "Extend your desktop to a second display in Windows to arrange it here."
            } else {
                "Drag a secondary display until its edge touches another display. Select a display to make it primary."
            }));
            self.diagram(ui);
            let selected = self.selected;
            let screen = &self.screens[selected];
            let is_primary = selected == self.anchor;
            ui.horizontal(|ui| {
                ui.label(heading(format!("Display {}", screen.number()), 15.));
                ui.label(note(format!("{} × {}", screen.rect.width, screen.rect.height)));
                if is_primary { badge(ui, "Primary", Tone::Success); }
                else {
                    right(ui, |ui| {
                        if regular(ui, "Make primary").clicked() {
                            match layout::make_primary(&mut self.draft, selected) {
                                Ok(()) => { self.anchor = selected; self.message = None; }
                                Err(e) => self.message = Some((e.to_string(), Tone::Warning)),
                            }
                        }
                    });
                }
            });
            if self.screens.len() < 2 { return; }
            ui.add_enabled_ui(!is_primary, |ui| {
                ui.horizontal(|ui| {
                    let region = &mut self.draft[selected];
                    let x = pixels(ui, "X", &mut region.x);
                    let y = pixels(ui, "Y", &mut region.y);
                    if x || y { self.message = None; }
                    ui.label(note("Offset from the primary display"));
                });
            });
            ui.add_space(6.);
            rule(ui);
            let valid = layout::validate(&self.draft);
            let changed = self.draft.iter().zip(&self.screens).any(|(r,s)| *r != s.rect);
            if let Err(e) = &valid { status(ui, &e.to_string(), Tone::Warning); }
            ui.horizontal(|ui| {
                ui.label(note("Preview for 15 seconds."));
                right(ui, |ui| {
                    if ui.add_enabled_ui(valid.is_ok() && changed, |ui| primary(ui, "Preview layout")).inner.clicked() {
                        self.begin(Preview::layout(self.screens.clone(), self.draft.clone()));
                    }
                    if regular(ui, "Reset").clicked() {
                        self.draft = self.screens.iter().map(|s| s.rect).collect();
                        self.anchor = self.draft.iter().position(|r| r.primary()).unwrap_or(0);
                        self.message = None;
                    }
                });
            });
        });
    }

    fn diagram(&mut self, ui: &mut Ui) {
        let (area, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), if compact(ui) { 150. } else { 208. }),
            Sense::hover(),
        );
        let theme = palette(ui);
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 14, theme.well);
        let bounds = self.draft.iter().fold(Rect::NOTHING, |all, r| {
            all.union(Rect::from_min_max(
                pos2(r.x as f32, r.y as f32),
                pos2(r.right() as f32, r.bottom() as f32),
            ))
        });
        let target = area.shrink(20.);
        let scale = (target.width() / bounds.width()).min(target.height() / bounds.height());
        let (origin, scale) = self
            .drag
            .as_ref()
            .map(|d| (d.origin, d.scale))
            .unwrap_or((target.center() - bounds.center().to_vec2() * scale, scale));
        for i in 0..self.draft.len() {
            let r = self.draft[i];
            let primary = i == self.anchor;
            let rect = Rect::from_min_size(
                origin + vec2(r.x as f32, r.y as f32) * scale,
                vec2(r.width as f32, r.height as f32) * scale,
            );
            let response = ui
                .interact(
                    rect.intersect(area),
                    ui.id().with(("arrange", i)),
                    if primary {
                        Sense::click()
                    } else {
                        Sense::click_and_drag()
                    },
                )
                .on_hover_cursor(if primary {
                    CursorIcon::PointingHand
                } else {
                    CursorIcon::Grab
                })
                .on_hover_text(monitor_name(&self.screens[i]));
            if response.clicked() || response.drag_started() {
                self.selected = i;
                self.reset_mode();
            }
            // Removing the message moves the diagram, so wait for a drag to end.
            if response.clicked() || response.drag_stopped() {
                self.message = None;
            }
            if response.drag_started()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                self.drag = Some(Drag {
                    start: r,
                    pointer,
                    origin,
                    scale,
                });
            }
            if response.dragged()
                && let Some(drag) = self.drag.as_ref()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                let delta = (pointer - drag.pointer) / scale;
                self.draft[i].x =
                    (drag.start.x + delta.x.round() as i32).clamp(-layout::LIMIT, layout::LIMIT);
                self.draft[i].y =
                    (drag.start.y + delta.y.round() as i32).clamp(-layout::LIMIT, layout::LIMIT);
            }
            if response.drag_stopped() {
                snap(&mut self.draft, i, (16. / scale) as i32);
                self.drag = None;
            }
            let selected = i == self.selected;
            let color = if selected { theme.green } else { theme.dim };
            let rect = rect.shrink(2.);
            if !rect.is_positive() {
                continue;
            }
            painter.rect_filled(rect, 9, if selected { theme.selected } else { theme.tile });
            painter.rect_stroke(
                rect,
                9,
                Stroke::new(if selected { 2_f32 } else { 1. }, color),
                StrokeKind::Inside,
            );
            if rect.width() > 20. && rect.height() > 20. {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    self.screens[i].number(),
                    bold((rect.height() * 0.33).clamp(12., 28.)),
                    color,
                );
            }
            if primary && rect.width() > 75. && rect.height() > 72. {
                painter.text(
                    rect.center_bottom() - vec2(0., 13.),
                    Align2::CENTER_CENTER,
                    "Primary",
                    bold(12.),
                    color,
                );
            }
        }
    }

    fn sync(&mut self, ui: &mut Ui) {
        let screen = &self.screens[self.selected];
        let result = self.sync.get_or_insert_with(|| {
            AdaptiveSync::load(screen)
                .map(|state| (state, state.enabled.unwrap_or(false)))
                .map_err(|e| format!("{e:#}"))
        });
        let (state, choice) = match result {
            Ok(pair) => pair,
            Err(error) => {
                status(ui, error, Tone::Warning);
                return;
            }
        };
        let mut preview = false;
        card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(heading("Variable refresh rate", 17.));
                right(ui, |ui| {
                    if state.available {
                        badge(ui, "Available", Tone::Success);
                    } else {
                        badge(ui, "Unavailable", Tone::Muted);
                    }
                });
            });
            if !state.capable {
                ui.label(note(concat!(
                    "This display does not report variable refresh support ",
                    "to NVIDIA."
                )));
                return;
            }
            if !state.available {
                ui.label(note(concat!(
                    "This monitor supports variable refresh. The current ",
                    "display mode does not. Check the monitor settings, ",
                    "cable and refresh rate."
                )));
                return;
            }
            if state.native {
                ui.label(note(concat!(
                    "NVIDIA reports a native G-SYNC display. Choose its ",
                    "policy under 3D settings."
                )));
                return;
            }
            if !state.permitted() {
                ui.label(note(concat!(
                    "This mode supports variable refresh, but NVIDIA did ",
                    "not return a readable Adaptive Sync flag. Refresh ",
                    "while a game is running."
                )));
                return;
            }
            let current = if state.enabled == Some(true) {
                "Allowed"
            } else {
                "Disabled"
            };
            ui.label(note(format!(
                "Adaptive Sync   ·   {current} for this output"
            )));
            ui.add_space(8.);
            rule(ui);
            ui.add_space(8.);
            let previous = *choice;
            ui.horizontal(|ui| {
                for (value, name) in [(true, "Allow"), (false, "Disable")] {
                    if segment(ui, name, *choice == value).clicked() {
                        *choice = value;
                    }
                }
            });
            if *choice != previous {
                self.message = None;
            }
            ui.label(note(concat!(
                "Allow lets compatible games vary this display’s ",
                "refresh rate. Global and per-game G-SYNC policies in ",
                "3D settings still apply."
            )));
            ui.label(note(concat!(
                "This setting reports the driver’s permission. Actual ",
                "refresh rates depend on the game. Check after changing ",
                "modes or restarting."
            )));
            ui.add_space(8.);
            ui.horizontal(|ui| {
                ui.label(note("Unconfirmed previews revert after 15 seconds."));
                right(ui, |ui| {
                    preview = ui
                        .add_enabled_ui(state.enabled != Some(*choice), |ui| {
                            primary(ui, "Preview change")
                        })
                        .inner
                        .clicked();
                });
            });
        });
        if preview {
            let result = Preview::adaptive_sync(screen.clone(), *state, *choice);
            self.begin(result);
        }
    }

    fn scaling(&mut self, ui: &mut Ui) {
        let screen = &self.screens[self.selected];
        let result = self.scaling.get_or_insert_with(|| {
            ScalingState::load(screen)
                .map(|state| {
                    let initial = state.current();
                    (state, initial)
                })
                .map_err(|e| format!("{e:#}"))
        });
        let (state, choice) = match result {
            Ok(values) => values,
            Err(e) => {
                status(ui, e, Tone::Warning);
                return;
            }
        };
        let mut preview = false;
        card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(heading("Desktop scaling", 17.));
                right(ui, |ui| {
                    badge(ui, "NVIDIA", Tone::Success);
                });
            });
            ui.label(note(format!(
                "Current   ·   {}   ·   {} × {} at {} Hz",
                state.current().label(),
                screen.rect.width,
                screen.rect.height,
                screen.hz()
            )));
            ui.add_space(10.);
            rule(ui);
            let before = *choice;
            for (name, modes, description) in [
                (
                    "GPU",
                    &Scaling::ALL[..4],
                    concat!(
                        "The GPU scales the image and sends the monitor its ",
                        "native resolution."
                    ),
                ),
                (
                    "Balanced",
                    &Scaling::ALL[4..],
                    concat!(
                        "The driver selects a supported signal close to the ",
                        "requested resolution. Your display may finish scaling ",
                        "it."
                    ),
                ),
            ] {
                ui.add_space(10.);
                ui.label(heading(name, 15.));
                ui.label(note(description));
                ui.horizontal_wrapped(|ui| {
                    for &mode in modes {
                        ui.push_id(mode as u32, |ui| {
                            if segment(ui, mode.mode(), *choice == mode).clicked() {
                                *choice = mode;
                            }
                        });
                    }
                });
            }
            if *choice != before {
                self.message = None;
            }
            ui.add_space(10.);
            rule(ui);
            ui.add_space(6.);
            ui.label(match *choice {
                Scaling::GpuFull | Scaling::BalancedFull => concat!(
                    "Stretch the image to fill the screen. Objects may ",
                    "appear wider or taller."
                ),
                Scaling::GpuCentered | Scaling::BalancedCentered => concat!(
                    "Centre a smaller image without enlargement. Black ",
                    "borders can appear."
                ),
                Scaling::GpuAspect | Scaling::BalancedAspect => concat!(
                    "Keep the original proportions. Black bars can appear ",
                    "along two edges."
                ),
                Scaling::Integer => concat!(
                    "Enlarge each pixel by a whole number. NVIDIA may ",
                    "reject this with DSR, HDR or unsupported hardware."
                ),
            });
            ui.label(note(concat!(
                "Scaling is most visible below native resolution. ",
                "Preview applies the setting immediately and may ",
                "briefly blank the screen."
            )));
            ui.add_space(8.);
            ui.horizontal(|ui| {
                ui.label(note("Unconfirmed previews revert after 15 seconds."));
                right(ui, |ui| {
                    preview = ui
                        .add_enabled_ui(*choice != state.current(), |ui| {
                            primary(ui, "Preview scaling")
                        })
                        .inner
                        .clicked();
                });
            });
        });
        if preview {
            let result = Preview::scaling(screen.clone(), state.clone(), *choice);
            self.begin(result);
        }
    }

    fn custom(&mut self, ui: &mut Ui) {
        let screen = &self.screens[self.selected];
        let Some(mut mode) = self.custom else {
            return;
        };
        let mut preview = false;
        card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(heading("Progressive timing", 17.));
                right(ui, |ui| { badge(ui, "NVIDIA", Tone::Success); });
            });
            ui.label(note(format!("Current desktop   ·   {} × {}   ·   {} Hz", screen.rect.width, screen.rect.height, screen.hz())));
            ui.add_space(7.);
            ui.horizontal_wrapped(|ui| {
                ui.label("Width");
                ui.add(DragValue::new(&mut mode.width).range(640..=8192).suffix(" px"));
                ui.label("Height");
                ui.add(DragValue::new(&mut mode.height).range(360..=8192).suffix(" px"));
                ui.label("Refresh");
                ui.add(DragValue::new(&mut mode.hz).range(24..=500).suffix(" Hz"));
            });
            ui.add_space(7.);
            ui.horizontal(|ui| {
                ui.label("Timing standard");
                right(ui, |ui| {
                    ComboBox::from_id_salt("custom-timing").width(220.)
                        .selected_text(timing_name(mode.timing))
                        .show_ui(ui, |ui| {
                            for t in [Timing::Automatic, Timing::Cvt, Timing::ReducedBlanking] {
                                ui.selectable_value(&mut mode.timing, t, timing_name(t));
                            }
                        });
                });
            });
            if Some(mode) != self.custom {
                self.custom = Some(mode);
                self.message = None;
                self.checked = None;
            }
            ui.add_space(8.);
            rule(ui);
            ui.add_space(5.);
            ui.label(note("Check timing asks the NVIDIA driver to calculate a signal without changing your display."));
            if let Some(summary) = &self.checked {
                status(ui, summary, Tone::Success);
                ui.label("Use only settings within your monitor’s specifications. The preview can blank the screen. The previous mode returns after 15 seconds unless you save.");
            }
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    if self.checked.is_some() {
                        preview = primary(ui, "Preview mode").clicked();
                    } else if primary(ui, "Check timing").clicked() {
                        match layout::check_timing(screen, mode) {
                            Ok(summary) => { self.checked = Some(summary); self.message = None; }
                            Err(e) => self.message = Some((format!("{e:#}"), Tone::Error)),
                        }
                    }
                });
            });
        });
        if preview {
            self.begin(Preview::custom(screen.clone(), mode));
        }
    }

    fn begin(&mut self, result: anyhow::Result<Preview>) {
        self.message = None;
        match result {
            Ok(p) => self.preview = Some(p),
            Err(e) => self.message = Some((format!("{e:#}"), Tone::Error)),
        }
    }

    fn confirm(&mut self, ctx: &Context) -> bool {
        let Some(preview) = &mut self.preview else {
            return false;
        };
        let mut decision = None;
        let closed = modal(ctx, "layout-trial", |ui| {
            let Some(secs) = super::displays::seconds(ui, preview) else {
                return;
            };
            if self.tab == Tab::Sync {
                ui.label(heading("Keep this Adaptive Sync setting?", 22.));
                if let Some(Ok((_, allow))) = &self.sync {
                    ui.label(note(if *allow {
                        "Allow variable refresh on this output."
                    } else {
                        "Disable variable refresh on this output."
                    }));
                }
            } else if self.tab == Tab::Calibration {
                ui.label(heading("Keep this calibration?", 22.));
                ui.label(note("Check the black and white steps on the selected display. Windows may reset this adjustment when the display mode changes."));
                calibration::steps(ui);
            } else if self.tab == Tab::Scaling {
                ui.label(heading("Keep this scaling mode?", 22.));
                if let Some(Ok((_, choice))) = &self.scaling {
                    ui.label(note(choice.label()));
                }
            } else if self.tab == Tab::Custom
                && let Some(mode) = self.custom
            {
                ui.label(heading("Save this custom resolution?", 22.));
                ui.label(note(format!(
                    "{} × {} at {} Hz   ·   This monitor and output only",
                    mode.width, mode.height, mode.hz
                )));
            } else {
                ui.label(heading("Keep this display layout?", 22.));
            }
            ui.label(format!(
                "Restoring your previous desktop in {secs} seconds."
            ));
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    if primary(
                        ui,
                        match self.tab {
                            Tab::Custom => "Save mode",
                            Tab::Scaling => "Keep scaling",
                            Tab::Calibration => "Keep colours",
                            Tab::Sync => "Keep setting",
                            Tab::Arrange => "Keep layout",
                        },
                    )
                    .clicked()
                    {
                        decision = Some(true);
                    }
                    if regular(ui, "Revert").clicked() {
                        decision = Some(false);
                    }
                });
            });
        });
        if closed || decision.is_some() {
            preview.decide(!closed && decision == Some(true));
        }
        let Some(result) = preview.result() else {
            return false;
        };
        self.preview = None;
        ctx.request_repaint();
        if self.tab == Tab::Calibration && matches!(result, Ok(true)) {
            self.calibration.remember();
        }
        self.refresh();
        if self.message.is_none() || result.is_err() {
            self.message = Some(match result {
                Ok(true) if self.tab == Tab::Scaling => {
                    ("Scaling saved and verified.".to_owned(), Tone::Success)
                }
                Ok(true) if self.tab == Tab::Calibration => (
                    "Calibration verified for the current desktop session.".to_owned(),
                    Tone::Success,
                ),
                Ok(true) if self.tab == Tab::Sync => (
                    "Adaptive Sync setting verified for this output.".to_owned(),
                    Tone::Success,
                ),
                Ok(true) if self.tab == Tab::Custom => (
                    "Custom resolution saved for this monitor and output.".to_owned(),
                    Tone::Success,
                ),
                Ok(true) => ("Display layout saved.".to_owned(), Tone::Success),
                Ok(false) => ("Previous desktop restored.".to_owned(), Tone::Muted),
                Err(e) => (format!("{e:#}"), Tone::Error),
            });
        }
        true
    }
}

fn monitor_name(screen: &Monitor) -> String {
    let mut name = format!("Display {}", screen.number());
    if !screen.name.is_empty() {
        name.push_str(&format!(" · {}", screen.name));
    }
    name
}

fn pixels(ui: &mut Ui, label: &str, value: &mut i32) -> bool {
    ui.label(label);
    ui.add(
        DragValue::new(value)
            .range(-layout::LIMIT..=layout::LIMIT)
            .suffix(" px"),
    )
    .changed()
}

fn timing_name(timing: Timing) -> &'static str {
    match timing {
        Timing::Automatic => "Automatic",
        Timing::Cvt => "CVT",
        Timing::ReducedBlanking => "CVT reduced blanking",
    }
}

fn snap(rects: &mut [Region], index: usize, distance: i32) {
    let moving = rects[index];
    let mut result = moving;
    let mut best = distance + 1;
    for (other, target) in rects.iter().enumerate() {
        if index == other {
            continue;
        }
        let mut fit = moving;
        let near = |v: i32, a: i32, b: i32| {
            if (v - a).abs() <= distance {
                a
            } else if (v - b).abs() <= distance {
                b
            } else {
                v
            }
        };
        if moving.x < target.right() && moving.right() > target.x {
            let y = near(moving.y, target.bottom(), target.y - moving.height);
            let delta = (y - moving.y).abs();
            if delta < best && (y == target.bottom() || y + moving.height == target.y) {
                fit.y = y;
                fit.x = near(moving.x, target.x, target.right() - moving.width);
                best = delta;
                result = fit;
            }
        }
        if moving.y < target.bottom() && moving.bottom() > target.y {
            let x = near(moving.x, target.right(), target.x - moving.width);
            let delta = (x - moving.x).abs();
            if delta < best && (x == target.right() || x + moving.width == target.x) {
                fit.x = x;
                fit.y = near(moving.y, target.y, target.bottom() - moving.height);
                best = delta;
                result = fit;
            }
        }
    }
    rects[index] = result;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_joins_near_edges_and_aligns_corners_only_in_range() {
        let home = Region {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        for ((x, y), expected) in [
            ((1914, 9), (1920, 0)),
            ((30, -1091), (30, -1080)),
            ((-1930, 200), (-1920, 200)),
            ((-2040, 0), (-2040, 0)),
        ] {
            let mut displays = [home, Region { x, y, ..home }];
            snap(&mut displays, 1, 15);
            assert_eq!((displays[1].x, displays[1].y), expected);
            assert_eq!(displays[0], home);
        }
    }
}
