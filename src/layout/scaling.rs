//! The public NVIDIA DISP path API describes the entire active desktop.
//! Retain every path and change only the selected output's NV_SCALING field.
use super::{
    Monitor,
    custom::{Driver, display_id},
    monitors,
};
use anyhow::{Context, Result, ensure};
use nvidia_profile_sys as nv;
use std::ptr::null_mut;

// NVIDIA nvapi.h, NV_DISPLAYCONFIG_PATH_INFO_V2, NV_DISPLAYCONFIG_PATH_TARGET_INFO_V2,
// NV_DISPLAYCONFIG_SOURCE_MODE_INFO_V1 and NV_DISPLAYCONFIG_PATH_ADVANCED_TARGET_INFO_V1.
#[derive(Default)]
#[repr(C)]
struct Path {
    version: u32,
    source_id: u32,
    count: u32,
    targets: *mut Target,
    source: *mut Source,
    flags: u32,
    adapter_luid: *mut u64,
}

#[derive(Default)]
#[repr(C)]
struct Target {
    display_id: u32,
    details: *mut Details,
    target_id: u32,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
#[repr(C)]
struct Source {
    width: u32,
    height: u32,
    depth: u32,
    format: u32,
    x: i32,
    y: i32,
    span: u32,
    flags: u32,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
#[repr(C)]
struct Details {
    version: u32,
    rotation: u32,
    scaling: u32,
    rate: u32,
    flags: u32,
    connector: u32,
    tv: u32,
    timing_override: u32,
    // NV_TIMING. Retained verbatim, never interpreted as custom timings.
    timing: [u32; 24],
}

const _: () = {
    assert!(size_of::<Source>() == 32);
    assert!(size_of::<Details>() == 128);
    assert!(std::mem::offset_of!(Details, scaling) == 8);
    #[cfg(target_pointer_width = "64")]
    {
        assert!(size_of::<Path>() == 48);
        assert!(size_of::<Target>() == 24);
        assert!(std::mem::offset_of!(Path, targets) == 16);
        assert!(std::mem::offset_of!(Path, adapter_luid) == 40);
    }
};

const PATH_VERSION: u32 = (2 << 16) | size_of::<Path>() as u32;
const DETAILS_VERSION: u32 = (1 << 16) | size_of::<Details>() as u32;

unsafe extern "C" {
    fn NvAPI_DISP_GetDisplayConfig(count: *mut u32, paths: *mut Path) -> i32;
    fn NvAPI_DISP_SetDisplayConfig(count: u32, paths: *mut Path, flags: u32) -> i32;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Output {
    source_id: u32,
    display_id: u32,
    target_id: u32,
    source: Source,
    details: Details,
}

// Pointers exist only during synchronous NVAPI calls. Buffers have fixed sizes,
// each path has exactly one independent target and pointer values are never read
// back as data from the driver.
fn packets(outputs: &mut [Output], targets: &mut [Target]) -> Vec<Path> {
    outputs
        .iter_mut()
        .zip(targets)
        .map(|(output, target)| {
            *target = Target {
                display_id: output.display_id,
                details: &raw mut output.details,
                target_id: output.target_id,
            };
            Path {
                version: PATH_VERSION,
                source_id: output.source_id,
                count: 1,
                targets: target,
                source: &raw mut output.source,
                ..Default::default()
            }
        })
        .collect()
}

fn read(count_expected: usize) -> Result<Vec<Output>> {
    let mut count = 0;
    // SAFETY: first pass asks for the array length with a null path buffer.
    let rc = unsafe { NvAPI_DISP_GetDisplayConfig(&mut count, null_mut()) };
    ensure!(
        rc == nv::NVAPI_OK && (1..=64).contains(&count) && count as usize == count_expected,
        "NVIDIA could not match all active display paths (code {rc})."
    );
    let mut paths: Vec<_> = (0..count)
        .map(|_| Path {
            version: PATH_VERSION,
            ..Default::default()
        })
        .collect();
    // SAFETY: second pass has one versioned slot per path, no nested buffers.
    let rc = unsafe { NvAPI_DISP_GetDisplayConfig(&mut count, paths.as_mut_ptr()) };
    ensure!(
        rc == nv::NVAPI_OK
            && count as usize == paths.len()
            && paths.iter().all(|p| p.flags == 0 && p.count == 1),
        "Scaling needs independent displays connected directly to NVIDIA (code {rc})."
    );
    let mut outputs = vec![Output::default(); paths.len()];
    for (output, path) in outputs.iter_mut().zip(paths) {
        output.source_id = path.source_id;
        output.details.version = DETAILS_VERSION;
    }
    let mut targets = (0..count).map(|_| Target::default()).collect::<Vec<_>>();
    let mut paths = packets(&mut outputs, &mut targets);
    // SAFETY: final pass supplies the indicated one-element buffers for every
    // path. A changed topology must be re-queried with fresh counts.
    let rc = unsafe { NvAPI_DISP_GetDisplayConfig(&mut count, paths.as_mut_ptr()) };
    ensure!(
        rc == nv::NVAPI_OK && count as usize == paths.len(),
        "Could not read NVIDIA scaling for this desktop (code {rc})."
    );
    for ((output, path), target) in outputs.iter_mut().zip(paths).zip(targets) {
        ensure!(
            path.count == 1
                && path.flags == 0
                && target.display_id != 0
                && output.details.version == DETAILS_VERSION
                && output.source.width > 0
                && output.source.height > 0,
            "NVIDIA returned incomplete display information."
        );
        output.source_id = path.source_id;
        output.display_id = target.display_id;
        output.target_id = target.target_id;
    }
    Ok(outputs)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Scaling {
    BalancedFull = 1,
    GpuFull = 2,
    GpuCentered = 3,
    GpuAspect = 5,
    BalancedAspect = 6,
    BalancedCentered = 7,
    Integer = 8,
}

impl Scaling {
    pub const ALL: [Self; 7] = [
        Self::GpuAspect,
        Self::GpuFull,
        Self::GpuCentered,
        Self::Integer,
        Self::BalancedAspect,
        Self::BalancedFull,
        Self::BalancedCentered,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::GpuAspect => "GPU · Aspect ratio",
            Self::GpuFull => "GPU · Full screen",
            Self::GpuCentered => "GPU · No scaling",
            Self::Integer => "GPU · Integer scaling",
            Self::BalancedAspect => "Balanced · Aspect ratio",
            Self::BalancedFull => "Balanced · Full screen",
            Self::BalancedCentered => "Balanced · No scaling",
        }
    }

    pub fn mode(self) -> &'static str {
        match self {
            Self::BalancedFull | Self::GpuFull => "Full screen",
            Self::BalancedAspect | Self::GpuAspect => "Aspect ratio",
            Self::BalancedCentered | Self::GpuCentered => "No scaling",
            Self::Integer => "Integer scaling",
        }
    }

    fn decode(value: u32) -> Result<Self> {
        Self::ALL.into_iter().find(|s| *s as u32 == value).context(
            "The current scaling type cannot be restored reliably. Use NVIDIA display settings.",
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScalingState {
    screens: Vec<Monitor>,
    outputs: Vec<Output>,
    selected: usize,
    current: Scaling,
}

impl ScalingState {
    pub fn current(&self) -> Scaling {
        self.current
    }

    pub fn load(screen: &Monitor) -> Result<Self> {
        let driver = Driver::for_display(screen)?;
        Self::capture(screen, &driver)
    }

    fn capture(screen: &Monitor, driver: &Driver) -> Result<Self> {
        let screens = monitors()?;
        ensure!(
            screens.contains(screen),
            "The desktop has changed. Refresh to continue."
        );
        let outputs = read(screens.len())?;
        for monitor in &screens {
            let id = display_id(&monitor.device)?;
            let mut matched = outputs.iter().filter(|o| o.display_id == id);
            let path = matched
                .next()
                .context("Windows and NVIDIA disagree about the active displays.")?;
            let source = path.source;
            ensure!(
                matched.next().is_none()
                    && source.span == 0
                    && (source.width, source.height, source.x, source.y)
                        == (
                            monitor.rect.width as u32,
                            monitor.rect.height as u32,
                            monitor.rect.x,
                            monitor.rect.y
                        ),
                "Scaling requires a matching, independent NVIDIA output for each display."
            );
        }
        let selected = outputs
            .iter()
            .position(|o| o.display_id == driver.id)
            .context("The selected NVIDIA path changed. Refresh to continue.")?;
        let current = Scaling::decode(outputs[selected].details.scaling)?;
        Ok(Self {
            screens,
            outputs,
            selected,
            current,
        })
    }

    fn changed(&self, choice: Scaling) -> Result<Self> {
        ensure!(
            self.current != choice,
            "Choose a different scaling setting."
        );
        let mut next = self.clone();
        next.outputs[self.selected].details.scaling = choice as u32;
        next.current = choice;
        Ok(next)
    }

    fn submit(&self, action: Action) -> Result<()> {
        let mut outputs = self.outputs.clone();
        for output in &mut outputs {
            // NvAPI documents colorFormat as output only, requiring
            // NV_FORMAT_UNKNOWN (0) on input even for 10-bit desktops.
            output.source.format = 0;
        }
        let mut targets = (0..outputs.len())
            .map(|_| Target::default())
            .collect::<Vec<_>>();
        let mut paths = packets(&mut outputs, &mut targets);
        // SAFETY: all source, target and details buffers are owned and stable
        // for this call. Never request a driver reload or re-enumeration.
        let code = unsafe {
            NvAPI_DISP_SetDisplayConfig(paths.len() as u32, paths.as_mut_ptr(), action as u32)
        };
        ensure!(
            code == nv::NVAPI_OK,
            "NVIDIA rejected {} (code {code}). Try another scaling mode.",
            self.current.label()
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
enum Action {
    Preview = 0,
    Save = 2,
}

pub(super) fn trial(
    screen: Monitor,
    original: ScalingState,
    choice: Scaling,
) -> Result<impl FnOnce(bool) -> Result<()>> {
    let driver = Driver::for_display(&screen)?;
    let proposed = original.changed(choice)?;
    // NV_DISPLAYCONFIG_VALIDATE_ONLY can itself change the reported scaling
    // state on some drivers. Nothing calls SetDisplayConfig before Preview.
    preview(
        original,
        proposed,
        move || ScalingState::capture(&screen, &driver),
        |state, action| {
            ensure!(
                monitors()? == state.screens,
                "The desktop changed during the trial. Check the scaling in NVIDIA display settings."
            );
            state.submit(action)
        },
    )
}

fn preview(
    original: ScalingState,
    proposed: ScalingState,
    read: impl Fn() -> Result<ScalingState>,
    write: impl Fn(&ScalingState, Action) -> Result<()>,
) -> Result<impl FnOnce(bool) -> Result<()>> {
    ensure!(
        read()? == original,
        "Display settings changed. Refresh and try again."
    );
    let apply = move |state: &ScalingState,
                      action,
                      read: &dyn Fn() -> Result<ScalingState>|
          -> Result<()> {
        write(state, action)?;
        ensure!(
            read()? == *state,
            "NVIDIA did not report the requested scaling."
        );
        Ok(())
    };
    if let Err(e) = apply(&proposed, Action::Preview, &read) {
        if !read().is_ok_and(|active| active == original) {
            apply(&original, Action::Preview, &read)
                .context("Check the restored scaling in NVIDIA display settings")?;
        }
        return Err(e.context("Scaling preview failed. Previous settings restored"));
    }
    Ok(move |keep: bool| {
        match read() {
            Ok(active) if active == proposed => {}
            Ok(active) if active == original && !keep => return Ok(()),
            Ok(_) => anyhow::bail!("The preview changed externally. Check your display settings."),
            Err(e) => {
                apply(&original, Action::Preview, &read)
                    .context("Could not restore the original scaling")?;
                return Err(e.context("Preview could not be verified. Previous settings restored"));
            }
        }
        if keep {
            if let Err(e) = apply(&proposed, Action::Save, &read) {
                apply(&original, Action::Save, &read).context(
                    "Scaling could not be saved or restored. Check NVIDIA display settings",
                )?;
                return Err(
                    e.context("Could not save the scaling option. Previous settings restored")
                );
            }
        } else {
            apply(&original, Action::Preview, &read)
                .context("Could not restore the original scaling")?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "read-only query of a live NVIDIA desktop"]
    fn read_scaling() -> Result<()> {
        let monitors = monitors()?;
        let driver = Driver::for_display(&monitors[0])?;
        let state = ScalingState::capture(&monitors[0], &driver)?;
        println!(
            "{} active path(s), {}",
            state.outputs.len(),
            state.current().label()
        );
        let output = &state.outputs[state.selected];
        println!(
            "{} × {} · {} mHz · {} bits · format {} · rotation {} · flags {} · timing override {}",
            output.source.width,
            output.source.height,
            output.details.rate,
            output.source.depth,
            output.source.format,
            output.details.rotation,
            output.details.flags,
            output.details.timing_override
        );
        ensure!(state == ScalingState::capture(&monitors[0], &driver)?);
        Ok(())
    }

    #[test]
    fn saves_only_after_confirmation_and_reverts_a_coerced_preview() -> Result<()> {
        use std::cell::RefCell;
        let mut item = Output::default();
        item.details.scaling = 5;
        let start = ScalingState {
            screens: vec![],
            outputs: vec![item],
            selected: 0,
            current: Scaling::GpuAspect,
        };
        let next = start.changed(Scaling::GpuFull)?;
        for (confirm, coerced) in [(true, false), (false, false), (false, true)] {
            let active = RefCell::new(start.clone());
            let writes = RefCell::new(Vec::new());
            let finish = preview(
                start.clone(),
                next.clone(),
                || Ok(active.borrow().clone()),
                |state, action| {
                    writes.borrow_mut().push(action);
                    *active.borrow_mut() = if coerced && *state == next {
                        start.changed(Scaling::BalancedFull)?
                    } else {
                        state.clone()
                    };
                    Ok(())
                },
            );
            if coerced {
                assert!(finish.is_err());
            } else {
                finish?(confirm)?;
            }
            assert_eq!(
                *active.borrow(),
                if confirm { next.clone() } else { start.clone() }
            );
            assert_eq!(
                *writes.borrow(),
                [
                    Action::Preview,
                    if confirm {
                        Action::Save
                    } else {
                        Action::Preview
                    }
                ]
            );
        }
        Ok(())
    }

    #[test]
    fn no_stale_or_conflicting_writes_and_failed_save_restores_previous() -> Result<()> {
        use std::cell::RefCell;
        let mut item = Output::default();
        item.details.scaling = 5;
        let start = ScalingState {
            screens: vec![],
            outputs: vec![item],
            selected: 0,
            current: Scaling::GpuAspect,
        };
        let next = start.changed(Scaling::GpuFull)?;
        let external = start.changed(Scaling::BalancedCentered)?;
        let active = RefCell::new(external.clone());
        let writes = RefCell::new(Vec::new());
        let open = || {
            preview(
                start.clone(),
                next.clone(),
                || Ok(active.borrow().clone()),
                |state, action| {
                    writes.borrow_mut().push(action);
                    if action == Action::Save && *state == next {
                        anyhow::bail!("Save rejected");
                    }
                    *active.borrow_mut() = state.clone();
                    Ok(())
                },
            )
        };
        assert!(open().is_err());
        assert!(writes.borrow().is_empty());
        *active.borrow_mut() = start.clone();
        let finish = open()?;
        *active.borrow_mut() = external.clone();
        assert!(finish(false).is_err());
        assert_eq!(*active.borrow(), external);
        assert_eq!(*writes.borrow(), [Action::Preview]);
        *active.borrow_mut() = start.clone();
        writes.borrow_mut().clear();
        assert!(open()?(true).is_err());
        assert_eq!(*active.borrow(), start);
        assert_eq!(
            *writes.borrow(),
            [Action::Preview, Action::Save, Action::Save]
        );
        Ok(())
    }

    #[test]
    fn preserve_other_targets_and_unknown_settings() {
        let mut outputs = vec![Output::default(); 2];
        outputs[0].details.scaling = 255;
        outputs[1].details.scaling = 5;
        outputs[1].details.timing[17] = 42;
        outputs[1].source_id = 1;
        let base = ScalingState {
            screens: vec![],
            outputs,
            selected: 1,
            current: Scaling::GpuAspect,
        };
        assert!(base.changed(Scaling::GpuAspect).is_err());
        let mut next = base.changed(Scaling::Integer).unwrap();
        assert_eq!(next.outputs[1].details.scaling, 8);
        assert_eq!(base.outputs[1].details.scaling, 5);
        let mut targets = [Target::default(), Target::default()];
        let paths = packets(&mut next.outputs, &mut targets);
        assert_eq!(paths[1].source_id, 1);
        assert_eq!(paths[1].targets, &raw mut targets[1]);
        assert_eq!(targets[1].details, &raw mut next.outputs[1].details);
        assert_eq!(next.changed(Scaling::GpuAspect).unwrap(), base);
    }

    #[test]
    fn recognized_modes_are_reversible() {
        for mode in Scaling::ALL {
            assert_eq!(Scaling::decode(mode as u32).unwrap(), mode);
        }
        for unknown in [0, 4, 9, 255, u32::MAX] {
            assert!(Scaling::decode(unknown).is_err());
        }
    }
}
