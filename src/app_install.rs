//! Portable updates are staged next to the installed executable. The already
//! verified new executable is its own one-shot helper. It never elevates,
//! accepts a destination path, starts a shell, or requests a system restart.
use anyhow::{Context, Result, bail, ensure};
use semver::Version;
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Cursor, Read, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::{self, Command},
    ptr::{null, null_mut},
    thread,
    time::Duration,
};
use tempfile::TempDir;
use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0},
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_READ, GetFileVersionInfoSizeW,
        GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    },
    System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, OpenEventW, OpenProcess,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
        SetEvent, WaitForMultipleObjects, WaitForSingleObject,
    },
    UI::{
        Shell::IsUserAnAdmin,
        WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW},
    },
};
use zip::ZipArchive;

const FINISH: &str = "--finish-vectorpanel-update";
pub const SHOW_UPDATES: &str = "--show-updates";
const PREFIX: &str = ".vectorpanel-update-";
const EXE: &str = "vector-panel.exe";
// The executable is committed last so a failed document replacement
// never leaves the portable app without a working executable.
const FILES: [&str; 5] = [
    "README.md",
    "LICENSE",
    "THIRD_PARTY.md",
    "THIRD_PARTY_NOTICES.html",
    EXE,
];
const MAX_TOTAL: u64 = 128 * 1024 * 1024;

#[derive(Debug)]
pub struct Prepared {
    stage: Option<TempDir>,
    fingerprint: String,
    version: String,
}

fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

fn check_user() -> Result<()> {
    ensure!(
        !cfg!(feature = "ui-smoke-test"),
        "App installation is disabled in UI tests"
    );
    // SAFETY: IsUserAnAdmin checks the caller's effective token.
    ensure!(
        unsafe { IsUserAnAdmin() } == 0,
        "Restart VectorPanel as a standard user before updating"
    );
    Ok(())
}

fn check_path(path: &Path, directory: bool) -> Result<()> {
    let info = fs::symlink_metadata(path).with_context(|| {
        format!(
            "Could not find {}. Extract the full VectorPanel package first.",
            path.display()
        )
    })?;
    ensure!(
        info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && if directory {
                info.is_dir()
            } else {
                info.is_file()
            },
        "Expected a regular VectorPanel {} at {}",
        if directory { "folder" } else { "file" },
        path.display()
    );
    Ok(())
}

fn root(exe: &Path) -> Result<&Path> {
    ensure!(
        exe.file_name() == Some(OsStr::new(EXE)),
        "Run the original vector-panel.exe from its extracted folder to update"
    );
    let dir = exe.parent().context("Missing installation folder")?;
    check_path(dir, true)?;
    Ok(dir)
}

fn executable_version(path: &Path) -> Result<Version> {
    let name = wide(path);
    // SAFETY: the version buffer is allocated for the exact reported size.
    // The returned root block belongs to that buffer and is copied while valid.
    unsafe {
        let size = GetFileVersionInfoSizeW(name.as_ptr(), null_mut());
        ensure!(
            (1..=1024 * 1024).contains(&size),
            "Missing app version information"
        );
        let mut data = vec![0u8; size as usize];
        ensure!(
            GetFileVersionInfoW(name.as_ptr(), 0, size, data.as_mut_ptr().cast()) != 0,
            "Unreadable app version"
        );
        let mut block = null_mut();
        let mut len = 0;
        ensure!(
            VerQueryValueW(
                data.as_ptr().cast(),
                windows_sys::w!("\\"),
                &mut block,
                &mut len
            ) != 0
                && !block.is_null()
                && len as usize >= size_of::<VS_FIXEDFILEINFO>(),
            "Missing app version block"
        );
        let info = block.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        let (ms, ls) = (info.dwProductVersionMS, info.dwProductVersionLS);
        ensure!(
            info.dwSignature == 0xFEEF04BD && ls & 0xffff == 0,
            "Invalid app version block"
        );
        Ok(Version::new(
            (ms >> 16).into(),
            (ms & 0xffff).into(),
            (ls >> 16).into(),
        ))
    }
}

