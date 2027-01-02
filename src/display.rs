//! Progressive display modes reported by Windows. Only Keep persists a change.
use anyhow::{Context, Result, bail, ensure};
use std::{
    ptr::{null, null_mut},
    sync::{Arc, OnceLock, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::Graphics::Gdi::*;

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
    /// Drivers that omit DM_DISPLAYORIENTATION can still change resolution.
    pub rotation: Option<Rotation>,
}

// Windows measures rotation counter-clockwise from the panel's natural orientation.
#[repr(u32)]
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Rotation {
    Normal = DMDO_DEFAULT,
    Left = DMDO_90,
    Inverted = DMDO_180,
    Right = DMDO_270,
}

impl Rotation {
    pub const ALL: [Self; 4] = [Self::Normal, Self::Left, Self::Inverted, Self::Right];

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Default (0°)",
            Self::Left => "90° left",
            Self::Inverted => "180°",
            Self::Right => "90° right",
        }
    }

    fn sideways(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

impl Mode {
    pub fn resolution(self) -> String {
        format!("{} × {}", self.width, self.height)
    }

    fn summary(self) -> String {
        format!("{} at {} Hz", self.resolution(), self.hz)
    }

    /// Windows reports 59 Hz after applying 60 Hz on a display that only has
    /// a 59.94 Hz timing, and 119 Hz for 120 Hz.
    pub fn near(self, other: Self) -> bool {
        (self.width, self.height, self.rotation) == (other.width, other.height, other.rotation)
            && self.hz.abs_diff(other.hz) <= 1
    }

    /// Return an enumerated mode only. Keep the physical pixel grid and use
    /// the closest refresh rate if Windows omits the current rate when rotated.
    pub fn rotated(self, rotation: Rotation, modes: &[Mode]) -> Option<Mode> {
        let (width, height) = if self.rotation?.sideways() != rotation.sideways() {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        modes
            .iter()
            .copied()
            .filter(|m| m.rotation == Some(rotation) && m.width == width && m.height == height)
            .min_by_key(|m| m.hz.abs_diff(self.hz))
    }
}

#[derive(Clone, Debug)]
pub struct Screen {
    device: [u16; 32],
    pub name: String,
    pub adapter: String,
    pub primary: bool,
    pub current: Mode,
    pub modes: Vec<Mode>,
}

impl Screen {
    pub fn device_name(&self) -> String {
        label(&self.device)
    }

    /// The display number in Windows settings, also used in `name`.
    pub fn number(&self) -> String {
        number(&self.device)
    }
}

fn label(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|&n| n == 0).unwrap_or(s.len())])
}

fn number(device: &[u16]) -> String {
    label(device).trim_start_matches(r"\\.\DISPLAY").to_owned()
}

fn mode(device: &[u16; 32], index: u32) -> Option<DEVMODEW> {
    let mut m = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // EDS_ROTATEDMODE includes monitor-compatible modes in all orientations.
    // SAFETY: device is a NUL-terminated DISPLAY_DEVICE name, dmSize is set.
    (unsafe { EnumDisplaySettingsExW(device.as_ptr(), index, &mut m, EDS_ROTATEDMODE) } != 0)
        .then_some(m)
}

fn current(device: &[u16; 32]) -> Option<Mode> {
    mode(device, ENUM_CURRENT_SETTINGS)
        .as_ref()
        .and_then(progressive)
}

fn progressive(m: &DEVMODEW) -> Option<Mode> {
    // SAFETY: this is a display (not printer) DEVMODE.
    let flags = unsafe { m.Anonymous2.dmDisplayFlags };
    if flags & DM_INTERLACED != 0
        || m.dmDisplayFrequency < 2
        || m.dmBitsPerPel != 32
        || m.dmPelsWidth == 0
        || m.dmPelsHeight == 0
    {
        return None;
    }
    let rotation = if m.dmFields & DM_DISPLAYORIENTATION != 0 {
        // SAFETY: Windows explicitly populated the display variant of the union.
        let raw = unsafe { m.Anonymous1.Anonymous2.dmDisplayOrientation };
        Some(Rotation::ALL.into_iter().find(|&r| r as u32 == raw)?)
    } else {
        None
    };
    Some(Mode {
        width: m.dmPelsWidth,
        height: m.dmPelsHeight,
        hz: m.dmDisplayFrequency,
        rotation,
    })
}

