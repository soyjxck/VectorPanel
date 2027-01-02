//! One encoder produces independently decodable, immutable one-second segments.
//! The replay history and the recording each retain the segments they need.
//! Starting or stopping either output never reopens a source or changes audio.
use super::{
    Action, Event, Mode, Options, Process, free_bytes, output,
    recovery::{BUFFER, CLIP, Folder, LIST, RECORDING},
    storage::Budget,
};
use anyhow::{Context, Result, ensure};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{Receiver, Sender},
    time::{Duration, Instant},
};
use tempfile::TempPath;

pub(super) const SPARE: u32 = 8;
pub(super) const LIST_HEADER: &str = "ffconcat version 1.0\n";

fn segment_name(id: u64) -> String {
    format!("clip-{id:03}.mkv")
}

pub(super) fn segment_id(name: &str) -> Option<u64> {
    let id = name.strip_prefix("clip-")?.strip_suffix(".mkv")?;
    let id = id.parse().ok()?;
    (segment_name(id) == name).then_some(id)
}

#[derive(Clone, Copy, Debug)]
struct Segment {
    id: u64,
    duration: f64,
}

impl Segment {
    fn name(self) -> String {
        segment_name(self.id)
    }

    fn parse(line: &str) -> Result<Self> {
        let mut fields = line.split(',');
        let name = fields.next().unwrap_or_default();
        let id = segment_id(name).context("Invalid segment name.")?;
        let start: f64 = fields
            .next()
            .context("Missing segment timestamp.")?
            .parse()?;
        let end: f64 = fields
            .next()
            .context("Missing segment timestamp.")?
            .parse()?;
        let segment = Self {
            id,
            duration: end - start,
        };
        ensure!(
            id < u64::from(u32::MAX)
                && fields.next().is_none()
                && start >= 0.
                && end.is_finite()
                && end > start,
            "Invalid capture index."
        );
        Ok(segment)
    }
}

// NTFS hard links can safely be shared because sequence numbers never wrap.
// An output on an exFAT volume falls back to copying an immutable segment.
struct Archive {
    // Written as segments arrive, so a crash leaves a recording to recover.
    manifest: File,
    folder: Folder,
    bytes: u64,
    recording: bool,
}

impl Archive {
    fn new(opts: &Options, recording: bool) -> Result<Self> {
        let folder = Folder::create(&opts.folder, if recording { RECORDING } else { CLIP })?;
        let mut manifest = File::create_new(folder.path().join(LIST))?;
        manifest.write_all(LIST_HEADER.as_bytes())?;
        Ok(Self {
            manifest,
            folder,
            bytes: 0,
            recording,
        })
    }

    fn add(&mut self, ring: &Path, segment: Segment) -> Result<()> {
        let name = segment.name();
        let original = ring.join(&name);
        let info = fs::symlink_metadata(&original)?;
        ensure!(info.is_file() && info.len() > 0, "Missing capture segment.");
        let dest = self.folder.path().join(&name);
        if fs::hard_link(&original, &dest).is_err() {
            ensure!(!dest.try_exists()?, "Repeated capture segment.");
            ensure!(
                fs::copy(&original, dest)? == info.len(),
                "Incomplete segment copy."
            );
        }
        self.bytes += info.len();
        // Anchor audio packets straddling a GOP to the video clock.
        let entry = format!("file {name}\nduration {:.6}\n", segment.duration);
        self.manifest.write_all(entry.as_bytes())?;
        Ok(())
    }

    fn preserve(self, reason: anyhow::Error) -> anyhow::Error {
        // A failed long recording must remain recoverable. Never retain
        // a discarded replay buffer or an empty recording.
        if !self.recording || self.bytes == 0 {
            return reason;
        }
        let folder = self.folder.keep();
        reason.context(format!("Recording segments kept in {}.", folder.display()))
    }

    fn export(self, opts: &Options) -> Result<Export> {
        let file = self.folder.path().join("video.mkv");
        let run = || -> Result<Process> {
            ensure!(self.bytes > 0, "No complete video frames yet.");
            let ffmpeg = opts.ffmpeg.as_deref().context("Choose FFmpeg first.")?;
            join(ffmpeg, self.folder.path(), LIST, &file)
        };
        match run() {
            Ok(process) => Ok(Export {
                process,
                file,
                started: Instant::now(),
                archive: self,
            }),
            Err(error) => Err(self.preserve(error)),
        }
    }
}

