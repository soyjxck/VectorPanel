//! Query live NGX feedback independently of the saved profile. Either source
//! can be absent, and a profile must never populate a live field.
pub(super) mod live;
use super::*;
use crate::{
    performance::{frames::Game, ngx},
    profiles::{self, Group, Snapshot},
};
use std::thread::{self, JoinHandle};

pub(super) struct Panel {
    pub(super) follow: bool,
    pub(super) foreground: Option<Game>,
    monitor: Option<ngx::Monitor>,
    start_error: Option<String>,
    worker: Option<JoinHandle<anyhow::Result<Snapshot>>>,
    loaded: Option<Snapshot>,
    error: Option<String>,
    defaults: bool,
    picker: Picker,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            follow: true,
            foreground: None,
            monitor: None,
            start_error: None,
            worker: None,
            loaded: None,
            error: None,
            defaults: false,
            picker: Picker::default(),
        }
    }
}

impl Panel {
    fn read(&mut self, exe: String) {
        self.loaded = None;
        self.error = None;
        match thread::Builder::new()
            .name("dlss-profile".into())
            .spawn(move || profiles::read(Some(&exe)))
        {
            Ok(job) => self.worker = Some(job),
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    fn poll(&mut self, ui: &Ui) {
        let Some(job) = self.worker.take() else {
            return;
        };
        if !job.is_finished() {
            self.worker = Some(job);
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            return;
        }
        match job.join() {
            Ok(Ok(profile)) => self.loaded = Some(profile),
            Ok(Err(e)) => self.error = Some(format!("{e:#}")),
            Err(_) => self.error = Some("The driver profile reader stopped.".into()),
        }
    }

    fn buttons(&mut self, ui: &mut Ui, selected: Option<&Game>, foreground: Option<&Path>) {
        if let Some(game) = selected
            && regular(ui, "Read selected game")
                .on_hover_text(&game.name)
                .clicked()
        {
            if let Some(path) = game.image_path() {
                self.read(path);
            } else {
                self.loaded = None;
                self.error = Some("This process is unavailable. Refresh the game list.".into());
            }
        }
        if let Some(path) = foreground.and_then(Path::to_str)
            && regular(ui, "Read foreground game")
                .on_hover_text(path)
                .clicked()
        {
            self.read(path.to_owned());
        }
        if flat(ui, "Choose game…").clicked() {
            self.picker.open(ui.ctx(), || {
                rfd::FileDialog::new()
                    .set_title("Read DLSS driver settings")
                    .add_filter("Windows program", &["exe"])
                    .pick_file()
            });
        }
        if let Some(path) = self.loaded.as_ref().and_then(|s| s.exe.as_ref())
            && flat(ui, "Refresh").clicked()
        {
            self.read(path.clone());
        }
    }

    fn rows(&mut self, ui: &mut Ui) {
        let Some(snapshot) = &self.loaded else { return };
        let path = snapshot.exe.as_deref().unwrap_or_default();
        ui.add(Label::new(note(path)).truncate())
            .on_hover_text(path);
        ui.checkbox(&mut self.defaults, "Include inherited and default values");
        let mut shown = 0;
        for s in &snapshot.settings {
            let Some(spec) = profiles::spec(s.id) else {
                continue;
            };
            if spec.group != Group::Dlss || spec.hidden || !self.defaults && !s.overridden {
                continue;
            }
            shown += 1;
            let source = if s.overridden {
                "Program override"
            } else {
                "Inherited or default"
            };
            let value = crate::ui::editor::current_text(spec, s);
            ui.horizontal_wrapped(|ui| {
                ui.label(note(spec.name));
                ui.label(value).on_hover_text(source);
            });
        }
        if shown == 0 {
            ui.label(note(if self.defaults {
                "This driver exposes no DLSS settings for this selection."
            } else {
                "No program overrides were reported."
            }));
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, game: &game::Panel, foreground: Option<&Path>) {
        card(ui)
            .inner_margin(Margin::symmetric(18, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.live(ui, game);
                ui.collapsing("Saved DLSS driver settings", |ui| {
                    ui.label(note("Read the configured profile separately. A game may use different settings."));
                    if let Some(path) = self.picker.take() {
                        self.read(path.display().to_string());
                    }
                    let idle = self.worker.is_none() && !self.picker.busy();
                    ui.add_enabled_ui(idle, |ui| {
                        ui.horizontal_wrapped(|ui| self.buttons(ui, game.selected_game(), foreground));
                    });
                    self.poll(ui);
                    if self.worker.is_some() {
                        ui.spinner();
                    }
                    if let Some(error) = &self.error {
                        status(ui, error, Tone::Error)
                    }
                    self.rows(ui);
                });
            });
    }
}
