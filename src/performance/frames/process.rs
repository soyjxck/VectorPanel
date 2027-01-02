//! Visible applications only. Hold a synchronizable process handle during
//! monitoring so a reused PID cannot silently become a different target.
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeSet,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_PARAMETER, FILETIME, HANDLE, HWND, LPARAM, WAIT_TIMEOUT},
    System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        QueryFullProcessImageNameW, WaitForSingleObject,
    },
    UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible},
};

fn open(pid: u32) -> io::Result<OwnedHandle> {
    // SAFETY: no pointers, the non-inheritable handle is owned on success.
    let handle = unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: OpenProcess returned a new, non-null handle closed by CloseHandle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn creation_time(handle: HANDLE) -> io::Result<u64> {
    let mut created = FILETIME::default();
    let mut exited = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: the caller holds the process handle and all four outputs are writable.
    if unsafe { GetProcessTimes(handle, &mut created, &mut exited, &mut kernel, &mut user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
}

unsafe extern "system" fn visible(window: HWND, data: LPARAM) -> i32 {
    // SAFETY: EnumWindows is synchronous and data is the live set below.
    unsafe {
        if IsWindowVisible(window) != 0 {
            let mut id = 0;
            GetWindowThreadProcessId(window, &mut id);
            (*(data as *mut BTreeSet<u32>)).insert(id);
        }
    }
    1
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub pid: u32,
    pub name: String,
    started: u64,
}

impl Game {
    pub fn image_path(&self) -> Option<String> {
        let (handle, path) = crate::running::track_image(self.pid)?;
        (creation_time(handle.as_raw_handle()).ok()? == self.started).then_some(path)
    }

    pub fn known(pid: u32, path: &std::path::Path) -> Option<Self> {
        let (handle, actual) = crate::running::track_image(pid)?;
        if actual != crate::running::key(path.to_str()?)? {
            return None;
        }
        Some(Self {
            pid,
            name: path.file_name()?.to_str()?.to_owned(),
            started: creation_time(handle.as_raw_handle()).ok()?,
        })
    }

    pub(in crate::performance) fn open(&self) -> Result<OwnedHandle> {
        let handle = open(self.pid).context("Cannot open the selected game. Refresh the list.")?;
        ensure!(
            alive(&handle) && creation_time(handle.as_raw_handle())? == self.started,
            "The game restarted. Refresh the list and select it again."
        );
        Ok(handle)
    }

    pub(super) fn matches(&self, row: &super::stream::Present<'_>) -> bool {
        // PresentMon's stdout is not UTF-8, so Latin letters can be lost on the
        // way. That leaves the PID, which --process_id and the held handle already fixed.
        self.pid == row.pid
            && row.name.rsplit(['/', '\\']).next().is_some_and(|name| {
                name.eq_ignore_ascii_case(&self.name)
                    || name.contains(char::REPLACEMENT_CHARACTER)
                    || name.to_lowercase() == self.name.to_lowercase()
            })
    }
}

pub(in crate::performance) fn alive(handle: &OwnedHandle) -> bool {
    // SAFETY: handle is owned and has SYNCHRONIZE access. A zero timeout only polls.
    unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) == WAIT_TIMEOUT }
}

/// True only if no process has this PID. One that can't be opened still runs.
pub(super) fn gone(pid: u32) -> bool {
    match open(pid) {
        Ok(handle) => !alive(&handle),
        Err(error) => error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32),
    }
}

pub fn games() -> Result<Vec<Game>> {
    let mut ids = BTreeSet::<u32>::new();
    // SAFETY: the set is alive for every synchronous callback.
    if unsafe { EnumWindows(Some(visible), (&raw mut ids) as LPARAM) } == 0 {
        return Err(io::Error::last_os_error()).context("Could not list visible applications");
    }
    let mut buffer = vec![0u16; 32768];
    let mut games = Vec::new();
    for pid in ids {
        if pid == 0 || pid == std::process::id() {
            continue;
        }
        let Ok(handle) = open(pid) else { continue };
        let Ok(started) = creation_time(handle.as_raw_handle()) else {
            continue;
        };
        let mut len = buffer.len() as u32;
        // SAFETY: the buffer has len UTF-16 code units and the handle has query access.
        if unsafe {
            QueryFullProcessImageNameW(handle.as_raw_handle(), 0, buffer.as_mut_ptr(), &mut len)
        } == 0
        {
            continue;
        }
        let path = &buffer[..len as usize];
        let name = String::from_utf16_lossy(
            path.rsplit(|&c| c == b'\\' as u16)
                .next()
                .unwrap_or_default(),
        );
        if !name.is_empty() && !name.eq_ignore_ascii_case("dwm.exe") {
            games.push(Game { pid, name, started });
        }
    }
    games.sort_by_cached_key(|game| game.name.to_lowercase());
    Ok(games)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filters_other_images_and_process_ids() {
        let game = Game {
            pid: 42,
            name: "Game.exe".into(),
            started: 12,
        };
        let mut row = super::super::stream::Present {
            pid: 42,
            name: r"C:\Games\GAME.exe",
            swap_chain: "0x1",
            timestamp_ms: 1.0,
            duration_ms: 12.,
            render_ms: None,
            display_ms: None,
            dropped: None,
            present_mode: "",
            generation: None,
        };
        assert!(game.matches(&row));
        row.pid = 7;
        assert!(!game.matches(&row));
        row.pid = 42;
        row.name = "other.exe";
        assert!(!game.matches(&row));
    }

    #[test]
    fn names_match_in_any_script_and_survive_a_lossy_stream() {
        let mut game = Game {
            pid: 42,
            name: "ведьмак.exe".into(),
            started: 12,
        };
        let mut row = super::super::stream::Present {
            pid: 42,
            name: "Ведьмак.exe",
            swap_chain: "0x1",
            timestamp_ms: 1.0,
            duration_ms: 12.,
            render_ms: None,
            display_ms: None,
            dropped: None,
            present_mode: "",
            generation: None,
        };
        assert!(game.matches(&row));
        game.name = "pokémon.exe".into();
        assert!(!game.matches(&row));
        row.name = "Pok\u{fffd}mon.exe";
        assert!(game.matches(&row));
        row.pid = 7;
        assert!(!game.matches(&row));
    }

    #[test]
    fn only_an_ended_process_is_gone() {
        assert!(!gone(std::process::id()));
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "exit"])
            .spawn()
            .unwrap();
        child.wait().unwrap();
        // The child handle is still held, so its PID can't have been reused.
        assert!(gone(child.id()));
    }
}