fn unpack(data: &[u8], dir: &Path, hash: &mut Sha256) -> Result<()> {
    // The packaging tool emits a plain, single-disk ZIP without a comment.
    // Validate the declared count too, since ZIP readers can coalesce duplicate names.
    let footer = data
        .last_chunk::<22>()
        .context("Incomplete VectorPanel archive")?;
    ensure!(
        &footer[..12] == b"PK\x05\x06\0\0\0\0\x05\0\x05\0" && footer[20..] == [0, 0],
        "Unexpected VectorPanel archive layout"
    );
    let mut zip = ZipArchive::new(Cursor::new(data))?;
    ensure!(zip.len() == FILES.len(), "Unexpected file count in update");
    let mut remaining = MAX_TOTAL;
    for name in FILES {
        let mut entry = zip
            .by_name(name)
            .with_context(|| format!("Missing {name} in update"))?;
        let size = entry.size();
        ensure!(
            entry.name_raw() == name.as_bytes()
                && entry.is_file()
                && !entry.is_symlink()
                && !entry.encrypted()
                && size > 0
                && size <= remaining,
            "Invalid update entry for {name}"
        );
        let mut output = File::create_new(dir.join(name))?;
        // Bind the handoff to the verified ZIP bytes themselves, rather than
        // trusting a later read of temporary files. Bound actual output too.
        hash.update(size.to_le_bytes());
        let mut buf = [0; 32 * 1024];
        let mut copied = 0;
        loop {
            let n = entry.read(&mut buf)?;
            if n == 0 {
                break;
            }
            copied += n as u64;
            ensure!(copied <= size, "Oversized update entry for {name}");
            hash.update(&buf[..n]);
            output.write_all(&buf[..n])?;
        }
        ensure!(copied == size, "Incomplete update entry for {name}");
        output.sync_all()?;
        remaining -= copied;
    }
    Ok(())
}

// Include existing files to detect another installation or local changes
// while the download confirmation is visible. Never replace unrelated docs
// in e.g. the Downloads folder or a source checkout.
fn hash_folder(folder: &Path, result: &mut Sha256) -> Result<()> {
    check_path(folder, true)?;
    for name in FILES {
        let path = folder.join(name);
        check_path(&path, false)?;
        let mut file = File::open(&path)?;
        let info = file.metadata()?;
        ensure!(
            !info.permissions().readonly(),
            "{name} is read-only. Use a writable portable folder."
        );
        let len = info.len();
        ensure!((1..=MAX_TOTAL).contains(&len), "Unexpected size for {name}");
        let mut header = [0u8; 512];
        let n = header.len().min(len as usize);
        file.read_exact(&mut header[..n])?;
        let bytes = &header[..n];
        let matches = match name {
            "README.md" => bytes.starts_with(b"# VectorPanel"),
            "LICENSE" => {
                bytes.starts_with(b"MIT License") && bytes.windows(12).any(|w| w == b"VectorPanel ")
            }
            "THIRD_PARTY.md" => {
                bytes.starts_with(b"# Third-party software")
                    && bytes.windows(11).any(|w| w == b"VectorPanel")
            }
            "THIRD_PARTY_NOTICES.html" => bytes
                .windows(31)
                .any(|w| w == b"VectorPanel third-party notices"),
            _ => bytes.starts_with(b"MZ"),
        };
        ensure!(
            matches,
            "Unrecognized {name}. Use a dedicated extracted VectorPanel folder."
        );
        result.update(len.to_le_bytes());
        result.update(bytes);
        let copied = io::copy(&mut file.take(len), result)?;
        ensure!(
            copied + n as u64 == len,
            "File changed while reading {name}"
        );
    }
    Ok(())
}

fn fingerprint(dir: &Path, stage: &Path) -> Result<String> {
    ensure!(
        fs::read_dir(stage)?.count() == FILES.len(),
        "Unexpected files in the update folder"
    );
    let mut result = Sha256::new();
    hash_folder(dir, &mut result)?;
    hash_folder(stage, &mut result)?;
    Ok(format!("{:x}", result.finalize()))
}

#[cfg(test)]
pub(super) fn validate_local_package(update: &crate::app_release::VerifiedUpdate) -> Result<()> {
    let dir = TempDir::new_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))?;
    let mut expected = Sha256::new();
    unpack(update.bytes(), dir.path(), &mut expected)?;
    ensure!(executable_version(&dir.path().join(EXE))? == Version::parse(update.version())?);
    let mut on_disk = Sha256::new();
    hash_folder(dir.path(), &mut on_disk)?;
    ensure!(expected.finalize() == on_disk.finalize());
    Ok(())
}

