use super::{Action, Event, Options, Process, output};
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{Receiver, Sender},
    time::{Duration, Instant},
};
use tempfile::{TempDir, TempPath};

// The writer wraps only after these additional slots. A save takes a private
// snapshot of closed segments and rejects it if the writer caught up.
pub(super) const SPARE: u32 = 8;
pub(super) struct Buffer {
    budget: Option<super::storage::Budget>,
    ring: TempDir,
    pending: Option<(Instant, f64)>,
    snapshot: Option<Snapshot>,
    saving: Option<Export>,
}

struct Snapshot {
    index: Index,
    saved: TempDir,
    copied: usize,
    manifest: String,
}

struct Export {
    process: Process,
    file: PathBuf,
    started: Instant,
    _snapshot: TempDir,
}

struct Index {
    files: Vec<String>,
    durations: Vec<f64>,
    end: f64,
}

impl Index {
    fn read(dir: &Path, seconds: u32) -> Result<Self> {
        let list = dir.join("clips.csv");
        if !list.exists() {
            return Ok(Self {
                files: vec![],
                durations: vec![],
                end: 0.,
            });
        }
        Self::parse(&fs::read_to_string(list)?, seconds)
    }

    fn parse(csv: &str, seconds: u32) -> Result<Self> {
        let mut used = vec![false; (seconds + SPARE) as usize];
        let mut files = vec![];
        let mut durations = vec![];
        let mut end = 0.;
        for line in csv.lines() {
            let mut fields = line.split(',');
            let name = fields.next().unwrap_or_default();
            let slot = name
                .strip_prefix("clip-")
                .and_then(|s| s.strip_suffix(".mkv"))
                .and_then(|s| s.parse::<u32>().ok())
                .context("Invalid replay filename")?;
            ensure!(
                slot < seconds + SPARE
                    && name == format!("clip-{slot:03}.mkv")
                    && files.len() < seconds as usize
                    && !used[slot as usize],
                "Invalid replay index."
            );
            used[slot as usize] = true;
            let start: f64 = fields.next().context("Missing replay timestamp")?.parse()?;
            let next: f64 = fields.next().context("Missing replay timestamp")?.parse()?;
            ensure!(
                fields.next().is_none()
                    && start.is_finite()
                    && next.is_finite()
                    && start >= 0.
                    && next > start
                    && next > end,
                "Invalid replay timestamps."
            );
            files.push(name.to_owned());
            durations.push(next - start);
            end = next;
        }
        Ok(Self {
            files,
            durations,
            end,
        })
    }
}

impl Snapshot {
    fn start(opts: &Options, index: Index) -> Result<Self> {
        Ok(Self {
            index,
            saved: tempfile::Builder::new()
                .prefix(".vectorpanel-clip-")
                .tempdir_in(&opts.folder)?,
            copied: 0,
            manifest: String::from("ffconcat version 1.0\n"),
        })
    }

    // Copy oldest-first in short batches so the capture worker still handles
    // stop and hotplug. Each copied second gives the writer another free slot.
    // Validate the oldest slot in this batch *after* the copy.
    fn advance(&mut self, ring: &Path, opts: &Options) -> Result<bool> {
        let first = self.copied;
        let started = Instant::now();
        while self.copied < self.index.files.len() {
            let file = &self.index.files[self.copied];
            let duration = self.index.durations[self.copied];
            let src = ring.join(file);
            ensure!(
                fs::symlink_metadata(&src)?.is_file(),
                "Invalid replay segment."
            );
            fs::copy(src, self.saved.path().join(file))?;
            // Anchor AAC packets straddling a GOP to the video clock.
            self.manifest
                .push_str(&format!("file {file}\nduration {duration:.6}\n"));
            self.copied += 1;
            if started.elapsed() >= Duration::from_millis(25) {
                break;
            }
        }
        let current = Index::read(ring, opts.seconds)?;
        ensure!(
            consistent(self.index.end, current.end, first),
            "The disk was too slow to take a consistent replay snapshot."
        );
        Ok(self.copied == self.index.files.len())
    }
}

fn consistent(original: f64, now: f64, copied: usize) -> bool {
    now >= original && now - original < f64::from(SPARE - 1) + copied as f64
}

