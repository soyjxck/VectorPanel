//! A user-visible Startup shortcut is the source of truth for sign-in launch.
//! Only an explicit change in Settings creates or removes it.
use anyhow::{Context, Result, ensure};
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    ptr::null_mut,
};
use windows::{
    Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
            STGM_READ,
        },
        UI::Shell::{
            FOLDERID_Startup, IShellLinkW, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath, SLGP_RAWPATH,
            ShellLink,
        },
    },
    core::{HSTRING, Interface},
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub const ARG: &str = "--startup";
const NAME: &str = "VectorPanel.lnk";

pub fn shortcut(change: Option<bool>) -> Result<bool> {
    // SAFETY: Copy the shell-owned string before freeing it.
    let folder = unsafe {
        let ptr = SHGetKnownFolderPath(&FOLDERID_Startup, KF_FLAG_DONT_VERIFY, None)?;
        let value = ptr.to_string();
        CoTaskMemFree(Some(ptr.0.cast()));
        PathBuf::from(value?)
    };
    update(&folder, &std::env::current_exe()?, change)
}

// Use a dedicated apartment so this works regardless of the renderer's COM mode.
fn update(folder: &Path, exe: &Path, change: Option<bool>) -> Result<bool> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                // SAFETY: Init and uninit are balanced on the same thread. The shell
                // objects in manage are released before the apartment is torn down.
                unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?
                };
                let result = manage(folder, exe, change);
                unsafe { CoUninitialize() };
                result
            })
            .join()
            .map_err(|_| anyhow::anyhow!("Could not access Windows Startup"))?
    })
}

fn manage(folder: &Path, exe: &Path, change: Option<bool>) -> Result<bool> {
    let path = folder.join(NAME);
    let exists = match fs::symlink_metadata(&path) {
        Ok(meta) => {
            ensure!(
                meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
                "Unexpected item at {}",
                path.display()
            );
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e.into()),
    };
    if !exists && change != Some(true) {
        return Ok(false);
    }
    // SAFETY: The apartment is initialized. GetPath reads the saved target
    // without resolving it, running it or prompting for a moved executable.
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)? };
    let file: IPersistFile = link.cast()?;
    if exists {
        let mut target = vec![0u16; 32768];
        let mut arguments = vec![0u16; 32768];
        unsafe {
            file.Load(&HSTRING::from(path.as_os_str()), STGM_READ)?;
            link.GetPath(&mut target, null_mut(), SLGP_RAWPATH.0 as u32)?;
            link.GetArguments(&mut arguments)?;
        }
        let read =
            |buf: &[u16]| String::from_utf16(buf.split(|u| *u == 0).next().unwrap_or_default());
        let current = PathBuf::from(read(&target)?);
        ensure!(
            current.as_os_str().eq_ignore_ascii_case(exe.as_os_str()) && read(&arguments)? == ARG,
            "A different shortcut already uses {}. It was left in place.",
            path.display()
        );
        if change == Some(false) {
            drop(file);
            drop(link);
            fs::remove_file(&path)?;
            return Ok(false);
        }
        return Ok(true);
    }
    let directory = exe.parent().context("Missing application directory")?;
    fs::create_dir_all(folder)?;
    let temp = tempfile::Builder::new()
        .suffix(".lnk")
        .tempfile_in(folder)?
        .into_temp_path();
    // SAFETY: The strings outlive each call. No command interpreter is used.
    unsafe {
        link.SetPath(&HSTRING::from(exe.as_os_str()))?;
        link.SetWorkingDirectory(&HSTRING::from(directory.as_os_str()))?;
        link.SetArguments(&HSTRING::from(ARG))?;
        file.Save(&HSTRING::from(temp.as_os_str()), true)?;
    }
    drop(file);
    drop(link);
    temp.persist_noclobber(&path)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_removes_only_our_own_shortcut_in_a_test_folder() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("Startup");
        let exe = std::env::current_exe()?;
        assert!(!update(&dir, &exe, None)?);
        assert!(!dir.exists());
        assert!(update(&dir, &exe, Some(true))?);
        assert!(update(&dir, &exe, None)?);
        assert!(update(&dir, &tmp.path().join("other.exe"), Some(false)).is_err());
        assert!(update(&dir, &exe, None)?);
        assert!(!update(&dir, &exe, Some(false))?);
        assert!(!dir.join(NAME).exists());
        fs::write(dir.join(NAME), b"unrelated")?;
        assert!(update(&dir, &exe, Some(true)).is_err());
        assert_eq!(fs::read(dir.join(NAME))?, b"unrelated");
        Ok(())
    }
}
