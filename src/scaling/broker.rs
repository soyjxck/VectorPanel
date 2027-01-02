//! Administrator side of a protected DSR change. All inputs are revalidated
//! before showing the final, default-No prompt, and again after consent.
//! This module never executes a script or stages an external executable.
use super::{
    access::{nonce, wide},
    change::{Change, SERVICE},
    format::State,
    registry, verify_target,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Write},
    os::windows::{fs::MetadataExt, io::FromRawHandle},
    path::{Component, Path, PathBuf, Prefix},
    ptr::null_mut,
    thread,
    time::{Duration, Instant},
};
use windows_service::{
    service::{
        Service, ServiceAccess, ServiceErrorControl, ServiceExitCode, ServiceInfo,
        ServiceStartType, ServiceState, ServiceType,
    },
    service_manager::{ServiceManager, ServiceManagerAccess},
};
use windows_sys::Win32::{
    Foundation::{ERROR_SERVICE_EXISTS, GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree},
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{
        CREATE_NEW, CreateDirectoryW, CreateFileW, FILE_ATTRIBUTE_NORMAL,
        FILE_ATTRIBUTE_REPARSE_POINT, GetDriveTypeW,
    },
    System::WindowsProgramming::DRIVE_FIXED,
    UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO, MessageBoxW,
    },
};

const WRITER: &[u8] = include_bytes!(env!("VECTOR_PANEL_WRITER"));
const STAGE: &str = "VectorPanel-DSR-";
const WORKER: &str = "vector-panel-dsr-writer.exe";
// Owner is Administrators. The temporary folder and the worker are both
// created private, with no inheritance from the staging path.
const ADMINISTRATORS: &str = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)";

