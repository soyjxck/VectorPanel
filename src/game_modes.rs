//! Per-executable, temporary desktop resolution changes. The worker keeps
//! observing launches and exits even while the GPUI window is minimised.
use crate::widgets;
use crate::{
    display::{Lease, Mode},
    running::Observer,
    supersampling::{self, Output},
    updater::data_dir,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::Duration,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub monitor: String,
    pub native: (u32, u32),
    pub mode: Mode,
}

impl Target {
    pub fn new(display: &Output, mode: Mode) -> Self {
        Self {
            monitor: display.key.clone(),
            native: display.native,
            mode,
        }
    }
    // Never substitute the primary screen, a different refresh rate, or a
    // similar resolution if the exact saved target has disappeared.
    pub fn resolve(&self) -> Result<Output> {
        let out = supersampling::detect()?
            .into_iter()
            .find(|item| item.key == self.monitor)
            .context("The saved monitor is unavailable. Check its connection and refresh.")?;
        ensure!(
            out.native == self.native && self.mode.rotation == out.screen.current.rotation,
            "Monitor orientation or native resolution changed. Check your settings."
        );
        ensure!(
            out.screen.modes.contains(&self.mode),
            "This display mode is no longer available."
        );
        Ok(out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub exe: String,
    pub name: String,
    pub target: Target,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub paused: bool,
    pub rules: Vec<Rule>,
    pub presets: Vec<Target>,
}

const LIMIT: u64 = 2 * 1024 * 1024;

impl Settings {
    fn validate(&self) -> Result<()> {
        use std::collections::HashSet;
        let mut paths = HashSet::new();
        for rule in &self.rules {
            ensure!(
                Path::new(&rule.exe).is_absolute()
                    && crate::profiles::program_name(&rule.exe).is_ok()
                    && !rule.name.is_empty()
                    && paths.insert(rule.exe.to_lowercase()),
                "Invalid or duplicate game switch rule."
            );
            let m = rule.target.mode;
            ensure!(
                m.width > rule.target.native.0 && m.height > rule.target.native.1,
                "Expected an above-native resolution."
            );
        }
        for target in self.rules.iter().map(|r| &r.target).chain(&self.presets) {
            ensure!(
                !target.monitor.is_empty()
                    && target.native.0 > 0
                    && target.native.1 > 0
                    && target.mode.width > 0
                    && target.mode.height > 0
                    && target.mode.hz > 1,
                "Invalid display mode in settings."
            );
        }
        Ok(())
    }
    pub fn rule(&self, exe: &str) -> Option<&Rule> {
        self.rules
            .iter()
            .find(|r| r.exe.eq_ignore_ascii_case(exe) || r.exe.to_lowercase() == exe.to_lowercase())
    }
    pub fn remove(&mut self, exe: &str) {
        let key = exe.to_lowercase();
        self.rules.retain(|r| r.exe.to_lowercase() != key);
    }
    pub fn upsert(&mut self, rule: Rule) {
        self.remove(&rule.exe);
        self.rules.push(rule);
        self.rules.sort_by_cached_key(|r| r.name.to_lowercase());
    }
}

fn dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("display-modes"))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let mut bytes = Vec::new();
    match fs::File::open(path) {
        Ok(file) => {
            file.take(LIMIT + 1).read_to_end(&mut bytes)?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    ensure!(
        bytes.len() as u64 <= LIMIT,
        "Display settings file is too large."
    );
    Ok(Some(
        serde_json::from_slice(&bytes).context("Unreadable display settings")?,
    ))
}
fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path.parent().context("Missing display settings folder")?;
    let bytes = serde_json::to_vec_pretty(value)?;
    ensure!(
        bytes.len() as u64 <= LIMIT,
        "Display settings file is too large."
    );
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    std::io::Write::write_all(&mut tmp, &bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

fn load(path: &Path) -> Result<Settings> {
    let s = read_json::<Settings>(path)?.unwrap_or_default();
    s.validate()?;
    Ok(s)
}

// Preserve the prior version for one-click undo, including rule deletion.
// The NVIDIA configuration captures are separate, immutable snapshots.
fn save(root: &Path, original: &Settings, next: &Settings) -> Result<()> {
    next.validate()?;
    let live = root.join("settings.json");
    ensure!(
        &load(&live)? == original,
        "Display rules changed elsewhere. Reload before saving."
    );
    write_json(&root.join("previous.json"), original)?;
    write_json(&live, next)
}

pub fn last_desktop() -> Result<Option<Target>> {
    read_json(&dir()?.join("last-desktop.json"))
}

pub fn save_desktop(target: &Target) -> Result<()> {
    write_json(&dir()?.join("last-desktop.json"), target)
}

#[derive(Default)]
struct Launches {
    previous: Option<Vec<String>>,
}
#[derive(Debug, Default, PartialEq, Eq)]
struct Transition {
    restore: bool,
    launch: Option<String>,
    overlap: bool,
}

impl Launches {
    /// Arm on the first successful observation. A game already running when
    /// the app starts or the user edits rules must never trigger a switch.
    fn observe(&mut self, now: &[String], active: Option<&str>) -> Transition {
        let Some(previous) = self.previous.replace(now.to_vec()) else {
            return Transition::default();
        };
        let restore = active.is_some_and(|exe| !now.iter().any(|s| s == exe));
        let mut new = now.iter().filter(|exe| !previous.contains(exe));
        let launch = if active.is_none() || restore {
            new.next().cloned()
        } else {
            None
        };
        // Record even the skipped launches so they don't trigger late.
        Transition {
            restore,
            launch,
            overlap: new.next().is_some(),
        }
    }
}

fn restore_mode(original: Mode, applied: Mode, current: Mode) -> Result<Option<Mode>> {
    if current == original {
        return Ok(None);
    }
    ensure!(
        current == applied,
        "The display changed elsewhere. Left the new mode in place."
    );
    Ok(Some(original))
}

struct Session {
    lease: Lease,
    rule: Rule,
    previous: Option<Mode>,
}
impl Session {
    fn start(rule: &Rule) -> Result<Self> {
        let lease = Lease::acquire()?;
        let out = rule.target.resolve()?;
        ensure!(
            out.modes.contains(&rule.target.mode),
            "That supersampled mode disappeared from this monitor."
        );
        let current = out.screen.current;
        let changed = current != rule.target.mode;
        if changed {
            save_desktop(&Target::new(&out, current))
                .context("Could not back up the desktop. Switch cancelled.")?;
            lease.switch(&out.screen, rule.target.mode)?;
        }
        Ok(Self {
            lease,
            rule: rule.clone(),
            previous: changed.then_some(current),
        })
    }
    fn restore(&mut self) -> Result<()> {
        if let Some(original) = self.previous.take() {
            let mut target = self.rule.target.clone();
            target.mode = original;
            let out = target.resolve()?;
            if let Some(mode) = restore_mode(original, self.rule.target.mode, out.screen.current)? {
                self.lease.switch(&out.screen, mode)?;
            }
        }
        Ok(())
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

enum Event {
    Started(Rule),
    Stopped,
    Problem(String),
}
struct Worker {
    stop: mpsc::Sender<()>,
    events: mpsc::Receiver<Event>,
    thread: thread::JoinHandle<Result<()>>,
}
impl Worker {
    fn start(rules: Vec<Rule>, ctx: widgets::Context) -> Result<Self> {
        let (stop, shutdown) = mpsc::channel();
        let (emit, events) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("display-rule-observer".into())
            .spawn(move || {
                observe(&rules, shutdown, |event| {
                    let _ = emit.send(event);
                    ctx.request_repaint();
                })
            })?;
        Ok(Self {
            stop,
            thread,
            events,
        })
    }
}

fn observe(rules: &[Rule], shutdown: mpsc::Receiver<()>, send: impl Fn(Event)) -> Result<()> {
    let paths: Vec<_> = rules.iter().map(|r| r.exe.clone()).collect();
    let mut observer = Observer::new(&paths);
    let mut launches = Launches::default();
    let mut active: Option<Session> = None;
    let mut failed = false;
    loop {
        match observer.snapshot() {
            Ok(running) => {
                failed = false;
                let current = active.as_ref().map(|s| s.rule.exe.as_str());
                let step = launches.observe(&running, current);
                let restored = if step.restore
                    && let Some(mut session) = active.take()
                {
                    let result = session.restore();
                    send(Event::Stopped);
                    result
                } else {
                    Ok(())
                };
                if let Err(e) = restored {
                    send(Event::Problem(format!(
                        "Could not restore the previous desktop. {e:#}"
                    )));
                } else if let Some(path) = step.launch
                    && let Some(rule) = rules.iter().find(|r| r.exe == path)
                {
                    if !matches!(shutdown.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                        break;
                    }
                    match Session::start(rule) {
                        Ok(session) => {
                            active = Some(session);
                            send(Event::Started(rule.clone()));
                        }
                        Err(e) => send(Event::Problem(format!(
                            "Could not switch for {}. {e:#}",
                            rule.name
                        ))),
                    }
                }
                if step.overlap {
                    send(Event::Problem("Skipped an overlapping launch. Only one game can control the display at a time.".into()));
                }
            }
            Err(e) if !failed => {
                failed = true;
                send(Event::Problem(format!(
                    "Could not confirm which games are running. {e:#}"
                )));
            }
            Err(_) => {}
        }
        if !matches!(
            shutdown.recv_timeout(Duration::from_millis(500)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            break;
        }
    }
    if let Some(mut session) = active {
        session.restore()?;
    }
    Ok(())
}

pub struct Manager {
    pub settings: Settings,
    pub active: Option<Rule>,
    pub error: Option<String>,
    pub previous: Option<Settings>,
    worker: Option<Worker>,
    ctx: widgets::Context,
}
impl Manager {
    pub fn new(ctx: &widgets::Context) -> Self {
        let mut m = Self {
            ctx: ctx.clone(),
            settings: Settings::default(),
            active: None,
            error: None,
            previous: None,
            worker: None,
        };
        if let Err(e) = m.reload() {
            m.error = Some(format!("Could not load game rules. {e:#}"));
        }
        m
    }
    pub fn reload(&mut self) -> Result<()> {
        let root = dir()?;
        let current = load(&root.join("settings.json"))?;
        self.previous = read_json::<Settings>(&root.join("previous.json"))
            .ok()
            .flatten()
            .filter(|s| s.validate().is_ok());
        if self.settings != current || self.worker.is_none() {
            self.settings = current;
            self.restart()?;
        }
        Ok(())
    }
    pub fn change(&mut self, next: Settings) -> Result<()> {
        if next == self.settings {
            return Ok(());
        }
        ensure!(
            self.active.is_none() || next.paused || self.settings.rules == next.rules,
            "Pause switching before changing a rule during a game."
        );
        let affects_observer =
            next.rules != self.settings.rules || next.paused != self.settings.paused;
        save(&dir()?, &self.settings, &next)?;
        self.previous = Some(std::mem::replace(&mut self.settings, next));
        if affects_observer {
            self.restart()?;
        }
        Ok(())
    }
    fn stop(&mut self) -> Result<()> {
        self.active = None;
        if let Some(w) = self.worker.take() {
            let _ = w.stop.send(());
            w.thread
                .join()
                .map_err(|_| anyhow::anyhow!("Game observer stopped unexpectedly."))??;
        }
        Ok(())
    }
    fn restart(&mut self) -> Result<()> {
        self.stop()?;
        if !self.settings.paused
            && !self.settings.rules.is_empty()
            && !cfg!(feature = "ui-smoke-test")
        {
            self.worker = Some(Worker::start(
                self.settings.rules.clone(),
                self.ctx.clone(),
            )?);
        }
        Ok(())
    }
    pub fn poll(&mut self) -> bool {
        let Some(worker) = &self.worker else {
            return false;
        };
        let mut changed = false;
        for event in worker.events.try_iter() {
            match event {
                Event::Started(rule) => {
                    self.active = Some(rule);
                    self.error = None;
                    changed = true;
                }
                Event::Stopped => {
                    self.active = None;
                    changed = true;
                }
                Event::Problem(error) => self.error = Some(error),
            }
        }
        if worker.thread.is_finished() {
            self.error = Some("Game switching stopped unexpectedly. Refresh to reconnect.".into());
            let _ = self.stop();
            changed = true;
        }
        changed
    }
    pub fn undo(&mut self) -> Result<()> {
        let Some(prev) = self.previous.clone() else {
            bail!("No previous settings to restore.")
        };
        self.change(prev)
    }
}
impl Drop for Manager {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rule(path: &str) -> Rule {
        Rule {
            exe: path.into(),
            name: "Game".into(),
            target: Target {
                monitor: "screen".into(),
                native: (1920, 1080),
                mode: Mode {
                    width: 2880,
                    height: 1620,
                    hz: 120,
                    rotation: None,
                },
            },
        }
    }
    #[test]
    fn arm_after_initial_snapshot_and_rearm_on_exit() {
        let mut events = Launches::default();
        let a = String::from("a.exe");
        let b = String::from("b.exe");
        let first = std::slice::from_ref(&a);
        let both = [a.clone(), b.clone()];
        assert_eq!(events.observe(first, None), Transition::default());
        assert_eq!(events.observe(&both, None).launch, Some(b.clone()));
        assert_eq!(events.observe(&both, Some(&b)), Transition::default());
        assert!(events.observe(&[], Some(&b)).restore);
        assert_eq!(events.observe(first, None).launch.as_ref(), Some(&a));
    }

    #[test]
    fn skip_overlapping_launches_and_restore_before_handoff() {
        let mut events = Launches::default();
        let a = String::from("a.exe");
        let b = String::from("b.exe");
        let first = std::slice::from_ref(&a);
        let second = std::slice::from_ref(&b);
        events.observe(&[], None);
        assert_eq!(events.observe(first, None).launch.as_ref(), Some(&a));
        let overlap = events.observe(&[a.clone(), b.clone()], Some(&a));
        assert!(overlap.overlap && !overlap.restore && overlap.launch.is_none());
        let exit = events.observe(second, Some(&a));
        assert!(exit.restore && exit.launch.is_none());
        assert_eq!(events.observe(second, None), Transition::default());
        let handoff = events.observe(first, None);
        assert_eq!(handoff.launch.as_ref(), Some(&a));
        let handoff = events.observe(second, Some(&a));
        assert!(handoff.restore && !handoff.overlap);
        assert_eq!(handoff.launch.as_ref(), Some(&b));
    }

    #[test]
    fn never_revert_an_external_resolution_or_rate_change() -> Result<()> {
        let applied = rule(r"C:\Games\one.exe").target.mode;
        let previous = Mode {
            width: 1920,
            height: 1080,
            ..applied
        };
        assert_eq!(restore_mode(previous, applied, applied)?, Some(previous));
        assert_eq!(restore_mode(previous, applied, previous)?, None);
        assert!(restore_mode(previous, applied, Mode { hz: 60, ..applied }).is_err());
        assert!(
            restore_mode(
                previous,
                applied,
                Mode {
                    width: 2560,
                    height: 1440,
                    ..applied
                }
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    #[ignore = "subprocess fixture for the game observer"]
    fn wait_for_test_pipe() -> Result<()> {
        if std::env::var_os("VECTOR_PANEL_TEST_PIPE").is_some() {
            std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink())?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "watch two short-lived Windows processes without using a display session"]
    fn real_process_lifetime_drives_one_switch_and_one_restore() -> Result<()> {
        use std::{
            os::windows::process::CommandExt,
            process::{Command, Stdio},
        };
        // A unique image path keeps pre-existing instances out of this test.
        // This helper reads an empty input pipe until Child::wait closes it.
        let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let path = temp.path().join("test-game.exe");
        fs::copy(std::env::current_exe()?, &path)?;
        let exe = path.to_str().context("Invalid test path")?.to_owned();
        let mut observer = Observer::new(std::slice::from_ref(&exe));
        let mut launches = Launches::default();
        assert_eq!(
            launches.observe(&observer.snapshot()?, None),
            Transition::default()
        );
        let spawn = || {
            Command::new(&path)
                .args([
                    "--exact",
                    "game_modes::tests::wait_for_test_pipe",
                    "--ignored",
                ])
                .env("VECTOR_PANEL_TEST_PIPE", "1")
                .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        };
        let mut first = spawn()?;
        let launched = launches.observe(&observer.snapshot()?, None);
        assert_eq!(launched.launch.as_ref(), Some(&exe));
        let mut second = spawn()?;
        assert!(first.wait()?.success());
        assert_eq!(
            launches.observe(&observer.snapshot()?, Some(&exe)),
            Transition::default()
        );
        assert!(second.wait()?.success());
        assert_eq!(
            launches.observe(&observer.snapshot()?, Some(&exe)),
            Transition {
                restore: true,
                ..Default::default()
            }
        );
        assert_eq!(
            launches.observe(&observer.snapshot()?, None),
            Transition::default()
        );
        Ok(())
    }

    #[test]
    fn exact_path_replace_restore_and_conflict() -> Result<()> {
        let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let root = temp.path();
        let before = Settings::default();
        let mut now = before.clone();
        now.upsert(rule(r"C:\Games\one.exe"));
        now.upsert(rule(r"C:\Games\alt\one.exe"));
        now.upsert(rule(r"c:\games\ONE.exe"));
        assert_eq!(now.rules.len(), 2);
        assert!(now.rule(r"C:\Games\ONE.exe").is_some());
        save(root, &before, &now)?;
        assert_eq!(load(&root.join("settings.json"))?, now);
        assert_eq!(load(&root.join("previous.json"))?, before);
        assert!(save(root, &before, &now).is_err());
        let mut bad = now.clone();
        bad.rules[0].target.mode.width = 1280;
        assert!(save(root, &now, &bad).is_err());
        assert_eq!(load(&root.join("settings.json"))?, now);
        Ok(())
    }
}
