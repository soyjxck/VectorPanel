//! Per-output Adaptive Sync. Separate from global and per-application
//! G-SYNC policy in 3D settings. Query only the selected NVIDIA path.
use super::{Monitor, custom::Driver, monitors};
use anyhow::{Context, Result, ensure};
use nvidia_profile_sys as nv;

// nvapi.h NV_MONITOR_CAPABILITIES_V1. The largest union member is
// NV_MONITOR_CAPS_VSDB (50 bytes). Only the generic byte is interpreted.
#[repr(C)]
struct Caps {
    version: u32,
    size: u16,
    kind: u32,
    connector: u32,
    valid: u8,
    data: [u8; 50],
}

// NV_GET_ADAPTIVE_SYNC_DATA_V1. The flip counters are transient.
#[repr(C)]
#[derive(Default)]
struct Get {
    version: u32,
    interval_us: u32,
    flags: u32,
    last_refresh_count: u32,
    timestamp: u64,
    token: u32,
    reserved: [u32; 3],
}

// NV_SET_ADAPTIVE_SYNC_DATA_VER2. The old microsecond field stays zero.
#[repr(C)]
#[derive(Debug)]
struct Set {
    version: u32,
    deprecated_us: u32,
    flags: u32,
    reserved: u32,
    interval_ns: u64,
    reserved_ex: [u32; 4],
}

const _: () = {
    assert!(size_of::<Caps>() == 68);
    assert!(std::mem::offset_of!(Caps, data) == 17);
    assert!(size_of::<Get>() == 40);
    assert!(size_of::<Set>() == 40);
    assert!(std::mem::offset_of!(Set, interval_ns) == 16);
};

