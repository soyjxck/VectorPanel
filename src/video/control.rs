//! Driver edition of NvCpl.dll, not the NVIDIA App DLL (different settings).
//! Driver ABI and observed values:
//! https://github.com/RankFTW/RHI/blob/86289929853e6551fad8ea36f7001293e354d085/RenoDXCommander/Services/RtxVideoService.cs
//! All six IDs below also match the setting names in the Windows x64 621.47
//! driver. In particular, 30C and 30D are NOT per-feature support flags.
use anyhow::{Context, Result, ensure};
use std::{mem::transmute, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
};

#[repr(u32)]
#[derive(Clone, Copy)]
pub(super) enum Key {
    SuperResolution = 0x308,
    TrueHdr = 0x309,
    SuperResolutionStatus = 0x30a,
    TrueHdrStatus = 0x30b,
    HdrEnabled = 0x30c,
    HdrDisplayConnected = 0x30d,
}

type Init = unsafe extern "system" fn(usize, usize) -> i32;
type Close = unsafe extern "system" fn() -> i32;
type Setting = unsafe extern "system" fn(u32, *mut u64, Key, *mut u32, usize) -> i32;
type Execute = unsafe extern "system" fn(u32, usize, i32) -> i32;

struct Library(HMODULE);

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: the session closes before its owned module is released.
        unsafe { FreeLibrary(self.0) };
    }
}

pub(super) struct Control {
    _library: Library,
    close: Close,
    get: Setting,
    set: Setting,
    execute: Execute,
}

impl Control {
    pub fn open() -> Result<Self> {
        ensure!(
            cfg!(target_arch = "x86_64"),
            "RTX Video requires Windows x64."
        );
        // SAFETY: fixed driver library and x64 export signatures. Resolve every
        // export before opening a session. The library outlives all calls.
        unsafe {
            let module = LoadLibraryExW(
                windows_sys::w!("nvcpl.dll"),
                null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            ensure!(
                !module.is_null(),
                "NVIDIA video controls are missing from the display driver."
            );
            let library = Library(module);
            let export = |name: &std::ffi::CStr| {
                GetProcAddress(module, name.as_ptr().cast())
                    .context("The NVIDIA driver lacks a required video function.")
            };
            let init: Init = transmute(export(c"NvCplApiInit")?);
            let close: Close = transmute(export(c"NvCplApiClose")?);
            let get: Setting = transmute(export(c"NvCplApiGetSetting")?);
            let set: Setting = transmute(export(c"NvCplApiSetSetting")?);
            let execute: Execute = transmute(export(c"NvCplApiExecute")?);
            let rc = init(0, 0);
            ensure!(rc == 0, "NVIDIA video controls unavailable (code {rc}).");
            Ok(Self {
                _library: library,
                close,
                get,
                set,
                execute,
            })
        }
    }

    fn scalar(&self, function: Setting, key: Key, value: u32) -> Result<u32> {
        let mut target = [0u64; 8];
        let mut data = [0u32; 256];
        data[0] = value;
        // SAFETY: one global target, DWORD settings only. Backing storage
        // exceeds both ABI sizes and stays alive through the synchronous call.
        let rc = unsafe { function(1, target.as_mut_ptr(), key, data.as_mut_ptr(), 4) };
        ensure!(rc == 0, "NVIDIA video request failed (code {rc}).");
        Ok(data[0])
    }

    pub fn read(&self, key: Key) -> Option<u32> {
        // An untouched output must never look like Off.
        self.scalar(self.get, key, u32::MAX)
            .ok()
            .filter(|&v| v != u32::MAX)
    }

    pub fn write(&self, key: Key, value: u32) -> Result<()> {
        ensure!(
            matches!(
                (key, value),
                (Key::SuperResolution, 0..=5) | (Key::TrueHdr, 0 | 5)
            ),
            "Unsupported RTX Video setting."
        );
        self.scalar(self.set, key, value)?;
        // SAFETY: commit the single setting using the driver's apply command.
        // A failed commit is not proof that the preceding setter was a no-op.
        let rc = unsafe { (self.execute)(0x10000, 0, -1) };
        ensure!(
            rc == 0,
            "NVIDIA could not confirm the video change (code {rc}). Refresh to check it."
        );
        Ok(())
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        // SAFETY: exactly one close after successful initialization.
        unsafe { (self.close)() };
    }
}
