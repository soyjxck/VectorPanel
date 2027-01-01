use super::Action;
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::{Component, Path, Prefix},
    process::{Child, Command, Stdio},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW},
    System::{JobObjects::*, Threading::CREATE_NO_WINDOW},
    UI::{
        Input::KeyboardAndMouse::{
            MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_F8, VK_F9,
        },
        WindowsAndMessaging::{MSG, PM_REMOVE, PeekMessageW, WM_HOTKEY},
    },
};

pub(super) fn local_path(path: &Path) -> Result<()> {
    let mut parts = path.components();
    ensure!(
        path.is_absolute()
            && matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
            && !parts.any(|p| p == Component::ParentDir),
        "Choose a path on a local disk."
    );
    let root = [path.as_os_str().encode_wide().next().unwrap(), 58, 92, 0];
    // SAFETY: root is a NUL-terminated drive root, e.g. D:\.
    ensure!(
        matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3),
        "Choose a local disk."
    );
    Ok(())
}

pub(super) fn free_bytes(dir: &Path) -> Result<u64> {
    let path: Vec<_> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut bytes = 0;
    // SAFETY: path is NUL-terminated and bytes is a writable output.
    if unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut bytes, null_mut(), null_mut()) } == 0 {
        return Err(std::io::Error::last_os_error()).context("Cannot read free disk space");
    }
    Ok(bytes)
}

pub(crate) struct Process {
    pub process: Child,
    pub(crate) errors: File,
    // A lost UI process must not leave an invisible recorder running.
    _job: OwnedHandle,
}

impl Process {
    pub fn spawn(cmd: &mut Command, folder: &Path) -> Result<Self> {
        Self::spawn_with_output(cmd, folder, Stdio::null())
    }

    pub(crate) fn spawn_with_output(
        cmd: &mut Command,
        folder: &Path,
        stdout: Stdio,
    ) -> Result<Self> {
        let errors = tempfile::tempfile_in(folder)?;
        // SAFETY: unnamed job with default security, uniquely owned here.
        let h = unsafe { CreateJobObjectW(null(), null()) };
        if h.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let job = unsafe { OwnedHandle::from_raw_handle(h) };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: JobObjectExtendedLimitInformation takes this exact input structure.
        ensure!(
            unsafe {
                SetInformationJobObject(
                    h,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    size_of_val(&info) as u32,
                )
            } != 0,
            "Windows could not protect this capture on exit."
        );
        let mut process = cmd
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(stdout)
            .stderr(errors.try_clone()?)
            .spawn()
            .context("Cannot run the selected FFmpeg")?;
        // SAFETY: process and job handles both stay alive while they are used.
        if unsafe { AssignProcessToJobObject(h, process.as_raw_handle()) } == 0 {
            let _ = process.kill();
            let _ = process.wait();
            anyhow::bail!("Windows could not attach the encoder to this capture.");
        }
        Ok(Self {
            process,
            errors,
            _job: job,
        })
    }

    pub fn diagnostic(&mut self) -> String {
        let len = self.errors.metadata().map(|m| m.len()).unwrap_or(0);
        let _ = self.errors.seek(SeekFrom::Start(len.saturating_sub(1400)));
        let mut buf = Vec::new();
        let _ = self.errors.read_to_end(&mut buf);
        if buf.is_empty() {
            "Check the chosen encoder, FFmpeg build and destination folder.".into()
        } else {
            String::from_utf8_lossy(&buf).trim().to_string()
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.process.try_wait().ok().flatten().is_none() {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}

pub(super) struct Hotkey(i32);
impl Hotkey {
    fn register(key: u16) -> Option<Self> {
        // Registration and polling are confined to the capture worker's message queue.
        let ok = unsafe {
            RegisterHotKey(
                null_mut(),
                key.into(),
                MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT,
                key.into(),
            )
        };
        (ok != 0).then(|| Self(key.into()))
    }
    pub fn stop() -> Option<Self> {
        Self::register(VK_F9)
    }
    pub fn save() -> Option<Self> {
        Self::register(VK_F8)
    }
    pub fn poll(stop: Option<&Self>, save: Option<&Self>) -> Option<Action> {
        if stop.is_none() && save.is_none() {
            return None;
        }
        let mut msg = MSG::default();
        // SAFETY: msg is a valid out buffer and no window handles are dereferenced.
        if unsafe { PeekMessageW(&mut msg, null_mut(), WM_HOTKEY, WM_HOTKEY, PM_REMOVE) } == 0 {
            return None;
        }
        Self::action(&msg, stop, save)
    }

    fn action(msg: &MSG, stop: Option<&Self>, save: Option<&Self>) -> Option<Action> {
        // WM_QUIT bypasses PeekMessage filters. Require the complete thread
        // message and key combination for a registration held by this worker.
        if msg.message != WM_HOTKEY || !msg.hwnd.is_null() {
            return None;
        }
        let registered = |key: u16, hotkey: Option<&Self>| {
            hotkey.is_some_and(|h| h.0 == i32::from(key))
                && msg.wParam == usize::from(key)
                && msg.lParam == ((u32::from(key) << 16) | MOD_CONTROL | MOD_SHIFT) as isize
        };
        if registered(VK_F8, save) {
            Some(Action::Save)
        } else if registered(VK_F9, stop) {
            Some(Action::Stop)
        } else {
            None
        }
    }
}

impl Drop for Hotkey {
    fn drop(&mut self) {
        // SAFETY: this registration belongs to the same worker thread.
        unsafe {
            UnregisterHotKey(null_mut(), self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::ManuallyDrop;

    #[test]
    fn only_active_registrations_and_complete_hotkey_messages_match() {
        let save = ManuallyDrop::new(Hotkey(i32::from(VK_F8)));
        let mut msg = MSG {
            message: WM_HOTKEY,
            wParam: VK_F8.into(),
            lParam: ((u32::from(VK_F8) << 16) | MOD_SHIFT | MOD_CONTROL) as isize,
            ..Default::default()
        };
        let check = |m: &MSG| Hotkey::action(m, None, Some(&save));
        assert!(matches!(check(&msg), Some(Action::Save)));
        assert!(Hotkey::action(&msg, None, None).is_none());
        msg.wParam += 0x10000;
        assert!(check(&msg).is_none());
        msg.wParam = VK_F8.into();
        msg.lParam ^= MOD_CONTROL as isize;
        assert!(check(&msg).is_none());
        msg.lParam ^= MOD_CONTROL as isize;
        msg.message = 0;
        assert!(check(&msg).is_none());
    }
}
