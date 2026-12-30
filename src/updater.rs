use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    drivers::{self, Branch, Release},
    hardware, installer,
};
use anyhow::{Context, Result};
use chrono::Local;
use serde::{Deserialize, Serialize};

const DRIVER_CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

pub fn data_dir() -> Result<PathBuf> {
    let appdata = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA isn't set")?;
    let path = PathBuf::from(appdata).join("VectorPanel");
    anyhow::ensure!(path.is_absolute(), "Expected an absolute LocalAppData path");
    Ok(path)
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    studio: bool,
    automatic: bool,
    automatic_app: bool,
    light_mode: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            studio: false,
            automatic: true,
            automatic_app: true,
            light_mode: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Lookup,
    Download,
    Launch,
}

enum Event {
    Release(Release),
    Progress(u64, Option<u64>),
    Ready(PathBuf),
    Launched,
    Failed(String),
}

struct Job {
    kind: Task,
    cancel: Arc<AtomicBool>,
    events: Receiver<Event>,
}

pub struct Updater {
    pub gpus: Vec<hardware::Gpu>,
    pub selected: usize,
    pub version: Option<String>,
    pub branch: Branch,
    pub automatic: bool,
    pub automatic_app: bool,
    pub light_mode: bool,
    pub release: Option<Release>,
    pub checked: Option<String>,
    pub package: Option<PathBuf>,
    pub progress: (u64, Option<u64>),
    pub error: Option<String>,
    pub message: Option<String>,
    job: Option<Job>,
    last_check: Option<Instant>,
}

impl Updater {
    pub fn new() -> Self {
        let prefs = data_dir()
            .ok()
            .and_then(|p| fs::read(p.join("settings.json")).ok())
            .and_then(|s| serde_json::from_slice::<Preferences>(&s).ok())
            .unwrap_or_default();
        let mut updater = Self::from_preferences(prefs);
        if updater.automatic {
            updater.check();
        } else {
            updater.detect();
        }
        updater
    }

    fn from_preferences(prefs: Preferences) -> Self {
        Self {
            gpus: vec![],
            selected: 0,
            version: None,
            branch: if prefs.studio {
                Branch::Studio
            } else {
                Branch::GameReady
            },
            automatic: prefs.automatic,
            automatic_app: prefs.automatic_app,
            light_mode: prefs.light_mode,
            release: None,
            checked: None,
            package: None,
            progress: (0, None),
            error: None,
            message: None,
            job: None,
            last_check: None,
        }
    }

    fn detect(&mut self) {
        let previous = self.gpus.get(self.selected).map(|gpu| gpu.name.clone());
        self.version = hardware::driver_version().ok();
        match hardware::adapters() {
            Ok(gpus) => {
                self.selected = gpus
                    .iter()
                    .position(|g| Some(&g.name) == previous.as_ref())
                    .unwrap_or_default();
                self.gpus = gpus;
            }
            Err(e) => {
                self.gpus.clear();
                self.selected = 0;
                self.error = Some(format!("{e:#}"));
            }
        }
    }

    pub fn save_preferences(&mut self) {
        if let Err(e) = (|| -> Result<()> {
            let dir = data_dir()?;
            fs::create_dir_all(&dir)?;
            let temp = tempfile::NamedTempFile::new_in(&dir)?;
            serde_json::to_writer(
                &temp,
                &Preferences {
                    studio: self.branch == Branch::Studio,
                    automatic: self.automatic,
                    automatic_app: self.automatic_app,
                    light_mode: self.light_mode,
                },
            )?;
            temp.persist(dir.join("settings.json"))?;
            Ok(())
        })() {
            self.error = Some(format!("Could not save preferences. {e:#}"));
        }
    }

    pub fn task(&self) -> Option<Task> {
        self.job.as_ref().map(|j| j.kind)
    }

    pub fn update_available(&self) -> bool {
        self.release
            .as_ref()
            .zip(self.version.as_deref())
            .and_then(|(r, current)| drivers::compare(&r.version, current))
            .is_some_and(|order| order.is_gt())
    }

    fn check_due(&self, now: Instant) -> bool {
        // Preserve a pending download or installer decision. A cached copy of
        // the installed version found on startup needn't block future checks.
        let pending = self.package.is_some()
            && (self.message.is_some() || self.version.is_none() || self.update_available());
        self.automatic
            && self.job.is_none()
            && !pending
            && self
                .last_check
                .is_none_or(|last| now.saturating_duration_since(last) >= DRIVER_CHECK_INTERVAL)
    }

    pub fn check_if_due(&mut self) {
        if self.check_due(Instant::now()) {
            self.check();
        }
    }

    pub fn cancel(&self) {
        if let Some(j) = &self.job {
            j.cancel.store(true, Ordering::Relaxed)
        }
    }
    pub fn cancelling(&self) -> bool {
        self.job
            .as_ref()
            .is_some_and(|j| j.cancel.load(Ordering::Relaxed))
    }

