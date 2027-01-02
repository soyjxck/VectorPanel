//! Windows Explorer, always from the Windows folder. A bare name would run a
//! file called explorer.exe next to the app first.
use anyhow::{Context, Result, ensure};
use std::{
    path::{Path, PathBuf},
    process::Command,
};
use windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW;

fn executable() -> Result<PathBuf> {
    let mut dir = [0u16; 32768];
    // SAFETY: dir is a writable buffer sized in UTF-16 characters.
    let len = unsafe { GetWindowsDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
    ensure!((1..dir.len()).contains(&len), "Cannot locate Explorer.");
    Ok(PathBuf::from(String::from_utf16(&dir[..len])?).join("explorer.exe"))
}

/// Open a folder.
pub fn open(folder: &Path) -> Result<()> {
    Command::new(executable()?)
        .arg(folder)
        .spawn()
        .context("Could not open the folder")?;
    Ok(())
}

/// Open the folder that holds a file, with the file selected.
pub fn reveal(file: &Path) -> Result<()> {
    Command::new(executable()?)
        .arg("/select,")
        .arg(file)
        .spawn()
        .context("Could not show the file")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn explorer_comes_from_the_windows_folder() {
        let path = super::executable().unwrap();
        assert!(path.is_absolute() && path.is_file());
    }
}
