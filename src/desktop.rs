//! Desktop digital vibrance and hue use private, driver-dependent NVAPI calls.
//! IDs, signatures and v1 layouts are documented by both community wrappers:
//! https://github.com/falahati/NvAPIWrapper/blob/master/NvAPIWrapper/Native/Delegates/Display.cs
//! https://github.com/jNizM/NVIDIA_NvAPI/blob/master/src/Class_NvAPI.ahk
use anyhow::{Context, Result, ensure};
use nvidia_profile_sys as nv;
use std::{
    ffi::{CString, c_char, c_void},
    mem::transmute,
    ops::RangeInclusive,
    ptr::null_mut,
    sync::mpsc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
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
                anyhow::bail!("NVIDIA driver unavailable.");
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

    fn write(&self, handle: Handle, state: &Desktop, target: Levels) -> Result<()> {
        ensure!(
            state.valid(target),
            "Colour values are outside the driver's range."
        );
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
        state.verify(target)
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

    fn verify(&self, target: Levels) -> Result<()> {
        let actual = Self::read(&self.device)?;
        ensure!(
            actual.id == self.id && actual.output == self.output && actual.current == target,
            "NVIDIA desktop colours changed. Refresh to check the current values."
        );
        Ok(())
    }

    fn restore(&self, target: Levels) -> Result<()> {
        let driver = Driver::open()?;
        let (handle, now) = driver.read(&self.device)?;
        ensure!(
            now.id == self.id && now.output == self.output,
            "The display changed during the preview."
        );
        let restored = now.current.restore(target, self.current);
        driver.write(handle, &now, restored)?;
        ensure!(
            restored == self.current,
            "Another app changed some colours during the preview. Those changes were preserved."
        );
        Ok(())
    }

    fn apply(&self, target: Levels) -> Result<()> {
        let driver = Driver::open()?;
        let (handle, now) = driver.read(&self.device)?;
        ensure!(
            now == *self,
            "Display settings changed. Refresh before previewing colours."
        );
        if let Err(error) = driver.write(handle, self, target) {
            self.restore(target)
                .context("Could not fully restore desktop colours")?;
            return Err(error);
        }
        Ok(())
    }
}

pub struct Preview {
    _lease: crate::display::Lease,
    pub until: Instant,
    decision: Option<mpsc::Sender<bool>>,
    worker: Option<JoinHandle<Result<bool>>>,
}

impl Preview {
    pub fn begin(state: &Desktop, target: Levels) -> Result<Self> {
        let lease = crate::display::Lease::acquire()?;
        ensure!(
            target != state.current && state.valid(target),
            "Choose valid desktop colour settings."
        );
        let state = state.clone();
        let (tx, rx) = mpsc::channel();
        let (ready, start) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("desktop-preview".into())
            .spawn(move || {
                if let Err(e) = state.apply(target) {
                    let _ = ready.send(Err(e));
                    return Ok(false);
                }
                let until = Instant::now() + Duration::from_secs(15);
                let _ = ready.send(Ok(until));
                if rx.recv_timeout(until.saturating_duration_since(Instant::now())) == Ok(true) {
                    state.verify(target)?;
                    Ok(true)
                } else {
                    state
                        .restore(target)
                        .context("Could not fully restore desktop colours")?;
                    Ok(false)
                }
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
            .map_err(|_| anyhow::anyhow!("Desktop preview ended unexpectedly."))?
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
        state.verify(state.current)
    }
}
