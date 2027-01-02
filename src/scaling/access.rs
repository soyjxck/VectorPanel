//! Short-lived UAC client. The only command-line argument after the operation
//! is a random ID. Both ends copy a bounded message out of session-local,
//! pagefile-backed memory. No elevated file exchanges or impersonation.
use super::{
    broker::{self, PrivateAccess},
    change::Change,
    format::{Raw, State},
    registry,
    trust::{self, User},
    verify_target,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        io::{FromRawHandle, OwnedHandle},
    },
    ptr::{self, null},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ALREADY_EXISTS, ERROR_CANCELLED, GetLastError, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    },
    System::{
        Com::{COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize},
        LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories},
        Memory::{
            CreateFileMappingW, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS,
            MapViewOfFile, OpenFileMappingW, PAGE_READWRITE, UnmapViewOfFile,
        },
        SystemInformation::GetSystemDirectoryW,
        Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject},
    },
    UI::{
        Shell::{
            IsUserAnAdmin, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
            SHELLEXECUTEINFOW, ShellExecuteExW,
        },
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

const READ: &str = "--read-dsr-once";
const APPLY: &str = "--review-dsr-once";
const SIZE: usize = 8192;

pub(super) fn nonce() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Could not create a unique request ID"))?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

pub(super) fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

fn mapping_name(id: &str) -> Result<Vec<u16>> {
    ensure!(
        id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid request ID"
    );
    Ok(wide(format!(r"Local\VectorPanel.DSR.v1.{id}")))
}

struct Exchange {
    _file: OwnedHandle,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl Exchange {
    fn open(id: &str, create: bool) -> Result<Self> {
        let name = mapping_name(id)?;
        let access = FILE_MAP_WRITE | FILE_MAP_READ;
        // The prompt may be approved with another administrator's account, which
        // the default permissions of this one wouldn't let in.
        let private = if create {
            let user = User::current()?.text()?;
            Some(PrivateAccess::new(&format!(
                "D:P(A;;GA;;;{user})(A;;GA;;;SY)(A;;GA;;;BA)"
            ))?)
        } else {
            None
        };
        // SAFETY: the name is NUL-terminated. Handles are non-inheritable.
        // A colliding name is never reused by the requesting UI.
        let (raw, err) = unsafe {
            let handle = if let Some(private) = &private {
                CreateFileMappingW(
                    INVALID_HANDLE_VALUE,
                    private.attributes(),
                    PAGE_READWRITE,
                    0,
                    SIZE as u32,
                    name.as_ptr(),
                )
            } else {
                OpenFileMappingW(access, 0, name.as_ptr())
            };
            (handle, GetLastError())
        };
        if raw.is_null() {
            return Err(io::Error::from_raw_os_error(err as i32))
                .context("Cannot open the local DSR request");
        }
        let file = unsafe { OwnedHandle::from_raw_handle(raw) };
        ensure!(
            !create || err != ERROR_ALREADY_EXISTS,
            "Conflicting DSR request"
        );
        let view = unsafe { MapViewOfFile(raw, access, 0, 0, SIZE) };
        if view.Value.is_null() {
            return Err(io::Error::last_os_error()).context("Cannot map the DSR request");
        }
        Ok(Self { _file: file, view })
    }
    fn put(&mut self, bytes: &[u8]) -> Result<()> {
        ensure!(
            !bytes.is_empty() && bytes.len() <= SIZE - 4,
            "Invalid DSR message size"
        );
        let mut local = [0u8; SIZE];
        local[..4].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        local[4..4 + bytes.len()].copy_from_slice(bytes);
        // SAFETY: the view is writable for SIZE bytes. No references into
        // memory shared with another process escape either copy operation.
        unsafe { ptr::copy_nonoverlapping(local.as_ptr(), self.view.Value.cast(), SIZE) };
        Ok(())
    }
    fn get(&self) -> Result<Vec<u8>> {
        let mut local = [0u8; SIZE];
        // Snapshot once before validating length and decoding any fields.
        unsafe { ptr::copy_nonoverlapping(self.view.Value.cast(), local.as_mut_ptr(), SIZE) };
        let len = u32::from_le_bytes(local[..4].try_into().unwrap()) as usize;
        ensure!((1..=SIZE - 4).contains(&len), "Invalid DSR response length");
        Ok(local[4..4 + len].to_vec())
    }
}

impl Drop for Exchange {
    fn drop(&mut self) {
        unsafe {
            UnmapViewOfFile(self.view);
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Reply {
    Snapshot {
        edid: String,
        driver: String,
        raw: Raw,
    },
    Applied,
    Failure(String),
}

fn handle(op: &str, request: &[u8]) -> Result<Reply> {
    let text = std::str::from_utf8(request)?;
    match op {
        READ => {
            registry::path(text)?;
            let current = super::read(text)?;
            verify_target(&current, None)?;
            Ok(Reply::Snapshot {
                edid: text.to_owned(),
                driver: current.driver,
                raw: current.raw,
            })
        }
        APPLY => {
            let change = Change::decode(text)?;
            let (before, after) = change.states()?;
            broker::review_and_apply(&before, &after)?;
            Ok(Reply::Applied)
        }
        _ => bail!("Unknown DSR operation"),
    }
}

fn elevated(op: &str, id: &str) -> Result<()> {
    // Restrict dynamic library loading before NVAPI or shell operations.
    ensure!(
        unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } != 0,
        "Cannot restrict the helper DLL search"
    );
    ensure!(
        unsafe { IsUserAnAdmin() } != 0,
        "Administrator approval is required"
    );
    let mut exchange = Exchange::open(id, false)?;
    let request = exchange.get()?;
    let reply = handle(op, &request).unwrap_or_else(|e| Reply::Failure(format!("{e:#}")));
    exchange.put(&serde_json::to_vec(&reply)?)
}

pub fn handle_command() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    let op = args.next()?;
    let op = op.to_str()?;
    if !matches!(op, READ | APPLY) {
        return None;
    }
    let Some(id) = args.next() else {
        return Some(2);
    };
    if args.next().is_some() || cfg!(feature = "ui-smoke-test") {
        return Some(2);
    }
    Some(if elevated(op, &id.to_string_lossy()).is_ok() {
        0
    } else {
        1
    })
}

fn launch(op: &str, id: &str) -> Result<()> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe {
                CoUninitialize();
            }
        }
    }
    // Called only on a fresh background thread after a user's explicit click.
    let status = unsafe {
        CoInitializeEx(
            null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        )
    };
    ensure!(status >= 0, "Could not initialise the administrator prompt");
    let _apartment = Apartment;
    let exe = std::env::current_exe()?;
    trust::check(&exe)?;
    let exe = wide(exe);
    let parameters = wide(format!("{op} {id}"));
    let mut system = [0u16; 32768];
    let len = unsafe { GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) } as usize;
    ensure!(
        (1..system.len()).contains(&len),
        "Cannot locate the Windows system directory"
    );
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: windows_sys::w!("runas"),
        lpFile: exe.as_ptr(),
        lpParameters: parameters.as_ptr(),
        lpDirectory: system.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: all input buffers live through the call. The only executable
    // is this app with a fixed handler verb and a generated hex nonce.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            bail!("Administrator request cancelled. Driver settings are unchanged.");
        }
        return Err(error).context("Windows could not launch the DSR helper");
    }
    ensure!(
        !info.hProcess.is_null(),
        "Windows returned no helper process"
    );
    let _process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let mut code = 1;
    ensure!(
        unsafe { WaitForSingleObject(info.hProcess, INFINITE) } == WAIT_OBJECT_0
            && unsafe { GetExitCodeProcess(info.hProcess, &mut code) } != 0
            && code == 0,
        "The helper could not complete the exchange. Refresh to check the current settings."
    );
    Ok(())
}

