use super::theme::*;
use crate::display::{self, Mode, Preview, Rotation, Screen};
use crate::widgets::*;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Displays {
    scan: super::job::Job<Vec<Screen>>,
    screens: Vec<Screen>,
    pub color: super::color::Panel,
    pub desktop: super::desktop::Panel,
    pub tab: usize,
    index: usize,
    pending: Option<Mode>,
    pub preview: Option<Preview>,
    message: Option<(String, Tone)>,
}

impl Displays {
    pub fn refresh(&mut self) {
        if self.preview.is_some() || self.color.previewing() || self.desktop.previewing() {
            return;
        }
        self.scan = super::job::Job::read(|| Ok(display::screens()));
        self.screens.clear();
        self.pending = None;
        self.message = None;
    }

    pub(super) fn reading(&self) -> bool {
        self.scan.busy() || self.color.reading() || self.desktop.reading()
    }

    fn select(&mut self, index: usize) {
        self.index = index.min(self.screens.len().saturating_sub(1));
        if let Some(screen) = self.screens.get(self.index) {
            let device = screen.device_name();
            self.color.refresh(&device);
            self.desktop.refresh(&device);
            self.pending = Some(screen.current);
        }
    }

    pub(super) fn poll(&mut self, ctx: &Context) {
        if let Some(result) = self.scan.take(ctx) {
            match result {
                Ok(screens) => {
                    self.screens = screens;
                    self.select(self.index);
                }
                Err(error) => self.message = Some((format!("{error:#}"), Tone::Error)),
            }
        }
        self.color.poll(ctx);
        self.desktop.poll(ctx);
    }

