//! User-initiated capture and shared controls for the app and overlay.
use super::{App, pending::Pending, picker::Picker, theme::*};
use crate::capture::{
    End, Event, Mode, Options, Session, audio, check_ffmpeg, platform::StopKey, recovery::Recovery,
};
use crate::widgets::*;
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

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

/// Waits between restarts. A new session that lasts for `SETTLED` starts over.
const DELAYS: [u64; 5] = [1, 2, 5, 10, 15];
const SETTLED: Duration = Duration::from_secs(30);

/// Another start after the source was interrupted.
#[derive(Debug)]
struct Restart {
    /// `End::Window` waits for the game to have focus, `End::Display` does not.
    source: End,
    mode: Mode,
    // A muted microphone must not come back live.
    muted: bool,
    attempts: usize,
    /// Attempts since a game window was last captured.
    failed: usize,
    /// `None` once the new session has been started.
    at: Option<Instant>,
    announced: bool,
}

enum Next {
    Stop,
    GiveUp,
    Again(Restart),
}

impl Restart {
    /// `ran` tells a capture that had started from a start that failed.
    fn after(previous: Option<Self>, end: Option<End>, ran: bool, mode: Mode, muted: bool) -> Next {
        let source = match (end, &previous) {
            // Only replay starts again in a game, unless it was turned off.
            (Some(End::Window), _) if !mode.replaying() => return Next::Stop,
            (Some(source @ (End::Display | End::Window)), _) => source,
            // Windows may not be ready for the new session yet.
            (None, Some(previous)) => previous.source,
            _ => return Next::Stop,
        };
        let (attempts, failed) = previous.map_or((0, 0), |p| (p.attempts, p.failed));
        // Leaving the game often is no reason to give up.
        let failed = if ran && end == Some(End::Window) {
            0
        } else {
            failed + 1
        };
        if failed > DELAYS.len() {
            return Next::GiveUp;
        }
        let delay = DELAYS[attempts.min(DELAYS.len() - 1)];
        Next::Again(Self {
            source,
            mode,
            muted,
            attempts: attempts + 1,
            failed,
            at: Some(Instant::now() + Duration::from_secs(delay)),
            announced: false,
        })
    }

    fn due(&self) -> bool {
        self.at.is_some_and(|at| at <= Instant::now())
    }
}

/// A path from a file dialog, already checked on the dialog's thread.
enum Picked {
    Ffmpeg(Result<PathBuf, String>),
    Folder(Result<PathBuf, String>),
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
    restart: Option<Restart>,
    restart_stop: Option<StopKey>,
    stop_asked: bool,
    picker: Picker<Picked>,
    pending: Pending,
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
    recovery: Recovery,
}

impl Default for State {
    fn default() -> Self {
        let (options, error) = if cfg!(any(test, feature = "ui-smoke-test")) {
            (Options::default(), None)
        } else {
            Options::load()
        };
        Self {
            options,
            encoder_check: Default::default(),
            session: None,
            restart: None,
            restart_stop: None,
            stop_asked: false,
            picker: Default::default(),
            pending: Default::default(),
            follow: Default::default(),
            stop_key: false,
            save_key: false,
            running: false,
            changing: false,
            gpu_window: false,
            stopping: false,
            saving: false,
            error,
            saved: None,
            recovery: Default::default(),
        }
    }
}

