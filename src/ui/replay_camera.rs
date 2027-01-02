//! Explicit camera controls for supported games. No background watcher.
use super::theme::*;
use crate::widgets::{self, Ui};
use api::{Camera, Command, Reply, Snapshot, Vector};
use std::{thread, time::Duration};

mod api;
mod bethesda;
mod xplane;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Game {
    #[default]
    League,
    XPlane,
    Skyrim,
    Fallout3,
    NewVegas,
}

impl Game {
    fn title(self) -> &'static str {
        match self {
            Self::League => "League of Legends",
            Self::XPlane => "X-Plane 12",
            Self::Skyrim => "Skyrim Special Edition",
            Self::Fallout3 => "Fallout 3",
            Self::NewVegas => "Fallout New Vegas",
        }
    }
}

#[derive(Default)]
pub(super) struct State {
    game: Game,
    flight: xplane::Panel,
    console: bethesda::Panel,
    session: Option<Session>,
    worker: Option<thread::JoinHandle<anyhow::Result<Reply>>>,
    notice: Option<(&'static str, Tone)>,
}

struct Session {
    initial: Camera,
    last: Snapshot,
    draft: Camera,
    shots: [Option<Camera>; 3],
}

impl State {
    fn start(&mut self, command: Command) {
        if self.worker.is_some() {
            return;
        }
        let previous = self.session.as_ref().map(|s| s.last.clone());
        match thread::Builder::new()
            .name("league-replay".into())
            .spawn(move || api::run(previous, command))
        {
            Ok(worker) => {
                self.worker = Some(worker);
                self.notice = None;
            }
            Err(_) => self.notice = Some(("Could not start the replay controls.", Tone::Error)),
        }
    }

    fn poll(&mut self) {
        if self.worker.as_ref().is_some_and(|job| job.is_finished()) {
            let result = self.worker.take().and_then(|job| job.join().ok()?.ok());
            self.finish(result);
        }
    }

    fn finish(&mut self, reply: Option<Reply>) {
        let Some(Reply {
            snapshot,
            warning,
            confirmation,
        }) = reply
        else {
            self.notice = Some((
                if self.session.is_some() {
                    "Couldn’t verify the same replay. Check the game before retrying. Reconnect if you opened another replay."
                } else {
                    "No compatible replay responded. Check the Replay API setting and wait for the replay to load."
                },
                Tone::Error,
            ));
            return;
        };
        let (initial, shots) = self.session.take().map_or_else(
            || (snapshot.camera.clone(), Default::default()),
            |s| (s.initial, s.shots),
        );
        self.session = Some(Session {
            initial,
            shots,
            draft: snapshot.camera.clone(),
            last: snapshot,
        });
        self.notice = Some(match warning {
            Some(message) => (message, Tone::Warning),
            None => (confirmation, Tone::Success),
        });
    }

    /// Every frame, so a preset is written even after leaving the page.
    pub(super) fn finish_dialog(&mut self) {
        self.console.finish_dialog(self.game);
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        self.poll();
        let old = self.game;
        ui.add_enabled_ui(self.worker.is_none() && !self.flight.busy(), |ui| {
            widgets::ComboBox::from_id_salt("camera-game")
                .selected_text(self.game.title())
                .width(ui.available_width().min(344.))
                .show_ui(ui, |ui| {
                    for game in [
                        Game::League,
                        Game::XPlane,
                        Game::Skyrim,
                        Game::Fallout3,
                        Game::NewVegas,
                    ] {
                        ui.selectable_value(&mut self.game, game, game.title());
                    }
                });
        });
        if old != self.game {
            self.console = Default::default();
        }
        match self.game {
            Game::League => self.league(ui),
            Game::XPlane => self.flight.show(ui),
            game => self.console.show(ui, game),
        }
    }

    fn league(&mut self, ui: &mut Ui) {
        ui.label(heading("Replay camera", 18.));
        let busy = self.worker.is_some();
        if busy {
            ui.label(note("Contacting the local replay…"));
        } else if let Some((message, tone)) = self.notice {
            status(ui, message, tone);
        }
        ui.add_enabled_ui(!busy, |ui| {
            if let Some(session) = &mut self.session {
                let command = session.controls(ui);
                ui.add_space(4.);
                rule(ui);
                ui.label(note("Restore before disconnecting if you want the starting view back. Disconnect forgets this camera."));
                if flat(ui, "Disconnect").clicked() {
                    self.session = None;
                    self.notice = None;
                } else if let Some(command) = command {
                    self.start(command);
                }
            } else {
                ui.label(note("In League’s Config\\game.cfg, set EnableReplayApi=1 under [General]. Open a replay or restart the one you’re watching."));
                ui.label(note("Connect reads the current camera and playback from this PC. Changes stay in the replay until you restore them."));
                if primary(ui, "Connect to replay").clicked() {
                    self.start(Command::Connect);
                }
            }
        });
        if self.worker.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(50));
        }
    }
}

