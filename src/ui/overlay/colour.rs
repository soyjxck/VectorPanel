//! The driver owns a display-wide adjustment. Stage controls locally and use
//! the same verified, independently timed rollback as Displays → Desktop colour.
use crate::widgets::*;
use crate::{
    desktop::{Desktop, HUE_RANGE, Levels},
    display::{self, Preview, Screen},
    ui::{displays, theme::*},
};
use std::{
    ops::RangeInclusive,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct State {
    screens: Option<Vec<Screen>>,
    selected: usize,
    edit: Option<Edit>,
    message: Option<(String, Tone)>,
}

struct Edit {
    desktop: Desktop,
    pending: Levels,
    // Leaving the overlay drops an unfinished Preview and requests rollback.
    preview: Option<Preview>,
}

impl State {
    pub(super) fn previewing(&self) -> bool {
        self.edit
            .as_ref()
            .is_some_and(|edit| edit.preview.is_some())
    }

    fn refresh(&mut self) {
        let previous = self
            .screens
            .as_ref()
            .and_then(|v| v.get(self.selected))
            .map(Screen::device_name);
        let screens = display::screens();
        let selected = screens
            .iter()
            .position(|s| Some(s.device_name()) == previous)
            .unwrap_or(0);
        self.screens = Some(screens);
        self.select(selected);
    }

    fn select(&mut self, index: usize) {
        self.selected = index;
        self.edit = None;
        self.message = None;
        let Some(s) = self.screens.as_ref().and_then(|v| v.get(index)) else {
            self.message = Some(("No supported displays are connected.".into(), Tone::Warning));
            return;
        };
        match Desktop::read(&s.device_name()) {
            Ok(desktop) => {
                self.edit = Some(Edit {
                    pending: desktop.current,
                    desktop,
                    preview: None,
                })
            }
            Err(e) => self.message = Some((format!("{e:#}"), Tone::Warning)),
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        if cfg!(any(test, feature = "ui-smoke-test")) {
            ui.add_enabled_ui(false, |ui| {
                ui.label(heading("Sample display", 17.));
                let sample = Levels {
                    vibrance: 50,
                    hue: 0,
                };
                let mut pending = sample;
                adjust(ui, sample, sample, 0..=100, &mut pending);
            });
            return;
        }
        if self.screens.is_none() {
            self.refresh();
        }
        if self.previewing() {
            self.confirm(ui);
            return;
        }
        ui.horizontal(|ui| {
            ui.label(heading("Display", 17.));
            right(ui, |ui| {
                if regular(ui, "Refresh").clicked() {
                    self.refresh();
                }
            });
        });
        if let Some(screens) = &self.screens
            && let Some(screen) = screens.get(self.selected)
        {
            let mut index = self.selected;
            displays::monitor(ui, &mut index, screen, screens.iter());
            if index != self.selected {
                self.select(index);
            }
        }
        if let Some(edit) = &mut self.edit {
            let previous = edit.pending;
            let requested = adjust(
                ui,
                edit.desktop.current,
                edit.desktop.defaults,
                edit.desktop.vibrance.clone(),
                &mut edit.pending,
            );
            if edit.pending != previous {
                self.message = None;
            }
            if requested {
                self.message = None;
                match Preview::desktop(&edit.desktop, edit.pending) {
                    Ok(preview) => {
                        edit.preview = Some(preview);
                        ui.ctx().request_repaint();
                    }
                    Err(e) => self.message = Some((format!("{e:#}"), Tone::Error)),
                }
            }
        }
        if let Some((message, tone)) = &self.message {
            status(ui, message, *tone);
        }
    }

    fn confirm(&mut self, ui: &mut Ui) {
        let Some(edit) = &mut self.edit else { return };
        let Some(preview) = &mut edit.preview else {
            return;
        };
        let Some(screen) = self.screens.as_ref().and_then(|v| v.get(self.selected)) else {
            self.edit = None;
            return;
        };
        let decision = ui
            .push_id("review-display-colour", |ui| {
                let until = displays::preview_deadline(ui, preview)?;
                review(
                    ui,
                    &screen.name,
                    edit.desktop.current,
                    edit.pending,
                    until,
                    Instant::now(),
                )
            })
            .inner;
        if let Some(keep) = decision {
            preview.decide(keep);
        }
        if let Some(result) = preview.result() {
            self.select(self.selected);
            match result {
                Ok(kept) if self.edit.is_some() => {
                    self.message = Some(if kept {
                        ("Display colours saved.".into(), Tone::Success)
                    } else {
                        ("Previous colours restored.".into(), Tone::Muted)
                    })
                }
                Err(e) => self.message = Some((format!("{e:#}"), Tone::Error)),
                _ => {}
            }
            ui.ctx().request_repaint();
        }
    }
}

fn adjust(
    ui: &mut Ui,
    current: Levels,
    defaults: Levels,
    vibrance: RangeInclusive<i32>,
    pending: &mut Levels,
) -> bool {
    ui.label(note(
        "These colours affect every app and the desktop on this display.",
    ));
    rule(ui);
    let suffix = if vibrance == (0..=100) { "%" } else { "" };
    for (name, value, range, unit) in [
        ("Digital vibrance", &mut pending.vibrance, vibrance, suffix),
        ("Hue", &mut pending.hue, HUE_RANGE, "°"),
    ] {
        if ui.available_width() >= 360. {
            slider(ui, name, value, range, unit);
        } else {
            let label = ui.label(heading(name, 15.));
            ui.scope(|ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 95.).max(90.);
                ui.add(Slider::new(value, range).suffix(unit))
                    .labelled_by(label.id);
            });
        }
    }
    ui.horizontal_wrapped(|ui| {
        if regular(ui, "Use defaults").clicked() {
            *pending = defaults;
        }
        if flat(ui, "Undo edits").clicked() {
            *pending = current;
        }
    });
    rule(ui);
    ui.label(note(
        "Preview for 15 seconds. Keep the changes to apply them.",
    ));
    ui.add_enabled_ui(*pending != current, |ui| primary(ui, "Preview colours"))
        .inner
        .clicked()
}

