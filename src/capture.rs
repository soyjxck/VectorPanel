//! Opt-in local video capture. Encoding, replay exports and the shortcut loop run off
//! the UI thread. The rolling buffer uses closed, individually decodable GOPs.
pub(crate) mod audio;
pub(crate) mod hdr;
pub(crate) mod platform;
mod profiles;
pub(crate) mod recovery;
mod replay;
pub(crate) mod storage;
mod video;
pub(crate) mod window;
mod window_feed;
use anyhow::{Context, Result, bail, ensure};
use platform::{Hotkey, Process, free_bytes};
pub(crate) use profiles::{GameProfile, Quality};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
pub(crate) use video::{Codec, Display, displays, screenshot_rect};

const DISK_RESERVE: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Record,
    Replay,
    Both,
}

impl Mode {
    pub fn recording(self) -> bool {
        matches!(self, Self::Record | Self::Both)
    }
    pub fn replaying(self) -> bool {
        matches!(self, Self::Replay | Self::Both)
    }
    pub fn toggled(self, feature: Self) -> Option<Self> {
        match (self, feature) {
            (Self::Both, Self::Record) => Some(Self::Replay),
            (Self::Both, Self::Replay) => Some(Self::Record),
            (Self::Record, Self::Replay) | (Self::Replay, Self::Record) => Some(Self::Both),
            _ => None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Options {
    pub ffmpeg: Option<PathBuf>,
    pub ignore_bundled_encoder: bool,
    pub folder: PathBuf,
    pub game_folders: bool,
    pub limit_gib: u32,
    pub cleanup: bool,
    pub follow_games: bool,
    pub profiles: std::collections::BTreeMap<String, GameProfile>,
    #[serde(skip)]
    pub base_quality: Option<Quality>,
    pub nvenc: bool,
    pub codec: Codec,
    pub display: Option<Display>,
    pub window_only: bool,
    pub gpu_window: bool,
    #[serde(skip)]
    pub window: Option<window::Target>,
    // Applying a filter to media is an explicit choice for this window only.
    #[serde(skip)]
    pub window_filter: Option<crate::filters::Look>,
    pub game_audio: bool,
    pub hdr: bool,
    pub hdr_screenshots: bool,
    pub duplication: bool,
    pub cursor: bool,
    pub max_height: u32,
    pub system_audio: bool,
    pub system_gain: u16,
    pub mic: audio::Mic,
    pub separate_mic: bool,
    pub fps: u32,
    pub bitrate: u32,
    pub seconds: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            ffmpeg: None,
            ignore_bundled_encoder: false,
            folder: std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|p| p.join("Videos").join("VectorPanel"))
                .unwrap_or_default(),
            game_folders: true,
            limit_gib: 0,
            cleanup: false,
            follow_games: false,
            profiles: Default::default(),
            base_quality: None,
            nvenc: true,
            codec: Codec::H264,
            display: None,
            window_only: false,
            gpu_window: true,
            window: None,
            window_filter: None,
            game_audio: false,
            hdr: false,
            hdr_screenshots: false,
            duplication: false,
            cursor: true,
            max_height: 0,
            system_audio: false,
            system_gain: 100,
            mic: Default::default(),
            separate_mic: false,
            fps: 30,
            bitrate: 20,
            seconds: 30,
        }
    }
}

impl Options {
    /// The settings to use, and what to tell the user if the file is unreadable.
    pub fn load() -> (Self, Option<String>) {
        let (mut config, error) = Self::read(settings_file());
        if config.ffmpeg.as_deref().is_some_and(encoder_gone) {
            config.ffmpeg = None;
        }
        if config.ffmpeg.is_none() && !config.ignore_bundled_encoder {
            config.ffmpeg = bundled_encoder();
        } else {
            // Checked here so the page and later saves need not wait for it.
            let _ = thread::Builder::new().spawn(bundled_encoder);
        }
        (config, error)
    }