fn details(state: &State) -> String {
    let mut choices = state
        .factors()
        .iter()
        .map(|f| {
            format!(
                "{:.2}× {}",
                f.multiplier,
                if f.dl { "DLDSR" } else { "DSR" }
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    if choices.is_empty() {
        choices = "Off".to_owned();
    }
    format!("{choices}  ·  {}% smoothness", state.smoothness())
}

fn check(before: &State, after: &State) -> Result<String> {
    let display = verify_target(before, Some(after))?;
    ensure!(
        registry::read(before.edid(), &before.driver)? == *before,
        "NVIDIA scaling changed since this snapshot. Refresh and review the new settings."
    );
    Ok(display)
}

pub(super) fn review_and_apply(before: &State, after: &State) -> Result<()> {
    let change = Change::new(before, after)?;
    let args = change.service_args()?;
    let display = check(before, after)?;
    let prompt = wide(format!(
        "Allow one DSR change as SYSTEM?\n\n{display}  ·  NVIDIA {}\n\nCurrent\n{}\n\nProposed\n{}\n\n\
        VectorPanel will run a temporary Windows service to update this monitor’s NVIDIA scaling settings. \
        You may need to power the display off and on or restart Windows.",
        before.driver,
        details(before),
        details(after)
    ));
    // Only live device metadata and the parsed, bounded settings are shown.
    // The UI cannot set or remember an affirmative answer to this dialog.
    let answer = unsafe {
        MessageBoxW(
            null_mut(),
            prompt.as_ptr(),
            windows_sys::w!("VectorPanel · Confirm driver change"),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING | MB_SETFOREGROUND,
        )
    };
    ensure!(
        answer == IDYES,
        "Change cancelled. No driver settings were written."
    );
    ensure!(
        check(before, after)? == display,
        "The display changed. Refresh before applying."
    );
    let staged = Staged::create()?;
    let applied = run_once(&staged.exe, &args);
    let cleanup = staged.cleanup();
    if let Err(cleanup_error) = cleanup {
        let status = match applied {
            Ok(()) => "Settings may have been saved. Refresh to check.".to_owned(),
            Err(e) => format!("{e:#}"),
        };
        bail!("{status} The temporary DSR helper could not be removed. {cleanup_error:#}");
    }
    applied?;
    ensure!(
        registry::read(before.edid(), &before.driver).context(
            "The service reported success but readback failed. Refresh to check the settings."
        )? == *after,
        "The driver settings differ from the reviewed change. Refresh before continuing."
    );
    Ok(())
}

// Use the machine's protected 64-bit Program Files location. Do not trust
// environment variables, the portable application's directory or temp paths.
fn program_files() -> Result<PathBuf> {
    let key = windows_registry::LOCAL_MACHINE.open(r"SOFTWARE\Microsoft\Windows\CurrentVersion")?;
    let path = PathBuf::from(key.get_string("ProgramFilesDir")?);
    let mut parts = path.components();
    ensure!(
        matches!(parts.next(),Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
            && matches!(parts.next(), Some(Component::RootDir))
            && parts.clone().next().is_some()
            && parts.all(|p| matches!(p, Component::Normal(_)))
            && !path.to_string_lossy().contains(['%', '"']),
        "Invalid Program Files location"
    );
    let root = path.ancestors().last().context("Missing system drive")?;
    ensure!(
        unsafe { GetDriveTypeW(wide(root).as_ptr()) } == DRIVE_FIXED,
        "Program Files must be on a local fixed disk"
    );
    for part in path.ancestors() {
        ensure!(
            part.symlink_metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Refusing a redirected Program Files location"
        );
    }
    Ok(path)
}

pub(super) struct PrivateAccess(SECURITY_ATTRIBUTES);
impl PrivateAccess {
    pub fn new(descriptor: &str) -> Result<Self> {
        let text = wide(descriptor);
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        // SAFETY: the text is NUL-terminated and Windows allocates the result.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                text.as_ptr(),
                SDDL_REVISION_1,
                &mut attrs.lpSecurityDescriptor,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error()).context("Cannot protect the DSR request");
        }
        Ok(Self(attrs))
    }

    pub fn attributes(&self) -> *const SECURITY_ATTRIBUTES {
        &self.0
    }

    #[cfg(test)]
    pub fn descriptor(&self) -> windows_sys::Win32::Security::PSECURITY_DESCRIPTOR {
        self.0.lpSecurityDescriptor
    }
}
impl Drop for PrivateAccess {
    fn drop(&mut self) {
        // SAFETY: LocalAlloc memory returned by the descriptor converter.
        unsafe {
            LocalFree(self.0.lpSecurityDescriptor);
        }
    }
}

/// Accept only a folder that Staged::create makes.
fn is_stage(root: &Path, dir: &Path) -> bool {
    dir.parent() == Some(root)
        && dir
            .file_name()
            .and_then(OsStr::to_str)
            .and_then(|name| name.strip_prefix(STAGE))
            .is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The folder of our worker, if this is the command line of our own service.
fn service_stage(root: &Path, command: &Path) -> Option<PathBuf> {
    let text = command.to_str()?;
    let exe = Path::new(
        text.strip_prefix('"')
            .and_then(|text| text.strip_suffix('"'))
            .unwrap_or(text),
    );
    let dir = exe.parent()?;
    (exe.file_name() == Some(OsStr::new(WORKER)) && is_stage(root, dir)).then(|| dir.to_owned())
}

// Best effort. Never delete recursively.
fn remove_stage(dir: &Path) {
    let _ = fs::remove_file(dir.join(WORKER));
    let _ = fs::remove_dir(dir);
}

/// Remove folders left by an interrupted helper. Another user's helper may be
/// at work right now, so leave recent ones alone.
fn sweep(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if is_stage(root, &path)
            && entry.metadata().is_ok_and(|data| {
                data.is_dir()
                    && data
                        .modified()
                        .ok()
                        .and_then(|time| time.elapsed().ok())
                        .is_some_and(|age| age > Duration::from_secs(3600))
            })
        {
            remove_stage(&path);
        }
    }
}

struct Staged {
    cleaned: bool,
    dir: PathBuf,
    exe: PathBuf,
}
impl Staged {
    fn create() -> Result<Self> {
        let root = program_files()?;
        sweep(&root);
        let dir = root.join(format!("{STAGE}{}", nonce()?));
        let exe = dir.join(WORKER);
        let private = PrivateAccess::new(ADMINISTRATORS)?;
        // Never reuse a pre-existing folder, executable or service.
        if unsafe { CreateDirectoryW(wide(&dir).as_ptr(), &private.0) } == 0 {
            return Err(io::Error::last_os_error())
                .context("Could not create a private DSR folder");
        }
        let raw = unsafe {
            CreateFileW(
                wide(&exe).as_ptr(),
                GENERIC_WRITE,
                0,
                &private.0,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            let error = io::Error::last_os_error();
            let _ = fs::remove_dir(&dir);
            return Err(error).context("Could not stage the DSR helper");
        }
        let stage = Self {
            dir,
            exe,
            cleaned: false,
        };
        // SAFETY: the handle came from a successful CREATE_NEW and has one owner.
        let mut file = unsafe { File::from_raw_handle(raw) };
        file.write_all(WRITER)?;
        file.sync_all()?;
        drop(file);
        ensure!(
            fs::read(&stage.exe)? == WRITER,
            "The staged DSR helper failed verification"
        );
        Ok(stage)
    }

    fn cleanup(mut self) -> Result<()> {
        // The process can take a moment to exit after reporting Stopped.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match fs::remove_file(&self.exe) {
                Ok(()) => break,
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(80)),
                Err(e) => return Err(e).context("Could not remove the DSR executable"),
            }
        }
        fs::remove_dir(&self.dir).context("Could not remove the temporary DSR folder")?;
        self.cleaned = true;
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.cleaned {
            remove_stage(&self.dir);
        }
    }
}

