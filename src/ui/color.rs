use super::theme::*;
use crate::color::{Display, Output};
use crate::display::Preview;
use crate::widgets::*;

#[derive(Default)]
pub struct Panel {
    read: super::job::Job<Display>,
    device: String,
    display: Option<Display>,
    pending: Option<Output>,
    preview: Option<Preview>,
    message: Option<(String, Tone)>,
}

impl Panel {
    pub fn refresh(&mut self, device: &str) {
        if self.previewing() {
            return;
        }
        self.device = device.into();
        self.message = None;
        self.display = None;
        self.pending = None;
        let device = device.to_owned();
        self.read = super::job::Job::read(move || Display::read(&device));
    }

    pub(super) fn reading(&self) -> bool {
        self.read.busy()
    }

    pub(super) fn poll(&mut self, ctx: &Context) {
        let Some(result) = self.read.take(ctx) else {
            return;
        };
        self.display = match result {
            Ok(display) => Some(display),
            Err(error) => {
                if !matches!(&self.message, Some((_, Tone::Error))) {
                    self.message = Some((format!("{error:#}"), Tone::Muted));
                }
                None
            }
        };
        self.pending = self.display.as_ref().map(|display| display.current);
    }

    pub fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    pub fn show(&mut self, ui: &mut Ui) {
        card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(heading("Output colour", 17.));
                if let Some(display) = &self.display {
                    right(ui, |ui| {
                        ui.label(heading(display.current.summary(), 14.).color(palette(ui).dim));
                        ui.label(note("Current"));
                    });
                }
            });
            let (Some(display), Some(next)) = (&self.display, &mut self.pending) else {
                return;
            };
            ui.add_space(8.);
            rule(ui);
            ui.add_space(8.);
            let original = *next;
            let choices = &display.choices;
            selector(
                ui,
                "Colour settings",
                next,
                choices,
                |_| true,
                |m| {
                    if m.automatic() {
                        "Driver default".into()
                    } else {
                        "Custom".into()
                    }
                },
            );
            ui.add_enabled_ui(!next.automatic(), |ui| {
                selector(
                    ui,
                    "Output format",
                    next,
                    choices,
                    |m| !m.automatic(),
                    |m| m.format().into(),
                );
                let format = next.format();
                selector(
                    ui,
                    "Output colour depth",
                    next,
                    choices,
                    |m| !m.automatic() && m.format() == format,
                    |m| format!("{} bpc", m.bits()),
                );
                if next.rgb() {
                    let bits = next.bits();
                    selector(
                        ui,
                        "RGB dynamic range",
                        next,
                        choices,
                        |m| !m.automatic() && m.rgb() && m.bits() == bits,
                        |m| m.range().into(),
                    );
                }
            });
            if original != *next {
                self.message = None;
            }
            ui.add_space(8.);
            rule(ui);
            ui.add_space(8.);
            ui.horizontal(|ui| {
                ui.label(note("Your screen may blink. Confirm within 15 seconds."));
                right(ui, |ui| {
                    if ui
                        .add_enabled_ui(*next != display.current && self.preview.is_none(), |ui| {
                            primary(ui, "Preview colours")
                        })
                        .inner
                        .clicked()
                    {
                        self.message = None;
                        match Preview::output(display, *next) {
                            Ok(p) => self.preview = Some(p),
                            Err(e) => self.message = Some((format!("{e:#}"), Tone::Error)),
                        }
                    }
                });
            });
        });
        if let Some((message, colour)) = &self.message {
            status(ui, message, *colour);
        }
    }

    pub fn confirm(&mut self, ctx: &Context) {
        let Some(preview) = &mut self.preview else {
            return;
        };
        let mut decision = None;
        let closed = modal(ctx, "keep-display-colour", |ui| {
            let Some(secs) = super::displays::seconds(ui, preview) else {
                return;
            };
            ui.label(heading("Keep these colours?", 22.));
            if let Some(mode) = self.pending {
                ui.label(mode.summary());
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
            self.refresh(&self.device.clone());
            match outcome {
                Ok(kept) => {
                    self.message = Some(if kept {
                        ("Output colours saved.".into(), Tone::Success)
                    } else {
                        ("Previous output colours restored.".into(), Tone::Muted)
                    });
                }
                Err(error) => self.message = Some((format!("{error:#}"), Tone::Error)),
            }
        }
    }
}

// Pick a complete driver-tested combination for each menu entry. Keep the
// remaining fields as close as possible when the available bandwidth changes.
fn selector(
    ui: &mut Ui,
    label: &str,
    next: &mut Output,
    choices: &[Output],
    filter: impl Fn(Output) -> bool,
    text: impl Fn(Output) -> String,
) {
    let mut options = Vec::new();
    for candidate in choices.iter().copied().filter(|&mode| filter(mode)) {
        let description = text(candidate);
        if !options.contains(&description) {
            options.push(description);
        }
    }
    ui.horizontal(|ui| {
        ui.label(heading(label, 15.));
        right(ui, |ui| {
            ComboBox::from_id_salt(label)
                .width(215.)
                .selected_text(text(*next))
                .show_ui(ui, |ui| {
                    for option in options {
                        if ui
                            .selectable_label(option == text(*next), &option)
                            .clicked()
                            && let Some(mode) = choices
                                .iter()
                                .copied()
                                .filter(|&m| filter(m) && text(m) == option)
                                .min_by_key(|m| m.distance(*next))
                        {
                            *next = mode;
                        }
                    }
                });
        });
    });
    ui.add_space(4.);
}