    fn start(
        &mut self,
        kind: Task,
        work: impl FnOnce(&AtomicBool, &mpsc::Sender<Event>) -> Result<Event> + Send + 'static,
    ) {
        if self.job.is_some() {
            return;
        }
        self.error = None;
        self.message = None;
        let (tx, events) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.job = Some(Job {
            kind,
            cancel: cancel.clone(),
            events,
        });
        thread::spawn(move || {
            let event = work(&cancel, &tx).unwrap_or_else(|e| Event::Failed(format!("{e:#}")));
            let _ = tx.send(event);
        });
    }
    pub fn check(&mut self) {
        if self.job.is_some() {
            return;
        }
        // Both manual and automatic attempts reset the timer, including
        // failures before the network request (for example a missing GPU).
        self.last_check = Some(Instant::now());
        self.error = None;
        self.release = None;
        self.checked = None;
        self.package = None;
        self.detect();
        let Some(gpu) = self.gpus.get(self.selected) else {
            return;
        };
        let gpu = gpu.name.clone();
        let branch = self.branch;
        self.start(Task::Lookup, move |_, _| {
            Ok(Event::Release(drivers::check(&gpu, branch)?))
        });
    }
    pub fn download(&mut self) {
        if let Some(release) = self.release.as_ref() {
            let url = release.url.clone();
            self.progress = (0, None);
            self.start(Task::Download, move |cancel, tx| {
                let dir = data_dir()?.join("downloads");
                installer::download(&url, &dir, cancel, |n, max| {
                    let _ = tx.send(Event::Progress(n, max));
                })
                .map(Event::Ready)
            });
        }
    }

    pub fn launch(&mut self) {
        if let Some(path) = self.package.clone() {
            self.start(Task::Launch, move |_, _| {
                installer::launch(&path)?;
                Ok(Event::Launched)
            });
        }
    }
    pub fn poll(&mut self) {
        while let Some(job) = &self.job {
            let msg = match job.events.try_recv() {
                Ok(msg) => msg,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Event::Failed("Background task stopped. Try again.".into())
                }
            };
            match msg {
                Event::Progress(n, total) => {
                    self.progress = (n, total);
                    continue;
                }
                Event::Release(r) => {
                    self.checked = Some(Local::now().format("%d %b %Y at %H:%M").to_string());
                    if let Ok(dir) = data_dir() {
                        self.package = cached_package(&dir.join("downloads"), &r.url);
                    }
                    self.release = Some(r);
                }
                Event::Ready(path) => {
                    self.package = Some(path);
                    self.message =
                        Some("Signature verified. Open the installer when ready.".into());
                }
                Event::Launched => {
                    self.message = Some(
                        "Installer opened. After setup finishes, check for updates again.".into(),
                    )
                }
                Event::Failed(e) if e == "Download cancelled" => self.message = Some(e),
                Event::Failed(e) => self.error = Some(e),
            }
            self.job = None;
        }
    }
}

// A cached filename is only a hint. launch() locks and checks the publisher
// again, for both cached and newly downloaded packages.
fn cached_package(dir: &Path, url: &str) -> Option<PathBuf> {
    let file = installer::filename(url).ok()?;
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|entry| {
            entry.file_name().to_string_lossy().starts_with("NVIDIA-")
                && entry.file_type().is_ok_and(|t| t.is_dir())
        })
        .map(|entry| entry.path().join(&file))
        .filter(|p| p.is_file())
        .max_by_key(|p| p.metadata().and_then(|m| m.modified()).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_preferences_keep_driver_choices_and_default_to_dark() {
        let prefs: Preferences =
            serde_json::from_str(r#"{"studio":true,"automatic":false}"#).unwrap();
        assert!(prefs.studio);
        assert!(!prefs.automatic);
        assert!(prefs.automatic_app);
        assert!(!prefs.light_mode);
    }

    #[test]
    fn preferences_round_trip_both_themes_with_driver_choices() {
        for light_mode in [false, true] {
            let prefs = Preferences {
                studio: true,
                automatic: light_mode,
                automatic_app: !light_mode,
                light_mode,
            };
            let json = serde_json::to_vec(&prefs).unwrap();
            let restored: Preferences = serde_json::from_slice(&json).unwrap();
            assert_eq!(restored.light_mode, light_mode);
            assert!(restored.studio);
            assert_eq!(restored.automatic, prefs.automatic);
            assert_eq!(restored.automatic_app, prefs.automatic_app);
        }
    }

    #[test]
    fn automatic_driver_checks_are_independent_and_daily() {
        let mut updater = Updater::from_preferences(Preferences::default());
        let now = Instant::now();
        let next = now + DRIVER_CHECK_INTERVAL;
        assert!(updater.automatic_app && updater.check_due(now));
        updater.automatic_app = false;
        assert!(updater.check_due(now));
        updater.last_check = Some(now);
        assert!(!updater.check_due(next - Duration::from_secs(1)));
        assert!(updater.check_due(next));
        updater.automatic = false;
        assert!(!updater.check_due(next));
    }

    #[test]
    fn periodic_checks_wait_for_driver_jobs_and_pending_installers() {
        let mut updater = Updater::from_preferences(Preferences::default());
        let now = Instant::now();
        for kind in [Task::Lookup, Task::Download, Task::Launch] {
            updater.job = Some(Job {
                kind,
                cancel: Arc::new(AtomicBool::new(false)),
                events: mpsc::channel().1,
            });
            assert!(!updater.check_due(now));
        }
        updater.job = None;
        updater.package = Some("installer.exe".into());
        updater.release = Some(Release {
            version: "621.47".into(),
            branch: Branch::GameReady,
            date: String::new(),
            url: String::new(),
            details_url: None,
            size: String::new(),
        });
        assert!(!updater.check_due(now));
        updater.version = Some("620.17".into());
        assert!(updater.update_available());
        assert!(!updater.check_due(now));
        updater.version = Some("621.47".into());
        assert!(!updater.update_available());
        assert!(updater.check_due(now));
        updater.message = Some("Installer opened.".into());
        assert!(!updater.check_due(now));
    }
}
