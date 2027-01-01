//! Explicit interactive Windows smoke test. Never enumerate or use a foreground
//! window. The only candidate is our own non-activating test pattern.
use super::*;
use anyhow::Context;
mod hdr;
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, w},
};

const CLASS: PCWSTR = w!("VectorPanelWgcSyntheticWindow");
static TICK: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn paint(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: standard WM_PAINT handling on our own window only. Every GDI
    // brush is deleted here and the paint DC is returned to the window.
    unsafe {
        if msg != WM_PAINT {
            return DefWindowProcW(hwnd, msg, w, l);
        }
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut rect = RECT::default();
        if GetClientRect(hwnd, &mut rect).is_ok() {
            let split = rect.bottom / 2;
            let x = (TICK.fetch_add(1, Ordering::Relaxed) % 64) as i32;
            for (area, colour) in [
                (
                    RECT {
                        bottom: split,
                        ..rect
                    },
                    0x0000ff,
                ),
                (RECT { top: split, ..rect }, 0xff0000),
                (
                    RECT {
                        left: x,
                        top: 4,
                        right: x + 12,
                        bottom: 16,
                    },
                    0x00ff00,
                ),
            ] {
                let brush = CreateSolidBrush(COLORREF(colour));
                FillRect(dc, &area, brush);
                let _ = DeleteObject(brush.into());
            }
        }
        let _ = EndPaint(hwnd, &ps);
        LRESULT(0)
    }
}

struct PatternWindow {
    hwnd: Option<HWND>,
    instance: HINSTANCE,
}

impl PatternWindow {
    fn new() -> Result<Self> {
        Self::with_style(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)
    }

