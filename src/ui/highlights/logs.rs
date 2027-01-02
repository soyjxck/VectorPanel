//! Opt-in, local UTF-8 log tail. The worker sends only status and fresh
//! events to the UI. File contents stay on the worker.
use super::Moment;
mod feeds;
use crate::ui::{picker::Picker, theme::*};
use crate::widgets::{Context, TextEdit, Ui};
use anyhow::{Context as _, Result, ensure};
pub(super) use feeds::{Feed, FeedSettings};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle,
};

const MAX_DELTA: u64 = 64 * 1024;
const MAX_LINE: usize = 4096;
const MAX_AGE: Duration = Duration::from_secs(2);
const INTERVAL: Duration = Duration::from_millis(500);

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Profile {
    #[serde(skip)]
    feed: Option<(Feed, FeedSettings)>,
    enabled: bool,
    file: Option<PathBuf>,
    minecraft: bool,
    player: String,
    kills: bool,
    advancements: bool,
    text: String,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            feed: None,
            enabled: false,
            file: None,
            minecraft: true,
            player: String::new(),
            kills: true,
            advancements: true,
            text: String::new(),
        }
    }
}

fn username(s: &str) -> bool {
    (1..=16).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn log_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("log") || e.eq_ignore_ascii_case("txt"))
        && path
            .file_name()
            .is_some_and(|n| !n.to_string_lossy().contains([':', '"', '\0']))
}

fn check_log(path: &Path) -> Result<()> {
    ensure!(log_extension(path), "Choose a .log or .txt file.");
    crate::capture::storage::check_directory(path.parent().context("Missing log folder.")?)
}

impl Profile {
    fn configured(&self) -> bool {
        if let Some((kind, options)) = &self.feed {
            return options.configured(*kind);
        }
        self.file.as_deref().is_some_and(log_extension)
            && if self.minecraft {
                username(&self.player) && (self.kills || self.advancements)
            } else {
                (3..=100).contains(&self.text.trim().chars().count())
                    && !self.text.contains(['\n', '\r', '\0'])
            }
    }

    fn event(&self, line: &str) -> Option<Moment> {
        if let Some((kind, options)) = &self.feed {
            return kind.event(options, line);
        }
        if !self.minecraft {
            return line.contains(self.text.trim()).then_some(Moment::LogMatch);
        }
        // Match the beginning of a system message, skipping ordinary player chat.
        // Older game versions mark both as [CHAT]. Chat then starts with <Name>.
        let (_, message) = line.split_once("]: ")?;
        let message = message
            .strip_prefix("[System] [CHAT] ")
            .or_else(|| message.strip_prefix("[CHAT] "))?;
        if self.advancements
            && let Some(rest) = message.strip_prefix(&self.player)
            && rest.ends_with(']')
            && [
                " has made the advancement [",
                " has completed the challenge [",
                " has reached the goal [",
                // Before Minecraft 1.12
                " has just earned the achievement [",
            ]
            .iter()
            .any(|s| rest.starts_with(s))
        {
            return Some(Moment::Advancement);
        }
        if self.kills {
            for marker in [" was slain by ", " was shot by "] {
                if let Some((victim, killer)) = message.split_once(marker)
                    && username(victim)
                    && victim != self.player
                    && let Some(suffix) = killer.strip_prefix(&self.player)
                    && (suffix.is_empty()
                        || (suffix.starts_with(" using [") && suffix.ends_with(']')))
                {
                    return Some(Moment::MinecraftKill);
                }
            }
        }
        None
    }
}

#[derive(Default)]
struct Cursor {
    active: Option<(Instant, PathBuf)>,
    id: Option<(u32, u32, u32, u64)>,
    offset: u64,
    last: Option<Instant>,
    anchor: Vec<u8>,
    line: Vec<u8>,
    skipping: bool,
}