    pub fn show(&mut self, ui: &mut Ui, dsr: &mut super::dsr::Panel) {
        if self.reading() {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
            title(ui, "Displays", "", |_| {});
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(note("Reading display settings…"));
            });
            return;
        }
        if self.preview.is_some()
            || self.color.previewing()
            || self.desktop.previewing()
            || dsr.previewing()
        {
            ui.disable();
        }
        title(ui, "Displays", "", |ui| {
            if regular(ui, "Refresh").clicked() {
                self.refresh();
                dsr.reset();
                return;
            }
            if self.tab == 3 {
                dsr.display_picker(ui);
            } else if self.tab < 3
                && let Some(screen) = self.screens.get(self.index)
            {
                let mut index = self.index;
                monitor(ui, &mut index, screen, self.screens.iter());
                if index != self.index {
                    self.select(index);
                    self.message = None;
                }
                if self.screens[index].primary {
                    badge(ui, "Primary", Tone::Success);
                }
            }
        });
        if self.reading() {
            ui.ctx().request_repaint();
            return;
        }
        ui.horizontal(|ui| {
            for (n, caption) in [
                "Display mode",
                "Output colour",
                "Desktop colour",
                "DSR / DLDSR",
                "More controls",
            ]
            .iter()
            .enumerate()
            {
                if segment(ui, caption, self.tab == n).clicked() {
                    if self.tab != n && (n == 3 || self.tab == 3) {
                        self.refresh();
                        dsr.invalidate();
                    }
                    self.tab = n;
                }
            }
        });
        if self.reading() {
            ui.ctx().request_repaint();
            return;
        }
        ui.add_space(6.);
        if self.tab == 3 {
            dsr.show_on_displays(ui);
            return;
        }
        if self.tab == 4 {
            super::links::show(ui);
            return;
        }
        scroll(ui, &format!("displays-{}", self.tab), |ui| {
            if self.screens.is_empty() {
                if let Some((msg, Tone::Error)) = &self.message {
                    status(ui, msg, Tone::Error);
                    return;
                }
                status(
                    ui,
                    "No active 32-bit progressive display modes were found.",
                    Tone::Warning,
                );
                return;
            }
            if self.tab == 1 {
                self.color.show(ui);
                return;
            }
            if self.tab == 2 {
                self.desktop.show(ui);
                return;
            }
            let s = &self.screens[self.index];
            let m = s.current;
            let Some(next) = &mut self.pending else {
                return;
            };
            summary(ui, s);
            ui.add_space(8.);
            card(ui).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(heading("Resolution", 15.));
                    right(ui, |ui| {
                        let mut sizes = s
                            .modes
                            .iter()
                            .filter(|r| r.rotation == next.rotation)
                            .map(|r| (r.width, r.height))
                            .collect::<Vec<_>>();
                        sizes.dedup();
                        ComboBox::from_id_salt("resolution")
                            .width(215.)
                            .selected_text(next.resolution())
                            .show_ui(ui, |ui| {
                                for (w, h) in sizes {
                                    if ui
                                        .selectable_label(
                                            w == next.width && h == next.height,
                                            format!("{w} × {h}"),
                                        )
                                        .clicked()
                                    {
                                        *next = *s
                                            .modes
                                            .iter()
                                            .filter(|q| {
                                                q.width == w
                                                    && q.height == h
                                                    && q.rotation == next.rotation
                                            })
                                            .min_by_key(|q| q.hz.abs_diff(next.hz))
                                            .unwrap();
                                    }
                                }
                            });
                    });
                });
                ui.add_space(7.);
                ui.horizontal(|ui| {
                    ui.label(heading("Refresh rate", 15.));
                    right(ui, |ui| {
                        ComboBox::from_id_salt("refresh")
                            .width(215.)
                            .selected_text(format!("{} Hz", next.hz))
                            .show_ui(ui, |ui| {
                                for r in &s.modes {
                                    if r.width == next.width
                                        && r.height == next.height
                                        && r.rotation == next.rotation
                                    {
                                        ui.selectable_value(next, *r, format!("{} Hz", r.hz));
                                    }
                                }
                            });
                    });
                });
                if let Some(rotation) = next.rotation {
                    ui.add_space(7.);
                    ui.horizontal(|ui| {
                        ui.label(heading("Rotation", 15.));
                        right(ui, |ui| {
                            ComboBox::from_id_salt("rotation")
                                .width(215.)
                                .selected_text(rotation.label())
                                .show_ui(ui, |ui| {
                                    for orientation in Rotation::ALL {
                                        if let Some(mode) = next.rotated(orientation, &s.modes) {
                                            ui.selectable_value(next, mode, orientation.label());
                                        }
                                    }
                                });
                        });
                    });
                }
                ui.add_space(14.);
                rule(ui);
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    ui.label(note("Unconfirmed previews revert after 15 seconds."));
                    right(ui, |ui| {
                        if ui
                            .add_enabled_ui(*next != m, |ui| primary(ui, "Preview mode"))
                            .inner
                            .clicked()
                        {
                            self.message = None;
                            match Preview::begin(s, *next) {
                                Ok(p) => self.preview = Some(p),
                                Err(e) => self.message = Some((format!("{e:#}"), Tone::Error)),
                            }
                        }
                    });
                });
            });
            if let Some((msg, c)) = &self.message {
                status(ui, msg, *c);
            }
        });
    }

    pub fn confirm(&mut self, ctx: &Context) {
        let Some(preview) = &mut self.preview else {
            return;
        };
        let mut decision = None;
        let closed = modal(ctx, "keep-display-mode", |ui| {
            let Some(secs) = seconds(ui, preview) else {
                return;
            };
            ui.label(heading("Keep this display mode?", 22.));
            if let Some(mode) = self.pending {
                let mut summary = format!("{}  ·  {} Hz", mode.resolution(), mode.hz);
                if let Some(rotation) = mode.rotation {
                    summary.push_str(&format!("  ·  {}", rotation.label()));
                }
                ui.label(note(summary));
            }
            ui.label(format!("Returning to the previous mode in {secs} seconds."));
            ui.add_space(10.);
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    if primary(ui, "Keep changes").clicked() {
                        decision = Some(true);
                    }
                    if regular(ui, "Revert").clicked() {
                        decision = Some(false);
                    }
                })
            });
        });
        if closed || decision.is_some() {
            preview.decide(!closed && decision == Some(true));
        }
        if let Some(result) = preview.result() {
            self.preview = None;
            ctx.request_repaint();
            self.refresh();
            self.message = Some(match result {
                Ok(true) => ("Display mode saved.".into(), Tone::Success),
                Ok(false) => ("Previous display mode restored.".into(), Tone::Muted),
                Err(e) => (format!("{e:#}"), Tone::Error),
            });
        }
    }
}

