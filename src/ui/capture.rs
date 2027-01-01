//! User-initiated capture and shared controls for the app and overlay.
use super::{App, theme::*};
use crate::capture::{Event, Mode, Options, Session, check_ffmpeg};
use crate::widgets::*;
use std::{path::Path, process::Command, time::Duration};

#[derive(Clone, Debug, PartialEq)]
struct Game {
    path: String,
    pid: u32,
    handle: isize,
}

impl Game {
    fn matches(&self, target: &crate::capture::window::Target) -> bool {
        target.pid() == self.pid
            && target.hwnd().0 as isize == self.handle
            // Rebind a manual pick when following starts, even for the same
            // window. Its original, exact-title selection must stay strict.
            && target.follow_path() == Some(&self.path)
            && !target.closed()
    }
}

type WindowJob = std::thread::JoinHandle<anyhow::Result<crate::capture::window::Target>>;

#[derive(Default)]
struct Follow {
    pending: Option<(Game, WindowJob)>,
    failed: Option<Game>,
    tried: Option<Game>,
    automatic: bool,
    mic_included: bool,
}

#[derive(Default, Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Tab {
    #[default]
    Video,
    Audio,
    Filters,
    Camera,
    Gallery,
    Highlights,
    Shortcuts,
}

impl Tab {
    const ALL: [Self; 7] = [
        Self::Video,
        Self::Audio,
        Self::Filters,
        Self::Camera,
        Self::Gallery,
        Self::Highlights,
        Self::Shortcuts,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Video => "Recording",
            Self::Audio => "Audio",
            Self::Filters => "Game filters",
            Self::Camera => "Game cameras",
            Self::Gallery => "Gallery",
            Self::Highlights => "Highlights",
            Self::Shortcuts => "Shortcuts",
        }
    }

    #[cfg(feature = "ui-smoke-test")]
    pub(super) fn next(&mut self) -> bool {
        let Some(next) = Self::ALL.windows(2).find(|pair| pair[0] == *self) else {
            return false;
        };
        *self = next[1];
        true
    }
}

pub(super) struct State {
    pub(super) options: Options,
    encoder_check: super::encoder_check::State,
    session: Option<Session>,
    follow: Follow,
    stop_key: bool,
    save_key: bool,
    running: bool,
    changing: bool,
    gpu_window: bool,
    stopping: bool,
    saving: bool,
    error: Option<String>,
    saved: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            options: Options::load(),
            encoder_check: Default::default(),
            session: None,
            follow: Default::default(),
            stop_key: false,
            save_key: false,
            running: false,
            changing: false,
            gpu_window: false,
            stopping: false,
            saving: false,
            error: None,
            saved: None,
        }
    }
}

impl State {
    pub(super) fn following(&self) -> bool {
        self.options.follow_games && self.options.window_only
    }

    pub(super) fn follow_paths(&self) -> Vec<String> {
        if self.following() {
            self.options.profiles.keys().cloned().collect()
        } else {
            Vec::new()
        }
    }

