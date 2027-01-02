//! Working folders that outlive a crash or power loss. Each one holds a lock
//! file open, so a later scan can tell abandoned folders from live ones. Old
//! replay buffers are discarded and unfinished recordings are joined.
use super::{
    DISK_RESERVE, Event, Options, check_ffmpeg, output_at,
    platform::free_bytes,
    replay,
    storage::{self, check_directory},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::HashMap,
    fmt::Write,
    fs::{self, File},
    io::{ErrorKind, Read, Write as _},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub(super) const RECORDING: &str = ".vectorpanel-recording-";
pub(super) const CLIP: &str = ".vectorpanel-clip-";
pub(super) const BUFFER: &str = ".vectorpanel-buffer-";
pub(super) const LIST: &str = "clips.ffconcat";
const LOCK: &str = "in-use.lock";
const FAILED: &str = "join-failed.txt";
const RECOVERED: &str = "recovered.ffconcat";
// Older versions keep no lock file, and may be recording right now. A live
// folder gains a segment every second, which updates its own timestamp.
const UNLOCKED_AGE: Duration = Duration::from_secs(24 * 60 * 60);

pub(super) struct Folder {
    // Closed before the folder is removed.
    _lock: File,
    dir: TempDir,
}

impl Folder {
    pub fn create(parent: &Path, prefix: &str) -> Result<Self> {
        let dir = tempfile::Builder::new().prefix(prefix).tempdir_in(parent)?;
        let lock = File::options()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(dir.path().join(LOCK))?;
        Ok(Self { _lock: lock, dir })
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Leave the folder unlocked on disk for the next scan.
    pub fn keep(self) -> PathBuf {
        self.dir.keep()
    }
}

#[derive(Default)]
pub(crate) struct Recovery {
    job: Option<(JoinHandle<bool>, Receiver<Event>)>,
    scanned: Option<(PathBuf, Option<PathBuf>)>,
    unavailable: bool,
}

impl Recovery {
    /// Scans on a worker thread at start-up and after the folder or encoder
    /// changes. Returns what there is to tell the user.
    pub fn tick(&mut self, options: &Options) -> Vec<Event> {
        if cfg!(any(test, feature = "ui-smoke-test")) {
            return Vec::new();
        }
        if let Some((job, events)) = &self.job {
            // Read events after the check so the last one cannot be missed.
            let finished = job.is_finished();
            let events = events.try_iter().collect();
            if finished && let Some((job, _)) = self.job.take() {
                self.unavailable = !job.join().unwrap_or(true);
            }
            return events;
        }
        if self
            .scanned
            .as_ref()
            .is_some_and(|(folder, ffmpeg)| *folder == options.folder && *ffmpeg == options.ffmpeg)
        {
            return Vec::new();
        }
        self.scanned = Some((options.folder.clone(), options.ffmpeg.clone()));
        let options = options.clone();
        let (send, events) = mpsc::channel();
        self.job = thread::Builder::new()
            .name("capture-recovery".into())
            .spawn(move || scan(&options, UNLOCKED_AGE, &send).is_ok())
            .ok()
            .map(|job| (job, events));
        Vec::new()
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// A failed capture may have left its segments behind.
    pub fn rescan(&mut self) {
        self.scanned = None;
    }

    /// The folder can be used now. Its drive may have been away before.
    pub fn available(&mut self) {
        if std::mem::take(&mut self.unavailable) {
            self.scanned = None;
        }
    }
}

/// Fails only if the capture folder can't be reached.
fn scan(options: &Options, unlocked_age: Duration, events: &Sender<Event>) -> Result<()> {
    check_directory(&options.folder)?;
    let mut roots = vec![options.folder.clone()];
    let games = options.folder.join("Games");
    if check_directory(&games).is_ok() {
        roots.extend(
            fs::read_dir(games)?
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| check_directory(path).is_ok()),
        );
    }
    let mut recordings = Vec::new();
    for root in roots {
        for entry in fs::read_dir(root).into_iter().flatten().flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(prefix) = [RECORDING, CLIP, BUFFER].into_iter().find(|prefix| {
                name.strip_prefix(prefix).is_some_and(|id| {
                    id.len() == 6 && id.bytes().all(|b| b.is_ascii_alphanumeric())
                })
            }) else {
                continue;
            };
            let path = entry.path();
            if check_directory(&path).is_err() || !working_files(&path) {
                continue;
            }
            let Some(lock) = claim(&path, unlocked_age) else {
                continue;
            };
            if prefix == RECORDING {
                recordings.push((path, lock));
            } else {
                discard(&path, lock);
            }
        }
    }
    for (path, lock) in recordings {
        if let Err(error) = recover(&path, lock, options, events) {
            let _ = events.send(Event::SaveFailed(format!(
                "Could not recover an interrupted recording. {error:#} The files are kept in {}.",
                path.display()
            )));
        }
    }
    Ok(())
}

// A prefix alone is not enough to claim or remove a directory. An older
// version may have no lock at all. Leave unknown files and links untouched.
fn working_files(path: &Path) -> bool {
    let Ok(files) = fs::read_dir(path) else {
        return false;
    };
    let mut recognized = false;
    for entry in files {
        let Ok(entry) = entry else { return false };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return false;
        };
        if !matches!(
            name,
            LOCK | FAILED | LIST | RECOVERED | "clips.csv" | "clips.csv.tmp" | "video.mkv"
        ) && replay::segment_id(name).is_none()
        {
            return false;
        }
        let Ok(meta) = entry.metadata() else {
            return false;
        };
        if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
        recognized |=
            matches!(name, LOCK | LIST | "clips.csv") || replay::segment_id(name).is_some();
    }
    recognized
}

