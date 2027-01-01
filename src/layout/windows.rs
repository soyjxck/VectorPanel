//! Keep every active path and target timing from QueryDisplayConfig. Only
//! source positions change. No per-monitor registry writes during a trial.
use super::{Monitor, Region, validate};
use anyhow::{Context, Result, bail, ensure};
use std::ptr::null_mut;
use windows_sys::Win32::{
    Devices::Display::*,
    Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, POINTL},
};

#[derive(Clone)]
pub(super) struct Config {
    paths: Vec<DISPLAYCONFIG_PATH_INFO>,
    modes: Vec<DISPLAYCONFIG_MODE_INFO>,
    indices: Vec<usize>,
    pub monitors: Vec<Monitor>,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Signal {
    pub connector: &'static str,
    pub advanced: bool,
    pub bits: u32,
    pub size: (u32, u32),
}

impl Signal {
    pub fn read(monitor: &Monitor) -> Result<Self> {
        let config = Config::capture()?;
        let index = config
            .monitors
            .iter()
            .position(|m| m == monitor)
            .context("The display changed. Refresh to continue.")?;
        let path = config
            .paths
            .iter()
            .find(|path| {
                // SAFETY: capture requests non-virtual mode indices.
                unsafe { path.sourceInfo.Anonymous.modeInfoIdx as usize == config.indices[index] }
            })
            .context("Windows could not match the selected output.")?;
        let target = &path.targetInfo;
        // SAFETY: the same non-virtual mode index convention applies to targets.
        let info = config
            .modes
            .get(unsafe { target.Anonymous.modeInfoIdx } as usize)
            .context("The output has no active signal timing.")?;
        ensure!(
            info.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_TARGET
                && info.id == target.id
                && info.adapterId.LowPart == target.adapterId.LowPart
                && info.adapterId.HighPart == target.adapterId.HighPart,
            "Windows could not identify the active display signal."
        );
        // SAFETY: the union's active member was checked above.
        let active = unsafe { info.Anonymous.targetMode.targetVideoSignalInfo.activeSize };
        let mut colour = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                size: size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                adapterId: target.adapterId,
                id: target.id,
            },
            ..Default::default()
        };
        // SAFETY: the mutable packet has its header at offset zero.
        let rc = unsafe { DisplayConfigGetDeviceInfo(&raw mut colour.header) };
        ensure!(
            rc == 0,
            "Windows could not report the colour mode (code {rc})."
        );
        // SAFETY: Windows reports its flags in a union with this value member.
        // Both advancedColorEnabled and wideColorEnforced preclude legacy ramps.
        let advanced = unsafe { colour.Anonymous.value } & 0b110 != 0;
        let connector = match target.outputTechnology {
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI => "HDMI",
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL => "DisplayPort",
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED => "Embedded DisplayPort",
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DVI => "DVI",
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HD15 => "VGA",
            DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL => "Internal panel",
            _ => "Display output",
        };
        Ok(Self {
            connector,
            advanced,
            bits: colour.bitsPerColorChannel,
            size: (active.cx, active.cy),
        })
    }
}

fn label(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|&n| n == 0).unwrap_or(s.len())])
}

fn names(p: &DISPLAYCONFIG_PATH_INFO) -> Result<(String, String, String)> {
    let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: p.sourceInfo.adapterId,
            id: p.sourceInfo.id,
        },
        ..Default::default()
    };
    let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: p.targetInfo.adapterId,
            id: p.targetInfo.id,
        },
        ..Default::default()
    };
    // SAFETY: headers are at offset zero of correctly sized, writable packets.
    ensure!(
        unsafe {
            DisplayConfigGetDeviceInfo(&raw mut source.header) == 0
                && DisplayConfigGetDeviceInfo(&raw mut target.header) == 0
        },
        "Windows could not identify an active display. Refresh and try again."
    );
    let device = label(&source.viewGdiDeviceName);
    let key = label(&target.monitorDevicePath);
    let name = label(&target.monitorFriendlyDeviceName);
    ensure!(
        !device.is_empty() && !key.is_empty(),
        "The display has no stable Windows identity."
    );
    Ok((device, key, name))
}

