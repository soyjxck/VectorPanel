use super::{
    editor::{Editor, unavailable},
    job::Job,
    theme::*,
};
use crate::widgets::*;
use crate::{
    backups::{self, Backup, Restore},
    updater::data_dir,
};

#[derive(Default)]
pub struct History {
    items: Vec<Backup>,
    notice: Option<(String, Tone)>,
    folder: bool,
    /// The date of the chosen backup and what it would change.
    restoring: Job<(String, Restore)>,
}

impl History {
    pub fn refresh(&mut self) {
        self.notice = None;
        self.restoring = Job::default();
        let dir = data_dir().map(|path| path.join("backups"));
        self.folder = dir.as_ref().is_ok_and(|path| path.is_dir());
        match dir.and_then(|path| backups::list(&path)) {
            Ok((items, count)) => {
                self.items = items;
                if count > 0 {
                    self.notice = Some((
                        format!("Skipped {count} unreadable backup files."),
                        Tone::Warning,
                    ));
                }
            }
            Err(e) => {
                self.notice = Some((format!("{e:#}"), Tone::Error));
                self.items.clear();
            }
        }
    }
    fn finish(&mut self, ctx: &Context, editor: &mut Editor) -> bool {
        match self.restoring.take(ctx) {
            Some(Ok((_, plan))) if plan.changes.is_empty() => {
                self.notice = Some(if plan.skipped.is_empty() {
                    (
                        "This profile already matches the selected backup.".into(),
                        Tone::Success,
                    )
                } else {
                    (
                        format!("Nothing to restore. {}", unavailable(&plan.skipped)),
                        Tone::Warning,
                    )
                });
                false
            }
            Some(Ok((stamp, plan))) if editor.changes.is_empty() => {
                *editor = Editor::default();
                editor.current = Some(plan.snapshot);
                editor.changes = plan.changes;
                editor.skipped = plan.skipped;
                editor.review = true;
                editor.message = Some(format!(
                    "Staged backup from {stamp}. Review before applying."
                ));
                true
            }
            Some(Err(e)) => {
                self.notice = Some((format!("{e:#}"), Tone::Error));
                false
            }
            _ => false,
        }
    }
    pub fn show(&mut self, ui: &mut Ui, editor: &mut Editor) -> bool {
        let restored = self.finish(ui.ctx(), editor);
        title(ui, "Backups", "", |ui| {
            if regular(ui, "Refresh").clicked() {
                self.refresh();
            }
            if self.folder
                && regular(ui, "Open folder").clicked()
                && let Ok(path) = data_dir()
            {
                let _ = crate::explorer::open(&path.join("backups"));
            }
        });
        ui.label(note(
            "Copies of driver profile settings. Backups of in-game settings are under Game presets, on the page of each game.",
        ));
        // Always one scope, so the list below keeps its scroll position.
        ui.scope(|ui| {
            if !editor.changes.is_empty() {
                status(
                    ui,
                    "Apply or discard pending 3D settings before restoring a backup.",
                    Tone::Warning,
                );
            }
            if self.restoring.busy() {
                status(ui, "Reading the current profile…", Tone::Info);
            } else if let Some((msg, c)) = &self.notice {
                status(ui, msg, *c);
            }
        });
        if self.items.is_empty() {
            if self.notice.is_some() {
                return restored;
            }
            card(ui).inner_margin(28).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(12.);
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(60.), Sense::hover());
                    ui.painter()
                        .circle_filled(rect.center(), 30., palette(ui).tile);
                    ui.painter().text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        '\u{e81c}',
                        symbols(27.),
                        palette(ui).green,
                    );
                    ui.add_space(5.);
                    ui.label(heading("No backups yet", 20.));
                    ui.label(note(
                        "VectorPanel saves a local copy before applying profile changes.",
                    ));
                    ui.label(note("For a manual backup, choose Back up in 3D settings."));
                    ui.add_space(14.);
                });
            });
            return restored;
        }
        let ready = editor.changes.is_empty() && !self.restoring.busy();
        scroll(ui, "history", |ui| {
            ui.spacing_mut().item_spacing.y = 12.;
            for item in &self.items {
                card(ui)
                    .inner_margin(Margin::symmetric(18, 14))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 4.;
                        ui.horizontal(|ui| {
                            let global = !item.snapshot.named && item.snapshot.exe.is_none();
                            let glyph = if global { "\u{e9e9}" } else { "\u{e7fc}" };
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(44.), Sense::hover());
                            ui.painter()
                                .circle_filled(rect.center(), 22., palette(ui).tile);
                            ui.painter().text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                glyph,
                                symbols(19.),
                                palette(ui).dim,
                            );
                            ui.add_space(3.);
                            ui.allocate_ui_with_layout(
                                vec2(ui.available_width() - 262., 46.),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_max_width(ui.available_width());
                                    let title = if global {
                                        "Global settings"
                                    } else {
                                        item.snapshot.profile.as_str()
                                    };
                                    ui.add(Label::new(heading(title, 16.)).truncate())
                                        .on_hover_text(
                                            item.snapshot.exe.as_deref().unwrap_or(title),
                                        );
                                    ui.label(note(format!(
                                        "{}   ·   Driver {}",
                                        item.stamp, item.driver
                                    )));
                                },
                            );
                            right(ui, |ui| {
                                if ui
                                    .add_enabled_ui(ready, |ui| regular(ui, "Review restore"))
                                    .inner
                                    .clicked()
                                {
                                    let item = item.clone();
                                    self.notice = None;
                                    self.restoring = Job::read(move || {
                                        Ok((item.stamp.clone(), backups::restore(&item)?))
                                    });
                                }
                                badge(
                                    ui,
                                    if item.automatic {
                                        "Automatic"
                                    } else {
                                        "Manual"
                                    },
                                    Tone::Info,
                                );
                            });
                        });
                    });
            }
        });
        restored
    }
}
