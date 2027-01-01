//! Public NvAPI DISP custom display V1. Timings are calculated by NVIDIA.
//! The trial is scoped to one active display, its output and its monitor.
use super::Monitor;
use crate::display;
use anyhow::{Context, Result, bail, ensure};
use nvidia_profile_sys as nv;
use std::ffi::{CString, c_char};
use windows_sys::Win32::Devices::Display::DISPLAYCONFIG_ROTATION_IDENTITY;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u32)]
pub enum Timing {
    #[default]
    Automatic = 1,
    Cvt = 5,
    ReducedBlanking = 6,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CustomMode {
    pub width: u32,
    pub height: u32,
    pub hz: u32,
    pub timing: Timing,
}

impl CustomMode {
    fn validate(self) -> Result<()> {
        ensure!(
            (640..=8192).contains(&self.width)
                && (360..=8192).contains(&self.height)
                && (24..=500).contains(&self.hz),
            "Use 640–8192 pixels wide, 360–8192 high and 24–500 Hz."
        );
        Ok(())
    }

    fn matches(self, mode: display::Mode) -> bool {
        (mode.width, mode.height) == (self.width, self.height) && mode.hz.abs_diff(self.hz) <= 1
    }

    fn check_output(self, timing: &NativeTiming) -> Result<()> {
        ensure!(
            u32::from(timing.horizontal.visible) == self.width
                && u32::from(timing.vertical.visible) == self.height
                && timing.horizontal.total > timing.horizontal.visible
                && timing.vertical.total > timing.vertical.visible
                && timing.interlaced == 0
                && timing.pixel_clock > 0
                && u32::from(timing.extra.rate) == self.hz,
            "The driver did not calculate the requested progressive timing. Try another timing standard."
        );
        let actual = timing.calculated_rate();
        ensure!(
            (actual - f64::from(self.hz)).abs() < 1.,
            "The calculated refresh rate differs from your request. Try another timing standard."
        );
        Ok(())
    }
}

// NVIDIA nvapi.h, NV_TIMING_INPUT, NV_TIMING, NV_CUSTOM_DISPLAY. The
// intermediate anonymous union occupies its own NvU32 in NV_TIMING_FLAG.
#[repr(C)]
struct TimingInput {
    version: u32,
    width: u32,
    height: u32,
    rate: f32,
    flags: [u32; 3],
    standard: u32,
}

#[repr(C)]
#[derive(Default)]
struct Axis {
    visible: u16,
    border: u16,
    porch: u16,
    sync: u16,
    total: u16,
    polarity: u8,
}

#[repr(C)]
struct Extra {
    flags: u32,
    rate: u16,
    millihertz: u32,
    aspect: u32,
    repetition: u16,
    status: u32,
    name: [u8; 40],
}

#[repr(C)]
struct NativeTiming {
    horizontal: Axis,
    vertical: Axis,
    interlaced: u16,
    pixel_clock: u32,
    extra: Extra,
}

impl NativeTiming {
    fn calculated_rate(&self) -> f64 {
        f64::from(self.pixel_clock) * 10_000.
            / (f64::from(self.horizontal.total) * f64::from(self.vertical.total))
    }
}

#[repr(C)]
struct NativeDisplay {
    version: u32,
    width: u32,
    height: u32,
    depth: u32,
    format: u32,
    partition: [f32; 4],
    x_ratio: f32,
    y_ratio: f32,
    timing: NativeTiming,
    hardware_only: u32,
}

const _: () = {
    assert!(size_of::<TimingInput>() == 32);
    assert!(size_of::<NativeTiming>() == 96);
    assert!(std::mem::offset_of!(NativeTiming, extra) == 32);
    assert!(size_of::<NativeDisplay>() == 144);
    assert!(std::mem::offset_of!(NativeDisplay, timing) == 44);
};

fn version<T>() -> u32 {
    (1 << 16) | size_of::<T>() as u32
}

unsafe extern "C" {
    fn NvAPI_DISP_GetDisplayIdByDisplayName(name: *const c_char, id: *mut u32) -> i32;
    fn NvAPI_DISP_GetTiming(id: u32, input: *mut TimingInput, timing: *mut NativeTiming) -> i32;
    fn NvAPI_DISP_EnumCustomDisplay(id: u32, index: u32, display: *mut NativeDisplay) -> i32;
    fn NvAPI_DISP_TryCustomDisplay(ids: *mut u32, count: u32, display: *mut NativeDisplay) -> i32;
    fn NvAPI_DISP_RevertCustomDisplayTrial(ids: *mut u32, count: u32) -> i32;
    fn NvAPI_DISP_SaveCustomDisplay(
        ids: *mut u32,
        count: u32,
        this_output: u32,
        this_monitor: u32,
    ) -> i32;
}

pub(super) struct Driver {
    pub(super) id: u32,
}

pub(super) fn display_id(device: &str) -> Result<u32> {
    let name = CString::new(device)?;
    let mut id = 0;
    // SAFETY: the caller holds an initialized driver. name is NUL terminated.
    let code = unsafe { NvAPI_DISP_GetDisplayIdByDisplayName(name.as_ptr(), &mut id) };
    ensure!(
        code == nv::NVAPI_OK && id != 0,
        "Select a display driven directly by NVIDIA."
    );
    Ok(id)
}

impl Driver {
    fn open(screen: &Monitor) -> Result<Self> {
        ensure!(
            screen.rotation == DISPLAYCONFIG_ROTATION_IDENTITY,
            "Select a display with default rotation."
        );
        Self::for_display(screen)
    }