    pub(super) fn follow_game(
        &mut self,
        ctx: &Context,
        game: Option<(&Path, u32, isize)>,
        allowed_to_start: bool,
    ) {
        if !self.following() || !allowed_to_start || cfg!(any(test, feature = "ui-smoke-test")) {
            return;
        }
        if self.session.is_none() && self.options.window.as_ref().is_some_and(|w| w.closed()) {
            self.options.set_window(None);
            self.follow.tried = None;
        }
        let Some((path, pid, handle)) = game else {
            self.follow.failed = None;
            return;
        };
        let Some(path) = path.to_str().and_then(crate::running::key) else {
            return;
        };
        let game = Game { path, pid, handle };
        let bound = self
            .options
            .window
            .as_ref()
            .is_some_and(|target| game.matches(target));
        if self.session.is_some() {
            // A manual recording or replay always stays on its pinned window.
            // Finish a pending save before changing automatic replay sources.
            if !bound
                && self.follow.automatic
                && self.mode() == Some(Mode::Replay)
                && !self.changing
                && !self.saving
            {
                self.follow.tried = None;
                self.stop();
            }
            return;
        }
        if !bound {
            self.options.set_window(None);
            if self.follow.failed.as_ref() == Some(&game) {
                return;
            }
            self.follow.failed = None;
            if let Some((_, job)) = &self.follow.pending {
                if !job.is_finished() {
                    return;
                }
                let Some((request, job)) = self.follow.pending.take() else {
                    return;
                };
                if request != game {
                    return;
                }
                match job
                    .join()
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("Window selection failed.")))
                {
                    Ok(target) if game.matches(&target) && target.check().is_ok() => {
                        self.options.set_window(Some(target));
                        self.error = None;
                    }
                    result => {
                        self.error = Some(result.err().map_or_else(
                            || "Game window changed during selection.".to_owned(),
                            |e| format!("Cannot follow this game. {e:#}"),
                        ));
                        self.follow.failed = Some(game);
                        return;
                    }
                }
            } else {
                let source = game.clone();
                let ctx = ctx.clone();
                let job = std::thread::Builder::new()
                    .name("select-game".into())
                    .spawn(move || {
                        let result = crate::capture::window::Choice::for_game(
                            &source.path,
                            source.pid,
                            source.handle,
                        )
                        .and_then(crate::capture::window::Choice::select);
                        ctx.request_repaint();
                        result
                    });
                match job {
                    Ok(job) => self.follow.pending = Some((game, job)),
                    Err(e) => {
                        self.error = Some(format!("Could not select the game window. {e}"));
                        self.follow.failed = Some(game);
                    }
                }
                return;
            }
        }
        if self.follow.tried.as_ref() == Some(&game) || !self.configured() {
            return;
        }
        if let Some(profile) = self.options.profiles.get(&game.path).copied()
            && profile.replay
        {
            // A manual stop or encoder error should stay stopped.
            self.follow.tried = Some(game);
            if let Err(e) = self.launch(Mode::Replay, Some(profile.replay_mic)) {
                self.error = Some(e);
            }
        }
    }

    pub(super) fn mode(&self) -> Option<Mode> {
        self.session.as_ref().map(|session| session.mode)
    }
    pub(super) fn ready_to_save(&self) -> bool {
        self.mode().is_some_and(Mode::replaying)
            && self.running
            && !self.saving
            && !self.stopping
            && !self.changing
    }
    pub(super) fn elapsed(&self) -> Option<String> {
        self.session.as_ref().map(|s| clock(s.started.elapsed()))
    }

    pub(super) fn mic_enabled(&self) -> bool {
        self.options.mic.enabled && (!self.follow.automatic || self.follow.mic_included)
    }
    pub(super) fn mic_muted(&self) -> bool {
        self.session.as_ref().is_some_and(Session::mic_muted)
    }

    pub(super) fn mic_status(&self) -> String {
        if !self.mic_enabled() {
            "Mic off".into()
        } else if self.mic_muted() {
            "Mic muted".into()
        } else if let Some(key) = self.options.mic.hold_key() {
            format!("Hold {key} to talk")
        } else if self.session.is_some() {
            "Mic live".into()
        } else {
            "Mic enabled".into()
        }
    }

    pub(super) fn toggle_mic(&self) {
        if self.mic_enabled()
            && let Some(session) = &self.session
        {
            session.set_mic_muted(!session.mic_muted());
        }
    }

    pub(super) fn persist(&mut self) {
        self.options.update_profile();
        if !self.following() {
            self.follow = Follow::default();
        } else if !self
            .options
            .selected_game()
            .and_then(|key| self.options.profiles.get(key))
            .is_some_and(|p| p.replay)
        {
            self.follow.tried = None;
        }
        if !cfg!(feature = "ui-smoke-test") {
            self.error = self
                .options
                .persist()
                .err()
                .map(|e| format!("Cannot save capture settings. {e:#}"));
        }
    }
    pub(super) fn configured(&self) -> bool {
        self.options.ffmpeg.is_some()
    }
    pub(super) fn status(&self) -> Option<&str> {
        self.error.as_deref().or(self.saved.as_deref())
    }

    pub(super) fn can_toggle(&self) -> bool {
        self.session.is_none() || (self.running && !self.changing && !self.stopping)
    }

    pub(super) fn start(&mut self, mode: Mode) -> Result<(), String> {
        if let Some(current) = self.mode() {
            if current == Mode::Both || current == mode {
                return Err("This capture mode is already running.".into());
            }
            return self.change(Mode::Both);
        }
        self.launch(mode, None)
    }

    pub(super) fn toggle(&mut self, feature: Mode) -> Result<(), String> {
        if !self.can_toggle() {
            return Err("Wait for the current capture action to finish.".into());
        }
        let Some(current) = self.mode() else {
            return self.start(feature);
        };
        if let Some(next) = current.toggled(feature) {
            self.change(next)
        } else {
            self.stop();
            Ok(())
        }
    }

    fn change(&mut self, next: Mode) -> Result<(), String> {
        if !self.can_toggle() || (self.saving && !next.replaying()) {
            return Err("Wait for the current capture action to finish.".into());
        }
        self.session
            .as_ref()
            .ok_or("Capture stopped.")?
            .change(next)
            .map_err(|e| format!("{e:#}"))?;
        self.changing = true;
        self.error = None;
        Ok(())
    }

    fn launch(&mut self, mode: Mode, automatic_mic: Option<bool>) -> Result<(), String> {
        if self.session.is_some() {
            return Err("Stop the current capture first.".into());
        }
        if cfg!(feature = "ui-smoke-test") || !self.configured() {
            return Err("Choose FFmpeg on the Capture page first.".into());
        }
        self.error = None;
        self.saved = None;
        self.running = false;
        self.changing = false;
        self.gpu_window = false;
        self.stopping = false;
        self.saving = false;
        let mut options = self.options.clone();
        if let Some(mic) = automatic_mic {
            options.mic.enabled &= mic;
        }
        let session = Session::start(options, mode).map_err(|e| format!("{e:#}"))?;
        self.follow.automatic = automatic_mic.is_some();
        self.follow.mic_included = automatic_mic.unwrap_or(false);
        self.session = Some(session);
        if self.following()
            && let Some(target) = self.options.window.as_ref()
            && let Some(path) = target.image()
        {
            self.follow.tried = Some(Game {
                path: path.to_owned(),
                pid: target.pid(),
                handle: target.hwnd().0 as isize,
            });
        }
        Ok(())
    }
    pub(super) fn stop(&mut self) {
        if let Some(session) = &self.session
            && !self.stopping
        {
            self.stopping = true;
            session.stop();
        }
    }
    pub(super) fn save_replay(&mut self) -> Result<(), String> {
        if !self.ready_to_save() {
            return Err("Wait until instant replay is ready.".into());
        }
        if let Some(session) = &self.session {
            session.save();
            self.saving = true;
        }
        Ok(())
    }
}

