//! Driver-specific DRS entry points for the non-SDK settings in our catalogue.
//!
//! IDs and C signatures follow NVIDIA Profile Inspector's NvapiDrsWrapper:
//! https://github.com/Orbmu2k/nvidiaProfileInspector/blob/master/nvidiaProfileInspector/Native/NVAPI/NvapiDrsWrapper.cs
//! Never call an SDK entry point with an extended signature or vice versa.
//! An extended setting requires a complete set of operations and explicit
//! advertisement by the currently loaded driver, even for a reset.

use super::{Profile, spec};
use nvidia_profile_sys::{self as nv, NvAPI_Status as Status, NvDRSSessionHandle as Session};
use std::{ffi::c_void, mem::transmute, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
};

type Query = unsafe extern "C" fn(u32) -> *const c_void;
type EnumIds = unsafe extern "C" fn(*mut u32, *mut u32) -> Status;
type Get = unsafe extern "C" fn(Session, Profile, u32, *mut nv::NVDRS_SETTING, *mut u32) -> Status;
type Set = unsafe extern "C" fn(Session, Profile, *mut nv::NVDRS_SETTING, u32, u32) -> Status;
type Reset = unsafe extern "C" fn(Session, Profile, u32) -> Status;

// Hold an independent module reference while calling through its function
// pointers. Never cache pointers or settings across NvAPI_Unload.
struct Module(HMODULE);

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: each Module owns exactly one successful LoadLibraryExW call.
        unsafe { FreeLibrary(self.0) };
    }
}

struct Extended {
    _module: Module,
    get: Get,
    set: Set,
    delete: Reset,
    restore: Reset,
}

impl Extended {
    fn for_setting(id: u32) -> Option<Self> {
        #[cfg(target_pointer_width = "64")]
        let library = windows_sys::w!("nvapi64.dll");
        #[cfg(target_pointer_width = "32")]
        let library = windows_sys::w!("nvapi.dll");

        // SAFETY: only look in the system directory for the fixed driver DLL.
        // The exported query and interface IDs have the signatures above.
        // Keep the module alive until all returned pointers go out of scope.
        unsafe {
            let handle = LoadLibraryExW(library, null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if handle.is_null() {
                return None;
            }
            let module = Module(handle);
            let address = GetProcAddress(module.0, c"nvapi_QueryInterface".as_ptr().cast())?;
            let query: Query = transmute(address);
            let entry = |key| {
                let ptr = query(key);
                (!ptr.is_null()).then_some(ptr)
            };
            let enumerate = transmute::<*const c_void, EnumIds>(entry(0xE5DE_48E5)?);
            let mut ids = [0u32; 4096];
            let mut count = ids.len() as u32;
            if enumerate(ids.as_mut_ptr(), &mut count) != nv::NVAPI_OK
                || !ids.get(..count as usize)?.contains(&id)
            {
                return None;
            }
            Some(Self {
                _module: module,
                get: transmute::<*const c_void, Get>(entry(0xEA99_498D)?),
                set: transmute::<*const c_void, Set>(entry(0x8A2C_F5F5)?),
                delete: transmute::<*const c_void, Reset>(entry(0xD20D_29DF)?),
                restore: transmute::<*const c_void, Reset>(entry(0x7DD5_B261)?),
            })
        }
    }
}

enum Access {
    Sdk,
    Extended(Extended),
    Unsupported,
}

fn access(id: u32) -> Access {
    match spec(id) {
        None => Access::Unsupported,
        Some(s) if !s.extended => Access::Sdk,
        Some(_) => Extended::for_setting(id)
            .map(Access::Extended)
            .unwrap_or(Access::Unsupported),
    }
}

/// # Safety
/// The loaded session must own the supplied profile for the duration of this call.
pub(super) unsafe fn get(
    session: Session,
    handle: Profile,
    id: u32,
    raw: &mut nv::NVDRS_SETTING,
) -> Status {
    if raw.version != nv::NVDRS_SETTING_VER {
        return nv::NVAPI_INVALID_ARGUMENT;
    }
    // SAFETY: the caller supplies live handles. Both output buffers are valid.
    unsafe {
        match access(id) {
            Access::Sdk => nv::NvAPI_DRS_GetSetting(session, handle, id, raw),
            Access::Extended(api) => (api.get)(session, handle, id, raw, &mut 0),
            Access::Unsupported => nv::NVAPI_NOT_SUPPORTED,
        }
    }
}

/// # Safety
/// The loaded session must own the supplied profile. The current value of a
/// DWORD setting must be initialised, and the caller must validate scope.
pub(super) unsafe fn set(session: Session, handle: Profile, raw: &mut nv::NVDRS_SETTING) -> Status {
    let Some(s) = spec(raw.settingId) else {
        return nv::NVAPI_NOT_SUPPORTED;
    };
    // SAFETY: read the initialised union field only for an allowed DWORD setting.
    if raw.version != nv::NVDRS_SETTING_VER
        || raw.settingType != nv::NVDRS_DWORD_TYPE
        || !s.allows(unsafe { raw.__bindgen_anon_2.u32CurrentValue })
    {
        return nv::NVAPI_INVALID_ARGUMENT;
    }
    // SAFETY: the handles are live and the argument is a versioned DWORD.
    unsafe {
        match access(s.id) {
            Access::Sdk => nv::NvAPI_DRS_SetSetting(session, handle, raw),
            Access::Extended(api) => (api.set)(session, handle, raw, 0, 0),
            Access::Unsupported => nv::NVAPI_NOT_SUPPORTED,
        }
    }
}

/// # Safety
/// The session must own the profile and the caller must have verified that
/// this setting is a local user override with no predefined value.
pub(super) unsafe fn delete(session: Session, handle: Profile, id: u32) -> Status {
    // SAFETY: the caller verified the target in the current session.
    unsafe {
        match access(id) {
            Access::Sdk => nv::NvAPI_DRS_DeleteProfileSetting(session, handle, id),
            Access::Extended(api) => (api.delete)(session, handle, id),
            Access::Unsupported => nv::NVAPI_NOT_SUPPORTED,
        }
    }
}

/// # Safety
/// The session must own the profile and the caller must have verified that
/// this setting is a local user override with a predefined value.
pub(super) unsafe fn restore(session: Session, handle: Profile, id: u32) -> Status {
    // SAFETY: the caller verified the target in the current session.
    unsafe {
        match access(id) {
            Access::Sdk => nv::NvAPI_DRS_RestoreProfileDefaultSetting(session, handle, id),
            Access::Extended(api) => (api.restore)(session, handle, id),
            Access::Unsupported => nv::NVAPI_NOT_SUPPORTED,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_recognised_settings_can_reach_a_driver_call() {
        assert!(matches!(access(u32::MAX), Access::Unsupported));
        assert!(matches!(access(nv::FRL_FPS_ID as u32), Access::Sdk));
        assert!(matches!(access(nv::VRRREQUESTSTATE_ID as u32), Access::Sdk));
    }
}