    fn read(path: Result<PathBuf>) -> (Self, Option<String>) {
        match path.and_then(|path| crate::settings::load_with(&path, Self::decode)) {
            Ok(saved) => (saved.unwrap_or_default(), None),
            // Never turn a malformed window selection into a global shortcut
            // that silently screenshots the entire desktop.
            Err(error) => (
                Self {
                    window_only: true,
                    ..Self::default()
                },
                Some(format!(
                    "Capture settings could not be read, so defaults are in use. Your next change keeps the old file as capture.json.bad. {error:#}"
                )),
            ),
        }
    }

    fn decode(bytes: &[u8]) -> Result<Self> {
        let config: Self = serde_json::from_slice(bytes)?;
        config.validate_values()?;
        Ok(config)
    }

    pub fn playback(&self) -> bool {
        if self.window_only {
            self.game_audio
        } else {
            self.system_audio
        }
    }

    pub fn source_label(&self) -> String {
        if self.window_only {
            self.window
                .as_ref()
                .map_or_else(|| "Choose a window".to_owned(), window::Target::label)
        } else {
            self.display_label().to_owned()
        }
    }

    pub fn separate_tracks(&self) -> bool {
        self.separate_mic && self.playback() && self.mic.enabled
    }

    pub fn snapshot(&self) -> Result<Snapshot> {
        if self.window_only {
            let target = self
                .window
                .as_ref()
                .context("Choose a game window in Recording first.")?;
            target.check()?;
            if self.hdr_screenshots {
                let ffmpeg = self
                    .ffmpeg
                    .clone()
                    .context("Choose FFmpeg before taking HDR screenshots.")?;
                Ok(Snapshot::HdrWindow(
                    target.clone(),
                    self.window_filter,
                    ffmpeg,
                ))
            } else {
                Ok(Snapshot::Window(target.clone(), self.window_filter))
            }
        } else if self.hdr_screenshots {
            let ffmpeg = self
                .ffmpeg
                .clone()
                .context("Choose FFmpeg before taking HDR screenshots.")?;
            Ok(Snapshot::Hdr(self.display.clone(), ffmpeg))
        } else {
            Ok(Snapshot::Display(self.display.clone()))
        }
    }

    pub fn persist(&self) -> Result<()> {
        self.write(&settings_file()?)
    }

    fn write(&self, path: &Path) -> Result<()> {
        self.validate_values()?;
        let mut saved = self.clone();
        saved.restore_quality();
        // Resolve the signed package's encoder relative to the running build
        // on every launch, including after a portable copy moves.
        if saved.ffmpeg.as_deref().is_some_and(is_adjacent) && bundled_encoder().is_some() {
            saved.ffmpeg = None;
            saved.ignore_bundled_encoder = false;
        }
        crate::settings::save(path, &saved)
    }

    // The folder's drive may be away right now. A capture checks that itself.
    fn validate_values(&self) -> Result<()> {
        ensure!(
            Quality::from(self).valid()
                && (!self.follow_games || self.window_only)
                && self
                    .profiles
                    .values()
                    .all(|profile| profile.quality.valid())
                && (1..=200).contains(&self.system_gain)
                && (1..=200).contains(&self.mic.gain),
            "Unsupported capture quality or duration."
        );
        platform::path_form(&self.folder)
    }

    pub fn buffer_mb(&self) -> u64 {
        // The ring has several spare slots. A save also takes a snapshot
        // and writes out the finished clip while capture continues.
        (u64::from(self.seconds + replay::SPARE)
            * (u64::from(self.bitrate) * 1000
                + if self.separate_tracks() {
                    384
                } else if self.playback() || self.mic.enabled {
                    192
                } else {
                    0
                }))
        .div_ceil(8000)
    }

    pub fn replay_space_bytes(&self) -> u64 {
        3 * self.buffer_mb() * 1_000_000 + DISK_RESERVE
    }

    pub fn display_label(&self) -> &str {
        self.display
            .as_ref()
            .map_or("Primary display", |d| d.label.as_str())
    }

    pub fn codec_label(&self) -> &'static str {
        match (self.codec, self.hdr) {
            (Codec::Hevc, true) => "HEVC HDR",
            (Codec::Av1, true) => "AV1 HDR",
            _ => self.codec.label(),
        }
    }
}