fn claim(path: &Path, unlocked_age: Duration) -> Option<File> {
    let mut lock = File::options();
    lock.write(true).share_mode(0);
    match lock.open(path.join(LOCK)) {
        Ok(lock) => Some(lock),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let age = fs::metadata(path).ok()?.modified().ok()?.elapsed().ok()?;
            if age < unlocked_age {
                return None;
            }
            lock.create_new(true).open(path.join(LOCK)).ok()
        }
        Err(_) => None,
    }
}

fn discard(path: &Path, lock: File) {
    drop(lock);
    let _ = fs::remove_dir_all(path);
}

struct Clip {
    id: u64,
    name: String,
    bytes: u64,
}

fn clips(folder: &Path) -> Result<Vec<Clip>> {
    let mut clips = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(id) = replay::segment_id(&name) {
            // A directory entry can be out of date for a hard link.
            let bytes = fs::symlink_metadata(entry.path())?.len();
            clips.push(Clip { id, name, bytes });
        }
    }
    clips.sort_unstable_by_key(|clip| clip.id);
    Ok(clips)
}

// A power cut can leave the last segments empty or filled with zeros, and one
// of those would stop the whole join.
fn playable(path: &Path) -> Result<bool> {
    let mut magic = [0; 4];
    match File::open(path)?.read_exact(&mut magic) {
        Ok(()) => Ok(magic == [0x1a, 0x45, 0xdf, 0xa3]),
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error.into()),
    }
}

// The saved list has the exact durations, but its end may be missing or torn.
fn join_list(saved: &str, clips: &[Clip]) -> String {
    let mut durations = HashMap::new();
    let mut lines = saved.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(name) = line.strip_prefix("file ")
            && let Some(duration) = lines
                .peek()
                .and_then(|next| next.strip_prefix("duration "))
                .filter(|s| s.split_once('.').is_some_and(|(_, tail)| tail.len() == 6))
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|d| d.is_finite() && *d > 0.)
        {
            durations.insert(name, duration);
        }
    }
    let mut list = String::from(replay::LIST_HEADER);
    for clip in clips {
        let _ = writeln!(list, "file {}", clip.name);
        if let Some(duration) = durations.get(clip.name.as_str()) {
            let _ = writeln!(list, "duration {duration:.6}");
        }
    }
    list
}

