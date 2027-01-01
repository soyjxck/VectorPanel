//! A separate, opt-in PnP restart for one verified local NVIDIA PCI adapter.
//! No device search by name. Keep the opaque CCD interface path intact and
//! ask Configuration Manager which present devnode owns that exact interface.
use super::{
    access_denied,
    reload::{self, Report, Target},
    restart_blocked,
};
use crate::{
    display::{Lease, Mode},
    hardware, layout,
    scaling::{self, DlFactors, State},
    supersampling::Output,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::OsString,
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::{FromRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr::null,
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Devices::{DeviceAndDriverInstallation::*, Properties::*},
    Foundation::{DEVPROPKEY, ERROR_CANCELLED, ERROR_SUCCESS_REBOOT_REQUIRED, WAIT_OBJECT_0},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, GetFileAttributesW, INVALID_FILE_ATTRIBUTES,
    },
    System::{
        Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize},
        SystemInformation::GetSystemDirectoryW,
        Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject},
    },
    UI::{
        Shell::{
            IsUserAnAdmin, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
            SHELLEXECUTEINFOW, ShellExecuteExW,
        },
        WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION, SW_HIDE},
    },
};

#[derive(Debug, PartialEq)]
struct Binding {
    instance: String,
    version: String,
    driver: String,
    native: (u32, u32),
    key: String,
    device: String,
    topology: Vec<layout::Monitor>,
}

#[derive(Debug)]
pub(super) struct Offer {
    binding: Binding,
    pub adapter: String,
    pub display: String,
    before: DlFactors,
    after: DlFactors,
}

impl Offer {
    /// Capture the route before the protected write. No device is restarted here.
    pub fn capture(target: &Target, before: &State, after: &State) -> Option<Box<Self>> {
        let (old, new) = (before.dl_factors()?, after.dl_factors()?);
        if old == new {
            return None;
        }
        let out = target.detect(before.edid()).ok()?;
        let binding = Binding::resolve(&out).ok()?;
        Some(Box::new(Self {
            binding,
            adapter: out.screen.adapter,
            display: out.screen.name,
            before: old,
            after: new,
        }))
    }

    pub fn instance(&self) -> &str {
        &self.binding.instance
    }

    /// Ambiguous readbacks, unrelated custom sizes and smoothness-only edits do
    /// not provide evidence that a changed DLDSR size is still pending.
    pub fn pending(&self, report: &Report) -> bool {
        report.warning
            && report.output.as_ref().is_some_and(|out| {
                out.key == self.binding.key
                    && out.screen.device_name() == self.binding.device
                    && out.native == self.binding.native
                    && out.screen.adapter == self.adapter
                    && mismatch(self.before, self.after, out.native, &out.modes)
            })
    }

    fn verify(&self, target: &Target, state: &State) -> Result<()> {
        let report = target.check(state);
        ensure!(
            self.pending(&report),
            "The mismatch is gone or no longer verifiable. Check Windows modes again."
        );
        let out = report.output.context("Monitor unavailable.")?;
        ensure!(
            state.dl_factors() == Some(self.after) && self.binding == Binding::resolve(&out)?,
            "The driver, GPU or display configuration changed. Refresh before continuing."
        );
        Ok(())
    }

    /// Called only from the separate restart confirmation. The existing
    /// scaling write grant cannot authorize either of these requests.
    pub fn run(
        self,
        ctx: &crate::widgets::Context,
        target: Target,
        state: State,
    ) -> Result<Report> {
        ensure!(
            !cfg!(feature = "ui-smoke-test") && !restart_blocked(ctx),
            "Finish active tasks first."
        );
        let _lease = Lease::acquire()?;
        self.verify(&target, &state)?;
        let fresh = match scaling::read(state.edid()) {
            Err(e) if access_denied(&e) => scaling::read_once(state.edid())?,
            other => other?,
        };
        ensure!(
            fresh == state,
            "The saved settings changed. No GPU restart was requested."
        );
        self.verify(&target, &state)?;
        ensure!(
            !restart_blocked(ctx),
            "Another task started. No GPU restart was requested."
        );
        let code = pnputil(&self.binding.instance)?;
        let mut report = target.check(&state);
        if code == 0 {
            // The graphics device can disappear during the restart. Never
            // retry the operation itself, only the read-only enumeration.
            for _ in 0..20 {
                if !report.warning {
                    break;
                }
                thread::sleep(Duration::from_millis(500));
                report = target.check(&state);
            }
        }
        let result = match code {
            0 => "Windows completed the GPU restart request. ".to_owned(),
            ERROR_SUCCESS_REBOOT_REQUIRED => {
                "Windows requires a manual reboot to finish the GPU restart. ".to_owned()
            }
            _ => format!("Windows could not complete the GPU restart (code {code}). "),
        };
        report.warning |= code != 0;
        report.message.insert_str(0, &result);
        Ok(report)
    }
}

