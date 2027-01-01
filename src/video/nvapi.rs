//! NVAPI's public display handle lookup and private VideoStateEx V1 ABI.
//! https://github.com/vyomanaut/local-video-upscaler/blob/22ac371e692855ee205e3c416e8edd8579649850/NvidiaVsrSettings.cs
//! Query only the verified Super Resolution component. In particular, no
//! neighbouring component ID is assumed to control HDR or playback status.
use super::Quality;
use anyhow::{Context, Result, ensure};
use nvidia_profile_sys as nv;
use std::{
    ffi::{CString, c_char, c_void},
    mem::{offset_of, transmute},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
};

type Handle = *mut c_void;
unsafe extern "C" {
    fn NvAPI_GetAssociatedNvidiaDisplayHandle(name: *const c_char, display: *mut Handle) -> i32;
    fn NvAPI_DISP_GetDisplayIdByDisplayName(name: *const c_char, id: *mut u32) -> i32;
}
type Query = unsafe extern "C" fn(u32) -> *const c_void;
type Get = unsafe extern "C" fn(Handle, *mut Read) -> i32;
type Set = unsafe extern "C" fn(Handle, *mut Write) -> i32;

const SUPER_RESOLUTION: u32 = 0x1d;

#[repr(C, align(8))]
#[derive(Default)]
struct Read {
    version: u32,
    component: u32,
    device: u32,
    flags: u32,
    unused: [u32; 2],
    min: u32,
    max: u32,
    reserved: [u32; 14],
    value: u32,
    tail: [u32; 9],
}

#[repr(C, align(8))]
#[derive(Default)]
struct Write {
    version: u32,
    component: u32,
    device: u32,
    enable: u32,
    algorithm: u32,
    value: u32,
    reserved: [u32; 10],
}

const _: () = {
    assert!(size_of::<Read>() == 0x80 && offset_of!(Read, value) == 0x58);
    assert!(offset_of!(Read, min) == 0x18 && offset_of!(Read, max) == 0x1c);
    assert!(size_of::<Write>() == 0x40 && offset_of!(Write, value) == 0x14);
};

pub(super) struct Driver(HMODULE);

impl Driver {
    pub fn open() -> Result<Self> {
        ensure!(
            cfg!(target_arch = "x86_64"),
            "RTX Video requires Windows x64."
        );
        // SAFETY: fixed driver library. Keep both references until all
        // handles and private API calls have gone out of scope.
        unsafe {
            let dll = LoadLibraryExW(
                windows_sys::w!("nvapi64.dll"),
                null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            ensure!(!dll.is_null(), "NVIDIA display driver unavailable.");
            if nv::NvAPI_Initialize() != nv::NVAPI_OK {
                FreeLibrary(dll);
                anyhow::bail!("NVIDIA display driver unavailable.");
            }
            Ok(Self(dll))
        }
    }

    pub fn output(&self, device: &str) -> Option<Output<'_>> {
        let name = CString::new(device).ok()?;
        let mut handle = null_mut();
        let mut id = 0;
        // SAFETY: name is NUL-terminated and both output pointers are writable.
        // Never use the default display handle on a hybrid system.
        unsafe {
            if NvAPI_DISP_GetDisplayIdByDisplayName(name.as_ptr(), &mut id) != nv::NVAPI_OK
                || id == 0
                || NvAPI_GetAssociatedNvidiaDisplayHandle(name.as_ptr(), &mut handle)
                    != nv::NVAPI_OK
                || handle.is_null()
            {
                return None;
            }
        }
        Some(Output {
            driver: self,
            handle,
            id,
        })
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: pairs with Driver::open.
        unsafe {
            nv::NvAPI_Unload();
            FreeLibrary(self.0);
        }
    }
}

pub(super) struct Output<'a> {
    driver: &'a Driver,
    handle: Handle,
    pub id: u32,
}

impl Output<'_> {
    fn api(&self) -> Option<(Get, Set)> {
        // SAFETY: the owned System32 library is live and these two non-null
        // entry points implement the VideoStateEx V1 signatures above.
        unsafe {
            let query: Query = transmute(GetProcAddress(
                self.driver.0,
                c"nvapi_QueryInterface".as_ptr().cast(),
            )?);
            let get = query(0x0b6e_f8b9);
            let set = query(0x9321_ca5b);
            if get.is_null() || set.is_null() {
                return None;
            }
            Some((
                transmute::<*const c_void, Get>(get),
                transmute::<*const c_void, Set>(set),
            ))
        }
    }

    pub fn quality(&self) -> Option<Quality> {
        let (get, _) = self.api()?;
        let mut read = Read {
            version: 0x10080,
            component: SUPER_RESOLUTION,
            value: u32::MAX,
            ..Default::default()
        };
        // SAFETY: the V1 packet is correctly aligned and lives through get.
        let rc = unsafe { get(self.handle, &mut read) };
        (rc == nv::NVAPI_OK
            && read.version == 0x10080
            && read.component == SUPER_RESOLUTION
            && read.flags & 1 != 0
            && read.min == 0)
            .then(|| Quality::checked(read.value, read.max))
            .flatten()
    }

    pub fn enable(&self, level: u32) -> Result<()> {
        let (_, set) = self
            .api()
            .context("NVIDIA quality controls are unavailable.")?;
        ensure!((1..=5).contains(&level), "Unsupported quality.");
        let mut request = Write {
            version: 0x10040,
            component: SUPER_RESOLUTION,
            enable: 1,
            algorithm: 1,
            value: level,
            ..Default::default()
        };
        // SAFETY: a freshly resolved handle and the verified V1 setter layout.
        let rc = unsafe { set(self.handle, &mut request) };
        ensure!(
            rc == nv::NVAPI_OK,
            "NVIDIA rejected the quality change (code {rc})."
        );
        Ok(())
    }
}