impl Config {
    pub fn capture() -> Result<Self> {
        for _ in 0..4 {
            let (mut np, mut nm) = (0, 0);
            // SAFETY: both counts are writable. The same query flags are used
            // for allocation and data retrieval, without virtual-mode indices.
            let rc =
                unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) };
            ensure!(
                rc == ERROR_SUCCESS && np > 0 && nm > 0,
                "Could not read the active desktop (Windows {rc})."
            );
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
            // SAFETY: arrays fit their counts. Active paths require null topology.
            let rc = unsafe {
                QueryDisplayConfig(
                    QDC_ONLY_ACTIVE_PATHS,
                    &mut np,
                    paths.as_mut_ptr(),
                    &mut nm,
                    modes.as_mut_ptr(),
                    null_mut(),
                )
            };
            if rc == ERROR_INSUFFICIENT_BUFFER {
                continue;
            }
            ensure!(
                rc == ERROR_SUCCESS,
                "Could not read the active desktop (Windows {rc})."
            );
            paths.truncate(np as usize);
            modes.truncate(nm as usize);
            let mut entries = Vec::new();
            for path in &paths {
                // SAFETY: QDC_VIRTUAL_MODE_AWARE is absent, so this is a plain index.
                let index = unsafe { path.sourceInfo.Anonymous.modeInfoIdx } as usize;
                let mode = modes
                    .get(index)
                    .context("An active display has no source mode.")?;
                ensure!(
                    mode.infoType == DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE
                        && mode.id == path.sourceInfo.id
                        && mode.adapterId.LowPart == path.sourceInfo.adapterId.LowPart
                        && mode.adapterId.HighPart == path.sourceInfo.adapterId.HighPart,
                    "Windows reported inconsistent display paths."
                );
                // SAFETY: mode type above identifies the union member.
                let source = unsafe { mode.Anonymous.sourceMode };
                let (device, key, name) = names(path)?;
                ensure!(
                    !entries
                        .iter()
                        .any(|(m, _): &(Monitor, usize)| m.device == device || m.key == key),
                    "Mirrored displays share a desktop. Switch to Extend in Windows before editing."
                );
                let rect = Region {
                    x: source.position.x,
                    y: source.position.y,
                    width: i32::try_from(source.width)?,
                    height: i32::try_from(source.height)?,
                };
                ensure!(
                    rect.width > 0
                        && rect.height > 0
                        && rect.width <= super::LIMIT
                        && rect.height <= super::LIMIT
                        && rect.x.unsigned_abs() <= super::LIMIT as u32
                        && rect.y.unsigned_abs() <= super::LIMIT as u32,
                    "Display geometry is outside the supported range."
                );
                let rate = path.targetInfo.refreshRate;
                entries.push((
                    Monitor {
                        device,
                        name,
                        key,
                        rect,
                        rotation: path.targetInfo.rotation,
                        refresh: (rate.Numerator, rate.Denominator),
                    },
                    index,
                ));
            }
            ensure!(!entries.is_empty(), "No active displays.");
            entries.sort_by(|(a, _), (b, _)| a.device.cmp(&b.device));
            let (monitors, indices) = entries.into_iter().unzip();
            return Ok(Self {
                paths,
                modes,
                monitors,
                indices,
            });
        }
        bail!("The display connections changed. Refresh and try again.")
    }

    fn positioned(&self, rects: &[Region]) -> Result<Self> {
        ensure!(
            self.monitors.len() == rects.len(),
            "The display count changed."
        );
        validate(rects)?;
        let mut next = self.clone();
        for ((screen, &index), &r) in next.monitors.iter_mut().zip(&next.indices).zip(rects) {
            ensure!(
                (r.width, r.height) == (screen.rect.width, screen.rect.height),
                "The display dimensions changed."
            );
            screen.rect = r;
            next.modes[index].Anonymous.sourceMode.position = POINTL { x: r.x, y: r.y };
        }
        ensure!(next.monitors != self.monitors, "Move a display first.");
        Ok(next)
    }

    fn set(&self, flags: SET_DISPLAY_CONFIG_FLAGS) -> Result<()> {
        // SAFETY: arrays came from one active-path query. All original mode
        // indices and counts are retained. The API copies them synchronously.
        let rc = unsafe {
            SetDisplayConfig(
                self.paths.len() as u32,
                self.paths.as_ptr(),
                self.modes.len() as u32,
                self.modes.as_ptr(),
                SDC_USE_SUPPLIED_DISPLAY_CONFIG | flags,
            )
        };
        ensure!(rc == 0, "Windows rejected the display layout (code {rc}).");
        Ok(())
    }

    fn restore(&self) -> Result<()> {
        self.set(SDC_APPLY)
            .context("Could not restore the previous layout")?;
        ensure!(
            super::monitors()? == self.monitors,
            "Check the restored layout in Windows Settings."
        );
        Ok(())
    }
}