fn request(op: &str, bytes: &[u8]) -> Result<Reply> {
    ensure!(
        !cfg!(feature = "ui-smoke-test"),
        "Protected actions disabled during UI tests"
    );
    let id = nonce()?;
    let mut exchange = Exchange::open(&id, true)?;
    exchange.put(bytes)?;
    launch(op, &id)?;
    match serde_json::from_slice(&exchange.get()?)? {
        Reply::Failure(reason) => bail!("{reason}"),
        reply => Ok(reply),
    }
}

pub(super) fn request_read(edid: &str) -> Result<State> {
    let Reply::Snapshot {
        edid: target,
        driver,
        raw,
    } = request(READ, edid.as_bytes())?
    else {
        bail!("Unexpected response to DSR read")
    };
    ensure!(target == edid, "Mismatched DSR reply");
    State::parse(edid, &driver, raw)
}

pub(super) fn request_write(change: Change) -> Result<()> {
    ensure!(
        matches!(
            request(APPLY, &serde_json::to_vec(&change)?)?,
            Reply::Applied
        ),
        "Unexpected response to DSR change"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_exchange_is_bounded_and_cannot_be_recreated() -> Result<()> {
        let id = nonce()?;
        let mut ui = Exchange::open(&id, true)?;
        assert!(Exchange::open(&id, true).is_err());
        assert!(ui.get().is_err());
        assert!(ui.put(&[42; SIZE]).is_err());
        ui.put(b"snapshot")?;
        {
            let mut helper = Exchange::open(&id, false)?;
            assert_eq!(helper.get()?, b"snapshot");
            helper.put(b"response")?;
        }
        assert_eq!(ui.get()?, b"response");
        drop(ui);
        assert!(Exchange::open(&id, false).is_err());
        Ok(())
    }
    #[test]
    fn read_cannot_be_redirected_to_apply() {
        for id in [
            "",
            "x",
            r"Global\VectorPanel",
            "0000111122223333444455556666777/",
        ] {
            assert!(mapping_name(id).is_err());
        }
        assert!(handle(READ, br#"{"previous":{},"desired":{}}"#).is_err());
        assert!(handle(APPLY, b"ABC1234_03_07E8_53").is_err());
        assert!(handle("other", b"").is_err());
    }
}