impl App {
    pub(super) fn capture_active(&self) -> bool {
        self.capture.session.is_some()
    }

    pub(super) fn capture_label(&self) -> Option<&'static str> {
        let session = self.capture.session.as_ref()?;
        Some(if self.capture.stopping {
            "Stopping capture"
        } else if self.capture.saving {
            "Saving replay"
        } else if !self.capture.running {
            "Starting capture"
        } else if session.mode == Mode::Both {
            "Record + replay"
        } else if session.mode == Mode::Record {
            "Recording"
        } else {
            "Replay on"
        })
    }

    pub(super) fn capture_tick(&mut self, ctx: &Context) {
        let state = &mut self.capture;
        let Some(session) = &mut state.session else {
            return;
        };
        ctx.request_repaint_after(Duration::from_millis(200));
        // Read events after the join check so the last saved file cannot be missed.
        let finished = session.finished();
        for event in session.events.try_iter() {
            match event {
                Event::Running {
                    stop_key,
                    save_key,
                    gpu_window,
                } => {
                    state.running = true;
                    state.gpu_window = gpu_window;
                    state.stop_key = stop_key;
                    state.save_key = save_key;
                    self.overlay.game_notice(match session.mode {
                        Mode::Both => "Recording and instant replay started",
                        Mode::Record => "Recording started",
                        Mode::Replay => "Instant replay started",
                    });
                }
                Event::Changed { mode, save_key } => {
                    if mode.recording() != session.mode.recording() {
                        session.started = std::time::Instant::now();
                    }
                    session.mode = mode;
                    state.changing = false;
                    state.save_key = save_key;
                    self.overlay.game_notice(match mode {
                        Mode::Both => "Recording and instant replay on",
                        Mode::Record => "Replay off. Recording continues.",
                        Mode::Replay => "Saving recording. Replay stays on.",
                    });
                }
                Event::ChangeFailed(error) => {
                    state.changing = false;
                    self.overlay
                        .game_notice("Capture unchanged. Check Capture in VectorPanel.");
                    state.error = Some(error);
                }
                Event::Stopping => {
                    state.stopping = true;
                    self.overlay.game_notice("Stopping capture");
                }
                Event::Saving => {
                    self.overlay.game_notice("Saving replay");
                    state.saving = true;
                    state.error = None;
                }
                Event::Saved { path, replay } => {
                    self.overlay.game_notice("Video saved to Gallery");
                    if replay {
                        state.saving = false;
                    }
                    self.gallery.capture_saved();
                    state.error = None;
                    state.saved = Some(format!("Saved {}", path.display()));
                    self.background.notify(
                        "Capture saved",
                        &path.display().to_string(),
                        crate::tray::Action::Capture,
                    );
                }
                Event::SaveFailed(error) => {
                    self.overlay
                        .game_notice("Replay save failed. Check Capture in VectorPanel.");
                    state.saving = false;
                    self.background.notify(
                        "Couldn't save replay",
                        &error,
                        crate::tray::Action::Capture,
                    );
                    state.error = Some(error);
                }
                Event::StorageWarning(warning) => {
                    self.overlay
                        .game_notice("Video saved. Check storage in Capture.");
                    self.background
                        .notify("Video storage", &warning, crate::tray::Action::Capture);
                    state.error = Some(warning);
                }
            }
        }
        if let Some(result) = finished {
            state.session = None;
            state.follow.automatic = false;
            if let Err(e) = result {
                self.overlay
                    .game_notice("Capture stopped. Check Capture in VectorPanel.");
                self.background.notify(
                    "Capture stopped",
                    &format!("{e:#}"),
                    crate::tray::Action::Capture,
                );
                state.error = Some(format!("{e:#}"));
            }
        }
    }

    pub(super) fn capture_page(&mut self, ui: &mut Ui) {
        let opts = &self.capture.options;
        let summary = format!(
            "{}  ·  {}  ·  {} FPS  ·  {}",
            if opts.window_only {
                "Game window"
            } else {
                opts.display_label()
            },
            opts.codec_label(),
            opts.fps,
            self.capture.mic_status()
        );
        title(ui, "Capture", &summary, |ui| {
            if let Some(text) = self.capture_label() {
                badge(ui, text, Tone::Warning);
            }
            if regular(ui, "Open folder").clicked() {
                self.capture.error = open_folder(&self.capture.options.folder)
                    .err()
                    .map(|e| format!("{e:#}"));
            }
            if regular(ui, "Open overlay").clicked() {
                self.overlay.toggle();
            }
        });
        ui.horizontal_wrapped(|ui| {
            for tab in Tab::ALL {
                if segment(ui, tab.name(), self.capture_tab == tab).clicked() {
                    self.capture_tab = tab;
                }
            }
        });
        ui.add_space(10.);
        match self.capture_tab {
            Tab::Video => self.recording_page(ui),
            Tab::Audio => scroll(ui, "audio-inputs", |ui| {
                if self.capture_active() {
                    ui.horizontal_wrapped(|ui| {
                        if self.capture.mic_enabled() {
                            mute_button(ui, &self.capture);
                        }
                        ui.label(note("Stop capture to change audio sources."));
                    });
                }
                if let Some(error) = &self.capture.error {
                    status(ui, error, Tone::Error);
                }
                section(ui, |ui| {
                    let changed = ui
                        .add_enabled_ui(!self.capture_active(), |ui| {
                            super::audio_options::show(ui, &mut self.capture.options)
                        })
                        .inner;
                    if changed {
                        self.capture.persist();
                    }
                });
            }),
            Tab::Gallery if self.overlay.gallery_open() => {
                ui.label(note("The gallery is open in the overlay."));
            }
            Tab::Gallery => self.show_gallery(ui),
            Tab::Camera if self.overlay.camera_open() => {
                ui.label(note("Game cameras are open in the overlay."));
            }
            Tab::Camera => scroll(ui, "game-cameras", |ui| {
                section(ui, |ui| self.replay_camera.show(ui));
            }),
            Tab::Filters => scroll(ui, "game-filters", |ui| self.show_filters(ui)),
            Tab::Highlights => scroll(ui, "highlights", |ui| self.highlights.show(ui)),
            Tab::Shortcuts => scroll(ui, "capture-keys", |ui| self.shortcuts.show(ui)),
        }
    }

    pub(super) fn show_gallery(&mut self, ui: &mut Ui) {
        self.gallery.show(
            ui,
            &self.capture.options.folder,
            self.capture.options.ffmpeg.as_deref(),
        );
    }

    pub(super) fn show_filters(&mut self, ui: &mut Ui) {
        let recording = self.capture_active();
        if self.filters.show(ui, &mut self.capture.options, recording) {
            self.capture.persist();
        }
        if let Some(error) = &self.capture.error {
            status(ui, error, Tone::Error);
        }
    }

    fn recording_page(&mut self, ui: &mut Ui) {
        let state = &mut self.capture;
        let ready = state.ready_to_save();
        let mut start = None;
        let mut stop = false;
        let mut toggle = None;
        let mut save = false;

        let mut changed = false;
        scroll(ui, "capture-body", |ui| {
            ui.spacing_mut().item_spacing.y = 12.;
            section(ui, |ui| {
                if let Some(session) = &state.session {
                    let elapsed = clock(session.started.elapsed());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(heading(
                            format!(
                                "{}  ·  {elapsed}",
                                match session.mode {
                                    Mode::Record => "Recording",
                                    Mode::Replay => "Instant replay",
                                    Mode::Both => "Recording + replay",
                                },
                            ),
                            19.,
                        ));
                        right(ui, |ui| {
                            ui.add_enabled_ui(!state.stopping, |ui| {
                                if state.mic_enabled() {
                                    mute_button(ui, state);
                                }
                                if regular(
                                    ui,
                                    if session.mode == Mode::Both {
                                        "Stop both"
                                    } else {
                                        "Stop"
                                    },
                                )
                                .clicked()
                                {
                                    stop = true;
                                }
                                if session.mode.replaying()
                                    && ui
                                        .add_enabled_ui(ready, |ui| primary(ui, "Save replay"))
                                        .inner
                                        .clicked()
                                {
                                    save = true;
                                }
                            });
                        });
                    });
                    if state.running {
                        ui.add_enabled_ui(state.can_toggle(), |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if session.mode.replaying()
                                    && regular(
                                        ui,
                                        if session.mode.recording() {
                                            "Stop recording"
                                        } else {
                                            "Start recording"
                                        },
                                    )
                                    .clicked()
                                {
                                    toggle = Some(Mode::Record);
                                }
                                if session.mode.recording()
                                    && regular(
                                        ui,
                                        if session.mode.replaying() {
                                            "Turn off replay"
                                        } else {
                                            "Turn on replay"
                                        },
                                    )
                                    .clicked()
                                {
                                    toggle = Some(Mode::Replay);
                                }
                            });
                        });
                        let mut keys = Vec::new();
                        if session.mode.replaying() {
                            keys.push(if state.save_key {
                                "Save replay with Ctrl+Shift+F8"
                            } else {
                                "Save shortcut unavailable"
                            });
                        }
                        keys.push(if state.stop_key {
                            "Stop with Ctrl+Shift+F9"
                        } else {
                            "Stop shortcut unavailable"
                        });
                        ui.label(note(keys.join("  ·  ")));
                    }
                    ui.label(note(if state.gpu_window {
                        "GPU window capture · NVENC. Keep the selected window visible. Resizing keeps the original video dimensions."
                    } else if state.options.window_only {
                        "Only the selected window is being captured. Keep it open at its original size."
                    } else {
                        "Your entire selected display is being captured, including while VectorPanel is in the tray."
                    }));
                } else {
                    changed |= super::video_options::source(ui, &mut state.options);
                    let window = state.options.window_only;
                    if !window {
                        ui.label(note("Recording, replay and screenshots include everything on this display, including notifications."));
                    }
                    rule(ui);
                    ui.horizontal_wrapped(|ui| {
                        ui.add_enabled_ui(
                            state.options.ffmpeg.is_some()
                                && (!window || state.options.window.is_some())
                                && !cfg!(feature = "ui-smoke-test"),
                            |ui| {
                                if primary(ui, "Start recording").clicked() {
                                    start = Some(Mode::Record);
                                }
                                if regular(ui, "Start instant replay").clicked() {
                                    start = Some(Mode::Replay);
                                }
                                if regular(ui, "Start both").clicked() {
                                    start = Some(Mode::Both);
                                }
                            },
                        );
                        if state.options.ffmpeg.is_none() {
                            ui.label(note("Choose FFmpeg below to begin."));
                        } else if window && state.options.window.is_none() {
                            ui.label(note("Choose a window above to begin."));
                        }
                    });
                }
            });
            ui.label(note("Recording and replay share one encoder and audio mix. Switching modes uses whole seconds. Keep room for a second copy of the recording while it saves."));
            if let Some(error) = &state.error {
                status(ui, error, Tone::Error);
            }
            if let Some(saved) = &state.saved {
                status(ui, saved, Tone::Success);
            }
            ui.add_enabled_ui(state.session.is_none(), |ui| {
                capture_settings(
                    ui,
                    &mut state.options,
                    &mut changed,
                    &mut state.error,
                    &mut state.encoder_check,
                );
            });
        });
        if changed {
            state.persist();
        }
        if let Some(mode) = start {
            if let Err(error) = state.start(mode) {
                state.error = Some(error);
            }
            ui.ctx().request_repaint();
        } else if let Some(mode) = toggle {
            if let Err(error) = state.toggle(mode) {
                state.error = Some(error);
            }
        } else if stop {
            state.stop();
        } else if save && let Err(error) = state.save_replay() {
            state.error = Some(error);
        }
    }
}