/// Delete the entry of a helper that ended before it could. Never start it.
fn remove_leftover(scm: &ServiceManager) -> Result<()> {
    let service = scm.open_service(
        SERVICE,
        ServiceAccess::QUERY_STATUS | ServiceAccess::QUERY_CONFIG | ServiceAccess::DELETE,
    )?;
    let stage = service_stage(&program_files()?, &service.query_config()?.executable_path)
        .context("The existing service does not belong to VectorPanel.")?;
    ensure!(
        service.query_status()?.current_state == ServiceState::Stopped,
        "The existing service is still running."
    );
    service.delete()?;
    // Windows removes the entry when its last handle closes.
    drop(service);
    remove_stage(&stage);
    Ok(())
}

fn run_once(exe: &Path, args: &[String]) -> Result<()> {
    let scm = ServiceManager::local_computer(
        None::<&str>,
        ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
    )?;
    let info = ServiceInfo {
        name: SERVICE.into(),
        display_name: "VectorPanel · One-time NVIDIA DSR change".into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::OnDemand,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe.to_owned(),
        launch_arguments: vec![],
        dependencies: vec![],
        account_name: None, // LocalSystem
        account_password: None,
    };
    let create = || {
        scm.create_service(
            &info,
            ServiceAccess::START | ServiceAccess::QUERY_STATUS | ServiceAccess::DELETE,
        )
    };
    let service = match create() {
        Err(windows_service::Error::Winapi(e))
            if e.raw_os_error() == Some(ERROR_SERVICE_EXISTS as i32) =>
        {
            remove_leftover(&scm).and_then(|()| Ok(create()?))
        }
        result => result.map_err(Into::into),
    }
    .with_context(|| {
        format!(
            "Could not create the one-time DSR service. No settings were written. If an \
             interrupted change left {SERVICE} behind, restart Windows or run \
             \"sc.exe delete {SERVICE}\" in an administrator terminal, then try again."
        )
    })?;
    // SCM forwards the bounded pieces of one change directly to ServiceMain.
    // Mark for deletion immediately, even when StartService failed. Closing
    // the last handle after the worker stops completes removal.
    let started = service.start(args);
    let deletion = service.delete();
    let result = match started {
        Ok(()) => wait_for_stop(&service),
        Err(e) => Err(e).context("Windows could not start the one-time DSR service"),
    };
    if deletion.is_err()
        && let Err(e) = service.delete()
    {
        bail!(
            "Windows could not remove the temporary {SERVICE} service. Check its status and refresh driver settings. {e}"
        );
    }
    result
}