#[derive(Clone)]
pub enum Snapshot {
    Display(Option<Display>),
    Hdr(Option<Display>, PathBuf),
    Window(window::Target, Option<crate::filters::Look>),
    HdrWindow(window::Target, Option<crate::filters::Look>, PathBuf),
}

pub fn check_folder(path: &Path) -> Result<()> {
    platform::local_path(path)
}

fn settings_file() -> Result<PathBuf> {
    Ok(crate::updater::data_dir()?.join("capture.json"))
}

// A saved encoder is forgotten only when its drive is there without it.
fn encoder_gone(path: &Path) -> bool {
    platform::path_form(path).is_err()
        || (platform::local_path(path).is_ok()
            && path.try_exists().is_ok()
            && check_encoder_path(path).is_err())
}

fn adjacent_encoder() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("ffmpeg.exe"))
}

fn is_adjacent(path: &Path) -> bool {
    adjacent_encoder()
        .is_some_and(|adjacent| adjacent.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
}

pub fn check_ffmpeg(path: &Path) -> Result<()> {
    check_encoder_path(path)?;
    // An automatically chosen encoder is trusted by content. Check it again
    // before use in case it was replaced while the app was open.
    if is_adjacent(path) && bundled_encoder().is_some() {
        ensure!(
            matches_bundle(path)?,
            "The bundled FFmpeg changed. Restore a supported bundle or choose another encoder."
        );
    }
    Ok(())
}

fn check_encoder_path(path: &Path) -> Result<()> {
    platform::local_path(path)?;
    ensure!(
        path.file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("ffmpeg.exe"))
            && fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && !m.is_symlink()),
        "Choose a trusted local copy of ffmpeg.exe."
    );
    Ok(())
}

// The updater never replaces a bundled ffmpeg.exe, so a new build must know
// the SHA-256 of every one that was handed out.
fn bundled_hashes(list: &str) -> impl Iterator<Item = &str> {
    list.lines()
        .filter_map(|line| line.split('#').next()?.split_whitespace().next())
}

fn matches_bundle(path: &Path) -> Result<bool> {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    std::io::copy(&mut fs::File::open(path)?, &mut digest)?;
    let digest = format!("{:x}", digest.finalize());
    Ok(bundled_hashes(include_str!("../assets/bundled-ffmpeg.txt"))
        .any(|hash| hash.eq_ignore_ascii_case(&digest)))
}

/// The ffmpeg.exe beside the app, if it came with a media bundle. Any other
/// copy there is used only when the user picks it.
pub fn bundled_encoder() -> Option<PathBuf> {
    static BUNDLED: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
        let path = adjacent_encoder()?;
        check_encoder_path(&path).ok()?;
        matches_bundle(&path).ok()?.then_some(path)
    });
    BUNDLED.clone()
}

pub enum Event {
    Running {
        stop_key: bool,
        save_key: bool,
        gpu_window: bool,
    },
    Changed {
        mode: Mode,
        save_key: bool,
    },
    ChangeFailed(String),
    Saving,
    Stopping,
    Saved {
        path: PathBuf,
        replay: bool,
    },
    SaveFailed(String),
    StorageWarning(String),
    AudioWarning(String),
}

/// Why a capture ended with an error. Other errors from starting up, and from an
/// encoder that never produced video, have none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Stopped by hand, even if something failed afterwards.
    Stopped,
    /// Windows interrupted the display, which is still connected.
    Display,
    /// The window was minimized, resized or closed, perhaps before the first frame.
    Window,
    Failed,
}

impl End {
    pub fn of(error: &anyhow::Error) -> Option<Self> {
        error.downcast_ref::<Ended>().map(|ended| ended.0)
    }
}

#[derive(Debug)]
struct Ended(End, String);

impl std::fmt::Display for Ended {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}
impl std::error::Error for Ended {}

enum Action {
    Change(Mode),
    Save,
    Stop,
    Close,
}

pub struct Session {
    pub mode: Mode,
    pub started: Instant,
    actions: Sender<Action>,
    pub events: Receiver<Event>,
    worker: Option<JoinHandle<Result<()>>>,
    mic_muted: Arc<AtomicBool>,
}

