//! Opt-in local video capture. Encoding, replay exports and the shortcut loop run off
//! the UI thread. The rolling buffer uses closed, individually decodable GOPs.
pub(crate) mod audio;
pub(crate) mod hdr;
pub(crate) mod platform;
mod profiles;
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
        Arc,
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
    pub fn load() -> Self {
        let file = crate::updater::data_dir().and_then(|p| Ok(fs::read(p.join("capture.json"))?));
        let mut config = if let Err(error) = &file
            && error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            Self::default()
        } else {
            Self::decode(file.as_deref().unwrap_or_default())
        };
        if config
            .ffmpeg
            .as_deref()
            .is_some_and(|p| check_ffmpeg(p).is_err())
        {
            config.ffmpeg = None;
        }
        if config.ffmpeg.is_none() && !config.ignore_bundled_encoder {
            config.ffmpeg = bundled_encoder();
        }
        config
    }

    fn decode(bytes: &[u8]) -> Self {
        // Never turn a malformed window selection into a global shortcut
        // that silently screenshots the entire desktop.
        serde_json::from_slice::<Self>(bytes)
            .ok()
            .filter(|c| c.validate_values().is_ok())
            .unwrap_or(Self {
                window_only: true,
                ..Self::default()
            })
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
        self.validate_values()?;
        let dir = crate::updater::data_dir()?;
        fs::create_dir_all(&dir)?;
        let file = tempfile::NamedTempFile::new_in(&dir)?;
        let mut saved = self.clone();
        saved.restore_quality();
        // Resolve the signed package's encoder relative to the running build
        // on every launch, including after a portable copy moves.
        if saved.ffmpeg.as_deref().is_some_and(is_packaged_path) {
            saved.ffmpeg = None;
            saved.ignore_bundled_encoder = false;
        }
        serde_json::to_writer(&file, &saved)?;
        file.as_file().sync_all()?;
        file.persist(dir.join("capture.json"))?;
        Ok(())
    }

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
        platform::local_path(&self.folder)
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

fn is_packaged_path(path: &Path) -> bool {
    option_env!("VECTOR_PANEL_FFMPEG_SHA256").is_some()
        && std::env::current_exe().is_ok_and(|exe| {
            exe.with_file_name("ffmpeg.exe")
                .as_os_str()
                .eq_ignore_ascii_case(path.as_os_str())
        })
}

pub fn check_ffmpeg(path: &Path) -> Result<()> {
    platform::local_path(path)?;
    ensure!(
        path.file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("ffmpeg.exe"))
            && fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && !m.is_symlink()),
        "Choose a trusted local copy of ffmpeg.exe."
    );
    if let Some(expected) = option_env!("VECTOR_PANEL_FFMPEG_SHA256")
        && is_packaged_path(path)
    {
        use sha2::{Digest, Sha256};
        let mut digest = Sha256::new();
        std::io::copy(&mut fs::File::open(path)?, &mut digest)?;
        ensure!(
            format!("{:x}", digest.finalize()).eq_ignore_ascii_case(expected),
            "The bundled FFmpeg does not match this build of VectorPanel."
        );
    }
    Ok(())
}

pub fn bundled_encoder() -> Option<PathBuf> {
    option_env!("VECTOR_PANEL_FFMPEG_SHA256")?;
    let path = std::env::current_exe().ok()?.with_file_name("ffmpeg.exe");
    check_ffmpeg(&path).ok()?;
    Some(path)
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
}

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
    pub fn start(options: Options, mode: Mode) -> Result<Self> {
        Self::launch(options, mode, Source::Primary)
    }

    fn launch(mut options: Options, mode: Mode, source: Source) -> Result<Self> {
        options.validate_values()?;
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
        let mic_muted = Arc::new(AtomicBool::new(false));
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
    let date = chrono::Local::now().format("%Y-%m-%d %H-%M-%S");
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
    let gpu_window = video::gpu_window(options, ffmpeg)?;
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
        .transpose()?;
    let mut audio = (options.playback() || options.mic.enabled)
        .then(|| audio::Audio::prepare(source, options, mic_muted))
        .transpose()?;
    let (mut cmd, target) = video::input(
        options,
        ffmpeg,
        source,
        audio.as_ref().map(|a| a.format),
        window.as_ref(),
        gpu_window,
    )?;
    let mut buffer = replay::Buffer::configure(&mut cmd, options, budget, mode)?;
    if let Some(target) = &options.window {
        target.before_start()?;
    }
    let mut child = Process::spawn(&mut cmd, dir)?;
    if let Some(feed) = &mut window {
        feed.start(child.process.id())
            .with_context(|| format!("Cannot start window capture. {}", child.diagnostic()))?;
    }
    if let Some(audio) = &mut audio {
        audio.connect(
            child
                .process
                .stdin
                .take()
                .context("Missing FFmpeg audio input")?,
        )?;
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
    loop {
        if let Some(exit) = child.process.try_wait()? {
            // Even after device loss, salvage all closed segments.
            let finished = buffer.finish(options, events, &requests);
            if warning.is_none() && (!exit.success() || stopping.is_none()) {
                warning = Some(
                    if gpu_window.is_some()
                        && options.window.as_ref().is_some_and(|t| t.check().is_err())
                    {
                        "Window capture stopped. The selected window is no longer available.".into()
                    } else {
                        format!("FFmpeg stopped. {}", child.diagnostic())
                    },
                );
            }
            return finish_result(finished, warning);
        }
        let delay = if buffer.copying() { 2 } else { 60 };
        let mut timeout = Duration::from_millis(delay);
        if stopping.is_none()
            && let Some(feed) = &window
        {
            timeout = timeout.min(feed.wait());
        }
        let request = match requests.recv_timeout(timeout) {
            Ok(action) => Some(action),
            Err(mpsc::RecvTimeoutError::Timeout) => Hotkey::poll(stop.as_ref(), save.as_ref()),
            Err(mpsc::RecvTimeoutError::Disconnected) => Some(Action::Stop),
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
            warning = Some(format!("Window capture stopped. {error:#}"));
        }
        if stopping.is_none()
            && gpu_window.is_some()
            && let Some(target) = options.window.as_ref()
            && let Err(error) = target.check()
        {
            warning = Some(format!("Window capture stopped. {error:#}"));
        }
        if check.elapsed() >= Duration::from_secs(1) {
            check = Instant::now();
            if !matches!(free_bytes(dir), Ok(bytes) if bytes > DISK_RESERVE + buffer.reserved()) {
                warning =
                    Some("Capture stopped because the video drive is full or unavailable.".into());
            } else if target.as_ref().is_some_and(|t| !t.unchanged(options)) {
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
        if stopping.is_none()
            && (matches!(request, Some(Action::Stop | Action::Close)) || warning.is_some())
        {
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
                    warning = Some(format!("Could not finalize recording. {error:#}"));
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

fn finish_result(finished: Result<()>, warning: Option<String>) -> Result<()> {
    if let Some(reason) = warning {
        finished.with_context(|| reason.clone())?;
        bail!("{reason}")
    }
    finished
}

#[cfg(test)]
mod tests;