/// Join the listed segments without encoding them again.
pub(super) fn join(ffmpeg: &Path, folder: &Path, list: &str, file: &Path) -> Result<Process> {
    let mut cmd = Command::new(ffmpeg);
    cmd.current_dir(folder)
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-xerror",
            "-f",
            "concat",
            "-safe",
            "1",
            "-i",
            list,
            "-map",
            "0:v:0",
            "-map",
            "0:a?",
            "-c",
            "copy",
            "-n",
            "-f",
            "matroska",
        ])
        .arg(file);
    Process::spawn(&mut cmd, folder)
}

struct Export {
    process: Process,
    file: PathBuf,
    started: Instant,
    archive: Archive,
}

impl Export {
    fn poll(
        &mut self,
        opts: &Options,
        budget: &mut Option<Budget>,
        reserved: u64,
        events: &Sender<Event>,
    ) -> Result<bool> {
        let Some(exit) = self.process.process.try_wait()? else {
            ensure!(
                self.started.elapsed() < Duration::from_secs(30 + self.archive.bytes / 25_000_000),
                "Video export timed out."
            );
            return Ok(false);
        };
        ensure!(exit.success(), "{}", self.process.diagnostic());
        let bytes = fs::metadata(&self.file)?.len();
        ensure!(bytes > 512, "No video was written.");
        let file = output(
            &opts.folder,
            if self.archive.recording {
                "Recording"
            } else {
                "Replay"
            },
        )?;
        persist_video(
            &self.file,
            file,
            self.archive.recording,
            bytes.saturating_add(reserved),
            budget,
            events,
        )?;
        Ok(true)
    }
}

// The storage limit stops a growing recording. Its last completed segment
// may cross that limit. Deliver those frames and account for them even then.
// A replay is optional and must always fit alongside the original recording.
pub(super) fn persist_video(
    source: &Path,
    file: PathBuf,
    recording: bool,
    incoming: u64,
    budget: &mut Option<Budget>,
    events: &Sender<Event>,
) -> Result<()> {
    let mut warning = None;
    if let Some(budget) = budget
        && let Err(error) = budget.reserve(incoming)
    {
        if !recording {
            return Err(error);
        }
        warning = Some(format!(
            "Recording saved beyond the storage limit. {error:#}"
        ));
    }
    TempPath::try_from_path(source)?.persist_noclobber(&file)?;
    let _ = events.send(Event::Saved {
        path: file.clone(),
        replay: !recording,
    });
    if let Some(budget) = budget
        && let Err(error) = budget.track(&file)
    {
        warning = Some(format!(
            "Video saved to {}. Could not update the storage index. {error:#}",
            file.display()
        ));
    }
    if let Some(msg) = warning {
        let _ = events.send(Event::StorageWarning(msg));
    }
    Ok(())
}

pub(super) struct Buffer {
    ring: Folder,
    budget: Option<Budget>,
    // The writer publishes a short rolling CSV of *closed* segments.
    next: u64,
    refresh: Instant,
    history: VecDeque<Segment>,
    replay_from: Option<u64>,
    recording: Option<(u64, Archive)>,
    recording_export: Option<Export>,
    pending: Option<(Instant, u64)>,
    snapshot: Option<(VecDeque<Segment>, Archive)>,
    saving: Option<Export>,
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // Last-resort recovery on IO failures, stalled encoders or a worker
        // panic. Only explicit recordings survive, never the replay history.
        let interrupted = || anyhow::anyhow!("Recording interrupted.");
        if let Some((_, recording)) = self.recording.take() {
            let _ = recording.preserve(interrupted());
        }
        if let Some(job) = self.recording_export.take() {
            drop(job.process);
            let _ = job.archive.preserve(interrupted());
        }
    }
}

impl Buffer {
    pub fn configure(
        cmd: &mut Command,
        opts: &Options,
        budget: Option<Budget>,
        mode: Mode,
    ) -> Result<Self> {
        let ring = Folder::create(&opts.folder, BUFFER)?;
        if opts.nvenc {
            cmd.args(["-forced-idr", "1"]);
        }
        cmd.current_dir(ring.path()).args([
            "-g",
            &opts.fps.to_string(),
            "-bf",
            "0",
            "-force_key_frames",
            "expr:gte(t,n_forced)",
            "-f",
            "segment",
            "-segment_time",
            "1",
            "-segment_list_size",
            &SPARE.to_string(),
            "-segment_list_type",
            "csv",
            "-segment_list",
            "clips.csv",
            "-reset_timestamps",
            "1",
            "-segment_format",
            "matroska",
            "-n",
            "clip-%03d.mkv",
        ]);
        Ok(Self {
            ring,
            budget,
            next: 0,
            refresh: Instant::now(),
            history: VecDeque::new(),
            replay_from: mode.replaying().then_some(0),
            recording: if mode.recording() {
                Some((0, Archive::new(opts, true)?))
            } else {
                None
            },
            recording_export: None,
            pending: None,
            snapshot: None,
            saving: None,
        })
    }

