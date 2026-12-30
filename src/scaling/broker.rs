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
    Foundation::{GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree},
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

struct PrivateAccess(SECURITY_ATTRIBUTES);
impl PrivateAccess {
    fn new() -> Result<Self> {
        let mut attrs = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            ..Default::default()
        };
        // Owner is Administrators. The temporary folder and the worker are
        // both created private, with no inheritance from the staging path.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                windows_sys::w!("O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)"),
                SDDL_REVISION_1,
                &mut attrs.lpSecurityDescriptor,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error()).context("Cannot protect the DSR helper");
        }
        Ok(Self(attrs))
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

struct Staged {
    cleaned: bool,
    dir: PathBuf,
    exe: PathBuf,
}
impl Staged {
    fn create() -> Result<Self> {
        let dir = program_files()?.join(format!("VectorPanel-DSR-{}", nonce()?));
        let exe = dir.join("vector-panel-dsr-writer.exe");
        let private = PrivateAccess::new()?;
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
        // Best effort also on early failure. Never delete recursively.
        if !self.cleaned {
            let _ = fs::remove_file(&self.exe);
            let _ = fs::remove_dir(&self.dir);
        }
    }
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
    let service = scm
        .create_service(
            &info,
            ServiceAccess::START | ServiceAccess::QUERY_STATUS | ServiceAccess::DELETE,
        )
        .context(
            "Could not create the one-time DSR service. No existing service will be reused.",
        )?;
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
        let _descriptor = PrivateAccess::new()?;
        Ok(())
    }
    #[test]
    #[ignore = "Read-only check of the local staging root. Never creates files."]
    fn protected_staging_location() -> Result<()> {
        assert!(program_files()?.is_dir());
        Ok(())
    }
}
