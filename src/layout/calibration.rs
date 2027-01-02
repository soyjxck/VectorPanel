//! Session-only SDR calibration. Transform the existing lookup table rather
//! than replacing a user's ICC calibration with an assumed linear ramp.
use super::{Monitor, Signal};
use anyhow::{Context, Result, bail, ensure};
use std::ptr::null;
use windows_sys::Win32::{
    Graphics::Gdi::{CreateDCW, DeleteDC, HDC},
    UI::ColorSystem::{GetDeviceGammaRamp, SetDeviceGammaRamp},
};

type Ramp = [[u16; 256]; 3];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Levels {
    pub brightness: i32,
    pub contrast: i32,
    pub gamma: [i32; 3],
}

impl Default for Levels {
    fn default() -> Self {
        Self {
            brightness: 0,
            contrast: 0,
            gamma: [100; 3],
        }
    }
}

impl Levels {
    fn transform(self, base: &Ramp) -> Result<Box<Ramp>> {
        ensure!(
            (-15..=15).contains(&self.brightness)
                && (-20..=20).contains(&self.contrast)
                && self.gamma.iter().all(|v| (75..=130).contains(v)),
            "Use the supported calibration ranges."
        );
        let mut result = Box::new(*base);
        if self == Self::default() {
            return Ok(result);
        }
        let brightness = f64::from(self.brightness) / 100.;
        let contrast = 1. + f64::from(self.contrast) / 100.;
        for ((source, target), gamma) in base.iter().zip(result.iter_mut()).zip(self.gamma) {
            for (i, sample) in target.iter_mut().enumerate() {
                let linear = (i as f64 / 255.).powf(100. / f64::from(gamma));
                let pos = ((linear - 0.5) * contrast + 0.5 + brightness).clamp(0., 1.) * 255.;
                let a = pos.floor() as usize;
                let b = (a + 1).min(255);
                let start = f64::from(source[a]);
                *sample = (start + (f64::from(source[b]) - start) * pos.fract()).round() as u16;
            }
        }
        Ok(result)
    }
}

struct Device(HDC);

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: each instance owns one successful CreateDCW on this thread.
        unsafe {
            DeleteDC(self.0);
        }
    }
}

impl Device {
    fn open(screen: &Monitor) -> Result<Self> {
        ensure!(
            !Signal::read(screen)?.advanced,
            "Calibration requires SDR. Disable HDR and advanced colour on this display first."
        );
        let name = screen.device.encode_utf16().chain([0]).collect::<Vec<_>>();
        // SAFETY: both device arguments identify the same NUL-terminated display.
        let dc = unsafe { CreateDCW(name.as_ptr(), name.as_ptr(), null(), null()) };
        ensure!(
            !dc.is_null(),
            "Windows could not access the selected display."
        );
        Ok(Self(dc))
    }

    fn read(&self) -> Result<Box<Ramp>> {
        let mut ramp = Box::new([[0u16; 256]; 3]);
        // SAFETY: storage is three contiguous channels of 256 WORDs each.
        ensure!(
            unsafe { GetDeviceGammaRamp(self.0, ramp.as_mut_ptr().cast()) } != 0,
            "The selected display cannot report its colour calibration."
        );
        Ok(ramp)
    }

    fn set(&self, ramp: &Ramp) -> Result<()> {
        // SAFETY: the driver consumes the complete fixed-size ramp synchronously.
        ensure!(
            unsafe { SetDeviceGammaRamp(self.0, ramp.as_ptr().cast()) } != 0,
            "Windows rejected this calibration. Try a smaller adjustment."
        );
        Ok(())
    }
}

fn valid(ramp: &Ramp) -> bool {
    ramp.iter().all(|channel| {
        channel[0] <= 8192 && channel[255] >= 49151 && channel.windows(2).all(|p| p[0] <= p[1])
    })
}

// A driver may round entries to its DAC precision. Allow one 8-bit step.
fn matches(a: &Ramp, b: &Ramp) -> bool {
    a.iter()
        .flatten()
        .zip(b.iter().flatten())
        .all(|(a, b)| a.abs_diff(*b) <= 257)
}

#[derive(Clone)]
pub struct Calibration {
    screen: Monitor,
    base: Box<Ramp>,
    active: Box<Ramp>,
    pub levels: Levels,
}

impl Calibration {
    pub fn load(screen: &Monitor, session: &[Self]) -> Result<Self> {
        let active = Device::open(screen)?.read()?;
        let mut state = Self {
            screen: screen.clone(),
            base: active.clone(),
            active,
            levels: Levels::default(),
        };
        if let Some(previous) = session.iter().find(|s| s.covers(screen, &state.active)) {
            state.levels = previous.levels;
            state.base = previous.base.clone();
        } else {
            ensure!(
                valid(&state.active),
                "This display already uses a strongly adjusted colour curve. If you calibrated it before VectorPanel last closed, restart Windows to reset the curve."
            );
        }
        Ok(state)
    }

    // Moving a display or changing its refresh rate can leave its curve alone.
    fn covers(&self, screen: &Monitor, active: &Ramp) -> bool {
        self.screen.key == screen.key && matches(&self.active, active)
    }

    pub fn remember(mut self, levels: Levels, session: &mut Vec<Self>) {
        if let Ok(next) = levels.transform(&self.base) {
            self.active = next;
            self.levels = levels;
            session.retain(|s| s.screen.key != self.screen.key);
            session.push(self);
        }
    }
}

fn restore(screen: &Monitor, original: &Ramp) -> Result<()> {
    let device = Device::open(screen)?;
    device
        .set(original)
        .context("Could not restore the previous colour curve")?;
    ensure!(
        matches(device.read()?.as_ref(), original),
        "Check the previous calibration in Windows colour management."
    );
    Ok(())
}