fn wait_for_stop(service: &Service) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let status = service
            .query_status()
            .context("Cannot verify the DSR service status. Refresh settings.")?;
        if status.current_state == ServiceState::Stopped {
            return match status.exit_code {
                ServiceExitCode::NO_ERROR => Ok(()),
                ServiceExitCode::ServiceSpecific(1) => {
                    bail!("The DSR service did not run as SYSTEM.")
                }
                ServiceExitCode::ServiceSpecific(2) => {
                    bail!("The DSR service rejected this change.")
                }
                ServiceExitCode::ServiceSpecific(3) => bail!(
                    "The DSR transaction or verification failed. Refresh to check the settings before retrying."
                ),
                error => bail!(
                    "DSR service stopped unexpectedly ({error:?}). Refresh to check the settings."
                ),
            };
        }
        ensure!(
            Instant::now() < deadline,
            "The DSR service is still busy. Refresh to verify the settings before trying again."
        );
        thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compiled_service_is_embedded_and_security_descriptor_parses() -> Result<()> {
        assert!(WRITER.starts_with(b"MZ"));
        let _descriptor = PrivateAccess::new(ADMINISTRATORS)?;
        Ok(())
    }

    #[test]
    fn only_our_own_leftovers_are_recognised() {
        let root = Path::new(r"C:\Program Files");
        let id = "0123456789abcdef0123456789abcdef";
        let stage = format!(r"C:\Program Files\VectorPanel-DSR-{id}");
        let exe = format!(r"{stage}\vector-panel-dsr-writer.exe");
        for command in [exe.clone(), format!("\"{exe}\"")] {
            assert_eq!(
                service_stage(root, Path::new(&command)),
                Some(PathBuf::from(&stage))
            );
        }
        for other in [
            format!("\"{exe}\" --argument"),
            format!(r"{stage}\other.exe"),
            format!(
                r"C:\Program Files\VectorPanel-DSR-{}\vector-panel-dsr-writer.exe",
                &id[1..]
            ),
            format!(r"C:\Temp\VectorPanel-DSR-{id}\vector-panel-dsr-writer.exe"),
            format!(r"C:\Program Files\Other\VectorPanel-DSR-{id}\vector-panel-dsr-writer.exe"),
            format!(r"{stage}\..\vector-panel-dsr-writer.exe"),
            String::new(),
        ] {
            assert_eq!(service_stage(root, Path::new(&other)), None, "{other}");
        }
    }

    #[test]
    fn sweeping_keeps_recent_and_unrelated_folders() -> Result<()> {
        let root = tempfile::tempdir()?;
        let old = root.path().join(format!("{STAGE}{}", "a".repeat(32)));
        let recent = root.path().join(format!("{STAGE}{}", "b".repeat(32)));
        let other = root.path().join("VectorPanel-DSR-notes");
        for dir in [&old, &recent, &other] {
            fs::create_dir(dir)?;
            fs::write(dir.join(WORKER), b"MZ")?;
        }
        for dir in [&old, &other] {
            use std::os::windows::fs::OpenOptionsExt;
            const DIRECTORY: u32 = 0x0200_0000;
            fs::OpenOptions::new()
                .write(true)
                .custom_flags(DIRECTORY)
                .open(dir)?
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(7200))?;
        }
        sweep(root.path());
        assert!(!old.exists() && recent.exists() && other.exists());
        Ok(())
    }
    #[test]
    #[ignore = "Read-only check of the local staging root. Never creates files."]
    fn protected_staging_location() -> Result<()> {
        assert!(program_files()?.is_dir());
        Ok(())
    }
}
