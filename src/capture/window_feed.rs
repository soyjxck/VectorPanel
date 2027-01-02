//! An explicitly bound Windows Graphics Capture item feeds one FFmpeg input.
//! The usual stdin stays available for WASAPI audio. Only the encoder's job can
//! receive pixels, even if another local process opens the pipe first.
use super::window::{Frame, PixelFormat, Target};
use crate::filters::{Capture, Look};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::File,
    io::{self, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::Command,
    ptr::{null, null_mut},
    sync::{
        Arc,
        mpsc::{self, SyncSender, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, INVALID_HANDLE_VALUE},
    Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_OUTBOUND},
    System::{
        JobObjects::IsProcessInJob,
        Pipes::*,
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
    },
};

pub(super) struct Pipe {
    pub path: String,
    file: File,
}

impl Pipe {
    pub fn create() -> Result<Self> {
        let id =
            getrandom::u64().map_err(|e| anyhow::anyhow!("Cannot name the encoder stream. {e}"))?;
        let path = format!(r"\\.\pipe\vectorpanel-{}-{id:016x}", std::process::id());
        let wide: Vec<_> = path.encode_utf16().chain([0]).collect();
        // SAFETY: a local, single-instance byte stream. The nul-terminated
        // name lives through the call. No handles are inherited by the child.
        let h = unsafe {
            CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_OUTBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_REJECT_REMOTE_CLIENTS | PIPE_NOWAIT | PIPE_TYPE_BYTE,
                1,
                1024 * 1024,
                0,
                0,
                null(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error()).context("Cannot create the encoder stream");
        }
        // SAFETY: the new server handle has one owner from this point on.
        Ok(Self {
            path,
            file: unsafe { File::from_raw_handle(h) },
        })
    }

    fn connect(&self, encoder: &OwnedHandle, deadline: Instant) -> Result<()> {
        while !self.accept(encoder)? {
            ensure!(
                Instant::now() < deadline,
                "FFmpeg did not open the window video stream."
            );
            thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    /// Returns false until a process in the encoder's job opens the stream. A
    /// package manager's ffmpeg.exe can be a launcher for the real one.
    pub fn accept(&self, encoder: &OwnedHandle) -> Result<bool> {
        let handle = self.file.as_raw_handle();
        // SAFETY: synchronous, non-blocking handle, no OVERLAPPED pointer.
        if unsafe { ConnectNamedPipe(handle, null_mut()) } == 0 {
            let err = io::Error::last_os_error();
            match err.raw_os_error().map(|e| e as u32) {
                Some(ERROR_PIPE_LISTENING) => return Ok(false),
                Some(ERROR_PIPE_CONNECTED) => {}
                _ => return Err(err).context("Cannot connect the encoder stream"),
            }
        }
        ensure!(
            self.client_in(encoder),
            "The stream was not opened by the selected encoder."
        );
        // SAFETY: switch to blocking writes on the isolated writer thread.
        // Process::drop closes the child before this thread is joined.
        let mode = PIPE_WAIT;
        if unsafe { SetNamedPipeHandleState(handle, &mode, null(), null()) } == 0 {
            return Err(io::Error::last_os_error()).context("Cannot set the encoder stream mode");
        }
        Ok(true)
    }

    fn client_in(&self, job: &OwnedHandle) -> bool {
        let (mut pid, mut inside) = (0, 0);
        // SAFETY: the pipe and job handles are live and both outputs are valid.
        // The opened process handle has one owner.
        unsafe {
            if GetNamedPipeClientProcessId(self.file.as_raw_handle(), &mut pid) == 0 {
                return false;
            }
            let client = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if client.is_null() {
                return false;
            }
            let client = OwnedHandle::from_raw_handle(client);
            IsProcessInJob(client.as_raw_handle(), job.as_raw_handle(), &mut inside) != 0
                && inside != 0
        }
    }

    pub fn into_file(self) -> File {
        self.file
    }
}

pub(super) struct Feed {
    source: Capture,
    last: Arc<Frame>,
    pipe: Option<Pipe>,
    sender: Option<SyncSender<Arc<Frame>>>,
    writer: Option<JoinHandle<io::Result<()>>>,
    clock: Instant,
    sent: u64,
    fps: u32,
}

impl Feed {
    pub fn open(
        target: Target,
        cursor: bool,
        fps: u32,
        effect: Option<Look>,
        hdr: bool,
    ) -> Result<Self> {
        let mut source = if hdr {
            super::hdr::window_source(target, cursor, effect)?
        } else {
            Capture::new(target, cursor, effect)?
        };
        let first = source
            .next(Duration::from_secs(3))?
            .context("The chosen window did not produce a frame. Keep it visible and try again.")?;
        first.validate(hdr)?;
        Ok(Self {
            source,
            last: Arc::new(first),
            pipe: Some(Pipe::create()?),
            sender: None,
            writer: None,
            clock: Instant::now(),
            sent: 0,
            fps,
        })
    }

    pub fn input(&self, cmd: &mut Command, opts: &super::Options) -> Result<String> {
        let path = &self
            .pipe
            .as_ref()
            .context("The video stream is already in use.")?
            .path;
        self.last.validate(opts.hdr)?;
        super::video::window_input(cmd, path, opts, (self.last.width, self.last.height))
    }

    pub fn start(&mut self, encoder: &OwnedHandle) -> Result<()> {
        let mut pipe = self
            .pipe
            .take()
            .context("The window stream was already started.")?;
        pipe.connect(encoder, Instant::now() + Duration::from_secs(4))?;
        // Keep one queued frame at most. A slow or hung encoder must never
        // grow the queue or prevent the capture loop from handling Stop.
        let (send, recv) = mpsc::sync_channel::<Arc<Frame>>(1);
        self.writer = Some(thread::Builder::new().name("window-video".into()).spawn(
            move || {
                for frame in recv {
                    pipe.file.write_all(&frame.pixels)?;
                }
                Ok(())
            },
        )?);
        self.clock = Instant::now();
        self.sender = Some(send);
        self.tick()
    }

    fn due(&self) -> Instant {
        self.clock + Duration::from_secs_f64(self.sent as f64 / f64::from(self.fps))
    }

    pub fn wait(&self) -> Duration {
        self.due()
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1))
    }

