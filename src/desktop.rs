//! Desktop digital vibrance and hue use private, driver-dependent NVAPI calls.
//! IDs, signatures and v1 layouts are documented by both community wrappers:
//! https://github.com/falahati/NvAPIWrapper/blob/master/NvAPIWrapper/Native/Delegates/Display.cs
//! https://github.com/jNizM/NVIDIA_NvAPI/blob/master/src/Class_NvAPI.ahk
use crate::display::Preview;
use anyhow::{Context, Result, bail, ensure};
use nvidia_profile_sys as nv;
use std::{
    ffi::{CString, c_char, c_void},
    mem::transmute,
    ops::RangeInclusive,
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
};

type Handle = *mut c_void;
unsafe extern "C" {
    fn NvAPI_DISP_GetDisplayIdByDisplayName(name: *const c_char, id: *mut u32) -> i32;
    fn NvAPI_GetAssociatedNvidiaDisplayHandle(name: *const c_char, handle: *mut Handle) -> i32;
    fn NvAPI_GetAssociatedDisplayOutputId(handle: Handle, output: *mut u32) -> i32;
}

#[repr(C)]
#[derive(Default)]
struct Dvc {
    version: u32,
    level: i32,
    min: i32,
    max: i32,
    default: i32,
}

#[repr(C)]
#[derive(Default)]
struct Hue {
    version: u32,
    angle: i32,
    default: i32,
}

const DVC_V1: u32 = 0x10000 | size_of::<Dvc>() as u32;
const HUE_V1: u32 = 0x10000 | size_of::<Hue>() as u32;
pub const HUE_RANGE: RangeInclusive<i32> = 0..=360;
type Query = unsafe extern "C" fn(u32) -> *const c_void;
type DvcFn = unsafe extern "C" fn(Handle, u32, *mut Dvc) -> i32;
type GetHue = unsafe extern "C" fn(Handle, u32, *mut Hue) -> i32;
type SetHue = unsafe extern "C" fn(Handle, u32, i32) -> i32;

struct Module(HMODULE);

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: the two owned references were obtained in Driver::open.
        unsafe {
            nv::NvAPI_Unload();
            FreeLibrary(self.0);
        }
    }
}

struct Driver {
    _module: Module,
    get_dvc: DvcFn,
    set_dvc: DvcFn,
    get_hue: GetHue,
    set_hue: SetHue,
}

impl Driver {
    fn open() -> Result<Self> {
        #[cfg(target_pointer_width = "64")]
        let library = windows_sys::w!("nvapi64.dll");
        #[cfg(target_pointer_width = "32")]
        let library = windows_sys::w!("nvapi.dll");
        // SAFETY: fixed System32 DLL only. Keep its reference and NVAPI alive
        // for the lifetime of all four typed, non-null function pointers.
        unsafe {
            let dll = LoadLibraryExW(library, null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            ensure!(!dll.is_null(), "NVIDIA driver unavailable.");
            if nv::NvAPI_Initialize() != nv::NVAPI_OK {
                FreeLibrary(dll);
                bail!("NVIDIA driver unavailable.");
            }
            let module = Module(dll);
            let symbol = GetProcAddress(dll, c"nvapi_QueryInterface".as_ptr().cast())
                .context("NVIDIA controls unavailable.")?;
            let query: Query = transmute(symbol);
            let entry = |id| {
                let ptr = query(id);
                (!ptr.is_null())
                    .then_some(ptr)
                    .context("This driver does not expose desktop colour adjustments.")
            };
            Ok(Self {
                _module: module,
                get_dvc: transmute::<*const c_void, DvcFn>(entry(0x0e45_002d)?),
                set_dvc: transmute::<*const c_void, DvcFn>(entry(0x4a82_c2b1)?),
                get_hue: transmute::<*const c_void, GetHue>(entry(0x95b6_4341)?),
                set_hue: transmute::<*const c_void, SetHue>(entry(0xf5a0_f22c)?),
            })
        }
    }
}

/// The driver calls behind a preview, simulated in the tests.
trait Controls {
    fn read(&self, device: &str) -> Result<(Handle, Desktop)>;
    /// Set what differs from `state`, which was just read with this handle.
    fn set(&self, handle: Handle, state: &Desktop, target: Levels) -> Result<()>;

