//! Opt-in, read-only test of the two private NVAPI getters on Windows x64.
//! Use one 4K 120 Hz NVIDIA output with 1.78× and 2.25× DL enabled,
//! no classic DSR and 33% smoothness.
//! cargo test --locked --bin vector-panel scaling::readback::live_dldsr_pair -- --ignored --exact --nocapture
//!
//! The 621.47 display component uses a v2 request for classic DSR and v4
//! with bit 1 set for DLDSR. Their third parameters have different ABIs.
//! IDs cross-checked against the local driver and the community table at
//! https://www.cnblogs.com/zzz3265/p/16517057.html

use crate::{hardware, supersampling};
use anyhow::{Context, Result, ensure};
use nvidia_profile_sys as nv;
use std::{
    ffi::{CStr, CString, c_char, c_void},
    mem::{offset_of, transmute},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
};

unsafe extern "C" {
    fn NvAPI_DISP_GetDisplayIdByDisplayName(name: *const c_char, id: *mut u32) -> i32;
}

type Query = unsafe extern "C" fn(u32) -> *const c_void;
type GetLegacy = unsafe extern "C" fn(u32, *mut SettingsV2, *mut u32) -> i32;
type GetEx = unsafe extern "C" fn(u32, *mut SettingsV4, u32) -> i32;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
struct Resolution {
    width: u32,
    height: u32,
    bits_per_pixel: u32,
}

#[repr(C)]
#[derive(Default)]
struct SettingsV2 {
    version: u32,
    count: u32,
    axes: *mut u32,
    smoothness: u32,
    reserved: u32,
    modes: *mut Resolution,
}

#[repr(C)]
#[derive(Default)]
struct SettingsV4 {
    base: SettingsV2,
    flags: u32,
    extra: [u32; 3],
}

const _: () = {
    assert!(size_of::<Resolution>() == 12);
    assert!(size_of::<SettingsV2>() == 32);
    assert!(offset_of!(SettingsV2, modes) == 24);
    assert!(size_of::<SettingsV4>() == 48);
    assert!(offset_of!(SettingsV4, flags) == 32);
};

struct Driver(HMODULE);
impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: the test holds one NVAPI reference and one DLL reference.
        unsafe {
            nv::NvAPI_Unload();
            FreeLibrary(self.0);
        }
    }
}

