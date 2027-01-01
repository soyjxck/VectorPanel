use super::theme::*;
use crate::desktop::{Desktop, HUE_RANGE, Levels, Preview};
use crate::widgets::*;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct Panel {
    state: Option<Desktop>,
    pending: Option<Levels>,
    preview: Option<Preview>,
    message: Option<(String, Tone)>,
}

impl Panel {
    pub fn refresh(&mut self, device: &str) {
        if self.previewing() {
            return;
        }
        self.message = None;
        self.state = match Desktop::read(device) {
            Ok(state) => Some(state),
            Err(error) => {
                self.message = Some((format!("{error:#}"), Tone::Muted));
                None
            }
        };
        self.pending = self.state.as_ref().map(|state| state.current);
    }

    pub fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    pub fn show(&mut self, ui: &mut Ui) {
        if let (Some(state), Some(next)) = (&self.state, &mut self.pending) {
            card(ui).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let old = *next;
                ui.horizontal(|ui| {
                    ui.label(heading("Desktop colour", 17.));
                    right(ui, |ui| {
                        if regular(ui, "Use defaults").clicked() {
                            *next = state.defaults;
                        }
                    });
                });
                ui.label(note(
                    "These adjustments affect every app on this display. Driver support varies.",
                ));
                ui.add_space(10.);
                rule(ui);
                ui.add_space(10.);
                let suffix = if state.vibrance == (0..=100) { "%" } else { "" };
                for (name, value, range, unit) in [
                    (
                        "Digital vibrance",
                        &mut next.vibrance,
                        state.vibrance.clone(),
                        suffix,
                    ),
                    ("Hue", &mut next.hue, HUE_RANGE, "°"),
                ] {
                    slider(ui, name, value, range, unit);
                }
                if old != *next {
                    self.message = None;
                }
                ui.add_space(10.);
                rule(ui);
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    ui.label(note("Unconfirmed previews revert after 15 seconds."));
                    right(ui, |ui| {
                        if ui
                            .add_enabled_ui(
                                *next != state.current && self.preview.is_none(),
                                |ui| primary(ui, "Preview changes"),
                            )
                            .inner
                            .clicked()
                        {
                            self.message = None;
                            match Preview::begin(state, *next) {
                                Ok(p) => self.preview = Some(p),
                                Err(e) => self.message = Some((format!("{e:#}"), Tone::Error)),
                            }
                        }
                    });
                });
            });
        }
        if let Some((message, colour)) = &self.message {
            status(ui, message, *colour);
        }
    }

    pub fn confirm(&mut self, ctx: &Context) {
        let Some(preview) = &self.preview else { return };
        let secs = preview
            .until
            .saturating_duration_since(Instant::now())
            .as_secs_f32()
            .ceil() as u32;
        ctx.request_repaint_after(Duration::from_millis(200));
        let mut decision = None;
        let closed = modal(ctx, "keep-desktop-colours", |ui| {
            ui.label(heading("Keep these desktop colours?", 22.));
            if let Some(values) = self.pending {
                ui.label(format!(
                    "Digital vibrance {}  ·  Hue {}°",
                    values.vibrance, values.hue
                ));
            }
            ui.label(note(format!(
                "Returning to the previous colours in {secs} seconds."
            )));
            ui.add_space(10.);
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    if primary(ui, "Keep changes").clicked() {
                        decision = Some(true);
                    }
                    if regular(ui, "Revert").clicked() {
                        decision = Some(false);
                    }
                });
            });
        });
        if closed || secs == 0 || decision.is_some() {
            let outcome = self
                .preview
                .take()
                .unwrap()
                .finish(decision.unwrap_or(false));
            let device = self.state.as_ref().unwrap().device.clone();
            self.refresh(&device);
            match outcome {
                Ok(kept) if self.state.is_some() => {
                    self.message = Some(if kept {
                        ("Desktop colours saved.".into(), Tone::Success)
                    } else {
                        ("Previous desktop colours restored.".into(), Tone::Muted)
                    });
                }
                Err(error) => self.message = Some((format!("{error:#}"), Tone::Error)),
                _ => {}
            }
        }
    }
}