fn mismatch(old: DlFactors, new: DlFactors, native: (u32, u32), modes: &[Mode]) -> bool {
    [(old.x178, new.x178, 1.78), (old.x225, new.x225, 2.25)]
        .iter()
        .any(|&(was, want, factor)| {
            was != want
                && (reload::listed(modes, reload::dimensions(native, factor)).is_some() != want)
        })
}

impl Binding {
    fn resolve(out: &Output) -> Result<Self> {
        // SAFETY: read-only checks of the current logon session and token.
        ensure!(
            unsafe { GetSystemMetrics(SM_REMOTESESSION) == 0 && IsUserAnAdmin() == 0 },
            "Use a regular local Windows session for a GPU restart."
        );
        let mode = out.screen.current;
        ensure!(
            out.edid.is_some()
                && (mode.width, mode.height) == out.native
                && out
                    .screen
                    .adapter
                    .to_ascii_uppercase()
                    .starts_with("NVIDIA GEFORCE RTX "),
            "Select a local GeForce RTX display at native resolution."
        );
        let topology = layout::monitors()?;
        let device = out.screen.device_name();
        ensure!(
            topology.iter().filter(|m| m.device == device).count() == 1,
            "The selected desktop output is ambiguous."
        );
        let interface = reload::adapter_path(&out.key)?;
        let instance = property(|kind, buffer, size| {
            // SAFETY: the interface path comes from CCD and is NUL-terminated.
            unsafe {
                CM_Get_Device_Interface_PropertyW(
                    interface.as_ptr(),
                    &DEVPKEY_Device_InstanceId,
                    kind,
                    buffer,
                    size,
                    0,
                )
            }
        })?;
        ensure!(
            valid_instance(&instance),
            "The GPU is not a recognized NVIDIA PCI device instance."
        );
        let id = wide(&instance);
        let (mut node, mut status, mut problem) = (0, 0, 0);
        // SAFETY: only present, local devices can be resolved. All outputs are writable.
        ensure!(
            unsafe {
                CM_Locate_DevNodeW(&mut node, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) == CR_SUCCESS
                    && CM_Get_DevNode_Status(&mut status, &mut problem, node, 0) == CR_SUCCESS
            } && status & (DN_STARTED | DN_HAS_PROBLEM) == DN_STARTED
                && problem == 0,
            "The graphics device is missing or has a Windows device problem."
        );
        let read = |key: &DEVPROPKEY| {
            property(|kind, buffer, size| {
                // SAFETY: the validated devnode belongs to this local machine.
                unsafe { CM_Get_DevNode_PropertyW(node, key, kind, buffer, size, 0) }
            })
        };
        ensure!(
            read(&DEVPKEY_Device_Class)?.eq_ignore_ascii_case("Display")
                && read(&DEVPKEY_Device_Service)?.eq_ignore_ascii_case("nvlddmkm")
                && read(&DEVPKEY_Device_InstanceId)?.eq_ignore_ascii_case(&instance),
            "The selected device is not an active NVIDIA display adapter."
        );
        Ok(Self {
            instance,
            driver: hardware::driver_version()?,
            version: read(&DEVPKEY_Device_DriverVersion)?,
            native: out.native,
            key: out.key.clone(),
            device,
            topology,
        })
    }
}

fn property(query: impl FnOnce(&mut u32, *mut u8, &mut u32) -> u32) -> Result<String> {
    let mut text = [0_u16; MAX_DEVICE_ID_LEN as usize];
    let mut size = size_of_val(&text) as u32;
    let mut kind = 0;
    let code = query(&mut kind, text.as_mut_ptr().cast(), &mut size);
    ensure!(
        code == CR_SUCCESS
            && kind == DEVPROP_TYPE_STRING
            && size.is_multiple_of(2)
            && (4..=size_of_val(&text) as u32).contains(&size),
        "Windows could not verify the graphics device properties (code {code})."
    );
    let end = size as usize / 2 - 1;
    ensure!(
        text[end] == 0 && !text[..end].contains(&0),
        "Invalid graphics device property."
    );
    Ok(String::from_utf16(&text[..end])?)
}