fn clock(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

fn mute_button(ui: &mut Ui, state: &State) {
    if regular(
        ui,
        if state.mic_muted() {
            "Unmute mic"
        } else {
            "Mute mic"
        },
    )
    .clicked()
    {
        state.toggle_mic();
    }
}

fn section(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    card(ui)
        .inner_margin(Margin::symmetric(20, if compact(ui) { 12 } else { 16 }))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 7.;
            body(ui);
        });
}
fn path_label(ui: &mut Ui, path: &Path) {
    let path = path.display().to_string();
    ui.add(Label::new(note(&path)).truncate())
        .on_hover_text(path);
}
fn open_folder(dir: &Path) -> anyhow::Result<()> {
    crate::capture::check_folder(dir)?;
    std::fs::create_dir_all(dir)?;
    Command::new("explorer.exe").arg(dir).spawn()?;
    Ok(())
}

fn capture_settings(
    ui: &mut Ui,
    options: &mut Options,
    changed: &mut bool,
    error: &mut Option<String>,
    check: &mut super::encoder_check::State,
) {
    section(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(heading("FFmpeg", 17.));
            right(ui, |ui| {
                if regular(ui, "Choose FFmpeg…").clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_title("Choose a trusted FFmpeg executable")
                        .add_filter("FFmpeg", &["exe"])
                        .pick_file()
                {
                    match check_ffmpeg(&path) {
                        Ok(()) => {
                            options.ffmpeg = Some(path);
                            *changed = true;
                        }
                        Err(e) => *error = Some(format!("{e:#}")),
                    }
                }
                if options.ffmpeg.is_some() && flat(ui, "Forget").clicked() {
                    options.ffmpeg = None;
                    options.ignore_bundled_encoder = true;
                    *changed = true;
                }
            });
        });
        if let Some(file) = &options.ffmpeg {
            path_label(ui, file);
        } else {
            if option_env!("VECTOR_PANEL_FFMPEG_SHA256").is_some()
                && regular(ui, "Use bundled FFmpeg").clicked()
            {
                if let Some(path) = crate::capture::bundled_encoder() {
                    options.ffmpeg = Some(path);
                    options.ignore_bundled_encoder = false;
                    *changed = true;
                } else {
                    *error =
                        Some("The bundled encoder is missing or does not match this build.".into());
                }
            }
            ui.label(note(
                "Choose a trusted ffmpeg.exe for recording, instant replay and clip exports.",
            ));
            ui.hyperlink_to(
                "FFmpeg for Windows  ↗",
                "https://ffmpeg.org/download.html#build-windows",
            );
        }
        *changed |= check.show(ui, options);
        rule(ui);
        ui.horizontal(|ui| {
            ui.label(heading("Captures and replay buffer", 17.));
            right(ui, |ui| {
                if regular(ui, "Choose folder…").clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_title("Choose a local video folder")
                        .pick_folder()
                {
                    match crate::capture::check_folder(&path) {
                        Ok(()) => {
                            options.folder = path;
                            *changed = true;
                        }
                        Err(e) => *error = Some(format!("{e:#}")),
                    }
                }
            });
        });
        path_label(ui, &options.folder);
        *changed |= toggle(ui, &mut options.game_folders, "Organise captures by game").changed();
        let mut limited = options.limit_gib > 0;
        if toggle(ui, &mut limited, "Limit saved video storage").changed() {
            options.limit_gib = if limited { 50 } else { 0 };
            options.cleanup = false;
            *changed = true;
        }
        if limited {
            *changed |= slider(ui, "Video budget", &mut options.limit_gib, 1..=2048, " GiB");
            *changed |= toggle(
                ui,
                &mut options.cleanup,
                "Delete oldest videos automatically",
            )
            .changed();
            ui.label(note("Counts recordings and replays saved here with this limit enabled. Temporary buffers need additional space."));
            ui.label(note(if options.cleanup {
                "Permanently removes the oldest managed videos when space is needed. Favourites and edited files are protected."
            } else {
                "At the limit, recording stops and new replay saves are blocked."
            }));
        }
    });
    *changed |= super::video_options::show(ui, options);
}