    fn write(&self, handle: Handle, state: &Desktop, target: Levels) -> Result<()> {
        ensure!(
            state.valid(target),
            "Colour values are outside the driver's range."
        );
        self.set(handle, state, target)?;
        let (_, now) = self
            .read(&state.device)
            .context("Could not check the desktop colours")?;
        ensure!(
            state.same_output(&now) && now.current == target,
            "NVIDIA did not apply the requested desktop colours."
        );
        Ok(())
    }
}

impl Controls for Driver {
    fn read(&self, device: &str) -> Result<(Handle, Desktop)> {
        let name = CString::new(device)?;
        let (mut handle, mut id, mut output) = (null_mut(), 0, 0);
        let mut dvc = Dvc {
            version: DVC_V1,
            ..Default::default()
        };
        let mut hue = Hue {
            version: HUE_V1,
            ..Default::default()
        };
        // SAFETY: the Windows device name is NUL-terminated. Every out pointer
        // is valid. Never fall back to the primary display or an implicit output.
        unsafe {
            ensure!(
                NvAPI_DISP_GetDisplayIdByDisplayName(name.as_ptr(), &mut id) == nv::NVAPI_OK
                    && id != 0
                    && NvAPI_GetAssociatedNvidiaDisplayHandle(name.as_ptr(), &mut handle)
                        == nv::NVAPI_OK
                    && !handle.is_null()
                    && NvAPI_GetAssociatedDisplayOutputId(handle, &mut output) == nv::NVAPI_OK
                    && output.is_power_of_two(),
                "NVIDIA could not identify a single output for this screen."
            );
            ensure!(
                (self.get_dvc)(handle, output, &mut dvc) == nv::NVAPI_OK
                    && (self.get_hue)(handle, output, &mut hue) == nv::NVAPI_OK,
                "NVIDIA desktop colour controls are unavailable on this screen."
            );
        }
        let state = Desktop {
            device: device.into(),
            id,
            output,
            vibrance: dvc.min..=dvc.max,
            current: Levels {
                vibrance: dvc.level,
                hue: hue.angle,
            },
            defaults: Levels {
                vibrance: dvc.default,
                hue: hue.default,
            },
        };
        ensure!(
            dvc.version == DVC_V1
                && hue.version == HUE_V1
                && dvc.min < dvc.max
                && state.valid(state.current)
                && state.valid(state.defaults),
            "The driver returned an unsupported colour range."
        );
        Ok((handle, state))
    }

