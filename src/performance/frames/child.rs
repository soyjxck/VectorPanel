//! The user chooses the console executable for this run. Keep the file and
//! its parent open through verification and launch, never resolve it via PATH.
use super::trace::Session;
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
        process::CommandExt,
    },
    path::Path,
    process::{Child, ChildStderr, ChildStdout, Command, Stdio},
    ptr::null,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ, FILE_SHARE_WRITE,
};
use windows_sys::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        Threading::{CREATE_NO_WINDOW, WaitForSingleObject},
    },
};

pub(super) const BINARY: &str = "PresentMon-2.5.1-x64.exe";
// RustBurner ThirdParty manifest, Intel PresentMon console 2.5.1 x64.
const SHA256: &str = "9bec3083069f58f911e6a512f4806db51a27bd096103087bc1d05ef54c80a191";

fn verify(mut reader: impl Read) -> Result<()> {
    let mut hash = Sha256::new();
    io::copy(&mut reader, &mut hash).context("Reading the PresentMon executable")?;
    ensure!(
        format!("{:x}", hash.finalize()) == SHA256,
        "SHA-256 mismatch. Select the original Intel PresentMon 2.5.1 x64 console executable."
    );
    Ok(())
}

fn open_component(path: &Path, directory: bool) -> Result<File> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .share_mode(if directory {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        } else {
            FILE_SHARE_READ
        })
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    let file = options
        .open(path)
        .with_context(|| format!("Opening {}", path.display()))?;
    let meta = file.metadata()?;
    ensure!(
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && (if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            }),
        "Unexpected file type or redirect in PresentMon path at {}",
        path.display()
    );
    Ok(file)
}

fn verified(path: &Path) -> Result<(File, File)> {
    ensure!(
        path.is_absolute()
            && path
                .file_name()
                .is_some_and(|f| f.eq_ignore_ascii_case(BINARY)),
        "Select the original {BINARY} console executable."
    );
    let directory = open_component(path.parent().context("Missing PresentMon directory")?, true)?;
    let file = open_component(path, false)?;
    ensure!(
        file.metadata()?.len() <= 32 * 1024 * 1024,
        "PresentMon executable is too large"
    );
    verify(&file)?;
    Ok((directory, file))
}

fn command(path: &Path, session: &str, pid: u32) -> Result<Command> {
    let mut cmd = Command::new(path);
    cmd.current_dir(path.parent().context("Missing PresentMon directory")?)
        .args([
            "--process_id",
            &pid.to_string(),
            "--terminate_on_proc_exit",
            "--session_name",
            session,
            "--output_stdout",
            // 2.5.1 ignores frame types with --v1_metrics. Its default CSV
            // includes both FrameType (when requested) and MsBetweenPresents.
            "--track_frame_type",
            "--no_console_stats",
            "--no_track_input",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(cmd)
}

fn make_job() -> io::Result<OwnedHandle> {
    // SAFETY: null attributes and name create a private, non-inheritable job.
    let raw = unsafe { CreateJobObjectW(null(), null()) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: CreateJobObjectW returned a new handle closed by CloseHandle.
    let job = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: the type, pointer and size describe the same live structure.
    if unsafe {
        SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

/// Own the process, crash-containment job and exact trace together. A partial
/// startup (including failing to create a pipe reader) takes the same teardown
/// path as an explicit stop.
pub(super) struct Running {
    child: Child,
    job: Option<OwnedHandle>,
    session: Option<Session>,
}

impl Running {
    pub(super) fn start(path: &Path, pid: u32) -> Result<(Self, ChildStdout, ChildStderr)> {
        let _files = verified(path)?;
        let job = make_job().context("Creating the PresentMon job")?;
        let session = Session::reserve()?;
        let child = command(path, session.name(), pid)?
            .spawn()
            .context("Launching PresentMon")?;
        let job_handle = job.as_raw_handle();
        let mut running = Self {
            child,
            job: Some(job),
            session: Some(session),
        };
        // SAFETY: both handles are owned until shutdown and refer only to this
        // private job and the freshly launched capture child.
        if unsafe { AssignProcessToJobObject(job_handle, running.child.as_raw_handle()) } == 0 {
            let error = io::Error::last_os_error();
            // An immediate refusal can exit before assignment. Its redirected
            // diagnostics still explain the failure better than a job error.
            if !matches!(running.child.try_wait(), Ok(Some(_))) {
                return Err(error).context("Assigning PresentMon to the capture job");
            }
        }
        let out = running
            .child
            .stdout
            .take()
            .context("Opening PresentMon stdout")?;
        let err = running
            .child
            .stderr
            .take()
            .context("Opening PresentMon stderr")?;
        Ok((running, out, err))
    }

    pub(super) fn exited(&mut self) -> Result<bool> {
        Ok(self.child.try_wait()?.is_some())
    }

    pub(super) fn stop(&mut self) -> Result<()> {
        let Some(session) = self.session.take() else {
            return Ok(());
        };
        // Terminate only our direct child. Closing the private job is also a
        // fallback for an interrupted launch or failure to terminate the child.
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
        }
        drop(self.job.take());
        // SAFETY: Child owns a process handle which is kept alive for the wait.
        let exited =
            unsafe { WaitForSingleObject(self.child.as_raw_handle(), 2000) } == WAIT_OBJECT_0;
        let trace_result = session.stop();
        ensure!(
            exited,
            "Timed out waiting for the PresentMon process to exit"
        );
        self.child.wait().context("Reaping PresentMon")?;
        trace_result
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn rejects_unknown_bytes_and_relative_paths_before_launch() {
        assert!(verify(b"MZ fake".as_slice()).is_err());
        assert!(verified(Path::new(BINARY)).is_err());
    }

    #[test]
    fn command_is_direct_noninteractive_and_never_takes_over_a_session() {
        let exe = Path::new(r"F:\App & Tools\ThirdParty\PresentMon\PresentMon-2.5.1-x64.exe");
        let cmd = command(exe, "VectorPanel-PM-42-10-1", 1234).unwrap();
        assert_eq!(cmd.get_program(), exe.as_os_str());
        assert_eq!(cmd.get_current_dir(), exe.parent());
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                "--process_id",
                "1234",
                "--terminate_on_proc_exit",
                "--session_name",
                "VectorPanel-PM-42-10-1",
                "--output_stdout",
                "--track_frame_type",
                "--no_console_stats",
                "--no_track_input",
            ]
            .map(OsStr::new)
        );
    }
}