impl Buffer {
    pub fn configure(
        cmd: &mut Command,
        opts: &Options,
        budget: Option<super::storage::Budget>,
    ) -> Result<Self> {
        let ring = tempfile::Builder::new()
            .prefix(".vectorpanel-buffer-")
            .tempdir_in(&opts.folder)?;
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
            "-segment_wrap",
            &(opts.seconds + SPARE).to_string(),
            "-segment_list_size",
            &opts.seconds.to_string(),
            "-segment_list_type",
            "csv",
            "-segment_list",
            "clips.csv",
            "-reset_timestamps",
            "1",
            "-segment_format",
            "matroska",
            "-y",
            "clip-%03d.mkv",
        ]);
        Ok(Self {
            budget,
            ring,
            pending: None,
            snapshot: None,
            saving: None,
        })
    }

    pub fn copying(&self) -> bool {
        self.snapshot.is_some()
    }

    pub fn cancel(&mut self) {
        self.pending = None;
        self.snapshot = None;
        self.saving = None;
    }

    fn export(opts: &Options, snapshot: Snapshot) -> Result<Export> {
        let Snapshot {
            saved, manifest, ..
        } = snapshot;
        fs::write(saved.path().join("clips.ffconcat"), manifest)?;
        // A cancelled or failed remux must not appear in the gallery.
        let file = saved.path().join("replay.mkv");
        let mut cmd = Command::new(opts.ffmpeg.as_deref().context("Choose FFmpeg first.")?);
        cmd.current_dir(saved.path())
            .args([
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "concat",
                "-safe",
                "1",
                "-i",
                "clips.ffconcat",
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
            .arg(&file);
        let process = Process::spawn(&mut cmd, saved.path())?;
        Ok(Export {
            process,
            file,
            started: Instant::now(),
            _snapshot: saved,
        })
    }

    fn update(&mut self, opts: &Options, save: bool, events: &Sender<Event>) -> Result<()> {
        if let Some(job) = &mut self.saving {
            if let Some(exit) = job.process.process.try_wait()? {
                ensure!(exit.success(), "{}", job.process.diagnostic());
                ensure!(
                    fs::metadata(&job.file)?.len() > 512,
                    "The replay was empty."
                );
                let file = output(&opts.folder, "Replay")?;
                if let Some(budget) = &mut self.budget {
                    budget.reserve(fs::metadata(&job.file)?.len())?;
                }
                TempPath::try_from_path(&job.file)?.persist_noclobber(&file)?;
                let _ = events.send(Event::Saved(file.clone()));
                if let Some(budget) = &mut self.budget {
                    budget.track(&file)?;
                }
                self.saving = None;
            } else {
                ensure!(
                    job.started.elapsed() < Duration::from_secs(30 + opts.buffer_mb() / 25),
                    "Replay export timed out."
                );
            }
        } else if let Some(snapshot) = &mut self.snapshot {
            if snapshot.advance(self.ring.path(), opts)? {
                let complete = self.snapshot.take().context("Missing replay snapshot")?;
                self.saving = Some(Self::export(opts, complete)?);
            }
        } else if let Some((time, end)) = self.pending {
            // Include the save keystroke itself, even halfway through a segment.
            let index = Index::read(self.ring.path(), opts.seconds)?;
            if index.end > end {
                self.snapshot = Some(Snapshot::start(opts, index)?);
                self.pending = None;
            } else {
                ensure!(
                    time.elapsed() < Duration::from_secs(6),
                    "No new video frames. Check the encoder and try again."
                );
            }
        } else if save {
            self.pending = Some((
                Instant::now(),
                Index::read(self.ring.path(), opts.seconds)?.end,
            ));
            let _ = events.send(Event::Saving);
        }
        Ok(())
    }

    pub fn poll(&mut self, opts: &Options, save: bool, events: &Sender<Event>) {
        if let Err(e) = self.update(opts, save, events) {
            self.cancel();
            let _ = events.send(Event::SaveFailed(format!("Could not save replay. {e:#}")));
        }
    }

    pub fn finish(&mut self, opts: &Options, events: &Sender<Event>, requests: &Receiver<Action>) {
        while self.pending.is_some() || self.snapshot.is_some() || self.saving.is_some() {
            if matches!(requests.try_recv(), Ok(Action::Close)) {
                break;
            }
            self.poll(opts, false, events);
            if !self.copying() {
                std::thread::sleep(Duration::from_millis(40));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Index;
    #[test]
    fn full_twenty_minute_index_wraps_and_copy_budget_advances() {
        let csv = (1180..2380)
            .map(|i| format!("clip-{:03}.mkv,{i},{}\n", i % 1208, i + 1))
            .collect::<String>();
        let index = Index::parse(&csv, 1200).unwrap();
        assert_eq!(index.files.len(), 1200);
        assert_eq!(index.files[28], "clip-000.mkv");
        assert_eq!(index.files[27], "clip-1207.mkv");
        assert!(!super::consistent(index.end, index.end + 8., 0));
        assert!(super::consistent(index.end, index.end + 250., 256));
        assert!(!super::consistent(index.end, index.end + 264., 256));
    }

    #[test]
    fn replay_uses_manifest_order_after_wrap() {
        let index = Index::parse("clip-022.mkv,22,23\nclip-000.mkv,23,24\n", 15).unwrap();
        assert_eq!(index.files, ["clip-022.mkv", "clip-000.mkv"]);
        assert_eq!(index.end, 24.);
    }
    #[test]
    fn reject_untrusted_clip_names_and_invalid_timelines() {
        for input in [
            "../a.mkv,0,1",
            "clip-023.mkv,0,1",
            "clip-000.mkv,0,nan",
            "clip-000.mkv,1,0",
            "clip-000.mkv,1,2\nclip-000.mkv,2,3",
            "clip-000.mkv,0,1,unexpected",
        ] {
            assert!(Index::parse(input, 15).is_err(), "{input}");
        }
    }
}
