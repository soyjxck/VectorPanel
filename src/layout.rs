//! Active, independent desktop outputs. Windows owns display topology, while
//! NVIDIA's custom timing API owns the separate custom-resolution trial.
mod calibration;
mod custom;
mod scaling;
mod sync;
mod windows;

use crate::display::Lease;
use anyhow::{Context, Result, ensure};
pub use calibration::{Calibration, Levels};
pub use custom::{CustomMode, Timing, check_timing};
pub use scaling::{Scaling, ScalingState};
use std::{
    sync::mpsc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
pub use sync::AdaptiveSync;
pub use windows::Signal;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Monitor {
    pub name: String,
    pub device: String,
    key: String,
    pub rect: Region,
    refresh: (u32, u32),
    rotation: i32,
}

impl Monitor {
    pub fn number(&self) -> &str {
        self.device.trim_start_matches(r"\\.\DISPLAY")
    }

    pub fn hz(&self) -> u32 {
        (f64::from(self.refresh.0) / f64::from(self.refresh.1.max(1))).round() as u32
    }
}

pub fn monitors() -> Result<Vec<Monitor>> {
    Ok(windows::Config::capture()?.monitors)
}

pub const LIMIT: i32 = 32767;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Region {
    pub fn primary(self) -> bool {
        self.x == 0 && self.y == 0
    }

    pub fn right(self) -> i32 {
        self.x + self.width
    }

    pub fn bottom(self) -> i32 {
        self.y + self.height
    }

    /// Negative distances mean a gap. Only an edge of positive length
    /// provides a mouse crossing. Corners don't connect two desktops.
    fn intersection(self, other: Self) -> (i32, i32) {
        (
            self.right().min(other.right()) - self.x.max(other.x),
            self.bottom().min(other.bottom()) - self.y.max(other.y),
        )
    }
}

pub fn validate(rects: &[Region]) -> Result<()> {
    ensure!(
        rects.len() >= 2,
        "Extend the desktop to a second display to arrange it."
    );
    ensure!(
        rects.iter().all(|r| {
            (1..=LIMIT).contains(&r.width)
                && (1..=LIMIT).contains(&r.height)
                && (-LIMIT..=LIMIT).contains(&r.x)
                && (-LIMIT..=LIMIT).contains(&r.y)
        }),
        "Display coordinates exceed the supported desktop range."
    );
    let primary = rects
        .iter()
        .position(|r| r.primary())
        .context("Choose a primary display.")?;
    for (i, a) in rects.iter().enumerate() {
        for b in &rects[..i] {
            let (w, h) = a.intersection(*b);
            ensure!(w <= 0 || h <= 0, "Separate the overlapping displays.");
        }
    }
    let mut reached = vec![false; rects.len()];
    reached[primary] = true;
    let mut stack = vec![primary];
    while let Some(i) = stack.pop() {
        for (j, b) in rects.iter().enumerate() {
            let (w, h) = rects[i].intersection(*b);
            if !reached[j] && (w == 0 && h > 0 || h == 0 && w > 0) {
                reached[j] = true;
                stack.push(j);
            }
        }
    }
    ensure!(
        reached.iter().all(|v| *v),
        "Join each display to another along an edge."
    );
    Ok(())
}

pub fn make_primary(rects: &mut [Region], index: usize) -> Result<()> {
    validate(rects)?;
    let origin = *rects.get(index).context("Choose a display.")?;
    let mut translated = rects.to_vec();
    for r in &mut translated {
        r.x -= origin.x;
        r.y -= origin.y;
    }
    validate(&translated)?;
    rects.copy_from_slice(&translated);
    Ok(())
}

const TIMEOUT: Duration = Duration::from_secs(15);

/// Keep the reservation and the native API call sequence on one worker.
pub struct Preview {
    pub until: Instant,
    decision: Option<mpsc::Sender<bool>>,
    worker: Option<JoinHandle<Result<bool>>>,
}

impl Preview {
    pub fn layout(screens: Vec<Monitor>, rects: Vec<Region>) -> Result<Self> {
        Self::start(move || windows::trial(screens, rects))
    }

    pub fn custom(screen: Monitor, mode: CustomMode) -> Result<Self> {
        Self::start(move || custom::trial(screen, mode))
    }

    pub fn scaling(screen: Monitor, original: ScalingState, choice: Scaling) -> Result<Self> {
        Self::start(move || scaling::trial(screen, original, choice))
    }

    pub fn calibration(state: Calibration, levels: Levels) -> Result<Self> {
        Self::start(move || calibration::trial(state, levels))
    }

    pub fn adaptive_sync(screen: Monitor, previous: AdaptiveSync, enabled: bool) -> Result<Self> {
        Self::start(move || sync::trial(screen, previous, enabled))
    }

    fn start<F>(start: impl FnOnce() -> Result<F> + Send + 'static) -> Result<Self>
    where
        F: FnOnce(bool) -> Result<()>,
    {
        let lease = Lease::acquire()?;
        let (tx, rx) = mpsc::channel();
        let (ready, started) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("layout-trial".into())
            .spawn(move || {
                let _reservation = lease;
                let finish = match start() {
                    Ok(finish) => finish,
                    Err(err) => {
                        let _ = ready.send(Err(err));
                        return Ok(false);
                    }
                };
                let until = Instant::now() + TIMEOUT;
                let _ = ready.send(Ok(until));
                let keep = decision(rx, until);
                finish(keep)?;
                Ok(keep)
            })?;
        Ok(Self {
            until: started.recv()??,
            decision: Some(tx),
            worker: Some(worker),
        })
    }

    pub fn finish(mut self, keep: bool) -> Result<bool> {
        let _ = self
            .decision
            .take()
            .unwrap()
            .send(keep && Instant::now() < self.until);
        self.worker
            .take()
            .unwrap()
            .join()
            .map_err(|_| anyhow::anyhow!("Display trial interrupted."))?
    }
}

fn decision(rx: mpsc::Receiver<bool>, until: Instant) -> bool {
    rx.recv_timeout(until.saturating_duration_since(Instant::now())) == Ok(true)
        && Instant::now() < until
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.decision.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(x: i32, y: i32) -> Region {
        Region {
            x,
            y,
            width: 1920,
            height: 1080,
        }
    }

    #[test]
    fn connected_without_overlaps_or_islands() {
        let home = panel(0, 0);
        assert!(validate(&[home, panel(-1920, -500), panel(-1920, 580)]).is_ok());
        for other in [
            home,
            panel(1919, 0),
            panel(1921, 0),
            panel(1920, 1080),
            panel(i32::MIN, 0),
        ] {
            assert!(validate(&[home, other]).is_err());
        }
        assert!(validate(&[home, panel(1920, 0), panel(4000, 0)]).is_err());
        assert!(validate(&[panel(-1920, 25), panel(0, 25)]).is_err());
    }

    #[test]
    fn changing_primary_preserves_relationships() {
        let mut layout = [panel(0, 0), panel(1920, 300), panel(-1920, -100)];
        make_primary(&mut layout, 1).unwrap();
        assert_eq!(
            layout,
            [panel(-1920, -300), panel(0, 0), panel(-3840, -400)]
        );
    }

    #[test]
    fn confirmation_requires_explicit_yes_before_deadline() {
        for (response, remaining, expected) in [
            (None, 5, false),
            (Some(true), 0, false),
            (Some(false), 5, false),
            (Some(true), 5, true),
        ] {
            let (tx, rx) = mpsc::channel();
            if let Some(keep) = response {
                tx.send(keep).unwrap();
            }
            drop(tx);
            assert_eq!(
                decision(rx, Instant::now() + Duration::from_secs(remaining)),
                expected
            );
        }
    }
}