unsafe extern "C" {
    fn NvAPI_DISP_GetMonitorCapabilities(display: u32, caps: *mut Caps) -> i32;
    fn NvAPI_DISP_GetAdaptiveSyncData(display: u32, data: *mut Get) -> i32;
    fn NvAPI_DISP_SetAdaptiveSyncData(display: u32, data: *mut Set) -> i32;
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct AdaptiveSync {
    pub capable: bool,
    pub available: bool,
    pub native: bool,
    pub enabled: Option<bool>,
    interval_us: u32,
    splitting_disabled: bool,
    display: u32,
}

impl AdaptiveSync {
    pub fn load(screen: &Monitor) -> Result<Self> {
        let driver = Driver::for_display(screen)?;
        ensure!(
            monitors()?.contains(screen),
            "The active output changed. Refresh and try again."
        );
        let mut caps = Caps {
            version: (1 << 16) | size_of::<Caps>() as u32,
            size: size_of::<Caps>() as u16,
            kind: 0x1002,
            connector: 0,
            valid: 0,
            data: [0; 50],
        };
        // SAFETY: initialized V1 packet requesting NV_MONITOR_CAPS_TYPE_GENERIC.
        let rc = unsafe { NvAPI_DISP_GetMonitorCapabilities(driver.id, &mut caps) };
        ensure!(
            rc == nv::NVAPI_OK && caps.valid & 1 != 0,
            "NVIDIA did not report variable refresh support (code {rc})."
        );
        let flags = caps.data[0];
        let capable = flags & 1 != 0;
        let available = capable && flags & 16 != 0;
        let native = flags & 4 != 0;
        let mut data = Get {
            version: (1 << 16) | size_of::<Get>() as u32,
            ..Default::default()
        };
        // SAFETY: the driver writes one V1 packet during this call.
        let enabled = if available
            && unsafe { NvAPI_DISP_GetAdaptiveSyncData(driver.id, &mut data) } == nv::NVAPI_OK
            && data.flags & !3 == 0
        {
            Some(data.flags & 1 == 0)
        } else {
            None
        };
        Ok(Self {
            capable,
            available,
            native,
            enabled,
            interval_us: data.interval_us,
            splitting_disabled: data.flags & 2 != 0,
            display: driver.id,
        })
    }

    pub fn permitted(self) -> bool {
        self.available && self.enabled.is_some() && !self.native
    }

    fn packet(self) -> Result<Set> {
        ensure!(
            self.permitted(),
            "This output does not report a readable Adaptive Sync control."
        );
        Ok(Set {
            version: (2 << 16) | size_of::<Set>() as u32,
            deprecated_us: 0,
            flags: u32::from(self.enabled == Some(false))
                | (u32::from(self.splitting_disabled) << 1),
            reserved: 0,
            interval_ns: u64::from(self.interval_us) * 1000,
            reserved_ex: [0; 4],
        })
    }

    fn apply(self, screen: &Monitor) -> Result<()> {
        let driver = Driver::for_display(screen)?;
        ensure!(
            driver.id == self.display && monitors()?.contains(screen),
            "The output has changed. Check the active display settings."
        );
        let mut packet = self.packet()?;
        // SAFETY: output identity and packet version have been checked. The
        // driver consumes this input only during the synchronous call.
        let rc = unsafe { NvAPI_DISP_SetAdaptiveSyncData(driver.id, &mut packet) };
        ensure!(
            rc == nv::NVAPI_OK,
            "NVIDIA rejected the Adaptive Sync change (code {rc})."
        );
        Ok(())
    }

    fn restore(self, screen: &Monitor) -> Result<()> {
        self.apply(screen)
            .context("Could not restore the previous Adaptive Sync setting")?;
        ensure!(
            Self::load(screen)? == self,
            "Unable to verify the previous Adaptive Sync state. Check the display settings."
        );
        Ok(())
    }
}

pub(super) fn trial(
    screen: Monitor,
    previous: AdaptiveSync,
    enabled: bool,
) -> Result<impl FnOnce(bool) -> Result<()>> {
    ensure!(
        previous.permitted() && previous.enabled != Some(enabled),
        "Choose another available Adaptive Sync setting."
    );
    ensure!(
        AdaptiveSync::load(&screen)? == previous,
        "Adaptive Sync changed. Refresh and try again."
    );
    let next = AdaptiveSync {
        enabled: Some(enabled),
        ..previous
    };
    next.apply(&screen)?;
    if !AdaptiveSync::load(&screen).is_ok_and(|current| current == next) {
        previous.restore(&screen)?;
        anyhow::bail!("NVIDIA did not confirm Adaptive Sync. Previous settings restored.");
    }
    Ok(move |keep: bool| {
        match AdaptiveSync::load(&screen) {
            Ok(observed) if observed == next => {
                if !keep {
                    previous.restore(&screen)?;
                }
            }
            Ok(observed) if observed == previous && !keep => {}
            Ok(observed) if observed.enabled.is_some() => anyhow::bail!(
                "A later Adaptive Sync change took precedence. Check the current setting."
            ),
            _ => {
                previous.restore(&screen)?;
                anyhow::bail!("The preview could not be verified. Previous settings restored.");
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "read-only query for the selected NVIDIA monitor"]
    fn read_vrr() -> Result<()> {
        let screen = monitors()?.remove(0);
        let state = AdaptiveSync::load(&screen)?;
        println!(
            "VRR supported={}, available={}, adaptive sync={:?}",
            state.capable, state.available, state.enabled
        );
        Ok(())
    }

    #[test]
    fn change_only_the_disable_bit_and_preserve_interval() {
        let state = AdaptiveSync {
            capable: true,
            available: true,
            native: false,
            enabled: Some(false),
            interval_us: 24750,
            splitting_disabled: true,
            display: 1,
        };
        let disabled = state.packet().unwrap();
        assert_eq!(disabled.flags, 3);
        assert_eq!(disabled.interval_ns, 24_750_000);
        assert_eq!(disabled.deprecated_us, 0);
        let allowed = AdaptiveSync {
            enabled: Some(true),
            interval_us: 0,
            ..state
        }
        .packet()
        .unwrap();
        assert_eq!(allowed.flags, 2);
        assert_eq!(allowed.interval_ns, 0);
        assert!(
            AdaptiveSync {
                enabled: None,
                ..state
            }
            .packet()
            .is_err()
        );
        assert!(
            AdaptiveSync {
                available: false,
                ..state
            }
            .packet()
            .is_err()
        );
        assert!(
            AdaptiveSync {
                native: true,
                ..state
            }
            .packet()
            .is_err()
        );
    }
}