/// Leave the modal in place while the driver starts or ends a preview.
/// Confirmation is available only during the worker's countdown.
pub(super) fn preview_deadline(ui: &mut Ui, preview: &Preview) -> Option<Instant> {
    ui.ctx().request_repaint_after(Duration::from_millis(100));
    if let Some(until) = preview.deadline() {
        return Some(until);
    }
    if preview.starting() {
        ui.label(heading("Starting the preview…", 20.));
    } else {
        ui.label(heading("Finishing the preview…", 20.));
        ui.label(note(
            "If the monitor is disconnected, reconnect it so the driver can restore your settings.",
        ));
    }
    None
}

pub(super) fn seconds(ui: &mut Ui, preview: &Preview) -> Option<u32> {
    let until = preview_deadline(ui, preview)?;
    Some(
        until
            .saturating_duration_since(Instant::now())
            .as_secs_f32()
            .ceil() as u32,
    )
}

// Keep long monitor names within the toolbar and show them in full on hover.
pub(super) fn monitor<'a>(
    ui: &mut Ui,
    index: &mut usize,
    selected: &Screen,
    screens: impl Iterator<Item = &'a Screen>,
) {
    let width = (ui.available_width() * 0.56).clamp(230., 315.);
    ui.allocate_ui_with_layout(
        vec2(width, 32.),
        Layout::left_to_right(Align::Center),
        |ui| {
            ComboBox::from_id_salt("screen")
                .width(width)
                .truncate()
                .selected_text(&selected.name)
                .show_ui(ui, |ui| {
                    for (i, screen) in screens.enumerate() {
                        ui.selectable_value(index, i, &screen.name);
                    }
                })
                .response
                .on_hover_text(&selected.name);
        },
    );
}

fn summary(ui: &mut Ui, screen: &Screen) {
    let mode = screen.current;
    let small = compact(ui);
    card(ui)
        .inner_margin(Margin::symmetric(20, if small { 12 } else { 18 }))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let size = if small {
                    vec2(122., 81.)
                } else {
                    vec2(155., 102.)
                };
                let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                let p = ui.painter();
                let ratio = (mode.width as f32 / mode.height as f32).clamp(0.55, 3.8);
                let width = (size.x - 8.).min((size.y - 16.) * ratio);
                let screen_rect =
                    Rect::from_center_size(r.center() - vec2(0., 6.), vec2(width, width / ratio));
                let foot = screen_rect.center_bottom() + vec2(0., 11.);
                p.line_segment(
                    [screen_rect.center_bottom(), foot],
                    Stroke::new(4_f32, palette(ui).dim),
                );
                p.hline(
                    foot.x - 19. ..=foot.x + 19.,
                    foot.y,
                    Stroke::new(3_f32, palette(ui).dim),
                );
                p.rect_filled(screen_rect, 7, palette(ui).well);
                p.rect_stroke(
                    screen_rect,
                    7,
                    Stroke::new(2_f32, ACCENT),
                    StrokeKind::Inside,
                );
                p.text(
                    screen_rect.center(),
                    Align2::CENTER_CENTER,
                    screen.number(),
                    bold(23.),
                    palette(ui).green,
                );
                ui.add_space(8.);
                ui.vertical(|ui| {
                    ui.add_space(if small { 0. } else { 8. });
                    ui.label(note("Current mode"));
                    ui.horizontal(|ui| {
                        ui.label(heading(mode.resolution(), if small { 24. } else { 29. }));
                        ui.separator();
                        ui.label(heading(
                            format!("{} Hz", mode.hz),
                            if small { 24. } else { 29. },
                        ));
                        if let Some(rotation) = mode.rotation {
                            ui.separator();
                            ui.label(heading(rotation.label(), 16.).color(palette(ui).dim));
                        }
                    });
                    ui.add(Label::new(note(&screen.adapter)).truncate())
                        .on_hover_text(&screen.adapter);
                });
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn display_controls_wait_for_the_scan_without_blocking_poll() {
        let (release, gate) = mpsc::channel::<()>();
        let mut displays = Displays {
            scan: super::super::job::Job::read(move || {
                gate.recv_timeout(Duration::from_secs(5))?;
                Ok(Vec::new())
            }),
            ..Default::default()
        };
        let ctx = Context::default();
        displays.poll(&ctx);
        assert!(displays.reading());
        release.send(()).unwrap();
        let start = Instant::now();
        while displays.reading() {
            assert!(start.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(1));
            displays.poll(&ctx);
        }
        assert!(displays.screens.is_empty() && displays.pending.is_none());
        assert!(displays.message.is_none());
    }
}