impl Session {
    fn controls(&mut self, ui: &mut Ui) -> Option<Command> {
        let mut command = None;
        let playback = &self.last.playback;
        let is_dirty = self.draft != self.last.camera;
        let state = if playback.paused { "Paused" } else { "Playing" };
        ui.label(note(format!(
            "Last read  ·  {state}  ·  {} / {}",
            clock(playback.time),
            clock(playback.length)
        )));
        ui.add_enabled_ui(!is_dirty, |ui| {
            ui.horizontal_wrapped(|ui| {
                if regular(ui, if playback.paused { "Resume" } else { "Pause" }).clicked() {
                    command = Some(Command::Pause(!playback.paused));
                }
                if flat(ui, "Refresh").clicked() {
                    command = Some(Command::Refresh);
                }
            });
        });
        rule(ui);
        ui.label(heading("Camera mode", 14.));
        ui.label(note(format!(
            "Last read  ·  {}",
            self.last.camera.camera_mode
        )));
        ui.horizontal_wrapped(|ui| {
            let fps = self.draft.camera_mode.eq_ignore_ascii_case("fps");
            if segment(ui, "FPS camera", fps).clicked() && !fps {
                self.draft.camera_mode = "fps".into();
            }
            if !self.initial.camera_mode.eq_ignore_ascii_case("fps")
                && segment(
                    ui,
                    "Original mode",
                    self.draft.camera_mode == self.initial.camera_mode,
                )
                .clicked()
            {
                self.draft.camera_mode.clone_from(&self.initial.camera_mode);
            }
        });
        ui.label(note(
            "If the mode won’t switch, choose FPS Camera in the replay and refresh here.",
        ));
        ui.label(heading("Field of view", 14.));
        ui.scope(|ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 96.).clamp(100., 300.);
            ui.add(
                widgets::Slider::new(&mut self.draft.field_of_view, 1.0..=179.0)
                    .clamping(widgets::SliderClamping::Edits)
                    .suffix("°")
                    .max_decimals(1),
            );
        });
        ui.label(heading("Position", 14.));
        vector(ui, &mut self.draft.camera_position, false);
        ui.label(heading("Rotation in degrees", 14.));
        vector(ui, &mut self.draft.camera_rotation, true);
        ui.label(note("Drag an axis or click to type a value."));
        bookmarks(ui, &mut self.draft, &mut self.shots);
        let dirty = self.draft != self.last.camera;
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(dirty, |ui| {
                if primary(ui, "Apply camera").clicked() {
                    command = Some(Command::Apply(self.draft.clone()));
                }
            });
            if dirty && flat(ui, "Discard edits").clicked() {
                self.draft.clone_from(&self.last.camera);
            }
        });
        ui.add_enabled_ui(!dirty, |ui| {
            if regular(ui, "Restore camera").clicked() {
                command = Some(Command::Restore(self.initial.clone()));
            }
        });
        command
    }
}

fn bookmarks<T: Clone>(ui: &mut Ui, draft: &mut T, shots: &mut [Option<T>; 3]) {
    ui.collapsing("Camera bookmarks", |ui| {
        ui.label(note("Recall loads a draft. Apply it to move the camera. Bookmarks last until you disconnect."));
        for (index, slot) in shots.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("View {}",index+1));
                    if regular(ui,if slot.is_some() {"Replace"} else {"Save"}).clicked() {
                        *slot=Some(draft.clone());
                    }
                    if let Some(view)=slot && flat(ui,"Recall").clicked() {
                        draft.clone_from(view);
                    }
                });
            });
        }
    });
}

fn clock(time: f32) -> String {
    let seconds = time.abs() as u32;
    format!(
        "{}{}:{:02}",
        if time < 0. { "−" } else { "" },
        seconds / 60,
        seconds % 60
    )
}

fn vector(ui: &mut Ui, value: &mut Vector, rotation: bool) {
    ui.columns(3, |columns| {
        for (column, (axis, field)) in columns.iter_mut().zip([
            ("X", &mut value.x),
            ("Y", &mut value.y),
            ("Z", &mut value.z),
        ]) {
            // Each axis needs space for a signed coordinate at overlay widths.
            column.spacing_mut().button_padding.x = 2.;
            if column.available_width() < 105. {
                column.style_mut().override_font_id = Some(widgets::FontId::monospace(11.));
            }
            let range = match (rotation, axis) {
                (false, _) => -1_000_000.0..=1_000_000.0,
                (true, "X") => 0.0..=360.0,
                _ => -90.0..=90.0,
            };
            column.add_sized(
                [column.available_width(), 30.],
                widgets::DragValue::new(field)
                    .prefix(format!("{axis} "))
                    .speed(if rotation { 0.25 } else { 10. })
                    .range(range)
                    .clamp_existing_to_range(false)
                    .max_decimals(1),
            );
        }
    });
}