fn review(
    ui: &mut Ui,
    display: &str,
    current: Levels,
    pending: Levels,
    until: Instant,
    now: Instant,
) -> Option<bool> {
    let left = until.saturating_duration_since(now);
    ui.ctx().request_repaint_after(Duration::from_millis(150));
    ui.label(heading("Keep these colours?", 20.));
    ui.label(note(display));
    ui.label(note("This change affects every app on the display."));
    rule(ui);
    ui.label(heading(
        format!(
            "Digital vibrance   {} → {}",
            current.vibrance, pending.vibrance
        ),
        15.,
    ));
    ui.label(heading(
        format!("Hue   {}° → {}°", current.hue, pending.hue),
        15.,
    ));
    ui.add_space(5.);
    ui.add(
        ProgressBar::new((left.as_secs_f32() / 15.).min(1.))
            .fill(ACCENT)
            .desired_height(6.),
    );
    ui.label(note(format!(
        "Reverting in {:.0} s or when you leave this page.",
        left.as_secs_f32().ceil()
    )));
    let mut decision = None;
    ui.horizontal_wrapped(|ui| {
        if primary(ui, "Keep").clicked() {
            decision = Some(true);
        }
        if regular(ui, "Revert").clicked() {
            decision = Some(false);
        }
    });
    if left.is_zero() {
        Some(false)
    } else {
        decision
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme;

    const OLD: Levels = Levels {
        vibrance: 0,
        hue: 52,
    };
    const TRIAL: Levels = Levels {
        vibrance: -14,
        hue: 260,
    };

    fn frame<T>(
        ctx: &Context,
        width: f32,
        pointer: Option<(Pos2, bool)>,
        mut draw: impl FnMut(&mut Ui) -> T,
    ) -> (f32, T) {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 620.))),
            ..Default::default()
        };
        if let Some((pos, pressed)) = pointer {
            input.events.push(Event::PointerMoved(pos));
            input.events.push(Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        let mut result = None;
        let _ = ctx.run(input, |ctx| {
            CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                let action = draw(ui);
                let rect = ui.min_rect();
                assert!(
                    rect.width() <= width + 1.,
                    "Controls spill past {width} at {rect:?}"
                );
                let last_row = ui.next_widget_position().y - ui.spacing().item_spacing.y - 17.;
                result = Some((last_row, action));
            });
        });
        result.unwrap()
    }

    #[test]
    fn signed_ranges_and_preview_fit_narrow_and_standard_menus() {
        let ctx = Context::default();
        theme::install(&ctx);
        for width in [285., 350., 360., 410.] {
            let mut pending = TRIAL;
            let (button_y, requested) = frame(&ctx, width, None, |ui| {
                adjust(ui, OLD, OLD, -32..=32, &mut pending)
            });
            assert!(!requested);
            assert_eq!(pending, TRIAL);
            let pos = pos2(45., button_y);
            for down in [true, false] {
                let (_, requested) = frame(&ctx, width, Some((pos, down)), |ui| {
                    adjust(ui, OLD, OLD, -32..=32, &mut pending)
                });
                assert_eq!(requested, !down);
            }
            assert_eq!(pending, TRIAL);
        }
    }

    #[test]
    fn review_requires_an_explicit_keep_before_timeout() {
        let ctx = Context::default();
        theme::install(&ctx);
        let start = Instant::now();
        let deadline = start + Duration::from_secs(15);
        for (width, x, now, expected) in [
            (285., 40., start, true),
            (410., 145., start, false),
            (285., 40., deadline, false),
        ] {
            let show =
                |ui: &mut Ui, now| review(ui, "Display 1 · Example", OLD, TRIAL, deadline, now);
            let (button_y, decision) = frame(&ctx, width, None, |ui| show(ui, start));
            assert_eq!(decision, None);
            let pos = pos2(x, button_y);
            let _ = frame(&ctx, width, Some((pos, true)), |ui| show(ui, start));
            let (_, decision) = frame(&ctx, width, Some((pos, false)), |ui| show(ui, now));
            assert_eq!(decision, Some(expected));
        }
    }
}
