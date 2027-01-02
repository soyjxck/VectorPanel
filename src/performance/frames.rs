//! PID-scoped PresentMon metrics and optional local benchmark reports.
//!
//! Adapted from RustBurner (MIT, Copyright (c) 2026 Afterglow contributors),
//! commit 8ae3a6d0a1bb059ce8ae75ef3377c2cfcf59d6d1, rust/platform/src/capture
//! and rust/core/src/frames. See THIRD_PARTY.md.
mod benchmark;
mod child;
pub(super) mod process;
mod stream;
#[cfg(test)]
mod tests;
mod trace;
mod tracker;

use anyhow::{Context, Result, bail, ensure};
pub use benchmark::{Saved, reports_dir};
pub use process::{Game, games};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
pub use stream::Generation;
pub use tracker::Stats;

fn helper() -> PathBuf {
    PathBuf::from("ThirdParty")
        .join("PresentMon")
        .join(child::BINARY)
}

fn beside_app() -> Option<[PathBuf; 2]> {
    let exe = std::env::current_exe().ok()?;
    let base = exe.parent()?;
    Some([base.join(child::BINARY), base.join(helper())])
}

/// Ships with this copy of VectorPanel, so `discover` finds it after a move.
pub fn bundled(path: &Path) -> bool {
    beside_app().is_some_and(|paths| paths.iter().any(|p| p == path))
}

pub fn discover() -> Option<PathBuf> {
    let helper = helper();
    let mut paths = Vec::from(beside_app()?);
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        paths.push(
            PathBuf::from(local)
                .join("Programs")
                .join("RustBurner")
                .join(&helper),
        );
    }
    if let Some(programs) = std::env::var_os("ProgramFiles") {
        paths.push(PathBuf::from(programs).join("RustBurner").join(&helper));
    }
    // Discovery is only a selection. Running::start pins and hashes each launch.
    paths
        .into_iter()
        .find(|path| path.is_absolute() && path.is_file())
}

type Latest = Arc<Mutex<Option<Stats>>>;
pub struct Monitor {
    stop: Option<mpsc::Sender<()>>,
    worker: Option<JoinHandle<Result<Option<Saved>>>>,
    latest: Latest,
}

impl Monitor {
    pub fn start(path: PathBuf, game: Game, report: bool) -> Result<Self> {
        let (stop, rx) = mpsc::channel();
        let latest = Latest::default();
        let publish = latest.clone();
        let worker = thread::Builder::new()
            .name("presentmon".into())
            .spawn(move || run(path, game, rx, publish, report))?;
        Ok(Self {
            stop: Some(stop),
            worker: Some(worker),
            latest,
        })
    }

    pub fn latest(&self) -> Option<Stats> {
        self.latest
            .lock()
            .ok()?
            .as_ref()
            .filter(|s| s.fresh())
            .cloned()
    }

    pub fn finished(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Ask the worker to stop without waiting. Once `finished`, `stop` returns
    /// its result at once.
    pub fn request_stop(&mut self) {
        self.stop.take();
    }

    pub fn stop(&mut self) -> Result<Option<Saved>> {
        self.request_stop();
        if let Some(worker) = self.worker.take() {
            return worker
                .join()
                .map_err(|_| anyhow::anyhow!("PresentMon worker stopped unexpectedly."))?;
        }
        Ok(None)
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

// A child that did not exit can keep its pipes open, so don't wait for good.
fn join<T>(reader: JoinHandle<T>, deadline: Instant, what: &str) -> Result<T> {
    while !reader.is_finished() {
        ensure!(Instant::now() < deadline, "{what} did not finish in time.");
        thread::sleep(Duration::from_millis(5));
    }
    reader
        .join()
        .map_err(|_| anyhow::anyhow!("{what} stopped unexpectedly."))
}

/// A problem never hides a report that was saved.
fn outcome(saved: Result<Option<Saved>>, problem: Result<()>) -> Result<Option<Saved>> {
    match (saved, problem) {
        (Ok(Some(mut saved)), Err(error)) => {
            saved.warning = Some(format!("{error:#}"));
            Ok(Some(saved))
        }
        (Err(save), Err(problem)) => Err(save).context(format!("{problem:#}")),
        (saved, problem) => problem.and(saved),
    }
}

// Drain both pipes, including diagnostics, even while the UI isn't repainting.
// The worker polls the original game handle independently of the CSV stream.
fn run(
    path: PathBuf,
    game: Game,
    stop: mpsc::Receiver<()>,
    latest: Latest,
    report: bool,
) -> Result<Option<Saved>> {
    let handle = game.open()?;
    let session = Arc::new(Mutex::new(if report {
        Some(benchmark::Session::create(&reports_dir()?, &game.name)?)
    } else {
        None
    }));
    let (mut child, stdout, stderr) = child::Running::start(&path, game.pid, &game.name)?;
    let tracker = Arc::new(Mutex::new(tracker::Tracker::default()));
    let shared = tracker.clone();
    let recording = session.clone();
    let errors = thread::Builder::new()
        .name("presentmon-errors".into())
        .spawn(move || stream::read_errors(stderr))?;
    let reader = thread::Builder::new()
        .name("presentmon-csv".into())
        .spawn(move || {
            let mut error = None;
            let decoded = stream::read(stdout, |event| {
                if let stream::Event::Frame(row) = event
                    && game.matches(&row)
                {
                    let Ok(mut recording) = recording.lock() else {
                        return false;
                    };
                    if let Some(session) = recording.as_mut()
                        && let Err(e) = session.push(row)
                    {
                        error = Some(e);
                        return false;
                    }
                    drop(recording);
                    let Ok(mut tracker) = shared.lock() else {
                        return false;
                    };
                    tracker.record(row, Instant::now());
                }
                true
            });
            (decoded, error)
        })?;
    let mut watch = || -> Result<bool> {
        loop {
            if !matches!(
                stop.recv_timeout(Duration::from_millis(200)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) || !process::alive(&handle)
            {
                return Ok(false);
            }
            if reader.is_finished() || child.exited()? {
                return Ok(true);
            }
            let stats = tracker
                .lock()
                .map_err(|_| anyhow::anyhow!("Frame reader stopped."))?
                .stats(Instant::now());
            *latest
                .lock()
                .map_err(|_| anyhow::anyhow!("Frame monitor stopped."))? = stats;
        }
    };
    // Keep every error until the report is finished.
    let unexpected = watch();
    let stopped = child.stop();
    // Stopping from the UI waits for this. Don't add much after a failed stop.
    let wait = Duration::from_millis(if stopped.is_ok() { 3000 } else { 500 });
    let deadline = Instant::now() + wait;
    let read = join(reader, deadline, "The frame reader");
    let diagnostic = join(errors, deadline, "The PresentMon diagnostic reader");
    let session = session
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    let saved = session.map_or(Ok(None), benchmark::Session::finish);
    let problem = (|| {
        let (decoded, error) = match read {
            Ok(read) => read,
            // A child that did not exit is why the reader is late.
            Err(late) => return stopped.and(Err(late)),
        };
        if let Some(error) = error {
            return Err(error).context("Writing the benchmark report");
        }
        if unexpected? && process::alive(&handle) {
            if let Some(message) = diagnostic?? {
                bail!("PresentMon stopped. {message}");
            }
            decoded.context("PresentMon stopped")?;
            bail!("PresentMon stopped sending frame data.");
        }
        stopped?;
        diagnostic??;
        Ok(())
    })();
    outcome(saved, problem)
}