    pub fn recording(&self) -> bool {
        self.recording.is_some()
    }

    pub fn has_video(&self) -> bool {
        self.next > 0
    }

    pub fn copying(&self) -> bool {
        self.snapshot.is_some()
    }

    pub fn cancel(&mut self) {
        self.pending = None;
        self.snapshot = None;
        self.saving = None;
    }

    fn collect(&mut self, opts: &Options) -> Result<()> {
        let index = self.ring.path().join("clips.csv");
        if !index.try_exists()? {
            self.refresh = Instant::now();
            return Ok(());
        }
        ensure!(
            fs::symlink_metadata(&index)?.is_file() && fs::metadata(&index)?.len() < 8192,
            "Invalid capture index."
        );
        let csv = fs::read_to_string(index)?;
        for segment in csv.lines().map(Segment::parse) {
            let segment = segment?;
            if segment.id < self.next {
                continue;
            }
            ensure!(
                segment.id == self.next,
                "Capture could not keep up with the encoder."
            );
            if let Some((from, archive)) = &mut self.recording
                && segment.id >= *from
            {
                archive.add(self.ring.path(), segment)?;
            }
            self.history.push_back(segment);
            self.next += 1;
        }
        self.refresh = Instant::now();
        let from = self
            .replay_from
            .unwrap_or(self.next)
            .max(self.next.saturating_sub(opts.seconds.into()));
        // Segments awaiting a private snapshot must survive until linked.
        let keep = self
            .snapshot
            .as_ref()
            .and_then(|s| s.0.front())
            .map_or(from, |s| from.min(s.id));
        while self.history.front().is_some_and(|s| s.id < keep) {
            let segment = self.history.front().unwrap();
            // FFmpeg lists a segment just before closing it, and a virus
            // scanner can hold it too. Try again on the next pass.
            if fs::remove_file(self.ring.path().join(segment.name())).is_err() {
                break;
            }
            self.history.pop_front();
        }
        Ok(())
    }

    pub fn change(&mut self, opts: &Options, mode: Mode) -> Result<()> {
        self.collect(opts)?;
        // Skip the open segment when enabling a feature. It may contain
        // material from before the click, including earlier microphone audio.
        let first = self.next + 1;
        if mode.replaying() && self.replay_from.is_none() {
            ensure!(
                free_bytes(&opts.folder)? > opts.replay_space_bytes() + self.unwritten(),
                "Not enough room for instant replay alongside this recording."
            );
        }
        if !mode.replaying() {
            ensure!(
                self.pending.is_none() && self.snapshot.is_none() && self.saving.is_none(),
                "Wait for the replay save to finish first."
            );
        }
        if mode.recording() && self.recording.is_none() {
            ensure!(
                self.recording_export.is_none(),
                "The previous recording is still saving."
            );
            self.recording = Some((first, Archive::new(opts, true)?));
        }
        if !mode.recording()
            && let Some((_, archive)) = self.recording.as_ref()
        {
            ensure!(
                archive.bytes > 0,
                "Wait for the first complete second of video."
            );
            self.end_recording(opts)?;
        }
        self.replay_from = mode.replaying().then(|| self.replay_from.unwrap_or(first));
        Ok(())
    }

    fn end_recording(&mut self, opts: &Options) -> Result<()> {
        if let Some((_, archive)) = self.recording.take() {
            self.recording_export = Some(archive.export(opts)?);
        }
        Ok(())
    }

    pub fn reserved(&self) -> u64 {
        self.recording.as_ref().map_or(0, |r| r.1.bytes)
            + self
                .recording_export
                .as_ref()
                .map_or(0, |e| e.archive.bytes)
    }

    /// Like `reserved`, less what a running copy has already put on the disk.
    pub fn unwritten(&self) -> u64 {
        let copied = self
            .recording_export
            .as_ref()
            .and_then(|e| Some(fs::metadata(&e.file).ok()?.len().min(e.archive.bytes)));
        self.reserved() - copied.unwrap_or(0)
    }