pub fn screens() -> Vec<Screen> {
    let mut screens = vec![];
    for i in 0.. {
        let mut gpu = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        // SAFETY: these calls use sized, writable structures and device names supplied by Windows.
        if unsafe { EnumDisplayDevicesW(null(), i, &mut gpu, 0) } == 0 {
            break;
        }
        if gpu.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP == 0
            || gpu.StateFlags & DISPLAY_DEVICE_MIRRORING_DRIVER != 0
        {
            continue;
        }
        let device = gpu.DeviceName;
        let Some(current) = current(&device) else {
            continue;
        };
        let mut monitor = DISPLAY_DEVICEW {
            cb: size_of::<DISPLAY_DEVICEW>() as u32,
            ..Default::default()
        };
        unsafe {
            EnumDisplayDevicesW(device.as_ptr(), 0, &mut monitor, 0);
        }
        let mut modes: Vec<_> = (0..)
            .map_while(|j| mode(&device, j))
            .filter_map(|m| progressive(&m))
            .collect();
        modes.push(current);
        modes.sort_unstable_by(|a, b| b.cmp(a));
        modes.dedup();
        let number = number(&device);
        let model = label(&monitor.DeviceString);
        let name = if model.is_empty() {
            format!("Display {number}")
        } else {
            format!("Display {number} · {model}")
        };
        screens.push(Screen {
            device,
            name,
            adapter: label(&gpu.DeviceString),
            primary: gpu.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE != 0,
            current,
            modes,
        });
    }
    screens.sort_by_key(|s| !s.primary);
    screens
}

fn settings(m: Mode) -> DEVMODEW {
    let mut info = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        dmFields: DM_PELSWIDTH
            | DM_PELSHEIGHT
            | DM_DISPLAYFREQUENCY
            | DM_DISPLAYFLAGS
            | DM_BITSPERPEL,
        dmPelsWidth: m.width,
        dmPelsHeight: m.height,
        dmDisplayFrequency: m.hz,
        dmBitsPerPel: 32,
        ..Default::default()
    };
    if let Some(rotation) = m.rotation {
        info.dmFields |= DM_DISPLAYORIENTATION;
        info.Anonymous1.Anonymous2.dmDisplayOrientation = rotation as u32;
    }
    info
}

fn set(device: &[u16; 32], m: Mode, flags: CDS_TYPE) -> Result<()> {
    let info = settings(m);
    // SAFETY: only the named display mode fields are supplied, no private data.
    let rc = unsafe { ChangeDisplaySettingsExW(device.as_ptr(), &info, null_mut(), flags, null()) };
    ensure!(
        rc == DISP_CHANGE_SUCCESSFUL,
        "Windows rejected the display mode (code {rc}). Check Windows display settings."
    );
    Ok(())
}

/// Reserve the display for one preview or a temporary game mode, including
/// between two VectorPanel instances on the same Windows desktop.
pub struct Lease {
    _handle: std::os::windows::io::OwnedHandle,
}

impl Lease {
    pub fn acquire() -> Result<Self> {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        use windows_sys::Win32::{
            Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
            System::Threading::CreateMutexW,
        };
        // SAFETY: no initial ownership or wait is needed. Existence of the
        // named object is the token. The handle closes on every exit path.
        let (handle, err) = unsafe {
            let h = CreateMutexW(
                null(),
                0,
                windows_sys::w!("Local\\VectorPanel.DisplayChange.v1"),
            );
            (h, GetLastError())
        };
        ensure!(
            !handle.is_null(),
            "Could not reserve the display for this change (Windows {err})."
        );
        let owned = unsafe { OwnedHandle::from_raw_handle(handle) };
        ensure!(
            err != ERROR_ALREADY_EXISTS,
            "A display preview or game switch is active. Finish it or pause switching first."
        );
        Ok(Self { _handle: owned })
    }

