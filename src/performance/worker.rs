//! Driver calls run on a single worker. Its fan deadline is independent of
//! rendering, window visibility and the refresh rate of the overlay.
use super::{
    Action, Change, Sample,
    nvml::{Board, Driver},
    system,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender},
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub struct Report {
    pub system: system::Readings,
    pub samples: Result<Vec<Sample>, String>,
    pub result: Option<Result<String, String>>,
    pub boost: Option<(String, Instant)>,
    pub undo: Option<(String, u32, u32)>,
}

pub struct Monitor {
    request: Option<SyncSender<(Option<Change>, Option<u32>)>>,
    report: Receiver<Report>,
    worker: Option<JoinHandle<()>>,
}

impl Monitor {
    pub fn start() -> Result<Self> {
        let (tx, rx) = mpsc::sync_channel(1);
        let (publish, report) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("nvml".into())
            .spawn(move || {
                let mut session = Session {
                    marks: Marks::open(marks_path()),
                    ..Default::default()
                };
                let mut cpu = system::Processor::open();
                let mut driver = None;
                let mut result = None;
                loop {
                    let (request, feed) = if let Some(boost) = &session.boost {
                        let wait = boost.deadline.saturating_duration_since(Instant::now());
                        if wait.is_zero() {
                            result = Some(session.stop(&mut driver).map_err(|e| format!("{e:#}")));
                            continue;
                        }
                        match rx.recv_timeout(wait) {
                            Ok(change) => change,
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        match rx.recv() {
                            Ok(change) => change,
                            Err(_) => break,
                        }
                    };
                    if let Some(change) = request {
                        result = Some(
                            session
                                .apply(&mut driver, change)
                                .map_err(|e| format!("{e:#}")),
                        );
                    }
                    let samples = attempt(&mut driver, Driver::open, |d| {
                        let mut samples = d.samples()?;
                        session.find_left(d, &mut samples);
                        Ok(samples)
                    })
                    .map_err(|e| format!("{e:#}"));
                    let report = Report {
                        system: system::read(&mut cpu, feed),
                        samples,
                        result: result.take(),
                        boost: session.boost.as_ref().map(|b| (b.uuid.clone(), b.deadline)),
                        undo: session.undo.clone(),
                    };
                    if publish.send(report).is_err() {
                        break;
                    }
                }
                // A normal exit or restart also ends a timed boost early.
                // The second try has a new driver connection.
                for _ in 0..2 {
                    if session.boost.is_some() {
                        let _ = session.stop(&mut driver);
                    }
                }
            })?;
        Ok(Self {
            request: Some(tx),
            report,
            worker: Some(worker),
        })
    }

    pub fn request(&self, change: Option<Change>, feed: Option<u32>) -> Result<()> {
        self.request
            .as_ref()
            .context("Monitor stopped.")?
            .try_send((change, feed))
            .map_err(|_| anyhow::anyhow!("GPU monitor is unavailable."))
    }

    pub fn poll(&self) -> Result<Option<Report>> {
        match self.report.try_recv() {
            Ok(report) => Ok(Some(report)),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => bail!("GPU monitor stopped unexpectedly."),
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.request.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn connect<D>(driver: &mut Option<D>, open: impl FnOnce() -> Result<D>) -> Result<&D> {
    if driver.is_none() {
        *driver = Some(open()?);
    }
    driver.as_ref().context("Driver unavailable.")
}

/// A restarted display driver leaves the open connection dead. Close it after a
/// failure, so the next attempt gets a new one.
fn attempt<D, T>(
    driver: &mut Option<D>,
    open: impl FnOnce() -> Result<D>,
    work: impl FnOnce(&D) -> Result<T>,
) -> Result<T> {
    let result = connect(driver, open).and_then(work);
    if result.is_err() {
        *driver = None;
    }
    result
}

fn marks_path() -> Option<PathBuf> {
    if cfg!(any(test, feature = "ui-smoke-test")) {
        return None;
    }
    Some(crate::updater::data_dir().ok()?.join("fan-boost.json"))
}

/// The boosted fans of each GPU, on disk until automatic control is back.
/// After a crash this tells them apart from fans another tool controls.
#[derive(Default)]
struct Marks {
    path: Option<PathBuf>,
    fans: BTreeMap<String, Vec<u32>>,
}

impl Marks {
    fn open(path: Option<PathBuf>) -> Self {
        let fans = path
            .as_ref()
            .and_then(|path| crate::settings::load(path).ok()?)
            .unwrap_or_default();
        Self { path, fans }
    }

    fn add(&mut self, uuid: &str, count: u32) -> Result<()> {
        let previous = self.fans.insert(uuid.to_owned(), (0..count).collect());
        if let Err(error) = self.save() {
            // The write failed before any fan was changed. Roll back in
            // memory only, without deleting a file we couldn't back up.
            if let Some(previous) = previous {
                self.fans.insert(uuid.to_owned(), previous);
            } else {
                self.fans.remove(uuid);
            }
            return Err(error);
        }
        Ok(())
    }

    fn remove(&mut self, uuid: &str) {
        if self.fans.remove(uuid).is_some() {
            // An outdated mark is dropped once its fans no longer run at 100%.
            let _ = self.save();
        }
    }

    fn save(&self) -> Result<()> {
        let path = self.path.as_ref().context("Missing settings folder.")?;
        if self.fans.is_empty() {
            return Ok(std::fs::remove_file(path)?);
        }
        crate::settings::save(path, &self.fans)
    }
}

/// Whether marked fans still run at the boost target. `None` if unreadable.
fn left(board: &impl Fans, fans: &[u32]) -> Option<bool> {
    let mut left = false;
    for &fan in fans {
        left |= board.state(fan)? == (1, 100);
    }
    Some(left)
}

fn reset_left(board: &impl Fans, fans: &[u32]) -> Result<()> {
    for &fan in fans {
        if board.state(fan) == Some((1, 100)) {
            board.reset(fan)?;
        }
    }
    ensure!(
        left(board, fans) == Some(false),
        "Could not verify automatic fan control."
    );
    Ok(())
}

#[derive(Default)]
struct Session {
    boost: Option<Boost>,
    marks: Marks,
    // Identity, last verified limit and the exact value in effect before this edit.
    undo: Option<(String, u32, u32)>,
}

struct Boost {
    uuid: String,
    fans: Vec<u32>,
    verified: bool,
    deadline: Instant,
}

impl Session {
    /// Flag GPUs whose fans an earlier run left at full speed.
    fn find_left(&mut self, driver: &Driver, samples: &mut [Sample]) {
        for sample in samples {
            if self.boost.as_ref().is_some_and(|b| b.uuid == sample.uuid) {
                continue;
            }
            let Some(fans) = self.marks.fans.get(&sample.uuid) else {
                continue;
            };
            let Ok(board) = driver.find(&sample.uuid) else {
                continue;
            };
            match left(&board, fans) {
                Some(true) => sample.boost_left = true,
                Some(false) => self.marks.remove(&sample.uuid),
                None => {}
            }
        }
    }

    fn apply(&mut self, driver: &mut Option<Driver>, change: Change) -> Result<String> {
        if matches!(change.action, Action::Automatic) {
            if self.boost.as_ref().is_some_and(|b| b.uuid == change.uuid) {
                return self.stop(driver);
            }
            let fans = self
                .marks
                .fans
                .get(&change.uuid)
                .context("This boost already ended.")?;
            attempt(driver, Driver::open, |d| {
                reset_left(&d.find(&change.uuid)?, fans)
            })?;
            self.marks.remove(&change.uuid);
            return Ok("Automatic fan control restored.".into());
        }
        ensure!(
            self.boost.is_none(),
            "End the current fan boost before other tuning."
        );
        let board = connect(driver, Driver::open)?.find(&change.uuid)?;
        let live = board.sample()?;
        let original = self
            .undo
            .as_ref()
            .filter(|(id, last, _)| *id == live.uuid && Some(*last) == live.power_limit_mw)
            .map(|(_, _, value)| *value);
        change.validate(&live, original)?;
        match change.action {
            Action::Power {
                previous, target, ..
            } => {
                let readback = board.power(target)?;
                let before = original.unwrap_or(previous);
                self.undo = (before != target).then_some((live.uuid, readback, before));
                Ok(format!(
                    "{} power limit verified at {} W.",
                    live.name,
                    readback as f64 / 1000.
                ))
            }
            Action::Boost { fans } => {
                self.marks
                    .add(&live.uuid, fans as u32)
                    .context("Could not prepare the fan boost. Nothing was changed.")?;
                let mut boost = Boost {
                    uuid: live.uuid,
                    fans: vec![],
                    verified: false,
                    deadline: Instant::now() + Duration::from_secs(30),
                };
                let result = boost.start(&board, fans as u32);
                if boost.fans.is_empty() {
                    self.marks.remove(&boost.uuid);
                } else {
                    if result.is_err() {
                        boost.deadline = Instant::now();
                    }
                    self.boost = Some(boost);
                }
                result?;
                Ok("Fan boost active. Automatic control returns in 30 seconds.".into())
            }
            Action::Automatic => unreachable!(),
        }
    }

    fn stop(&mut self, driver: &mut Option<Driver>) -> Result<String> {
        let boost = self.boost.as_mut().context("No active fan boost.")?;
        // Retry automatically if the driver was briefly unavailable.
        boost.deadline = Instant::now() + Duration::from_secs(3);
        let restored = attempt(driver, Driver::open, |d| {
            let board = d
                .find(&boost.uuid)
                .context("Fan reset pending. Check fan control.")?;
            boost.restore(&board)
        });
        if boost.fans.is_empty() {
            self.marks.remove(&boost.uuid);
            self.boost = None;
        }
        restored?;
        Ok("Automatic fan control restored.".into())
    }
}

trait Fans {
    fn state(&self, fan: u32) -> Option<(u32, u32)>;
    fn full(&self, fan: u32) -> Result<()>;
    fn reset(&self, fan: u32) -> Result<()>;
}

impl Fans for Board<'_> {
    fn state(&self, fan: u32) -> Option<(u32, u32)> {
        self.fan_state(fan)
    }
    fn full(&self, fan: u32) -> Result<()> {
        self.boost(fan)
    }
    fn reset(&self, fan: u32) -> Result<()> {
        self.auto(fan)
    }
}

impl Boost {
    fn start(&mut self, board: &impl Fans, count: u32) -> Result<()> {
        for fan in 0..count {
            let result = (|| {
                ensure!(
                    matches!(board.state(fan), Some((0, _))),
                    "Another controller changed the fan policy."
                );
                board.full(fan)?;
                self.fans.push(fan);
                ensure!(
                    board.state(fan) == Some((1, 100)),
                    "Could not verify the full-speed fan target."
                );
                Ok(())
            })();
            if let Err(e) = result {
                self.restore(board)?;
                return Err(e);
            }
        }
        self.verified = true;
        Ok(())
    }

    fn restore(&mut self, board: &impl Fans) -> Result<()> {
        let mut external = false;
        self.fans.retain(|&fan| match board.state(fan) {
            // Failed readback during a partial start requires immediate rollback.
            // After a verified start, preserve another controller's later edits.
            _ if !self.verified => board.reset(fan).is_err(),
            Some((0, _)) => false,
            Some((1, 100)) | None => board.reset(fan).is_err(),
            _ => {
                external = true;
                false
            }
        });
        ensure!(
            self.fans.is_empty(),
            "Could not reset every fan. Retrying automatic control."
        );
        ensure!(
            !external,
            "Another controller changed the fan target. Check its settings."
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake {
        state: RefCell<[(u32, u32); 2]>,
        fail_second: bool,
        mismatch: bool,
        fail_reset: bool,
    }

    impl Fans for Fake {
        fn state(&self, i: u32) -> Option<(u32, u32)> {
            Some(self.state.borrow()[i as usize])
        }
        fn full(&self, i: u32) -> Result<()> {
            ensure!(i != 1 || !self.fail_second, "Unsupported");
            self.state.borrow_mut()[i as usize] = (1, if self.mismatch { 99 } else { 100 });
            Ok(())
        }
        fn reset(&self, i: u32) -> Result<()> {
            ensure!(!self.fail_reset, "Unavailable");
            self.state.borrow_mut()[i as usize] = (0, 30);
            Ok(())
        }
    }

    fn setup() -> (Boost, Fake) {
        (
            Boost {
                uuid: "GPU-1".into(),
                fans: vec![],
                verified: false,
                deadline: Instant::now(),
            },
            Fake {
                state: RefCell::new([(0, 30); 2]),
                fail_second: false,
                mismatch: false,
                fail_reset: false,
            },
        )
    }

    #[test]
    fn partial_boost_rolls_back_and_failed_restores_remain_pending() {
        let (mut boost, mut board) = setup();
        board.fail_second = true;
        assert!(boost.start(&board, 2).is_err());
        assert!(boost.fans.is_empty());
        assert_eq!(board.state(0), Some((0, 30)));
        board.fail_reset = true;
        assert!(boost.start(&board, 2).is_err());
        assert_eq!(boost.fans, vec![0]);
        board.fail_reset = false;
        boost.restore(&board).unwrap();
        assert!(boost.fans.is_empty());
    }

    #[test]
    fn unverified_start_reverts_even_if_the_driver_changed_the_target() {
        let (mut boost, mut board) = setup();
        board.mismatch = true;
        assert!(boost.start(&board, 2).is_err());
        assert!(boost.fans.is_empty());
        assert_eq!(board.state(0), Some((0, 30)));
    }

    #[test]
    fn reset_only_touches_owned_full_speed_targets() {
        let (mut boost, board) = setup();
        boost.start(&board, 2).unwrap();
        board.state.borrow_mut()[1] = (1, 75);
        assert!(boost.restore(&board).is_err());
        assert_eq!(board.state(0), Some((0, 30)));
        assert_eq!(board.state(1), Some((1, 75)));
    }

    #[test]
    fn a_failed_attempt_reconnects_before_the_next_one() {
        let mut driver = Some(1);
        assert!(attempt(&mut driver, || bail!("Not needed"), |d| Ok(*d)).is_ok());
        assert_eq!(driver, Some(1));
        assert!(attempt(&mut driver, || Ok(2), |_| -> Result<()> { bail!("Dead") }).is_err());
        assert_eq!(driver, None);
        assert!(attempt(&mut driver, || bail!("Still restarting"), |d| Ok(*d)).is_err());
        assert_eq!(attempt(&mut driver, || Ok(2), |d| Ok(*d)).unwrap(), 2);
        assert_eq!(driver, Some(2));
    }

    #[test]
    fn a_crashed_boost_is_remembered_until_its_fans_are_reset() -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        let dir = tempfile::tempdir_in(root)?;
        let path = dir.path().join("fan-boost.json");
        let (mut boost, board) = setup();
        Marks::open(Some(path.clone())).add("GPU-1", 2)?;
        boost.start(&board, 2)?;

        let mut marks = Marks::open(Some(path.clone()));
        let fans = marks.fans["GPU-1"].clone();
        assert_eq!(left(&board, &fans), Some(true));
        // Another tool took this fan over in the meantime.
        board.state.borrow_mut()[1] = (1, 75);
        reset_left(&board, &fans)?;
        assert_eq!(board.state(0), Some((0, 30)));
        assert_eq!(board.state(1), Some((1, 75)));
        assert_eq!(left(&board, &fans), Some(false));
        marks.remove("GPU-1");
        assert!(!path.exists());
        assert!(Marks::open(Some(path)).fans.is_empty());
        // Without a mark there is no way back, so no boost either.
        let mut unavailable = Marks::open(None);
        assert!(unavailable.add("GPU-1", 2).is_err());
        assert!(unavailable.fans.is_empty());
        unavailable.fans.insert("GPU-1".into(), vec![0]);
        assert!(unavailable.add("GPU-1", 2).is_err());
        assert_eq!(unavailable.fans["GPU-1"], vec![0]);
        Ok(())
    }
}