/// Only authenticated archives can enter the staging path.
pub fn prepare(update: &crate::app_release::VerifiedUpdate) -> Result<Prepared> {
    check_user()?;
    let version = update.version();
    let wanted = Version::parse(version)?;
    ensure!(
        wanted.pre.is_empty()
            && wanted.build.is_empty()
            && wanted > Version::parse(env!("CARGO_PKG_VERSION"))?,
        "Expected a newer stable VectorPanel release"
    );
    let app = env::current_exe()?;
    let dir = root(&app)?;
    let stage = tempfile::Builder::new()
        .prefix(PREFIX)
        .rand_bytes(20)
        .tempdir_in(dir)
        .context("Extract VectorPanel to a folder you can write to before updating")?;
    let mut expected = Sha256::new();
    hash_folder(dir, &mut expected)?;
    unpack(update.bytes(), stage.path(), &mut expected)?;
    ensure!(
        executable_version(&stage.path().join(EXE))? == wanted,
        "App version differs from the selected release"
    );
    let fingerprint = fingerprint(dir, stage.path())?;
    ensure!(
        format!("{:x}", expected.finalize()) == fingerprint,
        "Update changed while extracting"
    );
    Ok(Prepared {
        stage: Some(stage),
        fingerprint,
        version: version.to_owned(),
    })
}

fn event_name(path: &Path) -> Result<Vec<u16>> {
    let name = path
        .file_name()
        .and_then(OsStr::to_str)
        .context("Missing update folder")?;
    let nonce = name
        .strip_prefix(PREFIX)
        .context("Unexpected update folder")?;
    ensure!(
        nonce.len() == 20 && nonce.bytes().all(|c| c.is_ascii_alphanumeric()),
        "Invalid update folder"
    );
    Ok(wide(format!(r"Local\VectorPanel.Update.{nonce}")))
}

fn own(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the Win32 create/open calls used here return owned handles on success.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

impl Prepared {
    /// Only return success once the helper has validated this installation
    /// and acquired a wait handle for the running app.
    pub fn launch(&mut self) -> Result<()> {
        check_user()?;
        let current = env::current_exe()?;
        let dir = root(&current)?;
        let stage = self
            .stage
            .as_ref()
            .context("Update already started")?
            .path();
        ensure!(stage.parent() == Some(dir), "Installation folder changed");
        let exe = stage.join(EXE);
        // Deny replacement of the verified helper between recheck and CreateProcess.
        let _guard = File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&exe)?;
        ensure!(
            fingerprint(dir, stage)? == self.fingerprint,
            "The downloaded update or installation has changed"
        );
        let name = event_name(stage)?;
        // SAFETY: names are NUL terminated and the handles stay open until the wait completes.
        let event = own(unsafe { CreateEventW(null(), 1, 0, name.as_ptr()) })?;
        ensure!(
            unsafe { GetLastError() } != ERROR_ALREADY_EXISTS,
            "This update is already running"
        );
        let mut child = Command::new(&exe)
            .current_dir(dir)
            .arg(FINISH)
            .arg(process::id().to_string())
            .arg(&self.version)
            .arg(&self.fingerprint)
            .spawn()
            .context("Cannot start the new VectorPanel build")?;
        let handles = [event.as_raw_handle(), child.as_raw_handle()];
        if unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, 10000) } != WAIT_OBJECT_0 {
            let _ = child.kill();
            let _ = child.wait();
            bail!("The update helper could not start. The current version is unchanged.");
        }
        let _ = self.stage.take().unwrap().keep();
        Ok(())
    }
}

fn watch_parent(pid: u32, path: &Path) -> Result<OwnedHandle> {
    // SAFETY: the process handle is opened with only image-query and wait rights.
    let parent = own(unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    })?;
    let mut buf = vec![0u16; 32768];
    let mut n = buf.len() as u32;
    ensure!(
        unsafe { QueryFullProcessImageNameW(parent.as_raw_handle(), 0, buf.as_mut_ptr(), &mut n) }
            != 0,
        "Cannot identify the current app"
    );
    let image = PathBuf::from(OsString::from_wide(&buf[..n as usize]));
    ensure!(
        image.canonicalize()? == path.canonicalize()?,
        "The update has a different parent app"
    );
    Ok(parent)
}

// A scanner can still be closing an image handle immediately after process exit.
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..20 {
        match fs::rename(from, to) {
            Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33)) => {
                thread::sleep(Duration::from_millis(100))
            }
            result => return result,
        }
    }
    fs::rename(from, to)
}