    pub fn tick(&mut self) -> Result<()> {
        let now = Instant::now();
        let due = self.due();
        if now < due {
            return Ok(());
        }
        ensure!(
            now - due < Duration::from_secs(1),
            "The window encoder cannot keep up. Lower the frame rate or resolution."
        );
        if self.sent > 0
            && let Some(frame) = self.source.poll(copy_wait(now, due, self.fps))?
        {
            frame.validate(self.last.format == PixelFormat::Rgba16Float)?;
            ensure!(
                (frame.width, frame.height) == (self.last.width, self.last.height),
                super::window::Resized
            );
            self.last = Arc::new(frame);
        }
        // WGC may emit no frames for an unchanged window, and a busy GPU can hold
        // one back. Repeat the last bound frame at the selected cadence to keep the audio clock aligned.
        match self
            .sender
            .as_ref()
            .context("The window stream is closed.")?
            .try_send(self.last.clone())
        {
            Ok(()) => self.sent += 1,
            Err(TrySendError::Full(_)) => {}
            Err(TrySendError::Disconnected(_)) => bail!("FFmpeg stopped accepting window frames."),
        }
        Ok(())
    }

    pub fn stop(&mut self) {
        self.sender.take();
    }
}

/// How long a tick can wait for pixels and still send the next frame on time.
/// Nothing when late: repeating the last frame lets the loop catch up.
fn copy_wait(now: Instant, due: Instant, fps: u32) -> Duration {
    // Time to take the pixels out of the finished copy.
    let margin = Duration::from_millis(2);
    (due + Duration::from_secs(1) / fps).saturating_duration_since(now + margin)
}

pub(super) fn raw_input(
    cmd: &mut Command,
    path: &str,
    format: PixelFormat,
    (w, h): (u32, u32),
    fps: u32,
) {
    cmd.args([
        "-probesize",
        "32",
        "-analyzeduration",
        "1",
        "-f",
        "rawvideo",
        "-pixel_format",
        format.raw_name(),
        "-video_size",
        &format!("{w}x{h}"),
        "-framerate",
        &fps.to_string(),
        "-i",
        path,
    ]);
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.stop();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::Process;
    use windows_sys::Win32::System::{
        JobObjects::{AssignProcessToJobObject, CreateJobObjectW},
        Threading::GetCurrentProcess,
    };

    fn job() -> Result<OwnedHandle> {
        // SAFETY: an unnamed job without limits, uniquely owned here.
        let job = unsafe { CreateJobObjectW(null(), null()) };
        ensure!(!job.is_null(), "Cannot create a test job.");
        Ok(unsafe { OwnedHandle::from_raw_handle(job) })
    }

    #[test]
    fn a_late_tick_does_not_wait_for_pixels() {
        let due = Instant::now();
        let after = |micros| copy_wait(due + Duration::from_micros(micros), due, 120);
        assert_eq!(after(0), Duration::from_nanos(6_333_333));
        assert_eq!(after(3_000), Duration::from_nanos(3_333_333));
        assert_eq!(after(6_400), Duration::ZERO);
        assert_eq!(after(500_000), Duration::ZERO);
    }

    #[test]
    fn an_unexpected_client_gets_no_pixels() -> Result<()> {
        let pipe = Pipe::create()?;
        let mut reader = File::open(&pipe.path)?;
        let error = pipe
            .connect(&job()?, Instant::now() + Duration::from_secs(1))
            .unwrap_err();
        assert!(error.to_string().contains("selected encoder"));
        drop(pipe);
        let mut bytes = Vec::new();
        io::Read::read_to_end(&mut reader, &mut bytes)?;
        assert!(bytes.is_empty());
        Ok(())
    }

    #[test]
    fn a_bound_local_reader_receives_exact_bytes() -> Result<()> {
        let mut pipe = Pipe::create()?;
        let mut reader = File::open(&pipe.path)?;
        let own = job()?;
        // SAFETY: both handles are live. The job has no limits, so it changes
        // nothing for this process.
        ensure!(
            unsafe { AssignProcessToJobObject(own.as_raw_handle(), GetCurrentProcess()) } != 0,
            "Cannot join the test job."
        );
        pipe.connect(&own, Instant::now() + Duration::from_secs(1))?;
        pipe.file.write_all(b"test frame")?;
        let mut bytes = [0u8; 10];
        io::Read::read_exact(&mut reader, &mut bytes)?;
        assert_eq!(&bytes, b"test frame");
        Ok(())
    }

    #[test]
    fn an_encoder_behind_a_launcher_is_accepted() -> Result<()> {
        let pipe = Pipe::create()?;
        let folder = tempfile::tempdir()?;
        // The escaped redirection makes the inner shell open the stream.
        let mut launcher = Command::new("cmd.exe");
        launcher.args(["/d", "/c", "cmd.exe", "/d", "/c", "pause", "^<", &pipe.path]);
        let child = Process::spawn(&mut launcher, folder.path())?;
        pipe.connect(&child.job, Instant::now() + Duration::from_secs(10))
    }
}