    pub fn check_space(&mut self) -> Result<()> {
        let incoming = self.reserved();
        if let Some(budget) = &mut self.budget {
            budget.reserve(incoming)?;
        }
        Ok(())
    }

    fn export_recording(&mut self, opts: &Options, events: &Sender<Event>) -> Result<()> {
        if let Some(job) = &mut self.recording_export {
            match job.poll(opts, &mut self.budget, 0, events) {
                Ok(true) => self.recording_export = None,
                Ok(false) => {}
                Err(error) => {
                    let job = self.recording_export.take().unwrap();
                    drop(job.process);
                    return Err(job.archive.preserve(error));
                }
            }
        }
        Ok(())
    }

    fn save_replay(&mut self, opts: &Options, save: bool, events: &Sender<Event>) -> Result<()> {
        let reserved = self.reserved();
        if let Some(job) = &mut self.saving {
            if job.poll(opts, &mut self.budget, reserved, events)? {
                self.saving = None;
            }
        } else if let Some((segments, archive)) = &mut self.snapshot {
            let started = Instant::now();
            while let Some(segment) = segments.pop_front() {
                archive.add(self.ring.path(), segment)?;
                if started.elapsed() >= Duration::from_millis(8) {
                    break;
                }
            }
            if segments.is_empty() {
                let (_, archive) = self.snapshot.take().unwrap();
                self.saving = Some(archive.export(opts)?);
            }
        } else if let Some((time, first)) = self.pending {
            if self.next > first {
                let from = self.replay_from.context("Replay is off.")?;
                let segments = self
                    .history
                    .iter()
                    .filter(|s| s.id >= from)
                    .copied()
                    .collect();
                self.snapshot = Some((segments, Archive::new(opts, false)?));
                self.pending = None;
            } else {
                ensure!(
                    time.elapsed() < Duration::from_secs(6),
                    "No new video frames. Check the encoder and try again."
                );
            }
        } else if save && let Some(first) = self.replay_from {
            self.pending = Some((Instant::now(), self.next.max(first)));
            let _ = events.send(Event::Saving);
        }
        Ok(())
    }

    pub fn poll(&mut self, opts: &Options, save: bool, events: &Sender<Event>) -> Result<()> {
        if save || self.refresh.elapsed() >= Duration::from_millis(120) {
            self.collect(opts)?;
        }
        self.export_recording(opts, events)?;
        if let Err(e) = self.save_replay(opts, save, events) {
            self.cancel();
            let _ = events.send(Event::SaveFailed(format!("Could not save replay. {e:#}")));
        }
        Ok(())
    }

