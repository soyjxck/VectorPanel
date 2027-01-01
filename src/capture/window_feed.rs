//! An explicitly bound Windows Graphics Capture item feeds one FFmpeg input.
//! The usual stdin stays available for WASAPI audio. Only the encoder child can
//! receive pixels, even if another local process opens the pipe first.
use super::window::{Frame, PixelFormat, Target};
use crate::filters::{Capture, Look};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::File,
    io::{self, Write},
    os::windows::io::{AsRawHandle, FromRawHandle},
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
    System::Pipes::*,
};

struct Pipe {
    path: String,
    file: File,
}

impl Pipe {
    fn create() -> Result<Self> {
        let id =
            getrandom::u64().map_err(|e| anyhow::anyhow!("Cannot name the video pipe. {e}"))?;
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
            return Err(io::Error::last_os_error()).context("Cannot create window video stream");
        }
        // SAFETY: the new server handle has one owner from this point on.
        Ok(Self {
            path,
            file: unsafe { File::from_raw_handle(h) },
        })
    }

    fn connect(&self, expected_pid: u32, deadline: Instant) -> Result<()> {
        let handle = self.file.as_raw_handle();
        loop {
            // SAFETY: synchronous, non-blocking handle, no OVERLAPPED pointer.
            if unsafe { ConnectNamedPipe(handle, null_mut()) } == 0 {
                let err = io::Error::last_os_error();
                match err.raw_os_error().map(|e| e as u32) {
                    Some(ERROR_PIPE_LISTENING) => {
                        ensure!(
                            Instant::now() < deadline,
                            "FFmpeg did not open the window video stream."
                        );
                        thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    Some(ERROR_PIPE_CONNECTED) => {}
                    _ => return Err(err).context("Cannot connect the window video stream"),
                }
            }
            let mut pid = 0;
            // SAFETY: this process still owns the handle and the PID output is valid.
            ensure!(
                unsafe { GetNamedPipeClientProcessId(handle, &mut pid) } != 0
                    && pid == expected_pid,
                "The window video stream was not opened by the selected encoder."
            );
            // SAFETY: switch to blocking writes on the isolated writer thread.
            // Process::drop closes the child before this thread is joined.
            let mode = PIPE_WAIT;
            if unsafe { SetNamedPipeHandleState(handle, &mode, null(), null()) } == 0 {
                return Err(io::Error::last_os_error()).context("Cannot set video pipe mode");
            }
            return Ok(());
        }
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

    pub fn start(&mut self, pid: u32) -> Result<()> {
        let mut pipe = self
            .pipe
            .take()
            .context("The window stream was already started.")?;
        pipe.connect(pid, Instant::now() + Duration::from_secs(4))?;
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
            && let Some(frame) = self.source.next(Duration::from_millis(1))?
        {
            frame.validate(self.last.format == PixelFormat::Rgba16Float)?;
            ensure!(
                (frame.width, frame.height) == (self.last.width, self.last.height),
                "The game window changed size. Restart capture at the new size."
            );
            self.last = Arc::new(frame);
        }
        // WGC may emit no frames for an unchanged window. Repeat the last
        // bound frame at the selected cadence to keep the audio clock aligned.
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
    #[test]
    fn an_unexpected_client_gets_no_pixels() -> Result<()> {
        let pipe = Pipe::create()?;
        let mut reader = File::open(&pipe.path)?;
        let error = pipe
            .connect(0, Instant::now() + Duration::from_secs(1))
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
        pipe.connect(std::process::id(), Instant::now() + Duration::from_secs(1))?;
        pipe.file.write_all(b"test frame")?;
        let mut bytes = [0u8; 10];
        io::Read::read_exact(&mut reader, &mut bytes)?;
        assert_eq!(&bytes, b"test frame");
        Ok(())
    }
}
