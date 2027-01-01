use super::{editor::Editor, theme::*};
use crate::widgets::*;
use crate::{
    backups::{self, Backup},
    updater::data_dir,
};

#[derive(Default)]
pub struct History {
    items: Vec<Backup>,
    notice: Option<(String, Tone)>,
}

impl History {
    pub fn refresh(&mut self) {
        self.notice = None;
        match data_dir().and_then(|path| backups::list(&path.join("backups"))) {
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
    pub fn show(&mut self, ui: &mut Ui, editor: &mut Editor) -> bool {
        let mut restored = false;
        title(ui, "Backups", "", |ui| {
            if regular(ui, "Refresh").clicked() {
                self.refresh();
            }
            if !self.items.is_empty()
                && regular(ui, "Open folder").clicked()
                && let Ok(path) = data_dir()
            {
                let _ = std::process::Command::new("explorer.exe")
                    .arg(path.join("backups"))
                    .spawn();
            }
        });
        if !editor.changes.is_empty() {
            status(
                ui,
                "Apply or discard pending 3D settings before restoring a backup.",
                Tone::Warning,
            );
        }
        if let Some((msg, c)) = &self.notice {
            status(ui, msg, *c);
        }
        if self.items.is_empty() {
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
            return false;
        }
        scroll(ui, "history", |ui| {
            ui.spacing_mut().item_spacing.y = 12.;
            for item in &self.items {
                card(ui).inner_margin(Margin::symmetric(18, 14)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 4.;
                    ui.horizontal(|ui| {
                        let global = !item.snapshot.named && item.snapshot.exe.is_none();
                        let glyph = if global { "\u{e9e9}" } else { "\u{e7fc}" };
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.), Sense::hover());
                        ui.painter().circle_filled(rect.center(), 22., palette(ui).tile);
                        ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, symbols(19.), palette(ui).dim);
                        ui.add_space(3.);
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width() - 262., 46.),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_max_width(ui.available_width());
                                let title = if global { "Global settings" } else { item.snapshot.profile.as_str() };
                                ui.add(Label::new(heading(title, 16.)).truncate())
                                    .on_hover_text(item.snapshot.exe.as_deref().unwrap_or(title));
                                ui.label(note(format!("{}   ·   Driver {}", item.stamp, item.driver)));
                            },
                        );
                        right(ui, |ui| {
                            if ui
                                .add_enabled_ui(editor.changes.is_empty(), |ui| {
                                    regular(ui, "Review restore")
                                })
                                .inner
                                .clicked()
                            {
                                match backups::restore(item) {
                                    Ok((_, changes)) if changes.is_empty() => {
                                        self.notice = Some((
                                            "This profile already matches the selected backup."
                                                .into(),
                                            Tone::Success,
                                        ));
                                    }
                                    Ok((snap, changes)) => {
                                        *editor = Editor {
                                            current: Some(snap),
                                            changes,
                                            review: true,
                                            message: Some(format!(
                                                "Staged backup from {}. Review before applying.",
                                                item.stamp
                                            )),
                                            ..Default::default()
                                        };
                                        restored = true;
                                    }
                                    Err(e) => self.notice = Some((format!("{e:#}"), Tone::Error)),
                                }
                            }
                            badge(ui, if item.automatic { "Automatic" } else { "Manual" }, Tone::Info);
                        });
                    });
                });
            }
        });
        restored
    }
}