fn valid_instance(id: &str) -> bool {
    let Some(rest) = id.strip_prefix(r"PCI\VEN_10DE&DEV_") else {
        return false;
    };
    let Some((device, tail)) = rest.split_once('\\') else {
        return false;
    };
    let Some((model, rest)) = device.split_once("&SUBSYS_") else {
        return false;
    };
    let Some((subsystem, rev)) = rest.split_once("&REV_") else {
        return false;
    };
    let hex = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_hexdigit());
    id.len() < MAX_DEVICE_ID_LEN as usize
        && model.len() == 4
        && hex(model)
        && subsystem.len() == 8
        && hex(subsystem)
        && rev.len() == 2
        && hex(rev)
        && tail.split('&').count() == 4
        && tail.split('&').all(hex)
}

fn parameters(id: &str) -> Result<String> {
    ensure!(valid_instance(id), "Invalid GPU device identifier.");
    Ok(format!("/restart-device \"{id}\""))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn pnputil(id: &str) -> Result<u32> {
    let args = wide(&parameters(id)?);
    let mut dir = [0u16; 32768];
    // SAFETY: the system directory comes from Windows, never PATH or user input.
    let n = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
    ensure!(
        (1..dir.len()).contains(&n),
        "Windows system directory unavailable."
    );
    let exe = PathBuf::from(OsString::from_wide(&dir[..n])).join("pnputil.exe");
    let file: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: file is an absolute, NUL-terminated system path.
    let attrs = unsafe { GetFileAttributesW(file.as_ptr()) };
    ensure!(
        exe.is_absolute()
            && attrs != INVALID_FILE_ATTRIBUTES
            && attrs & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && exe.is_file(),
        "Windows PnPUtil is unavailable."
    );
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    // SAFETY: fresh worker thread and paired COM teardown.
    ensure!(
        unsafe {
            CoInitializeEx(
                null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            )
        } >= 0,
        "Could not initialize the administrator prompt."
    );
    let _apartment = Apartment;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows_sys::w!("runas"),
        lpFile: file.as_ptr(),
        lpDirectory: dir.as_ptr(),
        lpParameters: args.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    // SAFETY: ask Windows to elevate the fixed executable directly. No command
    // interpreter. Buffers remain valid until the call returns.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            bail!("GPU restart cancelled.");
        }
        return Err(error).context("Windows could not launch PnPUtil");
    }
    ensure!(
        !info.hProcess.is_null(),
        "Windows returned no process to verify. Check the active modes."
    );
    // SAFETY: SEE_MASK_NOCLOSEPROCESS transfers this handle to the caller.
    let _handle = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let mut code = 0;
    ensure!(
        unsafe { WaitForSingleObject(info.hProcess, INFINITE) } == WAIT_OBJECT_0
            && unsafe { GetExitCodeProcess(info.hProcess, &mut code) } != 0,
        "Could not verify the GPU restart. Check Windows modes."
    );
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_exact_nvidia_pci_instance_can_be_targeted() {
        let id = r"PCI\VEN_10DE&DEV_2684&SUBSYS_12AB10DE&REV_A1\4&ABcde012&0&0008";
        assert_eq!(parameters(id).unwrap(), format!("/restart-device \"{id}\""));
        for wrong in [
            id.replace("10DE", "1002"),
            id.replace("PCI", "USB"),
            id.replace("REV_A1", "REV_**"),
            format!("{id} /reboot"),
            format!("{id}\" /force"),
            format!("{id}\0"),
            format!("{id}\\123"),
            id.split_once("\\4&").unwrap().0.to_owned(),
            String::new(),
        ] {
            assert!(parameters(&wrong).is_err());
        }
    }

    #[test]
    fn changed_factor_must_still_disagree_with_windows() {
        let before = DlFactors {
            x178: true,
            x225: true,
        };
        let after = DlFactors {
            x178: true,
            x225: false,
        };
        let mode = Mode {
            width: 5760,
            height: 3240,
            hz: 120,
            rotation: None,
        };
        assert!(mismatch(before, after, (3840, 2160), &[mode]));
        assert!(!mismatch(before, after, (3840, 2160), &[]));
        assert!(mismatch(after, before, (3840, 2160), &[]));
        assert!(!mismatch(before, before, (3840, 2160), &[]));
    }

    #[test]
    #[ignore = "read-only exact local NVIDIA display to PCI mapping"]
    fn identify_display_adapter() -> Result<()> {
        let out = crate::supersampling::detect()?
            .into_iter()
            .find(|out| out.screen.adapter.contains("GeForce RTX"))
            .context("No RTX display")?;
        let a = Binding::resolve(&out)?;
        ensure!(
            valid_instance(&a.instance) && a == Binding::resolve(&out)?,
            "Unstable adapter identity."
        );
        println!(
            "Verified one stable NVIDIA PCI display device using CCD and Configuration Manager."
        );
        Ok(())
    }
}
