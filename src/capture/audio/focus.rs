//! Windows hides the keyboard state from an app while a window that runs with
//! higher rights has focus. Push to talk can't see its key there.
use super::Target;
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::null_mut,
    sync::Mutex,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_ACCESS_DENIED, GetLastError},
    Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
        TOKEN_QUERY, TokenIntegrityLevel,
    },
    System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
    UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
};

/// The integrity level of a process, or nothing if Windows won't open it.
fn integrity(pid: u32) -> Option<u32> {
    // SAFETY: both handles are owned on success. The aligned buffer holds the
    // label and its SID, and outlives every pointer into it.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let process = OwnedHandle::from_raw_handle(process);
        let mut token = null_mut();
        if OpenProcessToken(process.as_raw_handle(), TOKEN_QUERY, &mut token) == 0 {
            // The token of a process started as administrator is off limits.
            return (GetLastError() == ERROR_ACCESS_DENIED).then_some(u32::MAX);
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut label = [0u64; 16];
        let mut size = 0;
        if GetTokenInformation(
            token.as_raw_handle(),
            TokenIntegrityLevel,
            label.as_mut_ptr().cast(),
            size_of_val(&label) as u32,
            &mut size,
        ) == 0
        {
            return None;
        }
        let sid = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let last = u32::from(*GetSidSubAuthorityCount(sid)).checked_sub(1)?;
        Some(*GetSidSubAuthority(sid, last))
    }
}

/// Whether the window in front or the chosen game hides its keys from us. The
/// answer is reused for a while, as the UI asks on every frame.
pub(crate) fn keys_hidden(target: Option<&Target>) -> bool {
    static LAST: Mutex<Option<(Instant, [u32; 2], bool)>> = Mutex::new(None);
    if cfg!(any(test, feature = "ui-smoke-test")) {
        return false;
    }
    let mut front = 0;
    // SAFETY: a null or stale window only leaves the process ID at zero.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut front) };
    let pids = [front, target.map_or(0, Target::pid)];
    let Ok(mut last) = LAST.lock() else {
        return false;
    };
    if let Some((checked, seen, hidden)) = *last
        && seen == pids
        && checked.elapsed() < Duration::from_secs(5)
    {
        return hidden;
    }
    let hidden = integrity(std::process::id()).is_some_and(|own| {
        pids.into_iter()
            .filter(|pid| *pid != 0)
            .any(|pid| integrity(pid).is_some_and(|level| level > own))
    });
    *last = Some((Instant::now(), pids, hidden));
    hidden
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_integrity_is_a_regular_level() {
        // Untrusted is zero and system is 0x4000.
        assert!(integrity(std::process::id()).is_some_and(|level| level <= 0x4000));
        assert_eq!(integrity(0), None);
    }
}