    /// A game changes only the desktop session, never the registry default.
    /// Returns the mode Windows reports afterwards. The caller decides what to
    /// do if that isn't the target, because `screen.current` can be the game's.
    pub fn switch(&self, screen: &Screen, target: Mode) -> Result<Option<Mode>> {
        ensure!(
            screen.modes.contains(&target) && screen.current.rotation == target.rotation,
            "The requested game mode or orientation is no longer available."
        );
        let device = &screen.device;
        ensure!(
            current(device) == Some(screen.current),
            "The desktop changed before the switch."
        );
        set(device, screen.current, CDS_TEST).context("The original mode cannot be validated")?;
        set(device, target, CDS_TEST).context("The requested game mode cannot be validated")?;
        if screen.current != target {
            set(device, target, 0)?;
        }
        Ok(current(device))
    }

    /// Put `screen.current` back after a switch that Windows did not confirm.
    pub fn undo(&self, screen: &Screen) -> Result<()> {
        set(&screen.device, screen.current, 0)
    }
}

/// Accept what Windows reports after a switch, or undo the switch.
pub fn confirm(
    target: Mode,
    observed: Option<Mode>,
    undo: impl FnOnce() -> Result<()>,
) -> Result<Mode> {
    if let Some(mode) = observed.filter(|m| m.near(target)) {
        return Ok(mode);
    }
    undo().with_context(|| stuck(target))?;
    bail!(
        "Windows did not apply {}. The previous mode was restored.",
        target.summary()
    );
}

fn stuck(target: Mode) -> String {
    format!(
        "Could not restore the previous mode. {} may still be active. Check Windows display settings",
        target.summary()
    )
}

/// Apply a preview and return the mode Windows reports for it.
fn apply(
    previous: Mode,
    target: Mode,
    read: impl Fn() -> Option<Mode>,
    write: impl Fn(Mode, CDS_TYPE) -> Result<()>,
) -> Result<Mode> {
    write(target, 0)?;
    let observed = confirm(target, read(), || write(previous, 0))?;
    ensure!(
        observed != previous,
        "Windows kept the current mode, {}. This display has no separate {} Hz timing.",
        previous.summary(),
        target.hz
    );
    Ok(observed)
}

/// Save or undo a preview that Windows reports as `observed`.
fn settle(
    previous: Mode,
    target: Mode,
    observed: Mode,
    keep: bool,
    read: impl Fn() -> Option<Mode>,
    write: impl Fn(Mode, CDS_TYPE) -> Result<()>,
) -> Result<bool> {
    let restore = || write(previous, 0).with_context(|| stuck(target));
    match read() {
        Some(now) if now == observed => {}
        Some(now) if now == previous && !keep => return Ok(false),
        Some(now) => bail!(
            "The display mode changed again during the preview. {} is active.",
            now.summary()
        ),
        None => {
            restore()?;
            ensure!(
                !keep,
                "Windows could not report the display mode. The previous mode was restored."
            );
            return Ok(false);
        }
    }
    if !keep {
        restore()?;
    } else if let Err(e) = write(target, CDS_UPDATEREGISTRY) {
        restore()?;
        return Err(e.context("Could not save the display mode. The previous mode was restored"));
    }
    Ok(keep)
}

const TIMEOUT: Duration = Duration::from_secs(15);

/// The worker starts the countdown only after the driver applies the preview.
/// Closing the app disconnects the decision channel, requesting rollback.
pub(crate) struct Watchdog {
    until: Arc<OnceLock<Instant>>,
    decision: mpsc::Receiver<bool>,
}

impl Watchdog {
    pub(crate) fn confirm(self) -> bool {
        let until = Instant::now() + TIMEOUT;
        let _ = self.until.set(until);
        decision(self.decision, until)
    }

    /// A failed change can still need time to roll back.
    pub(crate) fn finishing(self) {
        let _ = self.until.set(Instant::now());
    }
}

fn decision(rx: mpsc::Receiver<bool>, until: Instant) -> bool {
    rx.recv_timeout(until.saturating_duration_since(Instant::now())) == Ok(true)
        && Instant::now() < until
}

