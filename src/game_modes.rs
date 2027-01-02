//! Per-executable, temporary desktop resolution changes. The worker keeps
//! observing launches and exits even while the GPUI window is minimised.
use crate::widgets;
use crate::{
    display::{self, Lease, Mode},
    running::Observer,
    settings,
    supersampling::{self, Output},
    updater::data_dir,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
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

const LIMIT: usize = 2 * 1024 * 1024;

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

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    ensure!(bytes.len() <= LIMIT, "Display settings file is too large.");
    serde_json::from_slice(bytes).context("Unreadable display settings")
}
fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    ensure!(
        serde_json::to_vec_pretty(value)?.len() <= LIMIT,
        "Display settings file is too large."
    );
    settings::save(path, value)
}

fn load(path: &Path) -> Result<Settings> {
    let saved = settings::load_with(path, |bytes| {
        let s: Settings = parse(bytes)?;
        s.validate()?;
        Ok(s)
    })?;
    Ok(saved.unwrap_or_default())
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

// Replace a file that can't be read. `settings::save` keeps it as
// settings.json.bad, and previous.json stays for another undo.
fn replace_unreadable(root: &Path, next: &Settings) -> Result<()> {
    next.validate()?;
    let live = root.join("settings.json");
    ensure!(
        load(&live).is_err(),
        "The display rules can be read again. Reload them instead."
    );
    write_json(&live, next)
}

pub fn last_desktop() -> Result<Option<Target>> {
    settings::load_with(&dir()?.join("last-desktop.json"), parse)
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
    /// The mode before the switch and the one Windows reported after it.
    previous: Option<(Mode, Mode)>,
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
        let mut previous = None;
        if current != rule.target.mode {
            save_desktop(&Target::new(&out, current))
                .context("Could not back up the desktop. Switch cancelled.")?;
            let observed = lease.switch(&out.screen, rule.target.mode)?;
            let applied = display::confirm(rule.target.mode, observed, || lease.undo(&out.screen))?;
            previous = Some((current, applied));
        }
        Ok(Self {
            lease,
            rule: rule.clone(),
            previous,
        })
    }
    /// After an error, `previous` is still set if trying again can help.
    fn restore(&mut self) -> Result<()> {
        let Some((original, applied)) = self.previous else {
            return Ok(());
        };
        let mut target = self.rule.target.clone();
        target.mode = original;
        let out = target.resolve()?;
        match restore_mode(original, applied, out.screen.current) {
            Ok(Some(mode)) => {
                ensure!(
                    self.lease
                        .switch(&out.screen, mode)?
                        .is_some_and(|m| m.near(mode)),
                    "Windows did not report the previous display mode. Check the desktop resolution."
                );
            }

            Ok(None) => {}
            // A mode chosen elsewhere stays.
            Err(e) => {
                self.previous = None;
                return Err(e);
            }
        }
        self.previous = None;
        Ok(())
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// The display can be unavailable for a moment when a game exits, for example
/// after a driver reset. The session blocks previews and other rules while it
/// waits, so the attempts have to end.
#[derive(Default)]
struct Retry {
    first: Option<Instant>,
    last: Option<Instant>,
}
impl Retry {
    const PAUSE: Duration = Duration::from_secs(2);
    const LIMIT: Duration = Duration::from_secs(120);

    fn due(&self, now: Instant) -> bool {
        self.last.is_none_or(|last| now - last >= Self::PAUSE)
    }
    /// Count a failed attempt. False once it is time to give up.
    fn again(&mut self, now: Instant) -> bool {
        self.last = Some(now);
        now - *self.first.get_or_insert(now) < Self::LIMIT
    }
    fn failed(&self) -> bool {
        self.first.is_some()
    }
}

enum Event {
    Started(Rule),
    Stopped,
    Problem(String),
    /// A restore worked after an earlier attempt failed.
    Recovered,
    /// The desktop stays in the game's mode until the user changes it.
    Abandoned(String),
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
    let mut retry = Retry::default();
    let mut failed = false;
    loop {
        match observer.snapshot() {
            Ok(running) => {
                failed = false;
                let current = active.as_ref().map(|s| s.rule.exe.as_str());
                let step = launches.observe(&running, current);
                let now = Instant::now();
                let mut restored = true;
                if !step.restore {
                    // The game can come back while a restore is being retried.
                    retry = Retry::default();
                } else if let Some(session) = active.as_mut() {
                    if !retry.due(now) {
                        restored = false;
                    } else if let Err(e) = session.restore() {
                        restored = false;
                        let problem = format!("Could not restore the previous desktop. {e:#}");
                        if session.previous.is_none() {
                            active = None;
                            send(Event::Stopped);
                            send(Event::Problem(problem));
                        } else if retry.again(now) {
                            send(Event::Problem(format!("{problem} Trying again.")));
                        } else {
                            let name = session.rule.name.clone();
                            session.previous = None;
                            active = None;
                            send(Event::Stopped);
                            send(Event::Problem(problem));
                            send(Event::Abandoned(name));
                        }
                    } else {
                        active = None;
                        send(Event::Stopped);
                        if retry.failed() {
                            send(Event::Recovered);
                        }
                    }
                }
                if active.is_none() {
                    retry = Retry::default();
                }
                // Skip a launch until the earlier desktop is back.
                if restored
                    && let Some(path) = step.launch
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
    /// The rules file exists but can't be used. Nothing is saved until the
    /// user chooses what replaces it.
    pub damaged: bool,
    /// For a Windows notification. Taken by the app, also while it is hidden.
    pub notice: Option<String>,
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
            damaged: false,
            notice: None,
            worker: None,
        };
        if let Err(e) = m.reload() {
            m.error = Some(format!("Could not load game rules. {e:#}"));
        }
        m
    }
    pub fn reload(&mut self) -> Result<()> {
        let root = dir()?;
        let previous = root.join("previous.json");
        self.previous = previous.is_file().then(|| load(&previous).ok()).flatten();
        let current = load(&root.join("settings.json"));
        self.damaged = current.is_err();
        let current = current?;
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
                Event::Recovered => self.error = None,
                Event::Abandoned(name) => {
                    self.notice = Some(format!(
                        "The desktop still has the resolution of {name}. Open Displays, DSR / DLDSR, Presets and choose Previous desktop."
                    ));
                }
            }
        }
        if worker.thread.is_finished() {
            self.error = Some("Game switching stopped unexpectedly. Refresh to reconnect.".into());
            let _ = self.stop();
            changed = true;
        }
        changed
    }
    /// Replace an unreadable rules file with the previous rules, or with none.
    pub fn recover(&mut self, keep_previous: bool) -> Result<()> {
        let next = if keep_previous {
            self.previous
                .clone()
                .context("No previous settings to restore.")?
        } else {
            Settings::default()
        };
        replace_unreadable(&dir()?, &next)?;
        self.damaged = false;
        self.settings = next;
        self.restart()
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
    use std::fs;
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
    fn a_switch_is_accepted_as_reported_or_undone() -> Result<()> {
        let target = rule(r"C:\Games\one.exe").target.mode;
        let rounded = Mode { hz: 119, ..target };
        let applied = display::confirm(target, Some(rounded), || bail!("Not needed"))?;
        assert_eq!(applied, rounded);
        let previous = Mode { hz: 60, ..target };
        assert_eq!(restore_mode(previous, applied, rounded)?, Some(previous));
        for observed in [None, Some(previous)] {
            let mut undone = false;
            let result = display::confirm(target, observed, || {
                undone = true;
                Ok(())
            });
            assert!(result.is_err() && undone);
        }
        let error = display::confirm(target, None, || bail!("Rejected")).unwrap_err();
        assert!(error.to_string().contains("may still be active"));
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

    #[test]
    fn unreadable_rules_are_kept_and_replaced_only_on_request() -> Result<()> {
        let temp = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let root = temp.path();
        let live = root.join("settings.json");
        let before = Settings::default();
        let mut now = before.clone();
        now.upsert(rule(r"C:\Games\one.exe"));
        save(root, &before, &now)?;
        assert!(replace_unreadable(root, &before).is_err());
        let newer = br#"{"paused":false,"rules":[],"presets":[],"added_later":1}"#;
        fs::write(&live, newer)?;
        assert!(save(root, &before, &now).is_err());
        assert_eq!(fs::read(&live)?, newer);
        replace_unreadable(root, &now)?;
        assert_eq!(load(&live)?, now);
        assert_eq!(fs::read(root.join("settings.json.bad"))?, newer);
        assert_eq!(load(&root.join("previous.json"))?, before);
        Ok(())
    }

    #[test]
    fn restore_retries_pause_and_end() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut retry = Retry::default();
        assert!(retry.due(start) && !retry.failed());
        assert!(retry.again(start) && retry.failed());
        assert!(!retry.due(after(1)) && retry.due(after(2)));
        assert!(retry.again(after(119)));
        assert!(!retry.again(after(120)));
    }
}
