//! Window styles apply only to VectorPanel's own GPUI windows. As in RustBurner,
//! apply them outside entity updates: Win32 may dispatch a synchronous resize.
use crate::widgets::{Theme, ViewportBuilder, ViewportCommand, WindowLevel};
use anyhow::{Result, ensure};
use gpui::{
    Bounds, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, point, px,
    size,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::*,
};

pub fn hwnd(w: &Window) -> isize {
    match HasWindowHandle::window_handle(w).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}
pub fn minimized(w: &Window) -> bool {
    // SAFETY: GPUI holds the live window through this call.
    unsafe { IsIconic(hwnd(w) as HWND) != 0 }
}
/// GPUI recentres an initial rectangle outside every display and replaces
/// its dimensions. Size the hidden test client after creation instead.
#[cfg(feature = "ui-smoke-test")]
pub fn show_smoke_window(raw: isize, scale: f32, initial: [f32; 2]) -> Result<()> {
    let hwnd = raw as HWND;
    let mut inner = RECT::default();
    let mut outer = RECT::default();
    // SAFETY: the root GPUI window is live, and both RECTs are writable.
    unsafe {
        ensure!(
            GetClientRect(hwnd, &mut inner) != 0 && GetWindowRect(hwnd, &mut outer) != 0,
            "Could not measure the test window"
        );
        let width = (initial[0] * scale).round() as i32 + outer.right - outer.left - inner.right;
        let height = (initial[1] * scale).round() as i32 + outer.bottom - outer.top - inner.bottom;
        ensure!(
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                -5000,
                -5000,
                width,
                height,
                SWP_SHOWWINDOW | SWP_NOZORDER | SWP_NOACTIVATE
            ) != 0,
            "Could not size the test window"
        );
    }
    Ok(())
}
pub fn options(b: &ViewportBuilder) -> WindowOptions {
    let p = b.position.unwrap_or_default();
    let s = b.inner_size.unwrap_or_default();
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(p.x), px(p.y)),
            size(px(s.x), px(s.y)),
        ))),
        titlebar: None,
        kind: WindowKind::PopUp,
        show: false,
        focus: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: if b.transparent {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        },
        ..Default::default()
    }
}
pub fn position(raw: isize, b: &ViewportBuilder, scale: f32, opening: bool) -> Result<()> {
    let h = raw as HWND;
    ensure!(!h.is_null(), "Missing overlay handle");
    let p = b.position.unwrap_or_default() * scale;
    let size = b.inner_size.unwrap_or_default() * scale;
    let x = p.x.round() as i32;
    let y = p.y.round() as i32;
    let width = size.x.round() as i32;
    let height = size.y.round() as i32;
    let passive = b.mouse_passthrough == Some(true);
    // SAFETY: h comes from this live GPUI window and the code runs on its UI
    // thread. A passive window stays hidden until click-through is established.
    unsafe {
        if opening {
            let style = GetWindowLongW(h, GWL_STYLE) as u32;
            let mut ext = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            let style = (style & !(WS_CAPTION | WS_THICKFRAME | WS_SYSMENU)) | WS_POPUP;
            if b.taskbar == Some(false) {
                ext = (ext & !(WS_EX_APPWINDOW | WS_EX_WINDOWEDGE)) | WS_EX_TOOLWINDOW;
            }
            if passive {
                ext |= WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT;
            } else {
                ext &= !(WS_EX_NOACTIVATE | WS_EX_TRANSPARENT);
            }
            SetWindowLongW(h, GWL_STYLE, style as i32);
            SetWindowLongW(h, GWL_EXSTYLE, ext as i32);
            ensure!(
                GetWindowLongW(h, GWL_EXSTYLE) as u32 & ext == ext,
                "Could not configure the overlay"
            );
            if passive {
                ensure!(
                    SetLayeredWindowAttributes(h, 0, 255, LWA_ALPHA) != 0,
                    "Could not enable overlay click-through"
                );
            }
        }
        if opening && b.capture_excluded {
            // sync_capture_visibility checks this again and reports a failure.
            SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
        }
        let mut r = RECT::default();
        if !opening
            && GetWindowRect(h, &mut r) != 0
            && (r.left, r.top, r.right - r.left, r.bottom - r.top) == (x, y, width, height)
        {
            return Ok(());
        }
        let z = if b.window_level == Some(WindowLevel::AlwaysOnTop) {
            HWND_TOPMOST
        } else {
            HWND_TOP
        };
        let flags = SWP_NOACTIVATE
            | if opening {
                SWP_SHOWWINDOW | SWP_FRAMECHANGED
            } else {
                0
            };
        ensure!(
            SetWindowPos(h, z, x, y, width, height, flags) != 0,
            "Windows could not position the overlay"
        );
        if opening && b.active == Some(true) {
            SetForegroundWindow(h);
        }
    }
    Ok(())
}
pub fn command(raw: isize, cmd: ViewportCommand) {
    use ViewportCommand::*;
    let h = raw as HWND;
    if h.is_null() {
        return;
    }
    // SAFETY: the handle is obtained from the owned window on this thread.
    unsafe {
        match cmd {
            Focus => {
                SetForegroundWindow(h);
            }
            Visible(v) => {
                // SW_SHOWNOACTIVATE would restore a maximized window.
                ShowWindow(h, if v { SW_SHOWNA } else { SW_HIDE });
            }
            Minimized(v) => {
                if v {
                    ShowWindow(h, SW_MINIMIZE);
                } else if IsIconic(h) != 0 {
                    ShowWindow(h, SW_RESTORE);
                }
            }
            SetTheme(t) => {
                use windows::Win32::Graphics::Dwm::{
                    DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
                };
                let dark = i32::from(t == Theme::Dark);
                let _ = DwmSetWindowAttribute(
                    windows::Win32::Foundation::HWND(h),
                    DWMWA_USE_IMMERSIVE_DARK_MODE,
                    (&raw const dark).cast(),
                    4,
                );
            }
            // position() reconciles both axes at once on each frame using the
            // receiving window's latest physical scale.
            _ => {}
        }
    }
}