/// Held throughout startup, confirmation and rollback, so the modal and
/// display reservation are not released while a driver call is in progress.
pub struct Preview {
    until: Arc<OnceLock<Instant>>,
    decision: Option<mpsc::Sender<bool>>,
    worker: Option<JoinHandle<Result<bool>>>,
}

impl Preview {
    pub(crate) fn start(
        name: &str,
        run: impl FnOnce(Watchdog) -> Result<bool> + Send + 'static,
    ) -> Result<Self> {
        let lease = Lease::acquire()?;
        Self::spawn(name, move |watchdog| {
            let _reservation = lease;
            run(watchdog)
        })
    }

    fn spawn(
        name: &str,
        run: impl FnOnce(Watchdog) -> Result<bool> + Send + 'static,
    ) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let until = Arc::new(OnceLock::new());
        let watchdog = Watchdog {
            until: until.clone(),
            decision: rx,
        };
        let worker = thread::Builder::new()
            .name(name.into())
            .spawn(move || run(watchdog))?;
        Ok(Self {
            until,
            decision: Some(tx),
            worker: Some(worker),
        })
    }

    pub fn begin(screen: &Screen, target: Mode) -> Result<Self> {
        ensure!(
            target != screen.current && screen.modes.contains(&target),
            "Select another available display mode."
        );
        let screen = screen.clone();
        Self::start("display-preview", move |watchdog| {
            let device = screen.device;
            let previous = screen.current;
            let fresh = screens().into_iter().find(|s| {
                s.device == device && s.name == screen.name && s.adapter == screen.adapter
            });
            ensure!(
                fresh.is_some_and(|s| s.current == previous && s.modes.contains(&target)),
                "Display configuration changed. Refresh and try again."
            );
            set(&device, previous, CDS_TEST)
                .context("Windows cannot validate the previous mode for rollback")?;
            set(&device, target, CDS_TEST)?;
            let read = || current(&device);
            let write = |mode, flags| set(&device, mode, flags);
            let observed = apply(previous, target, read, write)?;
            let keep = watchdog.confirm();
            settle(previous, target, observed, keep, read, write)
        })
    }

    pub fn starting(&self) -> bool {
        self.decision.is_some() && self.until.get().is_none()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.until
            .get()
            .copied()
            .filter(|&until| self.decision.is_some() && Instant::now() < until)
    }

    pub fn decide(&mut self, keep: bool) {
        let keep = keep && self.deadline().is_some();
        if let Some(decision) = self.decision.take() {
            let _ = decision.send(keep);
        }
    }

    pub fn result(&mut self) -> Option<Result<bool>> {
        let worker = self.worker.take_if(|w| w.is_finished())?;
        Some(worker.join().unwrap_or_else(|_| {
            Err(anyhow::anyhow!(
                "Display preview ended unexpectedly. Check your display settings."
            ))
        }))
    }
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
    use std::cell::{Cell, RefCell};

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

    #[test]
    fn driver_work_does_not_block_preview_polling() -> Result<()> {
        let (begin, wait) = mpsc::channel();
        let (finished, ending) = mpsc::channel();
        let (release, finish) = mpsc::channel();
        let timeout = Duration::from_secs(5);
        let mut preview = Preview::spawn("test-preview", move |watchdog| {
            wait.recv_timeout(timeout)?;
            let keep = watchdog.confirm();
            finished.send(keep)?;
            finish.recv_timeout(timeout)?;
            Ok(keep)
        })?;
        assert!(preview.starting() && preview.deadline().is_none());
        assert!(preview.result().is_none());
        begin.send(())?;
        let start = Instant::now();
        while preview.deadline().is_none() {
            ensure!(start.elapsed() < timeout, "No confirmation requested");
            thread::sleep(Duration::from_millis(1));
        }
        preview.decide(true);
        assert!(ending.recv_timeout(timeout)?);
        assert!(!preview.starting() && preview.deadline().is_none());
        assert!(preview.result().is_none());
        release.send(())?;
        let start = Instant::now();
        loop {
            if let Some(result) = preview.result() {
                assert!(result?);
                break;
            }
            ensure!(start.elapsed() < timeout, "No preview result");
            thread::sleep(Duration::from_millis(1));
        }
        assert!(preview.result().is_none());
        Ok(())
    }

    #[test]
    fn dropping_a_preview_waits_for_rollback_even_during_startup() -> Result<()> {
        let (finished, ending) = mpsc::channel();
        let preview = Preview::spawn("test-rollback", move |watchdog| {
            let keep = watchdog.confirm();
            finished.send(keep)?;
            Ok(keep)
        })?;
        drop(preview);
        assert!(!ending.try_recv()?);
        Ok(())
    }

    #[test]
    #[ignore = "read-only validation of advertised supersampled modes on a Windows desktop"]
    fn validate_supersampled_modes() -> Result<()> {
        for output in crate::supersampling::detect()? {
            let device = &output.screen.device;
            for &m in &output.modes {
                set(device, m, CDS_TEST).with_context(|| format!("Windows rejected {m:?}"))?;
            }
            println!("Windows accepted {} modes via CDS_TEST", output.modes.len());
            assert_eq!(current(device), Some(output.screen.current));
        }
        Ok(())
    }

    #[test]
    #[ignore = "briefly reserves the local display lock without changing any settings"]
    fn concurrent_changes_are_excluded() -> Result<()> {
        let first = Lease::acquire()?;
        assert!(Lease::acquire().is_err());
        drop(first);
        drop(Lease::acquire()?);
        Ok(())
    }

    const BEFORE: Mode = Mode {
        width: 3840,
        height: 2160,
        hz: 120,
        rotation: Some(Rotation::Normal),
    };
    const TARGET: Mode = Mode {
        width: 1920,
        height: 1080,
        hz: 60,
        ..BEFORE
    };
    const ROUNDED: Mode = Mode { hz: 59, ..TARGET };

    /// A display that turns each requested mode into what `report` returns.
    struct Fake<F> {
        active: Cell<Option<Mode>>,
        writes: RefCell<Vec<(Mode, CDS_TYPE)>>,
        report: F,
    }

    impl<F: Fn(Mode, CDS_TYPE) -> Result<Option<Mode>>> Fake<F> {
        fn new(report: F) -> Self {
            Self {
                active: Cell::new(Some(BEFORE)),
                writes: RefCell::default(),
                report,
            }
        }
        fn write(&self, mode: Mode, flags: CDS_TYPE) -> Result<()> {
            self.writes.borrow_mut().push((mode, flags));
            self.active.set((self.report)(mode, flags)?);
            Ok(())
        }
        fn apply(&self, previous: Mode, target: Mode) -> Result<Mode> {
            apply(
                previous,
                target,
                || self.active.get(),
                |m, f| self.write(m, f),
            )
        }
        fn settle(&self, observed: Mode, keep: bool) -> Result<bool> {
            let read = || self.active.get();
            settle(BEFORE, TARGET, observed, keep, read, |m, f| {
                self.write(m, f)
            })
        }
    }

    fn rounding(mode: Mode, _: CDS_TYPE) -> Result<Option<Mode>> {
        Ok(Some(if mode == TARGET { ROUNDED } else { mode }))
    }

    #[test]
    fn a_rounded_refresh_rate_can_be_kept_and_reverted() -> Result<()> {
        for keep in [true, false] {
            let screen = Fake::new(rounding);
            let observed = screen.apply(BEFORE, TARGET)?;
            assert_eq!(observed, ROUNDED);
            assert_eq!(screen.settle(observed, keep)?, keep);
            let (last, active) = if keep {
                ((TARGET, CDS_UPDATEREGISTRY), ROUNDED)
            } else {
                ((BEFORE, 0), BEFORE)
            };
            assert_eq!(*screen.writes.borrow(), [(TARGET, 0), last]);
            assert_eq!(screen.active.get(), Some(active));
        }
        Ok(())
    }

    #[test]
    fn a_mode_windows_does_not_apply_is_undone_at_once() {
        for result in [
            Some(Mode { hz: 50, ..TARGET }),
            Some(Mode {
                rotation: Some(Rotation::Left),
                ..TARGET
            }),
            None,
        ] {
            let screen = Fake::new(|m, _| Ok(if m == TARGET { result } else { Some(m) }));
            let error = screen.apply(BEFORE, TARGET).unwrap_err().to_string();
            assert!(error.contains("previous mode was restored"), "{error}");
            assert_eq!(screen.active.get(), Some(BEFORE));
        }
        // Nothing to preview when 60 Hz is the 59 Hz timing already in use.
        let screen = Fake::new(rounding);
        screen.active.set(Some(ROUNDED));
        let error = screen.apply(ROUNDED, TARGET).unwrap_err().to_string();
        assert!(error.contains("kept the current mode"), "{error}");
        assert_eq!(*screen.writes.borrow(), [(TARGET, 0)]);
    }

    #[test]
    fn an_ended_preview_is_restored_or_names_the_active_mode() {
        let other = Mode { hz: 144, ..TARGET };
        for keep in [true, false] {
            let screen = Fake::new(rounding);
            screen.active.set(Some(other));
            let error = screen.settle(ROUNDED, keep).unwrap_err().to_string();
            assert!(error.contains("1920 × 1080 at 144 Hz is active"), "{error}");
            assert!(screen.writes.borrow().is_empty());

            screen.active.set(None);
            assert_eq!(screen.settle(ROUNDED, keep).is_err(), keep);
            assert_eq!(screen.active.get(), Some(BEFORE));

            let gone = Fake::new(|_, _| bail!("Rejected"));
            gone.active.set(Some(ROUNDED));
            let error = gone.settle(ROUNDED, keep).unwrap_err().to_string();
            assert!(
                error.contains("1920 × 1080 at 60 Hz may still be"),
                "{error}"
            );
        }
        let locked = Fake::new(|m, flags| {
            ensure!(flags == 0, "Rejected");
            Ok(Some(m))
        });
        locked.active.set(Some(TARGET));
        assert!(locked.settle(TARGET, true).is_err());
        assert_eq!(locked.active.get(), Some(BEFORE));
    }

    #[test]
    fn display_numbers_come_from_windows() {
        let name: Vec<u16> = "\\\\.\\DISPLAY12\0\0".encode_utf16().collect();
        assert_eq!(number(&name), "12");
    }

    #[test]
    fn rotation_uses_supported_dimensions_and_nearest_refresh() {
        let normal = Mode {
            width: 3840,
            height: 2160,
            hz: 120,
            rotation: Some(Rotation::Normal),
        };
        let left = Mode {
            width: 2160,
            height: 3840,
            hz: 119,
            rotation: Some(Rotation::Left),
        };
        let right = Mode {
            rotation: Some(Rotation::Right),
            ..left
        };
        let modes = [normal, Mode { hz: 60, ..left }, left, right];
        assert_eq!(normal.rotated(Rotation::Left, &modes), Some(left));
        assert_eq!(left.rotated(Rotation::Right, &modes), Some(right));
        assert_eq!(right.rotated(Rotation::Normal, &modes), Some(normal));
        assert_eq!(left.rotated(Rotation::Inverted, &modes), None);
        for mode in modes {
            assert_eq!(progressive(&settings(mode)), Some(mode));
        }
        let fixed = Mode {
            rotation: None,
            ..normal
        };
        assert_eq!(settings(fixed).dmFields & DM_DISPLAYORIENTATION, 0);
        assert_eq!(fixed.rotated(Rotation::Left, &modes), None);
    }

    #[test]
    #[ignore = "requires an active Windows desktop"]
    fn detect_displays() {
        let list = screens();
        assert!(!list.is_empty());
        for display in list {
            println!(
                "{} on {}: {:?} ({} modes)",
                display.name,
                display.adapter,
                display.current,
                display.modes.len()
            );
            assert!(display.modes.contains(&display.current));
            // Validate the mode struct with Windows, without applying it.
            set(&display.device, display.current, CDS_TEST).unwrap();
            for rotation in Rotation::ALL {
                if let Some(candidate) = display.current.rotated(rotation, &display.modes) {
                    println!("Testing {candidate:?}");
                    set(&display.device, candidate, CDS_TEST).unwrap();
                }
            }
            assert_eq!(current(&display.device), Some(display.current));
        }
    }
}