fn settle(
    keep: bool,
    before: &Ramp,
    observed: &Ramp,
    read: impl FnOnce() -> Result<Box<Ramp>>,
    undo: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let now = match read() {
        Ok(now) => now,
        Err(error) => {
            undo().context("The previewed calibration may still be active")?;
            return if keep {
                Err(error.context("Could not check the calibration. The previous one was restored"))
            } else {
                Ok(())
            };
        }
    };
    if *now == *before && !keep {
        return Ok(());
    }
    ensure!(
        *now == *observed,
        "Another colour change took precedence. Check the current calibration."
    );
    if keep { Ok(()) } else { undo() }
}

pub(super) fn trial(state: Calibration, levels: Levels) -> Result<impl FnOnce(bool) -> Result<()>> {
    let desired = levels.transform(&state.base)?;
    let device = Device::open(&state.screen)?;
    ensure!(
        device.read()? == state.active,
        "The calibration changed. Refresh before previewing."
    );
    ensure!(desired != state.active, "Choose different colour settings.");
    device.set(&desired)?;
    let observed = match device.read() {
        Ok(current) if current == state.active => {
            bail!("The driver ignored this change. Try smaller adjustments.")
        }
        Ok(current) if matches(&current, &desired) => current,
        _ => {
            restore(&state.screen, &state.active)?;
            bail!("The driver did not report the requested values. Previous calibration restored.");
        }
    };
    Ok(move |keep: bool| {
        settle(
            keep,
            &state.active,
            &observed,
            || Device::open(&state.screen)?.read(),
            || restore(&state.screen, &state.active),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn baseline() -> Box<Ramp> {
        Box::new(std::array::from_fn(|channel| {
            std::array::from_fn(|i| i as u16 * (255 + channel as u16))
        }))
    }
    #[test]
    fn neutral_preserves_existing_profiles_and_channel_adjustments_are_independent() {
        let base = baseline();
        assert!(valid(&base));
        assert_eq!(Levels::default().transform(&base).unwrap(), base);
        let adjusted = Levels {
            gamma: [120, 100, 80],
            ..Default::default()
        }
        .transform(&base)
        .unwrap();
        assert!(adjusted[0][127] > base[0][127]);
        assert_eq!(adjusted[1], base[1]);
        assert!(adjusted[2][127] < base[2][127]);
        assert!(valid(&adjusted));
    }
    #[test]
    fn reject_invalid_curves_and_unbounded_levels() {
        let mut base = baseline();
        assert!(
            Levels {
                gamma: [0; 3],
                ..Default::default()
            }
            .transform(&base)
            .is_err()
        );
        assert!(
            Levels {
                contrast: 21,
                ..Default::default()
            }
            .transform(&base)
            .is_err()
        );
        assert!(
            Levels {
                brightness: -16,
                ..Default::default()
            }
            .transform(&base)
            .is_err()
        );
        base[1][24] = 0;
        assert!(!valid(&base));
        assert!(!valid(&[[0; 256]; 3]));
    }
    #[test]
    fn a_moved_display_keeps_its_original_curve() {
        let screen = Monitor {
            name: String::new(),
            device: r"\\.\DISPLAY1".into(),
            key: "monitor".into(),
            rect: super::super::Region {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            refresh: (60, 1),
            rotation: 1,
        };
        let base = baseline();
        let levels = Levels {
            brightness: 10,
            ..Default::default()
        };
        let mut session = Vec::new();
        Calibration {
            screen: screen.clone(),
            base: base.clone(),
            active: base.clone(),
            levels: Levels::default(),
        }
        .remember(levels, &mut session);
        let adjusted = levels.transform(&base).unwrap();
        let mut moved = screen.clone();
        moved.rect.x = -1920;
        moved.refresh = (120, 1);
        assert!(session[0].covers(&moved, &adjusted));
        assert_eq!(session[0].base, base);
        assert!(!session[0].covers(&moved, &base));
        moved.key = "other".into();
        assert!(!session[0].covers(&moved, &adjusted));
    }

    #[test]
    fn an_unreadable_curve_is_restored() {
        let before = baseline();
        let observed = Levels {
            contrast: 10,
            ..Default::default()
        }
        .transform(&before)
        .unwrap();
        // None stands for a display that cannot report its curve.
        for (keep, now, undone, ok) in [
            (true, Some(&observed), false, true),
            (false, Some(&observed), true, true),
            (false, Some(&before), false, true),
            (true, Some(&before), false, false),
            (true, None, true, false),
            (false, None, true, true),
        ] {
            let mut restored = false;
            let result = settle(
                keep,
                &before,
                &observed,
                || now.cloned().context("No display"),
                || {
                    restored = true;
                    Ok(())
                },
            );
            assert_eq!((restored, result.is_ok()), (undone, ok));
        }
        let error = settle(
            false,
            &before,
            &observed,
            || bail!("No display"),
            || bail!("No display"),
        )
        .unwrap_err();
        assert!(error.to_string().contains("may still be active"));
    }

    #[test]
    fn readback_must_match_every_channel() {
        let a = baseline();
        let mut b = a.clone();
        b[2][45] += 257;
        assert!(matches(&a, &b));
        b[2][45] += 1;
        assert!(!matches(&a, &b));
    }
    #[test]
    #[ignore = "read-only inspection of the active display and SDR curve"]
    fn read_signal() -> Result<()> {
        for screen in super::super::monitors()? {
            let signal = Signal::read(&screen)?;
            println!("{signal:?}");
            if signal.advanced {
                assert!(Device::open(&screen).is_err());
            } else {
                let _ = Calibration::load(&screen, &[])?;
            }
        }
        Ok(())
    }
}