impl Drop for State {
    fn drop(&mut self) {
        if self.pending.flush() {
            self.save_options();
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
        if self.session.is_none()
            && let Some(window) = self.options.window.as_ref().filter(|w| w.closed())
        {
            let handle = window.hwnd().0 as isize;
            self.options.set_window(None);
            // Closing another game changes nothing for the one that was tried.
            if self
                .follow
                .tried
                .as_ref()
                .is_some_and(|g| g.handle == handle)
            {
                self.follow.tried = None;
                if self.restart.take().is_some() {
                    self.error = None;
                }
            }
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
        // A game without automatic replay leaves another game's restart waiting.
        let Some(profile) = self
            .options
            .profiles
            .get(&game.path)
            .copied()
            .filter(|profile| profile.replay)
        else {
            return;
        };
        if self.follow.tried.as_ref() != Some(&game) {
            self.restart = None;
        } else if !self.restart.as_ref().is_some_and(Restart::due) {
            return;
        }
        if !self.configured() {
            return;
        }
        // A manual stop or encoder error should stay stopped.
        self.follow.tried = Some(game);
        let muted = self.mic_muted();
        if let Some(restart) = &mut self.restart {
            restart.at = None;
        }
        if let Err(e) = self.launch(Mode::Replay, Some(profile.replay_mic)) {
            let lost = self
                .options
                .window
                .as_ref()
                .is_some_and(|w| w.check().is_err());
            let end = lost.then_some(End::Window);
            self.interrupted(Mode::Replay, muted, true, end, false, e);
        }
    }

    /// Display capture was interrupted and starts again shortly.
    fn restarting(&self) -> bool {
        self.session.is_none()
            && self
                .restart
                .as_ref()
                .is_some_and(|r| r.source == End::Display)
    }

    fn active(&self) -> bool {
        self.session.is_some() || self.restarting()
    }

    /// Plan another start if the source was only interrupted. Returns a notice
    /// for the game and whether Windows should show the error too.
    fn interrupted(
        &mut self,
        mode: Mode,
        muted: bool,
        automatic: bool,
        end: Option<End>,
        ran: bool,
        error: String,
    ) -> Option<(&'static str, bool)> {
        let end = match end {
            // Only automatic replay returns to a window, and only to an open one.
            Some(End::Window)
                if !automatic || self.options.window.as_ref().is_none_or(|w| w.closed()) =>
            {
                Some(End::Stopped)
            }
            end => end,
        };
        let (error, notice) = match Restart::after(self.restart.take(), end, ran, mode, muted) {
            Next::Stop => (
                error,
                Some(("Capture stopped. Check Capture in VectorPanel.", true)),
            ),
            Next::GiveUp => (
                format!(
                    "Capture keeps stopping, so VectorPanel gave up. Start it again when the source is ready. {error}"
                ),
                Some(("Capture stopped. Check Capture in VectorPanel.", true)),
            ),
            Next::Again(restart) => {
                let first = restart.attempts == 1;
                let result = if restart.source == End::Display {
                    (
                        "Display capture was interrupted. A UAC prompt, the lock screen or a display mode change can cause this. Starting again…",
                        first.then_some(("Capture interrupted. Starting again.", false)),
                    )
                } else if mode.recording() {
                    (
                        "Recording ended because the game window was minimised, resized or hidden. Only instant replay starts again in the game, with an empty buffer.",
                        Some((
                            "Recording ended. Only replay starts again in the game.",
                            true,
                        )),
                    )
                } else {
                    (
                        "Instant replay stopped because the game window was minimised, resized or hidden. It starts again in the game with an empty buffer.",
                        first.then_some(("Replay stopped. It starts again in the game.", true)),
                    )
                };
                self.restart = Some(restart);
                (result.0.to_owned(), result.1)
            }
        };
        self.error = Some(error);
        notice
    }

    /// Start display capture again when it is due. Returns a failed start's notice.
    fn restart_tick(&mut self, ctx: &Context) -> Option<(&'static str, bool)> {
        if !self.restarting() {
            return None;
        }
        let restart = self.restart.as_mut()?;
        let left = restart.at?.saturating_duration_since(Instant::now());
        if !left.is_zero() {
            ctx.request_repaint_after(left);
            return None;
        }
        restart.at = None;
        let (mode, muted) = (restart.mode, restart.muted);
        ctx.request_repaint();
        let error = self.launch(mode, None).err()?;
        self.interrupted(mode, muted, false, None, false, error)
    }

    /// The message for a restarted display capture, once it has proved to run.
    fn restarted(&mut self) -> Option<&'static str> {
        let session = self.session.as_ref().filter(|_| self.running)?;
        let restart = self.restart.as_mut()?;
        let age = session.started.elapsed();
        let message = (restart.source == End::Display
            && !restart.announced
            && age >= Duration::from_secs(3))
        .then_some(match restart.mode {
            Mode::Record => "Recording continues in a new file.",
            Mode::Replay => "Instant replay started again. The earlier buffer was lost.",
            Mode::Both => "Recording continues in a new file. The earlier replay buffer was lost.",
        });
        restart.announced |= message.is_some();
        if age >= SETTLED {
            self.restart = None;
        }
        message
    }

    pub(super) fn mode(&self) -> Option<Mode> {
        self.session
            .as_ref()
            .map(|session| session.mode)
            .or_else(|| {
                self.restart
                    .as_ref()
                    .filter(|_| self.restarting())
                    .map(|restart| restart.mode)
            })
    }
    /// Highlights belong to the current buffer. A restarted session gets a new one.
    pub(super) fn replaying(&self) -> bool {
        !self.stopping && self.session.as_ref().is_some_and(|s| s.mode.replaying())
    }
    pub(super) fn ready_to_save(&self) -> bool {
        self.mode().is_some_and(Mode::replaying)
            && self.running
            && !self.saving
            && !self.stopping
            && !self.changing
    }
    /// The replay length while a save or a mode change delays the next save.
    pub(super) fn replay_busy(&self) -> Option<Duration> {
        (self.running && !self.stopping && (self.saving || self.changing))
            .then(|| Duration::from_secs(self.options.seconds.into()))
    }
    pub(super) fn elapsed(&self) -> Option<String> {
        self.session.as_ref().map(|s| clock(s.started.elapsed()))
    }

    pub(super) fn mic_enabled(&self) -> bool {
        self.options.mic.enabled && (!self.follow.automatic || self.follow.mic_included)
    }
    pub(super) fn mic_muted(&self) -> bool {
        self.session.as_ref().map_or_else(
            || self.restart.as_ref().is_some_and(|r| r.muted),
            Session::mic_muted,
        )
    }

    pub(super) fn mic_status(&self) -> String {
        if !self.mic_enabled() {
            "Mic off".into()
        } else if self.active() && self.mic_muted() {
            "Mic muted".into()
        } else if let Some(key) = self.options.mic.hold_key() {
            let game = self.options.window.as_ref();
            if audio::keys_hidden(game.filter(|_| self.options.window_only)) {
                format!("{key} blocked by administrator app")
            } else {
                format!("Hold {key} to talk")
            }
        } else if self.session.is_some() {
            "Mic live".into()
        } else {
            "Mic enabled".into()
        }
    }

    pub(super) fn toggle_mic(&mut self) {
        if !self.mic_enabled() {
            return;
        }
        if let Some(session) = &self.session {
            session.set_mic_muted(!session.mic_muted());
        } else if let Some(restart) = &mut self.restart {
            restart.muted = !restart.muted;
        }
    }

    /// Apply changed options now and save them once a drag has settled.
    pub(super) fn persist(&mut self, ctx: &Context) {
        self.options.update_profile();
        if !self.following() {
            self.follow = Follow::default();
        } else if self.follow.tried.as_ref().is_some_and(|game| {
            !self
                .options
                .profiles
                .get(&game.path)
                .is_some_and(|p| p.replay)
        }) {
            // Another game's settings must not clear a manual stop or the
            // muted flag on a pending restart for this game.
            self.follow.tried = None;
        }
        if self.follow.tried.is_none()
            && self
                .restart
                .as_ref()
                .is_some_and(|r| r.source == End::Window)
        {
            self.restart = None;
        }
        if !cfg!(feature = "ui-smoke-test") {
            self.error = None;
            self.pending.mark(ctx);
        }
    }

    fn save_options(&mut self) {
        if !cfg!(any(test, feature = "ui-smoke-test"))
            && let Err(e) = self.options.persist()
        {
            self.error = Some(format!("Cannot save capture settings. {e:#}"));
        }
    }

    fn apply_pick(&mut self, ctx: &Context) {
        // Keep the choice until the recorder no longer owns the settings.
        if self.active() {
            return;
        }
        match self.picker.take() {
            Some(Picked::Ffmpeg(Ok(path))) => self.options.ffmpeg = Some(path),
            Some(Picked::Folder(Ok(path))) => self.options.folder = path,
            Some(Picked::Ffmpeg(Err(e)) | Picked::Folder(Err(e))) => {
                self.error = Some(e);
                return;
            }
            None => return,
        }
        self.persist(ctx);
    }
    pub(super) fn configured(&self) -> bool {
        self.options.ffmpeg.is_some()
    }
    pub(super) fn fail(&mut self, error: String) {
        self.error = Some(error);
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
        self.restart = None;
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
        if self.restarting()
            && let Some(restart) = &mut self.restart
        {
            restart.mode = next;
            return Ok(());
        }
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
        // Only one thread can hold the shortcut, and now it is the worker's.
        self.restart_stop = None;
        self.error = None;
        self.saved = None;
        self.running = false;
        self.changing = false;
        self.gpu_window = false;
        self.stopping = false;
        self.stop_asked = false;
        self.saving = false;
        let mut options = self.options.clone();
        if let Some(mic) = automatic_mic {
            options.mic.enabled &= mic;
        }
        let muted = self.restart.as_ref().is_some_and(|r| r.muted);
        let session = Session::start(options, mode, muted).map_err(|e| format!("{e:#}"))?;
        self.follow.automatic = automatic_mic.is_some();
        self.follow.mic_included = automatic_mic.unwrap_or(false);
        self.session = Some(session);
        self.recovery.available();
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
        if self.session.is_none() && self.restart.is_some() {
            self.restart = None;
            self.error = None;
        }
        // Also when the source was just lost and capture is already stopping.
        self.stop_asked = true;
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
        self.capture.active()
    }

    pub(super) fn capture_label(&self) -> Option<&'static str> {
        if self.capture.restarting() {
            return Some("Restarting capture");
        }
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

    fn recovery_tick(&mut self, ctx: &Context) {
        let state = &mut self.capture;
        for event in state.recovery.tick(&state.options) {
            match event {
                Event::Saved { path, .. } => {
                    self.gallery.capture_saved();
                    if self.driver.app.capture_notifications {
                        self.background.notify(
                            "Interrupted recording recovered",
                            &path.display().to_string(),
                            crate::tray::Action::Capture,
                        );
                    }
                    state.saved = Some(format!(
                        "Recovered an interrupted recording. Saved {}",
                        path.display()
                    ));
                }
                Event::SaveFailed(error) | Event::StorageWarning(error) => {
                    self.background.notify(
                        "Interrupted recording",
                        &error,
                        crate::tray::Action::Capture,
                    );
                    // Keep the reason a capture stopped.
                    state.error.get_or_insert(error);
                }
                _ => {}
            }
        }
        if state.recovery.busy() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    pub(super) fn capture_tick(&mut self, ctx: &Context) {
        self.recovery_tick(ctx);
        let state = &mut self.capture;
        state.apply_pick(ctx);
        if state.pending.due(ctx) {
            state.save_options();
        }
        if self.quitting && state.restarting() {
            state.restart = None;
        }
        if state.restart_stop.as_ref().is_some_and(StopKey::pressed) && state.restarting() {
            state.stop();
            self.overlay.game_notice("Capture stopped");
        }
        if !state.restarting() {
            state.restart_stop = None;
        } else if state.restart_stop.is_none() {
            let ctx = ctx.clone();
            state.restart_stop = StopKey::hold(move || ctx.request_repaint());
        }
        if let Some((notice, notify)) = state.restart_tick(ctx) {
            self.overlay.game_alert(notice);
            if notify {
                self.background.notify(
                    "Capture stopped",
                    state.error.as_deref().unwrap_or_default(),
                    crate::tray::Action::Capture,
                );
            }
        }
        if let Some(message) = state.restarted() {
            self.overlay.game_notice(message);
            if self.driver.app.capture_notifications {
                self.background
                    .notify("Capture restarted", message, crate::tray::Action::Capture);
            }
            state.saved = Some(message.to_owned());
        }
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
                    // A restarted display capture is announced once it lasts.
                    if state
                        .restart
                        .as_ref()
                        .is_none_or(|r| r.source != End::Display)
                    {
                        self.overlay.game_notice(match session.mode {
                            Mode::Both => "Recording and instant replay started",
                            Mode::Record => "Recording started",
                            Mode::Replay => "Instant replay started",
                        });
                    }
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
                        .game_alert("Capture unchanged. Check Capture in VectorPanel.");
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
                    if self.driver.app.capture_notifications {
                        self.background.notify(
                            "Capture saved",
                            &path.display().to_string(),
                            crate::tray::Action::Capture,
                        );
                    }
                }
                Event::SaveFailed(error) => {
                    self.overlay
                        .game_alert("Replay save failed. Check Capture in VectorPanel.");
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
                        .game_alert("Video saved. Check storage in Capture.");
                    self.background
                        .notify("Video storage", &warning, crate::tray::Action::Capture);
                    state.error = Some(warning);
                }
                Event::AudioWarning(warning) => {
                    self.overlay
                        .game_alert("Audio device lost. Check Capture in VectorPanel.");
                    self.background
                        .notify("Capture audio", &warning, crate::tray::Action::Capture);
                    state.error = Some(warning);
                }
            }
        }
        if let Some(result) = finished {
            let (mode, muted) = (session.mode, session.mic_muted());
            let (automatic, ran) = (state.follow.automatic, state.running);
            state.session = None;
            state.running = false;
            state.changing = false;
            state.stopping = false;
            state.saving = false;
            state.follow.automatic = false;
            let Err(e) = result else {
                state.restart = None;
                return;
            };
            state.recovery.rescan();
            let end = if state.stop_asked {
                Some(End::Stopped)
            } else {
                End::of(&e)
            };
            if let Some((notice, notify)) =
                state.interrupted(mode, muted, automatic, end, ran, format!("{e:#}"))
            {
                self.overlay.game_alert(notice);
                if notify {
                    self.background.notify(
                        "Capture stopped",
                        state.error.as_deref().unwrap_or_default(),
                        crate::tray::Action::Capture,
                    );
                }
            }
            ctx.request_repaint();
        }
    }

    pub(super) fn capture_page(&mut self, ui: &mut Ui) {
        let opts = &self.capture.options;
        let summary = format!(
            "{}  ·  {}  ·  {} FPS  ·  {}  ·  {}",
            if opts.window_only {
                "Game window"
            } else {
                opts.display_label()
            },
            opts.codec_label(),
            opts.fps,
            match (opts.window_only, opts.playback()) {
                (true, true) => "Game sound on",
                (true, false) => "No game sound",
                (false, true) => "System sound on",
                (false, false) => "No system sound",
            },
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
                            mute_button(ui, &mut self.capture);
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
                        self.capture.persist(ui.ctx());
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
            self.capture.persist(ui.ctx());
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
        let mut mute = false;
        let mut open_audio = false;

        let mut changed = false;
        scroll(ui, "capture-body", |ui| {
            ui.spacing_mut().item_spacing.y = 12.;
            section(ui, |ui| {
                if let Some(session) = &state.session {
                    super::video_options::forget_hdr_note(ui.ctx());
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
                                    mute = mute_clicked(ui, state);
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
                } else if state.restarting() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(heading("Restarting capture", 19.));
                        right(ui, |ui| stop = regular(ui, "Stop").clicked());
                    });
                } else {
                    if state.restart.is_some()
                        && regular(ui, "Cancel automatic replay restart").clicked()
                    {
                        state.stop();
                    }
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
                            ui.label(note(if state.following() {
                                "Switch to your game once so VectorPanel can select it."
                            } else {
                                "Choose a window above to begin."
                            }));
                        }
                    });
                    if !state.options.playback() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(note(match (window, state.options.mic.enabled) {
                                (true, true) => {
                                    "Game sound is off. Videos only have your microphone."
                                }
                                (true, false) => "Game sound is off. Videos will be silent.",
                                (false, true) => {
                                    "System sound is off. Videos only have your microphone."
                                }
                                (false, false) => "System sound is off. Videos will be silent.",
                            }));
                            open_audio = flat(ui, "Audio settings").clicked();
                        });
                    }
                }
            });
            ui.label(note("Recording and replay share one encoder and audio mix. Switching modes uses whole seconds. Keep room for a second copy of the recording while it saves."));
            if let Some(error) = &state.error {
                status(ui, error, Tone::Error);
            }
            if let Some(saved) = &state.saved {
                status(ui, saved, Tone::Success);
            }
            ui.add_enabled_ui(!state.active(), |ui| {
                capture_settings(
                    ui,
                    &mut state.options,
                    &mut changed,
                    &mut state.encoder_check,
                    &mut state.picker,
                );
            });
        });
        if changed {
            state.persist(ui.ctx());
        }
        if mute {
            state.toggle_mic();
        }
        if open_audio {
            self.capture_tab = Tab::Audio;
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

fn mute_clicked(ui: &mut Ui, state: &State) -> bool {
    regular(
        ui,
        if state.mic_muted() {
            "Unmute mic"
        } else {
            "Mute mic"
        },
    )
    .clicked()
}

fn mute_button(ui: &mut Ui, state: &mut State) {
    if mute_clicked(ui, state) {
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
    crate::explorer::open(dir)
}

fn capture_settings(
    ui: &mut Ui,
    options: &mut Options,
    changed: &mut bool,
    check: &mut super::encoder_check::State,
    picker: &mut Picker<Picked>,
) {
    section(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(heading("FFmpeg", 17.));
            right(ui, |ui| {
                if ui
                    .add_enabled_ui(!picker.busy(), |ui| regular(ui, "Choose FFmpeg…"))
                    .inner
                    .clicked()
                {
                    picker.open(ui.ctx(), || {
                        let path = rfd::FileDialog::new()
                            .set_title("Choose a trusted FFmpeg executable")
                            .add_filter("FFmpeg", &["exe"])
                            .pick_file()?;
                        let checked = check_ffmpeg(&path).map_err(|e| format!("{e:#}"));
                        Some(Picked::Ffmpeg(checked.map(|()| path)))
                    });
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
            if let Some(path) = crate::capture::bundled_encoder()
                && regular(ui, "Use bundled FFmpeg").clicked()
            {
                options.ffmpeg = Some(path);
                options.ignore_bundled_encoder = false;
                *changed = true;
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
                if ui
                    .add_enabled_ui(!picker.busy(), |ui| regular(ui, "Choose folder…"))
                    .inner
                    .clicked()
                {
                    picker.open(ui.ctx(), || {
                        let path = rfd::FileDialog::new()
                            .set_title("Choose a local video folder")
                            .pick_folder()?;
                        let checked =
                            crate::capture::check_folder(&path).map_err(|e| format!("{e:#}"));
                        Some(Picked::Folder(checked.map(|()| path)))
                    });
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

#[cfg(test)]
mod tests {
    use super::*;

    fn again(previous: Option<Restart>, end: Option<End>) -> Option<Restart> {
        match Restart::after(previous, end, true, Mode::Both, true) {
            Next::Again(restart) => Some(restart),
            _ => None,
        }
    }

    #[test]
    fn editing_other_settings_preserves_muted_replay_until_the_profile_is_disabled() {
        let ctx = Context::default();
        let mut state = State::default();
        state.options.follow_games = true;
        state.options.window_only = true;
        let path = String::from("game.exe");
        state.options.remember_quality(path.clone());
        state.options.profiles.get_mut(&path).unwrap().replay = true;
        state.follow.tried = Some(Game {
            path: path.clone(),
            pid: 123,
            handle: 42,
        });
        state.restart = again(None, Some(End::Window));
        state.persist(&ctx);
        assert!(state.follow.tried.is_some() && state.mic_muted());
        state.options.profiles.remove(&path);
        state.persist(&ctx);
        assert!(state.follow.tried.is_none() && state.restart.is_none());
    }

    #[test]
    fn a_display_restart_can_be_stopped_and_discards_old_highlights() {
        let mut state = State::default();
        assert!(
            state
                .interrupted(
                    Mode::Both,
                    true,
                    false,
                    Some(End::Display),
                    true,
                    "lost".into()
                )
                .is_some()
        );
        assert!(state.active() && state.mic_muted() && state.mode() == Some(Mode::Both));
        assert!(!state.replaying() && !state.ready_to_save());
        state.stop();
        assert!(!state.active() && state.mode().is_none());
    }

    #[test]
    fn only_a_lost_source_restarts_and_it_gives_up() {
        for end in [None, Some(End::Stopped), Some(End::Failed)] {
            assert!(matches!(
                Restart::after(None, end, true, Mode::Replay, false),
                Next::Stop
            ));
        }
        let mut restart = again(None, Some(End::Display)).unwrap();
        assert!(restart.mode == Mode::Both && restart.muted && !restart.due());
        let first = restart.at;
        for attempt in 2..=DELAYS.len() {
            // A failed start has no reason of its own.
            restart = again(Some(restart), None).unwrap();
            assert_eq!((restart.source, restart.attempts), (End::Display, attempt));
        }
        assert!(restart.at > first);
        assert!(matches!(
            Restart::after(Some(restart), None, false, Mode::Both, true),
            Next::GiveUp
        ));
    }

    #[test]
    fn a_manual_stop_or_failed_save_ends_a_restart() {
        for end in [End::Stopped, End::Failed] {
            let restart = again(None, Some(End::Window));
            assert!(matches!(
                Restart::after(restart, Some(end), true, Mode::Replay, false),
                Next::Stop
            ));
        }
    }

    #[test]
    fn leaving_a_game_often_never_gives_up_but_failed_starts_do() {
        let mut restart = None;
        for _ in 0..3 * DELAYS.len() {
            restart = again(restart, Some(End::Window));
            assert!(restart.is_some());
        }
        let fail = |restart, end| Restart::after(restart, end, false, Mode::Replay, false);
        for end in [None, Some(End::Window)]
            .into_iter()
            .cycle()
            .take(DELAYS.len())
        {
            let Next::Again(next) = fail(restart, end) else {
                panic!("gave up too early");
            };
            restart = Some(next);
        }
        assert!(matches!(fail(restart, Some(End::Window)), Next::GiveUp));
    }

    #[test]
    fn a_game_restarts_replay_only_while_it_is_on() {
        let after = |mode| Restart::after(None, Some(End::Window), true, mode, false);
        assert!(matches!(after(Mode::Record), Next::Stop));
        assert!(matches!(after(Mode::Replay), Next::Again(_)));
        assert!(matches!(after(Mode::Both), Next::Again(_)));
    }
}