    fn with_style(style: WINDOW_EX_STYLE) -> Result<Self> {
        // SAFETY: this class, its window and the message loop belong to this
        // test thread. SWP_NOACTIVATE and HWND_BOTTOM preserve user focus.
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None)?.0);
            let class = WNDCLASSW {
                hInstance: instance,
                lpszClassName: CLASS,
                lpfnWndProc: Some(paint),
                ..Default::default()
            };
            ensure!(
                RegisterClassW(&class) != 0,
                "Cannot register pattern window."
            );
            let mut pattern = Self {
                hwnd: None,
                instance,
            };
            let hwnd = CreateWindowExW(
                style,
                CLASS,
                w!("Synthetic colour bars"),
                WS_POPUP,
                8,
                8,
                320,
                192,
                None,
                None,
                Some(instance),
                None,
            )?;
            pattern.hwnd = Some(hwnd);
            SetWindowPos(
                hwnd,
                Some(HWND_BOTTOM),
                8,
                8,
                320,
                192,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
            pattern.repaint();
            Ok(pattern)
        }
    }

    fn repaint(&self) {
        // SAFETY: only the test-owned HWND is invalidated. In particular, never
        // call InvalidateRect with a null window after the close test.
        unsafe {
            if let Some(hwnd) = self.hwnd {
                let _ = InvalidateRect(Some(hwnd), None, false);
                let _ = UpdateWindow(hwnd);
            }
        }
        self.pump();
    }

    fn pump(&self) {
        // SAFETY: drain only this test thread's queue.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    fn close(&mut self) {
        if let Some(hwnd) = self.hwnd.take() {
            // SAFETY: the handle was created by this thread and is consumed once.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

impl Drop for PatternWindow {
    fn drop(&mut self) {
        self.close();
        // SAFETY: class registration succeeded and the only window is gone.
        unsafe {
            let _ = UnregisterClassW(CLASS, Some(self.instance));
        }
    }
}

static TEST_WINDOW: Mutex<()> = Mutex::new(());

/// Holding this guard keeps a dedicated colour-bar window repainting. It has
/// no affinity to the game, foreground, or any other windows on this PC.
pub(crate) struct Pattern {
    handle: isize,
    stop: Option<mpsc::Sender<()>>,
    job: Option<thread::JoinHandle<()>>,
}

impl Drop for Pattern {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(job) = self.job.take() {
            let _ = job.join();
        }
    }
}

pub(crate) fn synthetic_test_target() -> Result<(Target, Pattern)> {
    synthetic_pattern(false)
}

pub(crate) fn synthetic_hdr_target() -> Result<(Target, Pattern)> {
    synthetic_pattern(true)
}

fn synthetic_pattern(native_hdr: bool) -> Result<(Target, Pattern)> {
    let (tx, rx) = mpsc::sync_channel(1);
    let (stop, calls) = mpsc::channel();
    let job = thread::Builder::new()
        .name("synthetic-window".into())
        .spawn(move || {
            let _lock = TEST_WINDOW.lock().unwrap();
            let window = match PatternWindow::new() {
                Ok(window) => window,
                Err(e) => {
                    let _ = tx.send(Err(e));
                    return;
                }
            };
            let hwnd = window.hwnd.unwrap();
            let renderer = match native_hdr.then(|| hdr::Bars::new(hwnd)).transpose() {
                Ok(renderer) => renderer,
                Err(error) => {
                    let _ = tx.send(Err(error));
                    return;
                }
            };
            if tx
                .send(
                    Choice::test_pattern(hwnd, std::process::id())
                        .map(|choice| (choice, hwnd.0 as isize)),
                )
                .is_err()
            {
                return;
            }
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                calls.recv_timeout(Duration::from_millis(12))
            {
                if let Some(renderer) = &renderer {
                    window.pump();
                    if renderer.present().is_err() {
                        break;
                    }
                } else {
                    window.repaint();
                }
            }
        })?;
    let (choice, handle) = rx.recv()??;
    let pattern = Pattern {
        handle,
        stop: Some(stop),
        job: Some(job),
    };
    Ok((choice.select()?, pattern))
}

const CHILD_MARKER: &str = "VECTOR_PANEL_SILENT_CHILD_HWND=";

#[test]
#[ignore = "Helper for the process loopback test, launched through private pipes"]
fn silent_child() -> Result<()> {
    if std::env::var_os("VECTOR_PANEL_SILENT_CHILD").is_none() {
        return Ok(());
    }
    // Use the same window eligibility rules as an external app. SetWindowPos
    // still shows this at the bottom without activating it. Never play audio.
    let window = PatternWindow::with_style(WINDOW_EX_STYLE::default())?;
    println!("{CHILD_MARKER}{}", window.hwnd.unwrap().0 as isize);
    io::stdout().flush()?;
    let (done, stop) = mpsc::channel();
    thread::spawn(move || {
        let _ = io::stdin().read_exact(&mut [0]);
        let _ = done.send(());
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline
        && matches!(
            stop.recv_timeout(Duration::from_millis(12)),
            Err(mpsc::RecvTimeoutError::Timeout)
        )
    {
        window.repaint();
    }
    Ok(())
}

impl Target {
    /// The child owns no audio sources. Closing its stdin (including via
    /// Child::wait or dropping Child on error) ends its window message pump.
    pub(crate) fn silent_test_child() -> Result<(Self, Child)> {
        let mut child = Command::new(std::env::current_exe()?)
            .args([
                "--ignored",
                "--exact",
                "capture::window::dummy::silent_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("VECTOR_PANEL_SILENT_CHILD", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().context("Missing child stdout pipe.")?;
        let mut output = BufReader::new(stdout);
        for line in output.by_ref().lines() {
            let line = line?;
            if let Some((_, raw)) = line.split_once(CHILD_MARKER) {
                let hwnd = HWND(raw.trim().parse::<isize>()? as *mut _);
                let target = Choice::test_pattern(hwnd, child.id())?.select()?;
                ensure!(
                    target.pid() == child.id() && child.try_wait()?.is_none(),
                    "Lost test child."
                );
                // Keep the pipe open for the test harness's final status line.
                child.stdout = Some(output.into_inner());
                return Ok((target, child));
            }
        }
        anyhow::bail!("No test window from silent child ({}).", child.wait()?)
    }
}

#[test]
#[ignore = "Copies only our synthetic window to a shader-readable D3D11 texture"]
fn synthetic_gpu_window() -> Result<()> {
    use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM};

    let (target, pattern) = super::synthetic_test_target()?;
    assert_eq!(target.hwnd().0 as isize, pattern.handle);
    let mut source = GpuSource::new(target.clone())?;
    let first = source
        .next(Duration::from_secs(3))?
        .context("No GPU frame.")?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    let mut view = None;
    // SAFETY: the synthetic frame and all output slots remain live throughout.
    unsafe {
        first.GetDesc(&mut desc);
        assert_eq!(source.context().GetDevice()?, *source.device());
        source
            .device()
            .CreateShaderResourceView(&first, None, Some(&mut view))?;
    }
    assert_eq!(desc.Format, DXGI_FORMAT_B8G8R8A8_UNORM);
    assert_eq!(desc.Usage, D3D11_USAGE_DEFAULT);
    assert_eq!(desc.CPUAccessFlags, 0);
    assert_eq!(desc.BindFlags, D3D11_BIND_SHADER_RESOURCE.0 as u32);
    let _view = view.context("No shader view.")?;
    // Keep the view and first reference alive for more frames than there are
    // WGC slots. Neither should prevent a slot from returning to the pool.
    for _ in 0..4 {
        let next = source
            .next(Duration::from_secs(2))?
            .context("GPU stream stalled.")?;
        assert_eq!(first, next);
    }
    drop(pattern);
    assert!(target.before_start().is_err());
    assert!(source.next(Duration::from_millis(100)).is_err());
    Ok(())
}

#[test]
#[ignore = "Creates and captures only a dedicated test window in an interactive Windows session"]
fn only_synthetic_window() -> Result<()> {
    let (target, pattern) = super::synthetic_test_target()?;
    assert_eq!(target.pid(), std::process::id());
    assert!(target.label().starts_with("Synthetic colour bars"));
    assert!(!format!("{target:?}").contains("Synthetic"));
    let hwnd = HWND(pattern.handle as *mut _);
    // SAFETY: the Pattern guard owns this test window until the end of the test.
    unsafe { SetWindowTextW(hwnd, w!("Different synthetic title"))? };
    assert!(FrameSource::new(target.clone(), false).is_err());
    unsafe { SetWindowTextW(hwnd, w!("Synthetic colour bars"))? };
    let mut source = FrameSource::new(target.clone(), false)?;
    let limit = Instant::now() + Duration::from_secs(5);
    let mut last = None;
    loop {
        ensure!(
            Instant::now() < limit,
            "No moving synthetic frames arrived."
        );
        let Some(frame) = source.next(Duration::from_millis(1))? else {
            continue;
        };
        // DPI virtualization can enlarge the 320×192 logical window.
        let (w, h) = (frame.width as usize, frame.height as usize);
        assert!(w >= 320 && h >= 192 && (w * 3).abs_diff(h * 5) <= 5);
        assert_eq!(frame.format, PixelFormat::Bgra8);
        assert_eq!(frame.pixels.len(), w * h * 4);
        // Require actual content from our own pattern, including row order.
        let [b, g, r, _] = frame.pixels[(w * (h / 4) + w / 2) * 4..][..4] else {
            unreachable!()
        };
        let [b2, g2, r2, _] = frame.pixels[(w * (3 * h / 4) + w / 2) * 4..][..4] else {
            unreachable!()
        };
        if r > 130 && b < 100 && g < 100 && b2 > 130 && r2 < 100 && g2 < 100 {
            if last.as_ref().is_some_and(|pixels| *pixels != frame.pixels) {
                break;
            }
            last = Some(frame.pixels);
        }
    }
    // SAFETY: resize only this test window, preserving the user's foreground.
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            480,
            256,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOZORDER,
        )?;
    }
    let limit = Instant::now() + Duration::from_secs(3);
    while source.next(Duration::from_millis(50)).is_ok() {
        ensure!(
            Instant::now() < limit,
            "A resize must stop the current stream."
        );
    }
    drop(source);
    let mut source = FrameSource::new(target.clone(), false)?;
    ensure!(
        source.next(Duration::from_secs(3))?.is_some(),
        "Restart at new size failed."
    );
    drop(pattern);
    assert!(target.check().is_err());
    assert!(source.next(Duration::from_millis(100)).is_err());
    assert!(FrameSource::new(target, true).is_err());
    Ok(())
}