fn open_driver() -> Result<Driver> {
    // SAFETY: load only the system NVAPI DLL, keeping its reference until
    // every call is complete. Check the driver before resolving private APIs.
    let driver = unsafe {
        let dll = LoadLibraryExW(
            windows_sys::w!("nvapi64.dll"),
            null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        ensure!(!dll.is_null(), "Missing nvapi64.dll");
        if nv::NvAPI_Initialize() != nv::NVAPI_OK {
            FreeLibrary(dll);
            anyhow::bail!("Could not initialise NVAPI");
        }
        Driver(dll)
    };
    let version = hardware::driver_version()?;
    ensure!(
        version == "621.47",
        "Unverified getter ABI on driver {version}"
    );
    println!("Driver {version}");
    Ok(driver)
}

fn read_pair(device: &CStr) -> Result<[(u32, Resolution); 2]> {
    let driver = open_driver()?;
    let mut display_id = 0;
    // SAFETY: NVAPI receives a NUL-terminated GDI source name and writable ID.
    // Each ID below is a getter with the specified x64 signature on this driver.
    let (legacy, extended) = unsafe {
        let rc = NvAPI_DISP_GetDisplayIdByDisplayName(device.as_ptr(), &mut display_id);
        ensure!(
            rc == nv::NVAPI_OK && display_id != 0,
            "Display ID lookup failed ({rc})"
        );
        let query: Query = transmute(
            GetProcAddress(driver.0, c"nvapi_QueryInterface".as_ptr().cast())
                .context("Missing NVAPI query interface")?,
        );
        let legacy = query(0x461F_84C1);
        let extended = query(0xBB80_52C3);
        ensure!(
            !legacy.is_null() && !extended.is_null(),
            "Missing HyperSampling getter"
        );
        (
            transmute::<*const c_void, GetLegacy>(legacy),
            transmute::<*const c_void, GetEx>(extended),
        )
    };

    // First request counts with null output arrays, as NVIDIA's UI does.
    let mut classic = SettingsV2 {
        version: 0x20020,
        ..Default::default()
    };
    let mut option = 0;
    // SAFETY: v2 takes the option by address. All outputs live through the call.
    let rc = unsafe { legacy(display_id, &mut classic, &mut option) };
    ensure!(rc == nv::NVAPI_OK, "Classic getter failed ({rc})");
    let dl = || SettingsV4 {
        base: SettingsV2 {
            version: 0x40030,
            ..Default::default()
        },
        flags: 2,
        ..Default::default()
    };
    let mut count = dl();
    // SAFETY: v4 uses the option by value and count zero with null arrays.
    let rc = unsafe { extended(display_id, &mut count, 0) };
    ensure!(rc == nv::NVAPI_OK, "DL count failed ({rc})");
    println!(
        "Classic factors {}, DL factors {}",
        classic.count, count.base.count
    );
    ensure!(
        classic.count == 0 && count.base.count == 2,
        "Expected just the two DL factors"
    );

    let mut axes = [0; 2];
    let mut modes = [Resolution::default(); 2];
    let mut request = dl();
    request.base.count = axes.len() as u32;
    request.base.axes = axes.as_mut_ptr();
    request.base.modes = modes.as_mut_ptr();
    // SAFETY: both arrays have count writable elements and stay live. 621.47
    // limits writes to the supplied capacity even if the mode list changes.
    let rc = unsafe { extended(display_id, &mut request, 0) };
    ensure!(rc == nv::NVAPI_OK, "DL read failed ({rc})");
    ensure!(
        request.base.count == count.base.count,
        "DL count changed during read"
    );
    let mut rows = [(axes[0], modes[0]), (axes[1], modes[1])];
    rows.sort_by_key(|row| row.0);
    println!(
        "DL smoothness {}%, factors {rows:?}",
        request.base.smoothness
    );
    assert_eq!(request.base.smoothness, 33);
    Ok(rows)
}

#[test]
#[ignore = "read-only, requires NVIDIA 621.47 with both DL factors on a 4K 120 Hz display"]
fn live_dldsr_pair() -> Result<()> {
    let before = supersampling::detect()?;
    let [original] = before.as_slice() else {
        anyhow::bail!("Expected a single unambiguous NVIDIA output");
    };
    let device = CString::new(original.screen.device_name())?;
    let desktop = original.screen.current;
    println!(
        "{device:?}, native {:?}, desktop {desktop:?}",
        original.native
    );
    assert_eq!(original.native, (3840, 2160));
    assert_eq!(
        (desktop.width, desktop.height, desktop.hz),
        (3840, 2160, 120)
    );

    let rows = read_pair(&device)?;
    let after = supersampling::detect()?;
    let [output] = after.as_slice() else {
        anyhow::bail!("Display topology changed during readback");
    };
    ensure!(
        original.key == output.key && original.screen.device_name() == output.screen.device_name(),
        "Display target changed during readback"
    );
    assert_eq!(output.screen.current, desktop);
    assert_eq!(output.modes, original.modes);

    // NVAPI reports a per-axis scale in ten-thousandths. Control Panel
    // labels the factors by pixel area. Keep each pair together.
    let expected = [(13333, 5120, 2880), (15000, 5760, 3240)];
    for ((axis, mode), expected) in rows.into_iter().zip(expected) {
        assert_eq!((axis, mode.width, mode.height), expected);
        assert_eq!(mode.bits_per_pixel, 32);
        let hz = desktop.hz;
        ensure!(
            output
                .modes
                .iter()
                .any(|m| (m.width, m.height, m.hz) == (mode.width, mode.height, hz)),
            "No matching Windows mode for {mode:?} at {hz} Hz"
        );
        println!(
            "Windows confirmed {} × {} at {hz} Hz",
            mode.width, mode.height
        );
    }
    Ok(())
}
