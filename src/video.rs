//! RTX Video is global to eligible playback applications. It is independent
//! of per-game RTX HDR profiles and never changes Windows display settings.
mod control;
mod nvapi;

use anyhow::{Context, Result, ensure};
use control::{Control, Key};
use nvapi::Driver;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quality {
    pub value: u32,
    pub max: u32,
}

impl Quality {
    fn checked(value: u32, max: u32) -> Option<Self> {
        (matches!(max, 4 | 5) && value <= max).then_some(Self { value, max })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdrDisplay {
    Ready,
    Off,
    Missing,
    Unknown,
}

impl HdrDisplay {
    fn detect(connected: Option<u32>, enabled: Option<u32>) -> Self {
        match (connected, enabled) {
            (Some(1), Some(1)) => Self::Ready,
            (Some(1), Some(0)) => Self::Off,
            (Some(0), Some(0)) => Self::Missing,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    driver: String,
    device: String,
    id: u32,
    gpu: String,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    target: Target,
    pub quality: Option<Quality>,
    pub hdr: Option<bool>,
    pub display: HdrDisplay,
    pub vsr_activity: Option<u32>,
    pub hdr_activity: Option<u32>,
    direct: bool,
    pub can_disable_vsr: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Quality(u32),
    Hdr(bool),
}

fn rtx(name: &str) -> bool {
    let mut parts = name.split_ascii_whitespace();
    parts.next() == Some("NVIDIA") && parts.any(|part| part == "RTX")
}

// RTX Video HDR arrived in 551.23. Earlier control libraries may not have
// the full group of six video keys. NVAPI VSR is independently discoverable.
fn has_video_controls(version: &str) -> bool {
    version.split_once('.').is_some_and(|(major, minor)| {
        matches!((major.parse::<u32>(), minor.parse::<u32>()),
            (Ok(a), Ok(b)) if minor.len() == 2 && (a, b) >= (551, 23))
    })
}

fn hdr_value(raw: Option<u32>) -> Option<bool> {
    // The driver can report 1 for On (observed on 621.47), while the
    // classic control panel writes 5. Do not normalise other nonzero values.
    match raw? {
        0 => Some(false),
        1 | 5 => Some(true),
        _ => None,
    }
}

impl Snapshot {
    pub fn gpu(&self) -> &str {
        self.target
            .gpu
            .strip_prefix("NVIDIA ")
            .unwrap_or(&self.target.gpu)
    }

    pub fn read() -> Result<Self> {
        let driver = Driver::open()?;
        let version = crate::hardware::driver_version()?;
        let screens = crate::display::screens();
        let (screen, output) = screens
            .iter()
            .filter(|s| rtx(&s.adapter))
            .find_map(|s| driver.output(&s.device_name()).map(|output| (s, output)))
            .context(
                "Connect an active display to an NVIDIA RTX GPU to use these video controls.",
            )?;
        let target = Target {
            driver: version,
            device: screen.device_name(),
            id: output.id,
            gpu: screen.adapter.clone(),
        };
        let direct = output.quality();
        let control = if has_video_controls(&target.driver) {
            Control::open().ok()
        } else {
            None
        };
        let get = |key| control.as_ref()?.read(key);
        let mode = get(Key::SuperResolution);
        let quality = match (direct, mode) {
            // Never write if two available interfaces disagree.
            (Some(q), Some(value)) if q.value != value => None,
            (Some(q), _) => Some(q),
            (None, Some(value)) => Quality::checked(value, 5),
            _ => None,
        };
        let hdr = hdr_value(get(Key::TrueHdr));
        ensure!(
            quality.is_some() || hdr.is_some(),
            "This NVIDIA driver did not report compatible RTX Video settings. Check for a driver update."
        );
        // The control panel reports HDR across NVIDIA displays. Do not use
        // another NVIDIA GPU's HDR display to qualify an RTX adapter.
        let display = if screens
            .iter()
            .any(|s| s.adapter.starts_with("NVIDIA ") && s.adapter != screen.adapter)
        {
            HdrDisplay::Unknown
        } else {
            HdrDisplay::detect(get(Key::HdrDisplayConnected), get(Key::HdrEnabled))
        };
        Ok(Self {
            target,
            quality,
            hdr,
            display,
            vsr_activity: get(Key::SuperResolutionStatus).filter(|&v| v <= 4),
            hdr_activity: get(Key::TrueHdrStatus).filter(|&v| v <= 1),
            direct: direct.is_some(),
            can_disable_vsr: mode.is_some_and(|v| v <= 5),
        })
    }

    fn validate(&self, current: &Self, change: Change) -> Result<()> {
        ensure!(
            self.target == current.target,
            "The driver or display changed. Refresh and review your settings."
        );
        match change {
            Change::Quality(value) => {
                let q = current
                    .quality
                    .context("Super Resolution is unavailable.")?;
                ensure!(
                    self.quality == current.quality
                        && self.direct == current.direct
                        && self.can_disable_vsr == current.can_disable_vsr,
                    "Super Resolution changed elsewhere. Review the current value."
                );
                ensure!(
                    q.value != value && value <= q.max && (value != 0 || current.can_disable_vsr),
                    "Choose a supported Super Resolution quality."
                );
            }
            Change::Hdr(on) => {
                ensure!(
                    self.hdr == current.hdr && current.hdr == Some(!on),
                    "RTX Video HDR changed elsewhere or is unavailable."
                );
                ensure!(
                    !on || self.display == HdrDisplay::Ready
                        && current.display == HdrDisplay::Ready,
                    "Enable Windows HDR on an HDR10 display before using RTX Video HDR."
                );
            }
        }
        Ok(())
    }

    fn verify(&self, after: &Self, change: Change) -> Result<()> {
        let matches = match change {
            Change::Quality(value) => after.quality.is_some_and(|q| q.value == value),
            Change::Hdr(on) => after.hdr == Some(on),
        };
        ensure!(
            self.target == after.target && matches,
            "NVIDIA did not confirm the requested setting. Refresh to check its current value."
        );
        Ok(())
    }

    pub fn apply(&self, change: Change) -> Result<Self> {
        let _lease = crate::display::Lease::acquire()?;
        let current = Self::read()?;
        self.validate(&current, change)?;
        match change {
            // VideoStateEx has a verified setter for levels 1–4 and Auto.
            // Use the control panel's explicit Off value for disabling.
            Change::Quality(value) if current.direct && value != 0 => {
                let driver = Driver::open()?;
                let output = driver
                    .output(&self.target.device)
                    .filter(|o| o.id == self.target.id && o.quality() == self.quality)
                    .context("NVIDIA display or quality changed. Refresh before applying.")?;
                output.enable(value)?;
            }
            Change::Quality(value) => {
                let control = Control::open()?;
                ensure!(
                    control.read(Key::SuperResolution) == self.quality.map(|q| q.value),
                    "Super Resolution changed. Refresh before applying."
                );
                control.write(Key::SuperResolution, value)?;
            }
            Change::Hdr(on) => {
                let control = Control::open()?;
                ensure!(
                    hdr_value(control.read(Key::TrueHdr)) == self.hdr,
                    "Video HDR changed. Refresh before applying."
                );
                control.write(Key::TrueHdr, if on { 5 } else { 0 })?;
            }
        }
        // Reopen after the setter to avoid accepting a session-local echo.
        let after =
            Self::read().context("Could not verify the video change. Refresh to check it.")?;
        self.verify(&after, change)?;
        Ok(after)
    }
}

#[cfg(test)]
mod tests;