    pub(super) fn for_display(screen: &Monitor) -> Result<Self> {
        // SAFETY: each success is balanced by the Driver destructor.
        ensure!(
            unsafe { nv::NvAPI_Initialize() } == nv::NVAPI_OK,
            "NVIDIA driver unavailable."
        );
        let mut driver = Self { id: 0 };
        driver.id = display_id(&screen.device)?;
        Ok(driver)
    }

    fn timing(&self, mode: CustomMode) -> Result<NativeTiming> {
        mode.validate()?;
        let mut input = TimingInput {
            version: version::<TimingInput>(),
            width: mode.width,
            height: mode.height,
            rate: mode.hz as f32,
            flags: [0; 3],
            standard: mode.timing as u32,
        };
        // SAFETY: NV_TIMING is a C aggregate of integer fields. NVAPI copies
        // the V1 input and writes the supplied output during this call.
        let mut timing: NativeTiming = unsafe { std::mem::zeroed() };
        let code = unsafe { NvAPI_DISP_GetTiming(self.id, &mut input, &mut timing) };
        ensure!(
            code == nv::NVAPI_OK,
            "NVIDIA could not calculate this mode (code {code}). Try CVT reduced blanking or a lower refresh rate."
        );
        mode.check_output(&timing)?;
        Ok(timing)
    }

    fn prepare(screen: &Monitor, mode: CustomMode) -> Result<(Self, NativeTiming)> {
        mode.validate()?;
        ensure!(
            super::monitors()?.contains(screen),
            "The display changed. Refresh and try again."
        );
        let driver = Self::open(screen)?;
        let current = active(screen)?;
        ensure!(
            !current
                .modes
                .iter()
                .any(|m| m.rotation == current.current.rotation
                    && (m.width, m.height, m.hz) == (mode.width, mode.height, mode.hz)),
            "This mode already exists. Choose it under Displays."
        );
        let timing = driver.timing(mode)?;
        Ok((driver, timing))
    }

    fn saved(&self, mode: CustomMode) -> Result<bool> {
        // A Windows mode list includes the current trial even before it is saved.
        // Check the driver's persistent records separately.
        for index in 0..1024 {
            // SAFETY: the C struct is composed of numeric fields. Set the V1
            // size before the driver writes to our buffer.
            let mut item: NativeDisplay = unsafe { std::mem::zeroed() };
            item.version = version::<NativeDisplay>();
            let code = unsafe { NvAPI_DISP_EnumCustomDisplay(self.id, index, &mut item) };
            if code == nv::NVAPI_END_ENUMERATION {
                return Ok(false);
            }
            ensure!(
                code == nv::NVAPI_OK,
                "NVIDIA could not enumerate custom resolutions on this output (code {code})."
            );
            if (item.width, item.height, u32::from(item.timing.extra.rate))
                == (mode.width, mode.height, mode.hz)
                && item.timing.interlaced == 0
            {
                return Ok(true);
            }
        }
        bail!("NVIDIA did not finish reporting custom modes.");
    }

