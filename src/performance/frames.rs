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

use anyhow::{Context, Result, bail};
pub use benchmark::{Saved, reports_dir};
pub use process::{Game, games};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
pub use stream::Generation;
pub use tracker::Stats;

pub fn discover() -> Option<PathBuf> {
    let base = std::env::current_exe().ok()?.parent()?.to_owned();
    let helper = PathBuf::from("ThirdParty")
        .join("PresentMon")
        .join(child::BINARY);
    let mut paths = vec![base.join(child::BINARY), base.join(&helper)];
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

    pub fn stop(&mut self) -> Result<Option<Saved>> {
        self.stop.take();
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
    let mut session = if report {
        Some(benchmark::Session::create(&reports_dir()?, &game.name)?)
    } else {
        None
    };
    let (mut child, stdout, stderr) = child::Running::start(&path, game.pid)?;
    let tracker = Arc::new(Mutex::new(tracker::Tracker::default()));
    let shared = tracker.clone();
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
                    if let Some(session) = session.as_mut()
                        && let Err(e) = session.push(row)
                    {
                        error = Some(e);
                        return false;
                    }
                    let Ok(mut tracker) = shared.lock() else {
                        return false;
                    };
                    tracker.record(row, Instant::now());
                }
                true
            });
            (decoded, session, error)
        })?;
    let unexpected = loop {
        if !matches!(
            stop.recv_timeout(Duration::from_millis(200)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) || !process::alive(&handle)
        {
            break false;
        }
        if reader.is_finished() || child.exited()? {
            break true;
        }
        let stats = tracker
            .lock()
            .map_err(|_| anyhow::anyhow!("Frame reader stopped."))?
            .stats(Instant::now());
        *latest
            .lock()
            .map_err(|_| anyhow::anyhow!("Frame monitor stopped."))? = stats;
    };
    child.stop()?;
    let (decoded, session, error) = reader
        .join()
        .map_err(|_| anyhow::anyhow!("Frame reader stopped."))?;
    let diagnostic = errors
        .join()
        .map_err(|_| anyhow::anyhow!("PresentMon diagnostic reader stopped."))??;
    if let Some(error) = error {
        return Err(error).context("Writing the benchmark report");
    }
    let result = match session {
        Some(session) => session.finish()?,
        None => None,
    };
    if unexpected && process::alive(&handle) {
        if let Some(message) = diagnostic {
            bail!("PresentMon stopped. {message}");
        }
        decoded.context("PresentMon stopped")?;
        bail!("PresentMon stopped sending frame data.");
    }
    Ok(result)
}