fn install(dir: &Path, stage: &Path, launch: impl FnOnce() -> Result<()>) -> Result<()> {
    // Snapshot all managed files before replacing any of them. NTFS allows
    // a running image to be renamed, so the final move installs this helper
    // itself. Each destination is replaced with a same-volume rename.
    let old = TempDir::new_in(stage)?;
    for name in FILES {
        fs::copy(dir.join(name), old.path().join(name))?;
    }
    let mut moved = 0;
    let result = (|| -> Result<()> {
        for name in FILES {
            replace(&stage.join(name), &dir.join(name))
                .with_context(|| format!("Cannot replace {name}"))?;
            moved += 1;
        }
        launch()
    })();
    if let Err(err) = result {
        // Move the active helper back out of the way before restoring the old
        // executable. Leave the backups on disk if Windows blocks rollback.
        let mut failed = false;
        for name in FILES[..moved].iter().rev() {
            if replace(&dir.join(name), &stage.join(name)).is_err() {
                failed = true;
                continue;
            }
            if replace(&old.path().join(name), &dir.join(name)).is_err() {
                failed = true
            }
        }
        if failed {
            bail!(
                "{err:#}\nRecovery copies were kept in {}",
                old.keep().display()
            );
        }
        return Err(err).context("Previous version preserved");
    }
    Ok(())
}

fn start(dir: &Path) -> Result<()> {
    Command::new(dir.join(EXE))
        .current_dir(dir)
        .arg(SHOW_UPDATES)
        .spawn()
        .context("Could not open VectorPanel")?;
    Ok(())
}

fn finish(pid: u32, version: &str, digest: &str) -> Result<()> {
    check_user()?;
    ensure!(
        version == env!("CARGO_PKG_VERSION")
            && digest.len() == 64
            && digest.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid VectorPanel update request"
    );
    let helper = env::current_exe()?;
    let stage = root(&helper)?;
    let dir = stage.parent().context("Invalid installation folder")?;
    let name = event_name(stage)?;
    // SAFETY: this event must have been created by the running app.
    let ready = own(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) })?;
    let current = dir.join(EXE);
    let parent = watch_parent(pid, &current)?;
    ensure!(
        executable_version(&current)? < Version::parse(version)?
            && fingerprint(dir, stage)? == digest,
        "Unexpected VectorPanel installation"
    );
    // SAFETY: both handles are valid for the entire operation. Never touch
    // the running installation when the parent refuses or times out on close.
    ensure!(
        unsafe { SetEvent(ready.as_raw_handle()) } != 0,
        "Update cancelled"
    );
    ensure!(
        unsafe { WaitForSingleObject(parent.as_raw_handle(), 60_000) } == WAIT_OBJECT_0,
        "The previous app is still running"
    );
    drop(parent);
    let result = (|| -> Result<()> {
        ensure!(
            fingerprint(dir, stage)? == digest,
            "Installation changed while closing the app"
        );
        install(dir, stage, || start(dir))
    })();
    if let Err(err) = result {
        // Reopen only a restored old installation; never run a file changed
        // by another process while waiting for the original app to close.
        let restored =
            fingerprint(dir, stage).is_ok_and(|value| value == digest) && start(dir).is_ok();
        let action = if restored {
            "The previous app was reopened."
        } else {
            "Check your portable app folder before continuing."
        };
        let msg = wide(format!(
            "{err:#}\n{action}\nThe temporary files are in {}",
            stage.display()
        ));
        // SAFETY: both strings are NUL-terminated and live through MessageBoxW.
        unsafe {
            MessageBoxW(
                null_mut(),
                msg.as_ptr(),
                windows_sys::w!("VectorPanel update failed"),
                MB_OK | MB_ICONERROR,
            );
        }
        return Err(err);
    }
    let _ = fs::remove_dir(stage);
    Ok(())
}

