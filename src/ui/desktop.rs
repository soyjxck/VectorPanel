use super::theme::*;
use crate::desktop::{Desktop, HUE_RANGE, Levels};
use crate::display::Preview;
use crate::widgets::*;

#[derive(Default)]
pub struct Panel {
    read: super::job::Job<Desktop>,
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
        self.state = None;
        self.pending = None;
        let device = device.to_owned();
        self.read = super::job::Job::read(move || Desktop::read(&device));
    }

    pub(super) fn reading(&self) -> bool {
        self.read.busy()
    }

    pub(super) fn poll(&mut self, ctx: &Context) {
        let Some(result) = self.read.take(ctx) else {
            return;
        };
        self.state = match result {
            Ok(state) => Some(state),
            Err(error) => {
                if !matches!(&self.message, Some((_, Tone::Error))) {
                    self.message = Some((format!("{error:#}"), Tone::Muted));
                }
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
                            match Preview::desktop(state, *next) {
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
        let Some(preview) = &mut self.preview else {
            return;
        };
        let mut decision = None;
        let closed = modal(ctx, "keep-desktop-colours", |ui| {
            let Some(secs) = super::displays::seconds(ui, preview) else {
                return;
            };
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
        if closed || decision.is_some() {
            preview.decide(!closed && decision == Some(true));
        }
        if let Some(outcome) = preview.result() {
            self.preview = None;
            ctx.request_repaint();
            let device = self.state.as_ref().unwrap().device.clone();
            self.refresh(&device);
            match outcome {
                Ok(kept) => {
                    self.message = Some(if kept {
                        ("Desktop colours saved.".into(), Tone::Success)
                    } else {
                        ("Previous desktop colours restored.".into(), Tone::Muted)
                    });
                }
                Err(error) => self.message = Some((format!("{error:#}"), Tone::Error)),
            }
        }
    }
}