impl Cursor {
    fn poll(&mut self, profile: &Profile, now: Instant) -> Result<Option<Moment>> {
        let path =
            if let Some((kind, options)) = &profile.feed {
                if self.active.as_ref().is_none_or(|(at, _)| {
                    now.saturating_duration_since(*at) >= Duration::from_secs(2)
                }) {
                    self.active = Some((now, kind.latest(options)?));
                }
                self.active.as_ref().unwrap().1.as_path()
            } else {
                profile.file.as_deref().context("Choose a game log.")?
            };
        check_log(path)?;
        let mut file = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Choose a local log file."
        );
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the open file and local output structure live through this call.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let id = (
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
            meta.creation_time(),
        );
        let end = meta.len();
        let mut baseline = self.id != Some(id)
            || end < self.offset
            || end - self.offset
                > if profile.feed.is_some() {
                    4 << 20
                } else {
                    MAX_DELTA
                }
            || self
                .last
                .is_none_or(|last| now.saturating_duration_since(last) > MAX_AGE);
        // A common game-log rotation truncates and refills the same file
        // between polls. Verify a short boundary even on an unchanged length.
        if !baseline {
            let mut boundary = [0; 32];
            file.seek(SeekFrom::Start(self.offset - self.anchor.len() as u64))?;
            file.read_exact(&mut boundary[..self.anchor.len()])?;
            baseline = boundary[..self.anchor.len()] != self.anchor;
        }
        self.id = Some(id);
        self.last = Some(now);
        if baseline {
            self.offset = end;
            self.anchor.resize(end.min(32) as usize, 0);
            file.seek(SeekFrom::Start(end - self.anchor.len() as u64))?;
            file.read_exact(&mut self.anchor)?;
            self.line.clear();
            self.skipping = end > 0 && self.anchor.last() != Some(&b'\n');
            return Ok(None);
        }
        if end == self.offset {
            return Ok(None);
        }
        let mut delta = vec![0; (end - self.offset) as usize];
        file.read_exact(&mut delta)?;
        self.offset = end;
        self.anchor.extend_from_slice(&delta);
        self.anchor.drain(..self.anchor.len().saturating_sub(32));
        let mut hit = None;
        for byte in delta {
            if byte == b'\n' {
                if !self.skipping
                    && let Ok(line) = std::str::from_utf8(&self.line)
                {
                    hit = hit.max(profile.event(line.trim_end_matches('\r')));
                }
                self.line.clear();
                self.skipping = false;
            } else if self.line.len() >= MAX_LINE {
                self.skipping = true;
            } else if !self.skipping {
                self.line.push(byte);
            }
        }
        Ok(hit)
    }
}

#[derive(Clone, PartialEq, Eq, Default)]
enum Status {
    #[default]
    Idle,
    Watching,
    Unavailable(String),
    Stopped,
}

struct Worker {
    reports: Receiver<(Instant, Status, Option<Moment>)>,
    _stop: Sender<()>,
}