pub fn handle_command() -> Option<i32> {
    let mut args = env::args_os().skip(1);
    if args.next()? != FINISH {
        return None;
    }
    let (Some(pid), Some(version), Some(hash), None) =
        (args.next(), args.next(), args.next(), args.next())
    else {
        return Some(2);
    };
    let Some(pid) = pid.to_str().and_then(|v| v.parse::<u32>().ok()) else {
        return Some(2);
    };
    let (Some(version), Some(hash)) = (version.to_str(), hash.to_str()) else {
        return Some(2);
    };
    Some(if finish(pid, version, hash).is_ok() {
        0
    } else {
        1
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::{ZipWriter, write::SimpleFileOptions};

    fn package(names: &[&str]) -> Result<Vec<u8>> {
        let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
        for name in names {
            archive.start_file(*name, SimpleFileOptions::default())?;
            archive.write_all(b"payload")?;
        }
        Ok(archive.finish()?.into_inner())
    }

    #[test]
    fn accepts_only_the_portable_release_layout() -> Result<()> {
        let valid = TempDir::new()?;
        unpack(&package(&FILES)?, valid.path(), &mut Sha256::new())?;
        for invalid in [
            "../LICENSE",
            "license",
            "license.dll",
            "C:\\LICENSE",
            "one/other",
            "README.txt",
        ] {
            let mut names = FILES;
            names[1] = invalid;
            let dir = TempDir::new()?;
            assert!(unpack(&package(&names)?, dir.path(), &mut Sha256::new()).is_err());
        }
        assert!(
            unpack(
                &package(&FILES[..4])?,
                TempDir::new()?.path(),
                &mut Sha256::new()
            )
            .is_err()
        );
        assert!(unpack(&[1; 36], TempDir::new()?.path(), &mut Sha256::new()).is_err());
        assert!(executable_version(&valid.path().join(EXE)).is_err());
        Ok(())
    }

    #[test]
    fn rejects_unrelated_files_and_changed_packages() -> Result<()> {
        let (dir, stage) = fixture()?;
        assert!(fingerprint(dir.path(), stage.path()).is_err());
        let docs = [
            "# VectorPanel",
            "MIT License\nVectorPanel contributors",
            "# Third-party software\nVectorPanel",
            "<title>VectorPanel third-party notices</title>",
            "MZ executable",
        ];
        for folder in [dir.path(), stage.path()] {
            for (name, data) in FILES.into_iter().zip(docs) {
                fs::write(folder.join(name), data)?;
            }
        }
        let initial = fingerprint(dir.path(), stage.path())?;
        fs::write(stage.path().join(EXE), b"MZ changed")?;
        assert_ne!(fingerprint(dir.path(), stage.path())?, initial);
        fs::write(stage.path().join("extra.dll"), b"extra")?;
        assert!(fingerprint(dir.path(), stage.path()).is_err());
        Ok(())
    }

    fn fixture() -> Result<(TempDir, TempDir)> {
        let dir = TempDir::new()?;
        let stage = TempDir::new_in(dir.path())?;
        for name in FILES {
            fs::write(dir.path().join(name), b"old")?;
            fs::write(stage.path().join(name), b"new")?;
        }
        fs::write(dir.path().join("personal.txt"), b"mine")?;
        Ok((dir, stage))
    }

    #[test]
    fn replaces_only_app_files() -> Result<()> {
        let (dir, stage) = fixture()?;
        install(dir.path(), stage.path(), || Ok(()))?;
        for name in FILES {
            assert_eq!(fs::read(dir.path().join(name))?, b"new");
        }
        assert_eq!(fs::read(dir.path().join("personal.txt"))?, b"mine");
        assert!(fs::read_dir(stage.path())?.next().is_none());
        Ok(())
    }

    #[test]
    fn restores_every_file_on_move_or_relaunch_failure() -> Result<()> {
        for fail_early in [true, false] {
            let (dir, stage) = fixture()?;
            if fail_early {
                fs::remove_file(stage.path().join(FILES[3]))?;
            }
            assert!(install(dir.path(), stage.path(), || bail!("test startup failure")).is_err());
            for name in FILES {
                assert_eq!(fs::read(dir.path().join(name))?, b"old");
            }
            assert_eq!(fs::read(dir.path().join("personal.txt"))?, b"mine");
        }
        Ok(())
    }

    #[test]
    fn update_folder_is_private_and_specific() -> Result<()> {
        for name in [
            "vector-panel.exe",
            "..",
            ".vectorpanel-update-123",
            ".vectorpanel-update-::::::::::::::::::::",
        ] {
            assert!(event_name(Path::new(name)).is_err());
        }
        let dir = tempfile::Builder::new()
            .prefix(PREFIX)
            .rand_bytes(20)
            .tempdir()?;
        event_name(dir.path())?;
        Ok(())
    }
}