pub(super) fn trial(
    screens: Vec<Monitor>,
    rects: Vec<Region>,
) -> Result<impl FnOnce(bool) -> Result<()>> {
    let original = Config::capture()?;
    ensure!(
        original.monitors == screens,
        "The desktop changed. Refresh before previewing."
    );
    let proposed = original.positioned(&rects)?;
    original
        .set(SDC_VALIDATE)
        .context("Cannot validate the rollback layout")?;
    proposed.set(SDC_VALIDATE)?;
    proposed.set(SDC_APPLY)?;
    if !super::monitors().is_ok_and(|m| m == proposed.monitors) {
        original.restore()?;
        bail!("Windows adjusted the requested layout. The previous layout was restored.");
    }
    Ok(move |keep: bool| {
        match super::monitors() {
            Ok(current) if current == proposed.monitors => {}
            Ok(_) => bail!("Another display change took precedence. Check your Windows layout."),
            Err(e) => {
                original.restore()?;
                return Err(e.context("Could not verify the trial layout"));
            }
        }
        if !keep {
            return original.restore();
        }
        if let Err(e) = proposed.set(SDC_APPLY | SDC_SAVE_TO_DATABASE) {
            original.restore()?;
            return Err(e.context("Could not save the layout"));
        }
        ensure!(
            super::monitors()? == proposed.monitors,
            "Check the saved layout in Windows Settings."
        );
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_only_source_origins_even_when_mode_indices_differ() {
        let screens = [0, 1920].map(|x| Monitor {
            device: format!("Display{x}"),
            key: x.to_string(),
            name: String::new(),
            rect: Region {
                x,
                y: 0,
                width: 1920,
                height: 1080,
            },
            rotation: 1,
            refresh: (60, 1),
        });
        let mut config = Config {
            paths: vec![],
            modes: vec![DISPLAYCONFIG_MODE_INFO::default(); 3],
            indices: vec![2, 0],
            monitors: screens.to_vec(),
        };
        for &i in &config.indices {
            config.modes[i].infoType = DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE;
            config.modes[i].Anonymous.sourceMode.width = 1920;
        }
        let mut draft = screens.each_ref().map(|s| s.rect);
        assert!(config.positioned(&draft).is_err());
        draft[1].y = 300;
        let changed = config.positioned(&draft).unwrap();
        // SAFETY: indices 0 and 2 are source modes in this fixture.
        unsafe {
            assert_eq!(changed.modes[0].Anonymous.sourceMode.position.y, 300);
            assert_eq!(changed.modes[2].Anonymous.sourceMode.position.y, 0);
            assert_eq!(changed.modes[0].Anonymous.sourceMode.width, 1920);
            assert_eq!(config.modes[0].Anonymous.sourceMode.position.y, 0);
        }
        draft[1].width = 2000;
        assert!(config.positioned(&draft).is_err());
    }

    #[test]
    #[ignore = "read-only inspection of the interactive Windows desktop"]
    fn read_active_desktop() -> Result<()> {
        let config = Config::capture()?;
        ensure!(!config.monitors.is_empty(), "No active displays.");
        println!("{} active independent outputs", config.monitors.len());
        Ok(())
    }
}