impl Worker {
    fn start(ctx: Context, profile: Profile) -> std::io::Result<Self> {
        let (send, reports) = mpsc::sync_channel(4);
        let (stop, done) = mpsc::channel();
        thread::Builder::new()
            .name("game log highlights".into())
            .spawn(move || {
                let mut cursor = Cursor::default();
                let mut last = Status::Idle;
                loop {
                    let now = Instant::now();
                    let (status, hit) = match cursor.poll(&profile, now) {
                        Ok(hit) => (Status::Watching, hit),
                        Err(error) => {
                            cursor = Cursor::default();
                            (Status::Unavailable(format!("{error:#}")), None)
                        }
                    };
                    if (last != status || hit.is_some())
                        && send.try_send((now, status.clone(), hit)).is_ok()
                    {
                        last = status;
                        ctx.request_repaint();
                    }
                    if !matches!(
                        done.recv_timeout(INTERVAL),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
            })?;
        Ok(Self {
            reports,
            _stop: stop,
        })
    }
}

/// The dialog for a log or its folder. A path that can't be read later is
/// refused here, with the reason.
#[derive(Default)]
struct Choice {
    dialog: Picker<Result<PathBuf>>,
    error: Option<String>,
}

impl Choice {
    fn open(
        &mut self,
        ctx: &Context,
        dialog: impl FnOnce() -> Option<PathBuf> + Send + 'static,
        check: fn(&Path) -> Result<()>,
    ) {
        self.error = None;
        self.dialog.open(ctx, move || {
            dialog().map(|path| check(&path).map(|()| path))
        });
    }

    fn take(&mut self) -> Option<PathBuf> {
        match self.dialog.take()? {
            Ok(path) => Some(path),
            Err(error) => {
                self.error = Some(format!("{error:#}"));
                None
            }
        }
    }
}

pub(super) struct Watcher {
    pub profile: Profile,
    draft: Profile,
    choice: Choice,
    worker: Option<Worker>,
    status: Status,
}

impl Watcher {
    pub fn new(profile: Profile) -> Self {
        Self {
            draft: profile.clone(),
            profile,
            choice: Default::default(),
            worker: None,
            status: Status::Idle,
        }
    }
    pub fn stop(&mut self) {
        self.worker = None;
        self.status = Status::Idle;
    }

    /// `ready` is also false during a save. Only a new reader waits for it, so
    /// events logged meanwhile still count.
    pub fn tick(&mut self, ctx: &Context, ready: bool) -> Option<(Instant, Moment)> {
        if !self.profile.enabled || !self.profile.configured() || (!ready && self.worker.is_none())
        {
            self.stop();
            return None;
        }
        if self.worker.is_none()
            && self.status != Status::Stopped
            && !cfg!(any(test, feature = "ui-smoke-test"))
        {
            match Worker::start(ctx.clone(), self.profile.clone()) {
                Ok(worker) => self.worker = Some(worker),
                Err(_) => self.status = Status::Stopped,
            }
        }
        let worker = self.worker.as_ref()?;
        let mut hit = None;
        for _ in 0..4 {
            match worker.reports.try_recv() {
                Ok((at, status, event)) => {
                    self.status = status;
                    if let Some(moment) = event
                        && at.elapsed() <= MAX_AGE
                    {
                        hit = Some((at, moment))
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.worker = None;
                    self.status = Status::Stopped;
                    break;
                }
            }
        }
        hit
    }

    pub fn show(&mut self, ui: &mut Ui) -> bool {
        let mut changed = false;
        card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 7.;
            ui.horizontal_wrapped(|ui| {
                ui.label(heading("Game log", 18.));
                let (label, tone) = if !self.profile.enabled {
                    ("Off", Tone::Muted)
                } else {
                    match &self.status {
                        Status::Idle => ("Waiting for replay", Tone::Info),
                        Status::Unavailable(_) => ("Log unavailable", Tone::Warning),
                        Status::Watching => ("Watching new lines", Tone::Success),
                        Status::Stopped => ("Reader stopped", Tone::Error),
                    }
                };
                badge(ui, label, tone);
            });
            ui.label(note(
                "Matching new log lines saves a replay from your selected source, \
                 even when another game has focus.",
            ));
            if let Some(file) = self.choice.take() {
                self.draft.file = Some(file);
            }
            if self.profile.enabled {
                if let Status::Unavailable(reason) = &self.status {
                    status(ui, reason, Tone::Warning);
                }
                ui.label(note(if self.profile.minecraft {
                    format!("Minecraft Java · {}", self.profile.player)
                } else {
                    format!("Custom text · {}", self.profile.text)
                }));
                if regular(ui, "Disable log highlights").clicked() {
                    self.profile.enabled = false;
                    self.draft = self.profile.clone();
                    changed = true;
                }
            } else {
                self.edit(ui);
                ui.horizontal_wrapped(|ui| {
                    if self.choice.dialog.busy() {
                        ui.disable();
                    }
                    if regular(ui, "Choose log…").clicked()
                        && !cfg!(any(test, feature = "ui-smoke-test"))
                    {
                        let minecraft = self.draft.minecraft;
                        let dialog = move || {
                            let mut chooser =
                                rfd::FileDialog::new().add_filter("Game logs", &["log", "txt"]);
                            if minecraft && let Some(base) = std::env::var_os("APPDATA") {
                                chooser = chooser.set_directory(
                                    PathBuf::from(base).join(".minecraft").join("logs"),
                                );
                            }
                            chooser.pick_file()
                        };
                        self.choice.open(ui.ctx(), dialog, check_log);
                    }
                    let enable = ui.add_enabled_ui(self.draft.configured(), |ui| {
                        primary(ui, "Enable log highlights")
                    });
                    if enable.inner.clicked() {
                        self.choice.error = None;
                        self.draft.enabled = true;
                        self.profile = self.draft.clone();
                        changed = true;
                    }
                    if self.profile.file.is_some() && flat(ui, "Forget log").clicked() {
                        self.profile = Profile::default();
                        self.draft = Profile::default();
                        self.choice.error = None;
                        changed = true;
                    }
                });
                if let Some(error) = &self.choice.error {
                    status(ui, error, Tone::Error);
                }
            }
            if let Some(path) = &self.draft.file {
                ui.label(note(path.display().to_string()));
            }
        });
        changed
    }

    fn edit(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            for (mc, label) in [(true, "Minecraft Java"), (false, "Custom text")] {
                if segment(ui, label, self.draft.minecraft == mc).clicked() {
                    self.draft.minecraft = mc;
                }
            }
        });
        if self.draft.minecraft {
            ui.add(
                TextEdit::singleline(&mut self.draft.player)
                    .hint_text("Your Java player name")
                    .char_limit(16)
                    .desired_width(ui.available_width()),
            );
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut self.draft.kills, "Player kills");
                ui.checkbox(&mut self.draft.advancements, "Advancements");
            });
            ui.label(note(
                "Use latest.log with English system messages. Matches melee and bow kills.",
            ));
        } else {
            ui.add(
                TextEdit::singleline(&mut self.draft.text)
                    .hint_text("Exact event text")
                    .char_limit(100)
                    .desired_width(ui.available_width()),
            );
            ui.label(note(
                "At least three characters. Matching is case-sensitive and can include chat.",
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};

    #[test]
    fn minecraft_filters_local_system_messages() {
        let mut p = Profile {
            player: "Ada_1".into(),
            ..Default::default()
        };
        let event = |text: &str| format!("[03:04:05] [Render thread/INFO]: [System] [CHAT] {text}");
        assert_eq!(
            p.event(&event("Ada_1 has made the advancement [First]")),
            Some(Moment::Advancement)
        );
        assert_eq!(
            p.event(&event("Other was shot by Ada_1 using [Bow]")),
            Some(Moment::MinecraftKill)
        );
        assert_eq!(p.event(&event("Ada_1 was slain by Other")), None);
        assert_eq!(p.event(&event("Other was slain by Ada_12")), None);
        assert_eq!(p.event(&event("<Friend> Other was shot by Ada_1")), None);
        assert_eq!(
            p.event("[Render thread/INFO]: [CHAT] <Other> [System] [CHAT] Other was shot by Ada_1"),
            None
        );
        let older = |text: &str| format!("[03:04:05] [Render thread/INFO]: [CHAT] {text}");
        assert_eq!(
            p.event(&older("Ada_1 has made the advancement [First]")),
            Some(Moment::Advancement)
        );
        assert_eq!(
            p.event(&older(
                "Ada_1 has just earned the achievement [Taking Inventory]"
            )),
            Some(Moment::Advancement)
        );
        assert_eq!(
            p.event(&older("Other was slain by Ada_1")),
            Some(Moment::MinecraftKill)
        );
        assert_eq!(p.event(&older("<Friend> Other was slain by Ada_1")), None);
        assert_eq!(
            p.event(&older("<Ada_1> Ada_1 has made the advancement [First]")),
            None
        );
        p.kills = false;
        assert_eq!(p.event(&event("Other was slain by Ada_1")), None);
    }

    #[test]
    fn a_reader_starts_when_ready_and_keeps_collecting_during_a_save() {
        let dir = tempfile::tempdir_in(std::path::absolute("target").unwrap()).unwrap();
        let path = dir.path().join("local-game.log");
        fs::write(&path, b"Victory\n").unwrap();
        let profile = Profile {
            file: Some(path.clone()),
            enabled: true,
            minecraft: false,
            text: "Victory".into(),
            ..Default::default()
        };
        let ctx = Context::default();
        let mut watcher = Watcher::new(profile.clone());
        assert!(watcher.tick(&ctx, false).is_none());
        assert!(watcher.worker.is_none());
        let worker = Worker::start(ctx.clone(), profile).unwrap();
        let (_, status, hit) = worker.reports.recv_timeout(Duration::from_secs(4)).unwrap();
        assert!(status == Status::Watching && hit.is_none());
        watcher.worker = Some(worker);
        File::options()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"Victory\n")
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(4);
        let mut result = None;
        while result.is_none() && Instant::now() < deadline {
            result = watcher.tick(&ctx, false);
            thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(result.map(|(_, event)| event), Some(Moment::LogMatch));
        assert!(watcher.worker.is_some());
        watcher.stop();
        assert!(watcher.worker.is_none());
        // A reader that failed is tried again after the next save.
        watcher.status = Status::Stopped;
        assert!(watcher.tick(&ctx, false).is_none());
        assert!(watcher.status == Status::Idle);
    }

    #[test]
    fn a_refused_path_keeps_its_reason() {
        let dir = tempfile::tempdir_in(std::path::absolute("target").unwrap()).unwrap();
        let log = dir.path().join("latest.log");
        assert!(check_log(&log).is_ok());
        assert!(check_log(&dir.path().join("latest.exe")).is_err());
        assert!(check_log(Path::new(r"\\server\share\latest.log")).is_err());
        let profile = Profile {
            file: Some(log),
            minecraft: false,
            text: "Victory".into(),
            ..Default::default()
        };
        let worker = Worker::start(Context::default(), profile).unwrap();
        let (_, status, _) = worker.reports.recv_timeout(Duration::from_secs(4)).unwrap();
        assert!(matches!(status, Status::Unavailable(reason) if !reason.is_empty()));
    }

    #[test]
    fn starts_at_end_and_skips_rotation_backlog_and_partial_lines() {
        let dir = tempfile::tempdir_in(std::path::absolute("target").unwrap()).unwrap();
        let path = dir.path().join("latest.log");
        let p = Profile {
            minecraft: false,
            file: Some(path.clone()),
            text: "won".into(),
            ..Default::default()
        };
        assert!(p.configured());
        assert!(!p.enabled);
        let append = |data: &[u8]| {
            File::options()
                .append(true)
                .open(&path)
                .unwrap()
                .write_all(data)
                .unwrap()
        };
        let mut cursor = Cursor::default();
        let at = Instant::now();
        fs::write(&path, b"won\nwo").unwrap();
        assert_eq!(cursor.poll(&p, at).unwrap(), None);
        append(b"n\nwo");
        assert_eq!(cursor.poll(&p, at).unwrap(), None);
        append(b"n\r\n");
        assert_eq!(cursor.poll(&p, at).unwrap(), Some(Moment::LogMatch));
        assert_eq!(cursor.poll(&p, at).unwrap(), None);
        fs::write(&path, b"replaced with a longer line, won\n").unwrap();
        assert_eq!(cursor.poll(&p, at).unwrap(), None);
        append(&vec![b'x'; MAX_LINE + 1]);
        append(b"won\n");
        assert_eq!(cursor.poll(&p, at).unwrap(), None);
        append(&vec![b'\n'; MAX_DELTA as usize]);
        append(b"won\n");
        assert_eq!(cursor.poll(&p, at).unwrap(), None);
        append(b"won\n");
        assert_eq!(cursor.poll(&p, at + Duration::from_secs(3)).unwrap(), None);
        append(b"won\n");
        assert_eq!(
            cursor.poll(&p, at + Duration::from_secs(4)).unwrap(),
            Some(Moment::LogMatch)
        );
    }
}