impl Session {
    pub fn start(options: Options, mode: Mode, muted: bool) -> Result<Self> {
        Self::launch(options, mode, Source::Primary, muted)
    }

    fn launch(mut options: Options, mode: Mode, source: Source, muted: bool) -> Result<Self> {
        options.validate_values()?;
        check_folder(&options.folder)?;
        hdr::validate(&options)?;
        if options.window_only {
            options
                .window
                .as_ref()
                .context("Choose a game window before starting capture.")?
                .check()?;
            options.system_audio = false;
            options.duplication = false;
        } else {
            options.window = None;
            options.window_filter = None;
            options.game_audio = false;
        }
        let (actions, requests) = mpsc::channel();
        let (notify, events) = mpsc::channel();
        // A restarted session must already be muted before its first audio packet.
        let mic_muted = Arc::new(AtomicBool::new(muted));
        let mute = mic_muted.clone();
        let worker = thread::Builder::new()
            .name("video-capture".into())
            .spawn(move || capture(&options, mode, source, requests, &notify, mute))?;
        Ok(Self {
            mode,
            started: Instant::now(),
            actions,
            events,
            worker: Some(worker),
            mic_muted,
        })
    }

    pub fn set_mic_muted(&self, muted: bool) {
        self.mic_muted.store(muted, Ordering::SeqCst);
    }
    pub fn mic_muted(&self) -> bool {
        self.mic_muted.load(Ordering::SeqCst)
    }
    pub fn change(&self, mode: Mode) -> Result<()> {
        self.actions
            .send(Action::Change(mode))
            .context("Capture stopped before changing modes.")
    }
    pub fn save(&self) {
        let _ = self.actions.send(Action::Save);
    }
    pub fn stop(&self) {
        let _ = self.actions.send(Action::Stop);
    }
    pub fn finished(&mut self) -> Option<Result<()>> {
        if self.worker.as_ref()?.is_finished() {
            Some(
                self.worker.take()?.join().unwrap_or_else(|_| {
                    Err(anyhow::anyhow!("Capture worker stopped unexpectedly."))
                }),
            )
        } else {
            None
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.actions.send(Action::Close);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    /// User-selected monitor or window. Live audio is used only in this mode.
    Primary,
    #[cfg(test)]
    Pattern,
}

pub(crate) fn output(dir: &Path, name: &str) -> Result<PathBuf> {
    output_at(dir, name, chrono::Local::now())
}

fn output_at(dir: &Path, name: &str, date: chrono::DateTime<chrono::Local>) -> Result<PathBuf> {
    let date = date.format("%Y-%m-%d %H-%M-%S");
    let suffix =
        getrandom::u32().map_err(|e| anyhow::anyhow!("Cannot choose a unique filename. {e}"))?;
    Ok(dir.join(format!("{name} {date} {suffix:08x}.mkv")))
}

fn capture(
    options: &Options,
    mode: Mode,
    source: Source,
    requests: Receiver<Action>,
    events: &Sender<Event>,
    mic_muted: Arc<AtomicBool>,
) -> Result<()> {
    let ffmpeg = options
        .ffmpeg
        .as_deref()
        .context("Choose ffmpeg.exe first.")?;
    check_ffmpeg(ffmpeg)?;
    let mut live = options.clone();
    live.folder = options.media_folder();
    storage::prepare_directory(&live.folder)?;
    let budget = storage::Budget::open(options)?;
    let options = &live;
    let dir = &options.folder;
    let working_space = if mode.replaying() {
        options.replay_space_bytes()
    } else {
        DISK_RESERVE
    };
    ensure!(
        free_bytes(dir)? > working_space,
        "The selected folder has too little free space for this capture."
    );
    // The child must be dropped before either producer to unblock pipe writes on failure.
    let lost = |error| window_lost(options, error);
    let gpu_window = video::gpu_window(options, ffmpeg).map_err(lost)?;
    let mut window = options
        .window
        .clone()
        .filter(|_| gpu_window.is_none())
        .map(|target| {
            window_feed::Feed::open(
                target,
                options.cursor,
                options.fps,
                options.window_filter,
                options.hdr,
            )
        })
        .transpose()
        .map_err(lost)?;
    let mut audio = (options.playback() || options.mic.enabled)
        .then(|| audio::Audio::prepare(source, options, mic_muted, events.clone()))
        .transpose()?;
    let (mut cmd, target) = video::input(
        options,
        ffmpeg,
        source,
        audio.as_mut(),
        window.as_ref(),
        gpu_window,
    )
    .map_err(lost)?;
    let mut buffer = replay::Buffer::configure(&mut cmd, options, budget, mode)?;
    if let Some(target) = &options.window {
        target.before_start().map_err(lost)?;
    }
    let mut child = Process::spawn(&mut cmd, dir)?;
    if let Some(feed) = &mut window {
        feed.start(&child.job)
            .with_context(|| format!("Cannot start window capture. {}", child.diagnostic()))
            .map_err(lost)?;
    }
    if let Some(audio) = &mut audio {
        audio.connect(&mut child)?;
    }
    let stop = (source == Source::Primary).then(Hotkey::stop).flatten();
    let mut save = (source == Source::Primary && mode.replaying())
        .then(Hotkey::save)
        .flatten();
    let _ = events.send(Event::Running {
        stop_key: stop.is_some(),
        save_key: save.is_some(),
        gpu_window: gpu_window.is_some(),
    });
    let mut stopping = None;
    let mut check = Instant::now();
    let mut warning: Option<String> = None;
    let mut end = None;
    loop {
        if let Some(exit) = child.process.try_wait()? {
            // Even after device loss, salvage all closed segments.
            let finished = buffer.finish(options, events, &requests);
            if warning.is_none() && (!exit.success() || stopping.is_none()) {
                warning = Some(
                    if gpu_window.is_some()
                        && options.window.as_ref().is_some_and(|t| t.check().is_err())
                    {
                        end.get_or_insert(End::Window);
                        "Window capture stopped. The selected window is no longer available.".into()
                    } else if stopping.is_none()
                        && buffer.has_video()
                        && target.as_ref().is_some_and(|t| t.connected(options))
                    {
                        end = Some(End::Display);
                        "Display capture was interrupted. A UAC prompt, the lock screen or a display mode change can cause this.".into()
                    } else {
                        format!("FFmpeg stopped. {}", child.diagnostic())
                    },
                );
            }
            // The shortcut may have been pressed while the files were finished.
            while let Some(action) = Hotkey::poll(stop.as_ref(), save.as_ref()) {
                if matches!(action, Action::Stop) {
                    end = Some(End::Stopped);
                }
            }
            return end_result(finished, warning, end);
        }
        let delay = if buffer.copying() { 2 } else { 60 };
        let mut timeout = Duration::from_millis(delay);
        if stopping.is_none()
            && let Some(feed) = &window
        {
            timeout = timeout.min(feed.wait());
        }
        let received = if stopping.is_none() && window.is_some() {
            // A channel timeout can overshoot by a 15.6 ms system tick, which is
            // too coarse to pace frames. Sleep uses a high-resolution timer.
            thread::sleep(timeout);
            requests
                .try_recv()
                .map_err(|e| e == mpsc::TryRecvError::Disconnected)
        } else {
            requests
                .recv_timeout(timeout)
                .map_err(|e| e == mpsc::RecvTimeoutError::Disconnected)
        };
        let request = match received {
            Ok(action) => Some(action),
            Err(false) => Hotkey::poll(stop.as_ref(), save.as_ref()),
            Err(true) => Some(Action::Stop),
        };
        if stopping.is_none()
            && let Some(reason) = audio.as_mut().and_then(audio::Audio::failure)
        {
            warning = Some(reason);
        }
        if stopping.is_none()
            && warning.is_none()
            && !matches!(request, Some(Action::Stop | Action::Close))
            && let Some(feed) = &mut window
            && let Err(error) = feed.tick()
        {
            if error.is::<window::Resized>()
                || options.window.as_ref().is_some_and(|t| t.check().is_err())
            {
                end = Some(End::Window);
            }
            warning = Some(format!("Window capture stopped. {error:#}"));
        }
        if stopping.is_none()
            && gpu_window.is_some()
            && let Some(target) = options.window.as_ref()
            && let Err(error) = target.check()
        {
            end = Some(End::Window);
            warning = Some(format!("Window capture stopped. {error:#}"));
        }
        if check.elapsed() >= Duration::from_secs(1) {
            check = Instant::now();
            if !matches!(free_bytes(dir), Ok(bytes) if bytes > DISK_RESERVE + buffer.unwritten()) {
                warning =
                    Some("Capture stopped because the video drive is full or unavailable.".into());
            } else if let Some(target) = target.as_ref().filter(|t| !t.unchanged(options)) {
                if end.is_none() && target.connected(options) {
                    end = Some(End::Display);
                }
                warning = Some(
                    "Capture stopped because the selected display changed or disconnected.".into(),
                );
            } else if stopping.is_none()
                && options.hdr
                && let Some(window) = options.window.as_ref()
                && let Err(e) = hdr::check_window(window, options.window_filter)
            {
                warning = Some(format!("Window capture stopped. {e:#}"));
            } else if stopping.is_none()
                && let Err(e) = buffer.check_space()
            {
                warning = Some(format!("{e:#}"));
            }
        }
        if matches!(request, Some(Action::Close)) {
            // The ring must survive until the writer exits.
            buffer.cancel();
        }
        if matches!(request, Some(Action::Stop | Action::Close)) {
            // Also when the source was just lost and capture is already stopping.
            end = Some(End::Stopped);
        }
        if stopping.is_none() && (end == Some(End::Stopped) || warning.is_some()) {
            end.get_or_insert(End::Failed);
            if let Some(audio) = &audio {
                audio.stop();
            }
            if let Some(feed) = &mut window {
                feed.stop();
            } else if let Some(mut pipe) = child.process.stdin.take() {
                let _ = pipe.write_all(b"q\n");
            }
            stopping = Some(Instant::now());
            let _ = events.send(Event::Stopping);
        }
        if stopping.is_none()
            && let Some(Action::Change(next)) = request
        {
            let was_recording = buffer.recording();
            match buffer.change(options, next) {
                Ok(()) => {
                    if source == Source::Primary && next.replaying() && save.is_none() {
                        save = Hotkey::save();
                    } else if !next.replaying() {
                        save = None;
                    }
                    let _ = events.send(Event::Changed {
                        mode: next,
                        save_key: save.is_some(),
                    });
                }
                Err(error) if was_recording && !buffer.recording() => {
                    // The transition already handed off our recording. Do not
                    // keep the UI claiming it is still collecting frames.
                    warning = Some(format!("Could not finalise recording. {error:#}"));
                }
                Err(error) => {
                    let _ = events.send(Event::ChangeFailed(format!("{error:#}")));
                }
            }
        }
        if let Err(error) = buffer.poll(
            options,
            matches!(request, Some(Action::Save)) && stopping.is_none(),
            events,
        ) {
            warning = Some(format!("Capture stopped. {error:#}"));
        }
        if stopping.is_some_and(|t| t.elapsed() > Duration::from_secs(8)) {
            bail!("FFmpeg did not finish in time. Check the recording before using it.");
        }
    }
}

fn window_lost(options: &Options, error: anyhow::Error) -> anyhow::Error {
    let window = options.window.as_ref();
    if error.is::<window::Resized>() || window.is_some_and(|t| t.check().is_err()) {
        Ended(End::Window, format!("{error:#}")).into()
    } else {
        error
    }
}

fn end_result(finished: Result<()>, warning: Option<String>, end: Option<End>) -> Result<()> {
    // A video that could not be saved needs the user, not another capture.
    let end = match end {
        Some(End::Display | End::Window) if finished.is_err() => Some(End::Failed),
        end => end,
    };
    finish_result(finished, warning).map_err(|error| match end {
        Some(end) => Ended(end, format!("{error:#}")).into(),
        None => error,
    })
}

fn finish_result(finished: Result<()>, warning: Option<String>) -> Result<()> {
    if let Some(reason) = warning {
        finished.with_context(|| reason.clone())?;
        bail!("{reason}")
    }
    finished
}

#[cfg(test)]
mod tests;