    fn set(&self, handle: Handle, state: &Desktop, target: Levels) -> Result<()> {
        let mut dvc = Dvc {
            version: DVC_V1,
            level: target.vibrance,
            ..Default::default()
        };
        // SAFETY: handle and single output ID come from an immediately preceding
        // read. The V1 setter takes a pointer for DVC and a scalar for hue.
        let (vibrance, hue) = unsafe {
            (
                state.current.vibrance == target.vibrance
                    || (self.set_dvc)(handle, state.output, &mut dvc) == nv::NVAPI_OK,
                state.current.hue == target.hue
                    || (self.set_hue)(handle, state.output, target.hue) == nv::NVAPI_OK,
            )
        };
        ensure!(
            vibrance && hue,
            "NVIDIA rejected a desktop colour adjustment."
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Levels {
    pub vibrance: i32,
    pub hue: i32,
}

impl Levels {
    // Restore only values we actually changed. Preserve intervening edits
    // made by another application, including after a partial driver failure.
    fn restore(self, trial: Levels, previous: Levels) -> Levels {
        Self {
            vibrance: if self.vibrance == trial.vibrance {
                previous.vibrance
            } else {
                self.vibrance
            },
            hue: if self.hue == trial.hue {
                previous.hue
            } else {
                self.hue
            },
        }
    }
}

const ACTIVE: &str = "The previewed colours may still be active";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Desktop {
    pub device: String,
    id: u32,
    output: u32,
    pub vibrance: RangeInclusive<i32>,
    pub current: Levels,
    pub defaults: Levels,
}

impl Desktop {
    pub fn read(device: &str) -> Result<Self> {
        Ok(Driver::open()?.read(device)?.1)
    }

    fn valid(&self, levels: Levels) -> bool {
        self.vibrance.contains(&levels.vibrance) && HUE_RANGE.contains(&levels.hue)
    }

    fn same_output(&self, now: &Self) -> bool {
        now.id == self.id && now.output == self.output
    }

    fn restore(&self, driver: &impl Controls, target: Levels) -> Result<()> {
        let (handle, now) = driver.read(&self.device).context(ACTIVE)?;
        ensure!(
            self.same_output(&now),
            "The display changed during the preview. {ACTIVE}."
        );
        let restored = now.current.restore(target, self.current);
        driver.write(handle, &now, restored).context(ACTIVE)?;
        ensure!(
            restored == self.current,
            "Another app changed some colours during the preview. Those changes were preserved."
        );
        Ok(())
    }

    fn apply(&self, driver: &impl Controls, target: Levels) -> Result<()> {
        let (handle, now) = driver.read(&self.device)?;
        ensure!(
            now == *self,
            "Display settings changed. Refresh before previewing colours."
        );
        if let Err(error) = driver.write(handle, self, target) {
            self.restore(driver, target)
                .context("Could not fully restore desktop colours")?;
            bail!("{error:#} The previous colours were restored.");
        }
        Ok(())
    }

    /// Keep or undo a preview that `apply` started.
    fn settle(&self, driver: &impl Controls, target: Levels, keep: bool) -> Result<bool> {
        if !keep {
            self.restore(driver, target)
                .context("Could not fully restore desktop colours")?;
            return Ok(false);
        }
        let now = match driver.read(&self.device) {
            Ok((_, now)) => now,
            Err(error) => {
                self.restore(driver, target)?;
                return Err(error.context(
                    "Could not check the desktop colours. The previous ones were restored",
                ));
            }
        };
        ensure!(
            self.same_output(&now),
            "The display changed during the preview. {ACTIVE}."
        );
        ensure!(
            now.current == target,
            "Desktop colours changed again during the preview. Digital vibrance {} and hue {}° are active.",
            now.current.vibrance,
            now.current.hue
        );
        Ok(true)
    }
}

impl Preview {
    pub fn desktop(state: &Desktop, target: Levels) -> Result<Self> {
        ensure!(
            target != state.current && state.valid(target),
            "Choose valid desktop colour settings."
        );
        let state = state.clone();
        Self::start("desktop-preview", move |watchdog| {
            Driver::open().and_then(|driver| state.apply(&driver, target))?;
            let keep = watchdog.confirm();
            let driver = Driver::open().context(ACTIVE)?;
            state.settle(&driver, target, keep)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    const OLD: Levels = Levels {
        vibrance: 50,
        hue: 0,
    };
    const TRIAL: Levels = Levels {
        vibrance: 65,
        hue: 125,
    };

    /// A screen that fails the numbered reads and can ignore hue changes.
    struct Fake {
        state: RefCell<Desktop>,
        reads: Cell<u32>,
        fail: &'static [u32],
        fixed_hue: bool,
    }

    impl Fake {
        fn new(current: Levels, fail: &'static [u32]) -> Self {
            Self {
                state: RefCell::new(before(current)),
                reads: Cell::new(0),
                fail,
                fixed_hue: false,
            }
        }
        fn current(&self) -> Levels {
            self.state.borrow().current
        }
    }

    impl Controls for Fake {
        fn read(&self, _: &str) -> Result<(Handle, Desktop)> {
            self.reads.set(self.reads.get() + 1);
            ensure!(!self.fail.contains(&self.reads.get()), "No display.");
            Ok((null_mut(), self.state.borrow().clone()))
        }
        fn set(&self, _: Handle, _: &Desktop, target: Levels) -> Result<()> {
            let current = &mut self.state.borrow_mut().current;
            current.vibrance = target.vibrance;
            if !self.fixed_hue {
                current.hue = target.hue;
            }
            Ok(())
        }
    }

    fn before(current: Levels) -> Desktop {
        Desktop {
            device: String::new(),
            id: 1,
            output: 1,
            vibrance: 0..=100,
            current,
            defaults: OLD,
        }
    }

    #[test]
    fn a_preview_is_kept_or_reverted() -> Result<()> {
        for keep in [true, false] {
            let screen = Fake::new(OLD, &[]);
            before(OLD).apply(&screen, TRIAL)?;
            assert_eq!(screen.current(), TRIAL);
            assert_eq!(before(OLD).settle(&screen, TRIAL, keep)?, keep);
            assert_eq!(screen.current(), if keep { TRIAL } else { OLD });
        }
        Ok(())
    }

    #[test]
    fn a_failed_check_never_brings_the_preview_back() {
        // Read 1 finds the preview, read 2 checks the restored colours.
        let screen = Fake::new(TRIAL, &[2]);
        let error = before(OLD).settle(&screen, TRIAL, false).unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("may still be active"), "{error}");
        assert!(!error.contains("were restored"), "{error}");
        assert_eq!(screen.current(), OLD);
    }

    #[test]
    fn keeping_without_a_readable_state_reverts_or_warns() {
        let screen = Fake::new(TRIAL, &[1]);
        let error = before(OLD).settle(&screen, TRIAL, true).unwrap_err();
        assert!(error.to_string().contains("were restored"), "{error}");
        assert_eq!(screen.current(), OLD);

        let screen = Fake::new(TRIAL, &[1, 2]);
        let error = before(OLD).settle(&screen, TRIAL, true).unwrap_err();
        assert!(error.to_string().contains("may still be active"), "{error}");
        assert_eq!(screen.current(), TRIAL);
    }

    #[test]
    fn keeping_names_the_colours_of_another_app() {
        let other = Levels { hue: 35, ..TRIAL };
        let screen = Fake::new(other, &[]);
        let error = before(OLD).settle(&screen, TRIAL, true).unwrap_err();
        let error = error.to_string();
        assert!(
            error.contains("vibrance 65 and hue 35° are active"),
            "{error}"
        );
        assert_eq!(screen.current(), other);
    }

    #[test]
    fn a_preview_that_does_not_start_reports_the_restored_colours() {
        let ignored = Fake {
            fixed_hue: true,
            ..Fake::new(OLD, &[])
        };
        // Read 2 checks the colours that were just set.
        for (screen, reason) in [
            (ignored, "did not apply"),
            (Fake::new(OLD, &[2]), "Could not check"),
        ] {
            let error = before(OLD).apply(&screen, TRIAL).unwrap_err().to_string();
            assert!(error.contains(reason), "{error}");
            assert!(
                error.ends_with("The previous colours were restored."),
                "{error}"
            );
            assert!(!error.contains("active"), "{error}");
            assert_eq!(screen.current(), OLD);
        }
    }

    #[test]
    fn input_validation_uses_the_range_reported_by_the_driver() {
        let current = Levels {
            vibrance: 0,
            hue: 0,
        };
        let state = Desktop {
            device: String::new(),
            id: 1,
            output: 1,
            vibrance: -32..=32,
            current,
            defaults: current,
        };
        assert!(state.valid(Levels {
            vibrance: -32,
            hue: 360
        }));
        assert!(!state.valid(Levels {
            vibrance: 33,
            ..current
        }));
        assert!(!state.valid(Levels { hue: -1, ..current }));
        assert!(!state.valid(Levels {
            hue: 361,
            ..current
        }));
    }

    #[test]
    fn rollback_preserves_external_changes_and_handles_partial_failure() {
        let old = Levels {
            vibrance: 50,
            hue: 0,
        };
        let trial = Levels {
            vibrance: 65,
            hue: 125,
        };
        assert_eq!(trial.restore(trial, old), old);
        assert_eq!(Levels { hue: 0, ..trial }.restore(trial, old), old);
        assert_eq!(
            Levels { hue: 35, ..trial }.restore(trial, old),
            Levels { hue: 35, ..old }
        );
    }

    #[test]
    #[ignore = "read-only, requires an NVIDIA desktop"]
    fn read_desktop_colours() -> Result<()> {
        assert_eq!((DVC_V1, HUE_V1), (0x10014, 0x1000c));
        let state = Desktop::read(r"\\.\DISPLAY1")?;
        println!("{state:?}");
        assert!(state.valid(state.current) && state.valid(state.defaults));
        assert_eq!(Desktop::read(&state.device)?, state);
        Ok(())
    }
}
