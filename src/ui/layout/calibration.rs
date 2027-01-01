use super::*;
use crate::layout::{Calibration, Levels};

#[derive(Default)]
pub(super) struct Panel {
    session: Vec<Calibration>,
    draft: Option<Result<(Calibration, Levels), String>>,
}

impl Panel {
    pub(super) fn reset(&mut self) {
        self.draft = None;
    }

    pub(super) fn remember(&mut self) {
        if let Some(Ok((entry, levels))) = self.draft.take() {
            entry.remember(levels, &mut self.session);
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        screen: &Monitor,
        message: &mut Option<(String, Tone)>,
    ) -> Option<anyhow::Result<Preview>> {
        let result = self.draft.get_or_insert_with(|| {
            Calibration::load(screen, &self.session)
                .map(|entry| {
                    let levels = entry.levels;
                    (entry, levels)
                })
                .map_err(|e| format!("{e:#}"))
        });
        let (entry, pending) = match result {
            Ok(pair) => pair,
            Err(e) => {
                card(ui).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(heading("SDR calibration", 17.));
                    status(ui, e, Tone::Warning);
                    ui.label(note(concat!(
                        "Brightness, contrast and RGB gamma use Windows SDR ",
                        "colour curves. After changing display settings, select ",
                        "Refresh."
                    )));
                    if regular(ui, "Windows HDR settings  ↗").clicked()
                        && !super::super::links::hdr()
                    {
                        *message =
                            Some(("Could not open Windows HDR settings.".into(), Tone::Error));
                    }
                });
                return None;
            }
        };
        let mut preview = false;
        card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let before = *pending;
            ui.horizontal(|ui| {
                ui.label(heading("SDR calibration", 17.));
                right(ui, |ui| {
                    if regular(ui, "Original curve").clicked() {
                        *pending = Levels::default();
                    }
                    if flat(ui, "Undo edits").clicked() {
                        *pending = entry.levels;
                    }
                });
            });
            ui.label(note(concat!(
                "Adjust every app on this display relative to its ",
                "original colour curve. Move this window to that ",
                "display to judge the preview."
            )));
            steps(ui);
            slider(ui, "Brightness", &mut pending.brightness, -15..=15, "%");
            slider(ui, "Contrast", &mut pending.contrast, -20..=20, "%");
            ui.add_space(6.);
            rule(ui);
            ui.add_space(6.);
            let mut all = pending.gamma.iter().sum::<i32>() / 3;
            let label = if pending.gamma == [all; 3] {
                "RGB gamma"
            } else {
                "RGB average"
            };
            if slider(ui, label, &mut all, 75..=130, "%") {
                pending.gamma = [all; 3];
            }
            for (name, value) in ["Red gamma", "Green gamma", "Blue gamma"]
                .into_iter()
                .zip(&mut pending.gamma)
            {
                slider(ui, name, value, 75..=130, "%");
            }
            if before != *pending {
                *message = None;
            }
            ui.add_space(8.);
            ui.label(note(concat!(
                "Changing RGB gamma sets all three channels together. ",
                "Choose Original curve and preview to restore the ",
                "starting values while VectorPanel is running."
            )));
            ui.label(note(concat!(
                "Windows, games and colour management tools may reset ",
                "these values. This adjustment does not edit your ",
                "colour profile."
            )));
            ui.add_space(7.);
            ui.horizontal(|ui| {
                ui.label(note("Reverts after 15 seconds unless confirmed."));
                right(ui, |ui| {
                    preview = ui
                        .add_enabled_ui(*pending != entry.levels, |ui| {
                            primary(ui, "Preview colours")
                        })
                        .inner
                        .clicked();
                });
            });
        });
        preview.then(|| Preview::calibration(entry.clone(), *pending))
    }
}

pub(super) fn steps(ui: &mut Ui) {
    ui.add_space(7.);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.), Sense::hover());
    let values = [
        0, 4, 8, 12, 16, 24, 32, 48, 64, 96, 128, 160, 192, 208, 224, 232, 240, 244, 248, 252, 255,
    ];
    let pitch = rect.width() / values.len() as f32;
    for (i, v) in values.into_iter().enumerate() {
        let left = rect.left() + i as f32 * pitch;
        let step = Rect::from_min_max(pos2(left, rect.top()), pos2(left + pitch, rect.bottom()));
        ui.painter().rect_filled(step, 0., Color32::from_gray(v));
    }
    ui.add_space(7.);
}
