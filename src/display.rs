//! Progressive display modes reported by Windows. Only Keep persists a change.
use anyhow::{Context, Result, bail, ensure};
use std::{
    ptr::{null, null_mut},
    sync::mpsc,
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
}

fn label(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|&n| n == 0).unwrap_or(s.len())])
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
        let Some(current) = mode(&device, ENUM_CURRENT_SETTINGS)
            .as_ref()
            .and_then(progressive)
        else {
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
        let number = label(&device).trim_start_matches(r"\\.\DISPLAY").to_owned();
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
    pub fn switch(&self, screen: &Screen, target: Mode) -> Result<()> {
        ensure!(
            screen.modes.contains(&target) && screen.current.rotation == target.rotation,
            "The requested game mode or orientation is no longer available."
        );
        let device = &screen.device;
        let current = || {
            mode(device, ENUM_CURRENT_SETTINGS)
                .as_ref()
                .and_then(progressive)
        };
        ensure!(
            current() == Some(screen.current),
            "The desktop changed before the switch."
        );
        set(device, screen.current, CDS_TEST).context("The original mode cannot be validated")?;
        set(device, target, CDS_TEST).context("The requested game mode cannot be validated")?;
        if screen.current != target {
            set(device, target, 0)?;
            ensure!(
                current() == Some(target),
                "Windows did not report the requested display mode. Check the desktop resolution."
            );
        }
        Ok(())
    }
}

const TIMEOUT: Duration = Duration::from_secs(15);

/// A watchdog is independent of UI rendering. Closing the window drops the
/// sender, which rolls a preview back before this process exits.
pub struct Preview {
    _lease: crate::display::Lease,
    pub until: Instant,
    decision: Option<mpsc::Sender<bool>>,
    worker: Option<JoinHandle<Result<bool>>>,
}

impl Preview {
    pub fn begin(screen: &Screen, target: Mode) -> Result<Self> {
        let lease = crate::display::Lease::acquire()?;
        ensure!(
            target != screen.current && screen.modes.contains(&target),
            "Select another available display mode."
        );
        let device = screen.device;
        let previous = screen.current;
        let fresh = screens()
            .into_iter()
            .find(|s| s.device == device && s.name == screen.name && s.adapter == screen.adapter);
        ensure!(
            fresh.is_some_and(|s| s.current == previous && s.modes.contains(&target)),
            "Display configuration changed. Refresh and try again."
        );
        set(&device, previous, CDS_TEST)
            .context("Windows cannot validate the previous mode for rollback")?;
        set(&device, target, CDS_TEST)?;
        let (tx, rx) = mpsc::channel();
        let (ready, start) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("display-preview".into())
            .spawn(move || {
                if let Err(e) = set(&device, target, 0) {
                    let _ = ready.send(Err(e));
                    return Ok(false);
                }
                let until = Instant::now() + TIMEOUT;
                let _ = ready.send(Ok(until));
                let keep =
                    rx.recv_timeout(until.saturating_duration_since(Instant::now())) == Ok(true);
                if mode(&device, ENUM_CURRENT_SETTINGS)
                    .as_ref()
                    .and_then(progressive)
                    != Some(target)
                {
                    bail!("Windows changed the display again. Check the current mode.");
                }
                if keep {
                    if let Err(e) = set(&device, target, CDS_UPDATEREGISTRY) {
                        set(&device, previous, 0).context("Could not revert the preview")?;
                        return Err(e);
                    }
                } else {
                    set(&device, previous, 0).context("Could not revert the preview")?;
                }
                Ok(keep)
            })?;
        let until = start.recv()??;
        Ok(Self {
            until,
            decision: Some(tx),
            worker: Some(worker),
            _lease: lease,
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
            .map_err(|_| anyhow::anyhow!("Display preview ended unexpectedly"))?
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

    #[test]
    #[ignore = "read-only validation of advertised supersampled modes on a Windows desktop"]
    fn validate_supersampled_modes() -> Result<()> {
        for output in crate::supersampling::detect()? {
            let device = &output.screen.device;
            for &m in &output.modes {
                set(device, m, CDS_TEST).with_context(|| format!("Windows rejected {m:?}"))?;
            }
            println!("Windows accepted {} modes via CDS_TEST", output.modes.len());
            assert_eq!(
                mode(device, ENUM_CURRENT_SETTINGS)
                    .as_ref()
                    .and_then(progressive),
                Some(output.screen.current)
            );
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
            assert_eq!(
                mode(&display.device, ENUM_CURRENT_SETTINGS)
                    .as_ref()
                    .and_then(progressive),
                Some(display.current)
            );
        }
    }
}