fn recover(path: &Path, lock: File, options: &Options, events: &Sender<Event>) -> Result<()> {
    let clips = clips(path)?;
    let Some(last) = clips.last() else {
        ensure!(
            !path.join("video.mkv").try_exists()?,
            "Only the unfinished output is left."
        );
        discard(path, lock);
        return Ok(());
    };
    let ffmpeg = options
        .ffmpeg
        .as_deref()
        .context("Choose FFmpeg in Capture to finish it.")?;
    let failed = path.join(FAILED);
    let encoder = ffmpeg.to_string_lossy();
    if fs::metadata(&failed).is_ok_and(|m| m.len() == encoder.len() as u64)
        && fs::read_to_string(&failed).is_ok_and(|tried| tried == encoder)
    {
        // The user has already been told about this one.
        return Ok(());
    }
    check_ffmpeg(ffmpeg)?;
    let ended = fs::metadata(path.join(&last.name))?.modified()?;
    let mut readable = Vec::new();
    for clip in clips {
        if playable(&path.join(&clip.name))? {
            readable.push(clip);
        }
    }
    ensure!(!readable.is_empty(), "No readable recording segments.");
    let bytes = readable
        .iter()
        .try_fold(0_u64, |sum, clip| sum.checked_add(clip.bytes))
        .context("Recording too large.")?;
    let root = path.parent().context("Missing capture folder.")?;
    ensure!(
        free_bytes(root)? > bytes.saturating_add(DISK_RESERVE),
        "Free {:.1} GB on this drive and restart VectorPanel to finish it.",
        bytes.saturating_add(DISK_RESERVE) as f64 / 1e9
    );
    // An interrupted save leaves an incomplete copy.
    let video = path.join("video.mkv");
    if let Err(error) = fs::remove_file(&video)
        && error.kind() != ErrorKind::NotFound
    {
        return Err(error.into());
    }
    let mut saved = Vec::new();
    if let Ok(list) = File::open(path.join(LIST)) {
        let _ = list
            .take(128 * (readable.len() as u64 + 1))
            .read_to_end(&mut saved);
    }
    // Never truncate an existing file, which could have another hard link.
    let manifest = path.join(RECOVERED);
    if let Err(error) = fs::remove_file(&manifest)
        && error.kind() != ErrorKind::NotFound
    {
        return Err(error.into());
    }
    File::create_new(manifest)?
        .write_all(join_list(&String::from_utf8_lossy(&saved), &readable).as_bytes())?;
    let joined = {
        let mut process = replay::join(ffmpeg, path, RECOVERED, &video)?;
        let started = Instant::now();
        let exit = loop {
            if let Some(exit) = process.process.try_wait()? {
                break exit;
            }
            ensure!(
                started.elapsed() < Duration::from_secs(300 + bytes / 5_000_000),
                "Joining it timed out."
            );
            thread::sleep(Duration::from_millis(100));
        };
        if exit.success() && fs::metadata(&video).is_ok_and(|m| m.len() > 512) {
            Ok(())
        } else {
            Err(process.diagnostic())
        }
    };
    if let Err(reason) = joined {
        let _ = fs::remove_file(&video);
        let _ = fs::remove_file(&failed);
        let _ = File::create_new(failed).and_then(|mut f| f.write_all(encoder.as_bytes()));
        bail!("{reason}");
    }
    let (mut budget, untracked) = match storage::Budget::attach(options) {
        Ok(budget) => (budget, None),
        Err(error) => (None, Some(error)),
    };
    let file = output_at(root, "Recording", ended.into())?;
    let size = fs::metadata(&video)?.len();
    replay::persist_video(&video, file, true, size, &mut budget, events)?;
    drop(budget);
    if let Some(error) = untracked {
        let _ = events.send(Event::StorageWarning(format!(
            "The recovered recording is not counted in the storage limit. {error:#}"
        )));
    }
    // Renamed first, so an interrupted removal can't be joined again.
    drop(lock);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let spent = path.with_file_name(name.replacen(RECORDING, CLIP, 1));
    let spent = if fs::rename(path, &spent).is_ok() {
        spent
    } else {
        path.to_owned()
    };
    let _ = fs::remove_dir_all(spent);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> Result<TempDir> {
        Ok(tempfile::tempdir_in(std::path::absolute("target")?)?)
    }

    fn abandoned(root: &Path, prefix: &str, id: &str) -> Result<PathBuf> {
        let path = root.join(format!("{prefix}{id}"));
        fs::create_dir_all(&path)?;
        fs::write(path.join("clip-000.mkv"), b"\x1a\x45\xdf\xa3 segment")?;
        Ok(path)
    }

    #[test]
    fn only_abandoned_buffers_are_removed_and_recordings_stay_until_joined() -> Result<()> {
        let root = folder()?;
        let game = root.path().join("Games").join("Test");
        let options = Options {
            folder: root.path().to_owned(),
            ..Default::default()
        };
        let buffer = abandoned(root.path(), BUFFER, "aB3dE6")?;
        let clip = abandoned(&game, CLIP, "000001")?;
        let recording = abandoned(&game, RECORDING, "000002")?;
        let unrelated = abandoned(root.path(), BUFFER, "my copy")?;
        let edited = abandoned(root.path(), BUFFER, "000004")?;
        fs::write(edited.join("notes.txt"), "keep this")?;
        for path in [&buffer, &clip, &recording] {
            fs::write(path.join(LOCK), b"")?;
        }
        let empty = Folder::create(root.path(), RECORDING)?.keep();
        let live = Folder::create(root.path(), BUFFER)?;
        // A folder without a lock file may belong to an older version.
        let older = abandoned(root.path(), BUFFER, "000003")?;
        let (send, events) = mpsc::channel();
        scan(&options, UNLOCKED_AGE, &send)?;
        assert!(!buffer.exists() && !clip.exists() && !empty.exists());
        assert!(live.path().exists() && older.exists() && unrelated.exists());
        assert!(recording.join("clip-000.mkv").exists());
        let Ok(Event::SaveFailed(message)) = events.try_recv() else {
            panic!("An unfinished recording was not mentioned")
        };
        assert!(message.contains("Choose FFmpeg") && message.contains("000002"));
        assert!(events.try_recv().is_err());
        scan(&options, Duration::ZERO, &send)?;
        assert!(!older.exists() && live.path().exists());
        assert_eq!(fs::read_to_string(edited.join("notes.txt"))?, "keep this");
        assert!(!edited.join(LOCK).exists());
        let path = live.path().to_owned();
        drop(live);
        assert!(!path.exists());
        Ok(())
    }

    #[test]
    fn a_lone_video_is_reported_and_kept_for_manual_recovery() -> Result<()> {
        let root = folder()?;
        let options = Options {
            folder: root.path().to_owned(),
            ..Default::default()
        };
        let recording = Folder::create(root.path(), RECORDING)?.keep();
        fs::write(recording.join("video.mkv"), b"possibly complete")?;
        let (send, events) = mpsc::channel();
        scan(&options, UNLOCKED_AGE, &send)?;
        assert!(matches!(events.try_recv(), Ok(Event::SaveFailed(_))));
        assert_eq!(fs::read(recording.join("video.mkv"))?, b"possibly complete");
        Ok(())
    }

    #[test]
    fn a_failed_join_keeps_every_segment() -> Result<()> {
        let root = folder()?;
        let ffmpeg = root.path().join("ffmpeg.exe");
        fs::write(&ffmpeg, b"not a program")?;
        let recording = abandoned(root.path(), RECORDING, "000001")?;
        fs::write(recording.join(LOCK), b"")?;
        fs::write(recording.join("video.mkv"), b"incomplete")?;
        let options = Options {
            folder: root.path().to_owned(),
            ffmpeg: Some(ffmpeg),
            ..Default::default()
        };
        let (send, events) = mpsc::channel();
        scan(&options, UNLOCKED_AGE, &send)?;
        assert!(matches!(events.try_recv(), Ok(Event::SaveFailed(_))));
        assert!(recording.join("clip-000.mkv").exists());
        assert!(!recording.join("video.mkv").exists());
        Ok(())
    }

    #[test]
    #[ignore = "Synthetic video only, joined by the specified local FFmpeg"]
    fn an_interrupted_recording_becomes_a_normal_file() -> Result<()> {
        let ffmpeg = PathBuf::from(
            std::env::var_os("VECTORPANEL_TEST_FFMPEG").context("Supply ffmpeg.exe")?,
        );
        let root = folder()?;
        let recording = root.path().join(format!("{RECORDING}000001"));
        fs::create_dir(&recording)?;
        let made = std::process::Command::new(&ffmpeg)
            .current_dir(&recording)
            .args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=320x180:rate=30:duration=4")
            .args(["-c:v", "mpeg4", "-g", "30", "-bf", "0", "-f", "segment"])
            .args(["-segment_time", "1", "-reset_timestamps", "1"])
            .arg("clip-%03d.mkv")
            .status()?;
        ensure!(made.success(), "No test video.");
        fs::write(recording.join("clip-009.mkv"), [0; 4096])?;
        fs::write(recording.join(LOCK), b"")?;
        let options = Options {
            folder: root.path().to_owned(),
            ffmpeg: Some(ffmpeg),
            ..Default::default()
        };
        let (send, events) = mpsc::channel();
        scan(&options, UNLOCKED_AGE, &send)?;
        let Ok(Event::Saved { path, .. }) = events.try_recv() else {
            panic!("The recording was not recovered")
        };
        assert!(path.is_file() && events.try_recv().is_err());
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn the_join_list_survives_a_torn_or_missing_end() -> Result<()> {
        let root = folder()?;
        for id in [10, 2, 1, 3] {
            fs::write(root.path().join(format!("clip-{id:03}.mkv")), b"x")?;
        }
        fs::write(root.path().join("clip-4.mkv"), b"x")?;
        let clips = clips(root.path())?;
        let saved = "ffconcat version 1.0\nfile clip-001.mkv\nduration 1.000000\n\
                     file clip-002.mkv\nduration 0.966667\nfile clip-003.mkv\nduration 1.0";
        assert_eq!(
            join_list(saved, &clips),
            "ffconcat version 1.0\nfile clip-001.mkv\nduration 1.000000\n\
             file clip-002.mkv\nduration 0.966667\nfile clip-003.mkv\nfile clip-010.mkv\n"
        );
        fs::write(root.path().join("zeros.mkv"), [0; 64])?;
        assert!(!playable(&root.path().join("zeros.mkv"))?);
        assert!(!playable(&root.path().join("clip-001.mkv"))?);
        Ok(())
    }
}
