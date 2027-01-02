//! Tells whether the focused window runs with more rights than VectorPanel.
//! Windows then hides the keyboard state from us.
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::ERROR_ACCESS_DENIED,
    Security::{
        GetSidSubAuthority, GetTokenInformation, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
        TokenIntegrityLevel,
    },
    System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
    UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
};

fn integrity(pid: u32) -> io::Result<u32> {
    // Room for the label and its SID, aligned for the pointer inside.
    let mut label = [0u64; 16];
    let mut size = 0;
    let mut token = null_mut();
    // SAFETY: both handles are owned here. The label points into its own
    // buffer, and an integrity SID always has exactly one subauthority.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = OwnedHandle::from_raw_handle(process);
        if OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = OwnedHandle::from_raw_handle(token);
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            label.as_mut_ptr().cast(),
            size_of_val(&label) as u32,
            &mut size,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let label = &*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        Ok(*GetSidSubAuthority(label.Label.Sid, 0))
    }
}

// Windows can refuse to open a process with more rights than ours.
fn outranks(ours: io::Result<u32>, theirs: io::Result<u32>) -> bool {
    match (ours, theirs) {
        (Ok(ours), Ok(theirs)) => theirs > ours,
        (Ok(_), Err(error)) => error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32),
        (Err(_), _) => false,
    }
}

pub(super) fn foreground_outranks_us() -> bool {
    let mut pid = 0;
    // SAFETY: the HWND is opaque and pid is writable.
    unsafe {
        let window = GetForegroundWindow();
        if window.is_null() || GetWindowThreadProcessId(window, &mut pid) == 0 {
            return false;
        }
    }
    outranks(integrity(std::process::id()), integrity(pid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_process_with_more_rights_outranks_us() {
        let denied = || Err(io::Error::from_raw_os_error(ERROR_ACCESS_DENIED as i32));
        assert!(outranks(Ok(0x2000), Ok(0x3000)));
        assert!(outranks(Ok(0x2000), denied()));
        assert!(!outranks(Ok(0x2000), Ok(0x2000)));
        assert!(!outranks(Ok(0x3000), Ok(0x2000)));
        assert!(!outranks(Ok(0x2000), Err(io::Error::from_raw_os_error(87))));
        assert!(!outranks(denied(), Ok(0x3000)));
        let own = integrity(std::process::id()).unwrap();
        assert!((0x1000..=0x4000).contains(&own), "{own:#x}");
    }
}