    fn revert(&self) -> Result<()> {
        let mut id = self.id;
        // SAFETY: called only after a successful trial on this exact display.
        let code = unsafe { NvAPI_DISP_RevertCustomDisplayTrial(&mut id, 1) };
        ensure!(
            code == nv::NVAPI_OK,
            "NVIDIA could not restore the previous mode (code {code}). Check Windows display settings."
        );
        Ok(())
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: releases only this reference to the driver.
        unsafe {
            nv::NvAPI_Unload();
        }
    }
}

fn active(screen: &Monitor) -> Result<display::Screen> {
    display::screens()
        .into_iter()
        .find(|s| s.device_name() == screen.device)
        .context("This output needs a progressive 32-bit desktop.")
}

pub fn check_timing(screen: &Monitor, mode: CustomMode) -> Result<String> {
    let (_driver, timing) = Driver::prepare(screen, mode)?;
    Ok(format!(
        "{} × {} total pixels   ·   {:.3} Hz   ·   {:.2} MHz pixel clock",
        timing.horizontal.total,
        timing.vertical.total,
        timing.calculated_rate(),
        f64::from(timing.pixel_clock) / 100.
    ))
}

pub(super) fn trial(screen: Monitor, mode: CustomMode) -> Result<impl FnOnce(bool) -> Result<()>> {
    let (driver, timing) = Driver::prepare(&screen, mode)?;
    let original = active(&screen)?.current;
    let mut custom = NativeDisplay {
        version: version::<NativeDisplay>(),
        width: mode.width,
        height: mode.height,
        depth: 32,
        format: 0,
        partition: [0., 0., 1., 1.],
        x_ratio: 1.,
        y_ratio: 1.,
        timing,
        hardware_only: 0,
    };
    let mut id = driver.id;
    // SAFETY: one ID and one fully initialized V1 display. Notify Windows of
    // the temporary mode so it can be checked independently of the driver.
    let code = unsafe { NvAPI_DISP_TryCustomDisplay(&mut id, 1, &mut custom) };
    ensure!(
        code == nv::NVAPI_OK,
        "NVIDIA rejected this trial (code {code}). The mode or output may not support custom timings."
    );
    Ok(move |keep| {
        if keep {
            let verified = display_id(&screen.device).ok() == Some(driver.id)
                && super::monitors().is_ok_and(|views| {
                    views
                        .iter()
                        .any(|m| m.device == screen.device && m.key == screen.key)
                })
                && active(&screen).is_ok_and(|s| s.current != original && mode.matches(s.current));
            if !verified {
                driver.revert()?;
                bail!(
                    "Could not confirm the requested mode on the selected monitor. The trial was reverted."
                );
            }
            let mut id = driver.id;
            // SAFETY: a successful trial for this one monitor is active.
            // Both restrictions prevent saving the timing on unrelated outputs.
            let code = unsafe { NvAPI_DISP_SaveCustomDisplay(&mut id, 1, 1, 1) };
            if code != nv::NVAPI_OK {
                driver.revert()?;
                bail!("NVIDIA could not save this mode (code {code}). The trial was reverted.");
            }
            ensure!(
                driver
                    .saved(mode)
                    .context("NVIDIA accepted the mode but its saved list could not be read")?,
                "NVIDIA accepted the mode but did not list a saved custom resolution."
            );
            ensure!(
                active(&screen)?.modes.iter().any(|&m| mode.matches(m)),
                "NVIDIA saved the mode but Windows has not listed it yet. Refresh Displays."
            );
        } else {
            driver.revert()?;
            ensure!(
                active(&screen)?.current == original,
                "Check the restored mode in Windows display settings."
            );
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_matching_progressive_timings_pass() {
        let mode = CustomMode {
            width: 1920,
            height: 1080,
            hz: 60,
            timing: Timing::Automatic,
        };
        // SAFETY: NV_TIMING contains only integer fields.
        let mut timing: NativeTiming = unsafe { std::mem::zeroed() };
        timing.horizontal.visible = 1920;
        timing.horizontal.total = 2200;
        timing.vertical.visible = 1080;
        timing.vertical.total = 1125;
        timing.pixel_clock = 14850;
        timing.extra.rate = 60;
        assert!(mode.check_output(&timing).is_ok());
        timing.interlaced = 1;
        assert!(mode.check_output(&timing).is_err());
        timing.interlaced = 0;
        timing.pixel_clock *= 2;
        assert!(mode.check_output(&timing).is_err());
        assert!(
            CustomMode {
                hz: u32::MAX,
                ..mode
            }
            .validate()
            .is_err()
        );
        assert!(CustomMode { width: 0, ..mode }.validate().is_err());
    }

    #[test]
    #[ignore = "read-only timing calculation for a connected NVIDIA display"]
    fn calculate_timing() -> Result<()> {
        let screen = super::super::monitors()?
            .into_iter()
            .find(|s| Driver::open(s).is_ok())
            .context("No NVIDIA screen.")?;
        let driver = Driver::open(&screen)?;
        let t = driver.timing(CustomMode {
            width: 1920,
            height: 1080,
            hz: 60,
            timing: Timing::ReducedBlanking,
        })?;
        println!(
            "Calculated a progressive timing of {:.3} Hz",
            t.calculated_rate()
        );
        let checked = check_timing(
            &screen,
            CustomMode {
                width: 1888,
                height: 1080,
                hz: 60,
                timing: Timing::ReducedBlanking,
            },
        )?;
        println!("Custom mode preflight {checked}");
        Ok(())
    }
}