    pub fn finish(
        &mut self,
        opts: &Options,
        events: &Sender<Event>,
        requests: &Receiver<Action>,
    ) -> Result<()> {
        self.collect(opts)?;
        self.end_recording(opts)?;
        while self.pending.is_some()
            || self.snapshot.is_some()
            || self.saving.is_some()
            || self.recording_export.is_some()
        {
            if matches!(requests.try_recv(), Ok(Action::Close)) {
                self.cancel();
            }
            self.poll(opts, false, events)?;
            if !self.copying() {
                std::thread::sleep(Duration::from_millis(30));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recording_survives_replay_expiration_and_interrupted_worker() -> Result<()> {
        let root = tempfile::tempdir_in(std::path::absolute("target")?)?;
        let opts = Options {
            folder: root.path().to_owned(),
            seconds: 15,
            ..Default::default()
        };
        let mut cmd = Command::new("unused");
        let mut buffer = Buffer::configure(&mut cmd, &opts, None, Mode::Both)?;
        let ring = buffer.ring.path().to_owned();
        let archive = buffer
            .recording
            .as_ref()
            .unwrap()
            .1
            .folder
            .path()
            .to_owned();
        for id in 0..24 {
            let name = format!("clip-{id:03}.mkv");
            fs::write(ring.join(&name), format!("segment {id}"))?;
            fs::write(ring.join("clips.csv"), format!("{name},{id},{}\n", id + 1))?;
            buffer.collect(&opts)?;
        }
        assert_eq!(buffer.history.len(), 15);
        assert_eq!(buffer.history.front().unwrap().id, 9);
        assert!(!ring.join("clip-000.mkv").exists());
        assert_eq!(
            fs::read_to_string(archive.join("clip-000.mkv"))?,
            "segment 0"
        );
        buffer.change(&opts, Mode::Record)?;
        buffer.collect(&opts)?;
        assert!(buffer.history.is_empty());
        assert!(buffer.replay_from.is_none());
        // Dropping without finish simulates a worker error. Only explicit
        // recordings should retain their closed, independently decodable parts.
        drop(buffer);
        assert!(!ring.exists());
        let manifest = fs::read_to_string(archive.join("clips.ffconcat"))?;
        assert_eq!(manifest.matches("file clip-").count(), 24);
        Ok(())
    }

    #[test]
    fn a_busy_segment_is_removed_later_and_the_list_is_on_disk_at_once() -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let root = tempfile::tempdir_in(std::path::absolute("target")?)?;
        let opts = Options {
            folder: root.path().to_owned(),
            ..Default::default()
        };
        let mut buffer = Buffer::configure(&mut Command::new("unused"), &opts, None, Mode::Record)?;
        let ring = buffer.ring.path().to_owned();
        let first = ring.join("clip-000.mkv");
        fs::write(&first, b"segment")?;
        fs::write(ring.join("clips.csv"), b"clip-000.mkv,0,1\n")?;
        // Shared for reading and writing only, like a file FFmpeg has open.
        let busy = File::options().read(true).share_mode(3).open(&first)?;
        buffer.collect(&opts)?;
        assert!(first.exists() && buffer.history.len() == 1);
        let folder = buffer.recording.as_ref().unwrap().1.folder.path();
        assert_eq!(
            fs::read_to_string(folder.join(LIST))?,
            "ffconcat version 1.0\nfile clip-000.mkv\nduration 1.000000\n"
        );
        drop(busy);
        buffer.collect(&opts)?;
        assert!(!first.exists() && buffer.history.is_empty());
        Ok(())
    }

    #[test]
    fn a_running_copy_counts_only_what_it_still_has_to_write() -> Result<()> {
        let root = tempfile::tempdir_in(std::path::absolute("target")?)?;
        let opts = Options {
            folder: root.path().to_owned(),
            ..Default::default()
        };
        let mut buffer = Buffer::configure(&mut Command::new("unused"), &opts, None, Mode::Replay)?;
        let mut archive = Archive::new(&opts, true)?;
        archive.bytes = 100;
        let file = archive.folder.path().join("video.mkv");
        buffer.recording_export = Some(Export {
            process: Process::spawn(Command::new("cmd").args(["/c", "exit"]), root.path())?,
            file: file.clone(),
            started: Instant::now(),
            archive,
        });
        assert_eq!((buffer.reserved(), buffer.unwritten()), (100, 100));
        fs::write(&file, [0; 60])?;
        assert_eq!((buffer.reserved(), buffer.unwritten()), (100, 40));
        fs::write(&file, [0; 130])?;
        assert_eq!((buffer.reserved(), buffer.unwritten()), (100, 0));
        Ok(())
    }

    #[test]
    fn pending_save_blocks_disabling_replay_and_missing_segments_are_rejected() -> Result<()> {
        let root = tempfile::tempdir_in(std::path::absolute("target")?)?;
        let opts = Options {
            folder: root.path().to_owned(),
            ..Default::default()
        };
        let mut cmd = Command::new("unused");
        let mut buffer = Buffer::configure(&mut cmd, &opts, None, Mode::Replay)?;
        let ring = buffer.ring.path().to_owned();
        let (tx, _rx) = std::sync::mpsc::channel();
        buffer.poll(&opts, true, &tx)?;
        assert!(buffer.change(&opts, Mode::Record).is_err());
        assert!(buffer.pending.is_some() && !buffer.recording());
        fs::write(ring.join("clips.csv"), b"clip-001.mkv,1,2\n")?;
        assert!(buffer.collect(&opts).is_err());
        drop(buffer);
        assert!(!ring.exists());
        assert!(fs::read_dir(root.path())?.next().is_none());
        Ok(())
    }

    #[test]
    fn unbounded_sequence_numbers_keep_closed_segments_immutable() {
        assert_eq!(
            Segment::parse("clip-1208.mkv,1208,1209").unwrap().name(),
            "clip-1208.mkv"
        );
        for input in [
            "../a.mkv,0,1",
            "clip-0003.mkv,0,1",
            "clip-000.mkv,0,nan",
            "clip-000.mkv,1,0",
            "clip-000.mkv,1,2,unexpected",
        ] {
            assert!(Segment::parse(input).is_err(), "{input}");
        }
    }
}
