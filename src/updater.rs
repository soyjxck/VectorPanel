use std::{
    fs,
    path::PathBuf,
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
use anyhow::{Context, Result, ensure};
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
    #[serde(default)]
    pub app: crate::preferences::Options,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            studio: false,
            automatic: true,
            automatic_app: true,
            light_mode: false,
            app: Default::default(),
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
    Releases(Vec<Release>),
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
    pub app: crate::preferences::Options,
    /// Always the newest compatible release, including for tray notifications.
    pub release: Option<Release>,
    previous: Vec<Release>,
    release_index: usize,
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
            app: prefs.app,
            release: None,
            previous: Vec::new(),
            release_index: 0,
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
        if let Err(e) = self.try_save_preferences() {
            self.error = Some(format!("Could not save preferences. {e:#}"));
        }
    }

    pub fn try_save_preferences(&self) -> Result<()> {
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
                app: self.app.clone(),
            },
        )?;
        temp.as_file().sync_all()?;
        temp.persist(dir.join("settings.json"))?;
        Ok(())
    }

    pub fn download_dir(&self) -> Result<PathBuf> {
        match &self.app.download_folder {
            Some(path) => {
                installer::check_directory(path)?;
                Ok(path.clone())
            }
            None => Ok(data_dir()?.join("downloads")),
        }
    }

    pub fn set_download_dir(&mut self, dir: Option<PathBuf>) -> Result<()> {
        anyhow::ensure!(self.task().is_none(), "Wait for the driver task to finish.");
        if let Some(path) = &dir {
            installer::check_directory(path)?;
        }
        let previous = std::mem::replace(&mut self.app.download_folder, dir);
        if let Err(err) = self.try_save_preferences() {
            self.app.download_folder = previous;
            return Err(err).context("Could not save the download folder");
        }
        self.refresh_package();
        Ok(())
    }

    pub fn releases(&self) -> impl Iterator<Item = &Release> {
        self.release.iter().chain(&self.previous)
    }

    fn matches_target(&self, release: &Release) -> bool {
        self.branch == release.branch
            && self
                .gpus
                .get(self.selected)
                .is_some_and(|gpu| gpu.name == release.gpu)
    }

    pub fn selected_release(&self) -> Option<&Release> {
        self.releases()
            .nth(self.release_index)
            .filter(|r| self.matches_target(r))
    }

    pub fn rollback_index(&self) -> Option<usize> {
        let installed = self.version.as_deref()?;
        self.releases().position(|r| {
            self.matches_target(r)
                && drivers::compare(&r.version, installed).is_some_and(|o| o.is_lt())
        })
    }

    pub fn select_release(&mut self, index: usize) {
        if self.job.is_some()
            || index == self.release_index
            || !self
                .releases()
                .nth(index)
                .is_some_and(|r| self.matches_target(r))
        {
            return;
        }
        self.release_index = index;
        self.error = None;
        self.progress = (0, None);
        self.refresh_package();
    }

    fn allow_legacy(&self) -> bool {
        // Historical packages and downgrades need a tracked download receipt.
        self.app.download_folder.is_none()
            && self.release_index == 0
            && self.latest_comparison().is_some_and(|order| !order.is_lt())
    }

    pub fn refresh_package(&mut self) {
        self.package = self.selected_release().and_then(|release| {
            installer::cached_package(
                &self.download_dir().ok()?,
                &release.url,
                self.allow_legacy(),
            )
        });
        self.message = None;
    }

    pub fn task(&self) -> Option<Task> {
        self.job.as_ref().map(|j| j.kind)
    }

    pub fn latest_comparison(&self) -> Option<std::cmp::Ordering> {
        self.release
            .as_ref()
            .filter(|r| self.matches_target(r))
            .zip(self.version.as_deref())
            .and_then(|(r, current)| drivers::compare(&r.version, current))
    }

    pub fn update_available(&self) -> bool {
        self.latest_comparison().is_some_and(|order| order.is_gt())
    }

    fn check_due(&self, now: Instant) -> bool {
        // Preserve a pending download or installer decision. A cached copy of
        // the installed version found on startup needn't block future checks.
        let pending = self.package.is_some()
            && (self.message.is_some()
                || self.release_index != 0
                || self.latest_comparison().is_none_or(|order| order.is_gt()));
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
        self.previous.clear();
        self.release_index = 0;
        self.checked = None;
        self.package = None;
        self.message = None;
        self.progress = (0, None);
        self.detect();
        let Some(gpu) = self.gpus.get(self.selected) else {
            return;
        };
        let gpu = gpu.name.clone();
        let branch = self.branch;
        self.start(Task::Lookup, move |_, _| {
            drivers::check(&gpu, branch).map(Event::Releases)
        });
    }
    pub fn download(&mut self) {
        if self.job.is_none()
            && let Some(release) = self.selected_release()
        {
            let url = release.url.clone();
            let dir = self.download_dir();
            self.progress = (0, None);
            self.start(Task::Download, move |cancel, tx| {
                installer::download(&url, &dir?, cancel, |n, max| {
                    let _ = tx.send(Event::Progress(n, max));
                })
                .map(Event::Ready)
            });
        }
    }

    fn reviewed_package(&self, rollback_confirmed: bool) -> Result<(Release, PathBuf, String)> {
        let release = self
            .selected_release()
            .context("Check for compatible drivers again.")?;
        let installed = self
            .version
            .as_ref()
            .context("Cannot verify the installed driver.")?;
        let order = drivers::compare(&release.version, installed)
            .context("Cannot compare driver versions. Check for updates again.")?;
        ensure!(
            order.is_lt() == rollback_confirmed,
            "Review the selected driver version again."
        );
        let path = self
            .package
            .as_ref()
            .context("Download the selected installer first.")?;
        ensure!(
            release.matches_file(path),
            "The installer does not match the selected release."
        );
        Ok((release.clone(), path.clone(), installed.clone()))
    }

    pub fn launch(&mut self, rollback_confirmed: bool) {
        if self.job.is_some() {
            return;
        }
        let (release, path, installed) = match self.reviewed_package(rollback_confirmed) {
            Ok(reviewed) => reviewed,
            Err(error) => {
                self.error = Some(error.to_string());
                return;
            }
        };
        let dir = self.download_dir();
        let legacy = self.allow_legacy();
        self.start(Task::Launch, move |_, _| {
            ensure!(
                hardware::driver_version()? == installed
                    && hardware::adapters()?
                        .iter()
                        .any(|gpu| gpu.name == release.gpu),
                "The installed driver or GPU changed. Check for updates again."
            );
            ensure!(
                installer::cached_package(&dir?, &release.url, legacy).as_ref() == Some(&path),
                "The selected installer changed. Check for updates and download it again."
            );
            installer::launch(&path)?;
            Ok(Event::Launched)
        });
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
                Event::Releases(releases) => {
                    if releases.is_empty() || !releases.iter().all(|r| self.matches_target(r)) {
                        self.error = Some(
                            "No matching drivers. Check the GPU and channel, then try again."
                                .into(),
                        );
                        self.job = None;
                        return;
                    }
                    let mut releases = releases.into_iter();
                    self.checked = Some(Local::now().format("%d %b %Y at %H:%M").to_string());
                    self.release = releases.next();
                    self.previous = releases.collect();
                    self.release_index = 0;
                    self.refresh_package();
                }
                Event::Ready(path) => {
                    if let Some(release) = self.selected_release().filter(|r| r.matches_file(&path))
                    {
                        self.message = Some(format!(
                            "NVIDIA signature verified for driver {}. Open setup when ready.",
                            release.version
                        ));
                        self.package = Some(path);
                    } else {
                        self.error = Some("The downloaded installer does not match your selection. Check for updates again.".into());
                    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn release(version: &str) -> Release {
        Release {
            gpu: "GeForce RTX 4090".into(),
            version: version.into(),
            branch: Branch::GameReady,
            date: String::new(),
            url: format!(
                "https://us.download.nvidia.com/Windows/{version}/{version}-desktop-win10-win11-64bit-international-dch-whql.exe"
            ),
            details_url: None,
            size: String::new(),
        }
    }

    fn with_history() -> Updater {
        let mut updater = Updater::from_preferences(Preferences::default());
        updater.gpus.push(hardware::Gpu {
            name: release("621.47").gpu,
            memory: 0,
        });
        updater.version = Some("621.40".into());
        updater.release = Some(release("621.47"));
        updater.previous = vec![release("621.40"), release("620.10")];
        // Isolate cache lookups from the user's real download directory.
        updater.app.download_folder =
            Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"));
        updater
    }

    #[test]
    fn rollback_uses_the_nearest_strictly_older_driver_if_available() {
        let mut u = with_history();
        assert_eq!(u.rollback_index(), Some(2));
        u.version = Some("621.45".into());
        assert_eq!(u.rollback_index(), Some(1));
        u.version = Some("622.00".into());
        assert_eq!(u.rollback_index(), Some(0));
        for version in [Some("620.10"), Some("600.00"), Some("unknown"), None] {
            u.version = version.map(String::from);
            assert_eq!(u.rollback_index(), None);
        }
        u.version = Some("621.47".into());
        u.previous.clear();
        assert_eq!(u.rollback_index(), None);
    }

    #[test]
    fn switching_release_clears_pending_work_and_preserves_latest_notifications() {
        let mut u = with_history();
        u.package = Some("old.exe".into());
        u.message = Some("Signature verified".into());
        u.error = Some("Failed download".into());
        u.progress = (100, Some(100));
        u.select_release(2);
        assert!(u.package.is_none() && u.message.is_none() && u.error.is_none());
        assert_eq!(u.progress, (0, None));
        assert_eq!(u.selected_release().unwrap().version, "620.10");
        assert_eq!(u.release.as_ref().unwrap().version, "621.47");
        assert!(u.update_available());
        u.version = Some("621.47".into());
        assert!(!u.update_available());
        u.package = Some("pending.exe".into());
        assert!(!u.check_due(Instant::now()));
        u.select_release(99);
        assert_eq!(u.selected_release().unwrap().version, "620.10");
        u.select_release(0);
        assert_eq!(u.selected_release().unwrap().version, "621.47");
        assert!(u.package.is_none());
    }

    #[test]
    fn rollback_needs_specific_consent_and_an_exact_installer_for_this_gpu_and_channel() {
        let mut u = with_history();
        u.select_release(2);
        u.app.download_folder = None;
        assert!(!u.allow_legacy());
        let name = installer::filename(&u.selected_release().unwrap().url).unwrap();
        u.package = Some(name.clone().into());
        assert!(u.reviewed_package(false).is_err());
        assert!(u.reviewed_package(true).is_ok());
        for wrong in [
            name.replace("620.10", "621.47"),
            name.replace("desktop", "notebook"),
            name.replace("-dch-", "-nsd-dch-"),
        ] {
            u.package = Some(wrong.into());
            assert!(u.reviewed_package(true).is_err());
        }
        u.package = Some(name.into());
        u.branch = Branch::Studio;
        assert!(u.reviewed_package(true).is_err());
        u.branch = Branch::GameReady;
        u.gpus[0].name.push_str(" D");
        assert!(u.reviewed_package(true).is_err());
        u.gpus[0].name = release("620.10").gpu;
        u.version = None;
        assert!(u.reviewed_package(true).is_err());
        u.version = Some("620.10".into());
        assert!(u.reviewed_package(true).is_err());
        assert!(u.reviewed_package(false).is_ok());
    }

    #[test]
    fn a_running_job_locks_selection_and_rejects_a_stale_download() {
        let mut u = with_history();
        let (tx, events) = mpsc::channel();
        u.job = Some(Job {
            kind: Task::Download,
            cancel: Arc::new(AtomicBool::new(false)),
            events,
        });
        u.select_release(2);
        assert_eq!(u.selected_release().unwrap().version, "621.47");
        tx.send(Event::Ready(
            installer::filename(&release("620.10").url).unwrap().into(),
        ))
        .unwrap();
        u.poll();
        assert!(u.error.is_some() && u.package.is_none() && u.task().is_none());
    }

    #[test]
    fn legacy_preferences_keep_driver_choices_and_default_to_dark() {
        let prefs: Preferences =
            serde_json::from_str(r#"{"studio":true,"automatic":false}"#).unwrap();
        assert!(prefs.studio);
        assert!(!prefs.automatic);
        assert!(prefs.automatic_app);
        assert!(!prefs.light_mode);
        assert!(prefs.app.download_folder.is_none());
    }

    #[test]
    fn preferences_round_trip_both_themes_with_driver_choices() {
        for light_mode in [false, true] {
            let prefs = Preferences {
                studio: true,
                automatic: light_mode,
                automatic_app: !light_mode,
                light_mode,
                app: crate::preferences::Options {
                    download_folder: Some(r"F:\Drivers".into()),
                    ..Default::default()
                },
            };
            let json = serde_json::to_vec(&prefs).unwrap();
            let restored: Preferences = serde_json::from_slice(&json).unwrap();
            assert_eq!(restored.light_mode, light_mode);
            assert!(restored.studio);
            assert_eq!(restored.automatic, prefs.automatic);
            assert_eq!(restored.automatic_app, prefs.automatic_app);
            assert_eq!(restored.app, prefs.app);
        }
    }

    #[test]
    fn download_folder_changes_are_blocked_during_driver_work() {
        let mut updater = Updater::from_preferences(Preferences::default());
        updater.app.download_folder = Some(r"F:\Drivers".into());
        for kind in [Task::Lookup, Task::Download, Task::Launch] {
            updater.job = Some(Job {
                kind,
                cancel: Arc::new(AtomicBool::new(false)),
                events: mpsc::channel().1,
            });
            assert!(updater.set_download_dir(None).is_err());
            assert_eq!(updater.app.download_folder, Some(r"F:\Drivers".into()));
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
        let mut updater = with_history();
        updater.version = None;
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
