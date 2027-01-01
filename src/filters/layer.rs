//! A worker-owned DirectComposition host. Only our popup is positioned.
//! The game is neither a parent nor an owner of this window.
use crate::capture::window::Target;
use anyhow::{Context, Result, ensure};
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::{
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                SetThreadDpiAwarenessContext,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_CLOSE => {
            // SAFETY: signal this rendering thread. Layer owns destruction.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: forward the unchanged arguments from Windows.
        _ => unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
}

pub(super) struct Layer {
    hwnd: HWND,
    instance: HINSTANCE,
    class: HSTRING,
    previous_dpi: DPI_AWARENESS_CONTEXT,
}

impl Layer {
    pub(super) fn new() -> Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        // Separate registrations allow a previous worker to finish shutting
        // down while a replacement worker starts.
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let class = HSTRING::from(format!("VectorPanelFilterLayer{id}"));
        // SAFETY: class storage is retained until after window destruction.
        // The raw HWND and DPI context keep this owner on its creating thread.
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None)?.0);
            let definition = WNDCLASSW {
                hInstance: instance,
                lpszClassName: PCWSTR(class.as_ptr()),
                lpfnWndProc: Some(window_proc),
                ..Default::default()
            };
            ensure!(
                RegisterClassW(&definition) != 0,
                "Cannot register the filter window."
            );
            let mut layer = Self {
                hwnd: HWND::default(),
                instance,
                class,
                previous_dpi: SetThreadDpiAwarenessContext(
                    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                ),
            };
            ensure!(
                !layer.previous_dpi.0.is_null(),
                "Cannot use physical display coordinates."
            );
            // LAYERED + TRANSPARENT passes mouse events to other processes.
            // NOREDIRECTIONBITMAP leaves drawing to DirectComposition.
            layer.hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOREDIRECTIONBITMAP,
                definition.lpszClassName,
                w!("VectorPanel game filter"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance),
                None,
            )
            .context("Cannot create the filter window.")?;
            SetLayeredWindowAttributes(layer.hwnd, COLORREF(0), 255, LWA_ALPHA)?;
            Ok(layer)
        }
    }

    pub(super) fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub(super) fn update(&mut self, target: &Target, size: (u32, u32)) -> Result<bool> {
        let result = self.place(target, size);
        if !matches!(result, Ok(true)) {
            self.set_visible(false)?;
        }
        result
    }

    fn set_visible(&self, visible: bool) -> Result<()> {
        // SAFETY: change only our own popup. Both show and hide preserve
        // activation and the position already verified against the game.
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() != visible {
                let change = if visible {
                    SWP_SHOWWINDOW
                } else {
                    SWP_HIDEWINDOW
                };
                SetWindowPos(
                    self.hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    change
                        | SWP_NOACTIVATE
                        | SWP_NOOWNERZORDER
                        | SWP_NOZORDER
                        | SWP_NOMOVE
                        | SWP_NOSIZE,
                )?;
            }
        }
        Ok(())
    }

    fn place(&self, target: &Target, size: (u32, u32)) -> Result<bool> {
        // SAFETY: dispatch only this worker's messages. Query the pinned
        // window's placement, but never send it messages or change its state.
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                ensure!(message.message != WM_QUIT, "The filter window closed.");
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            let game = target.hwnd();
            let foreground = GetForegroundWindow();
            if foreground != game && !our_menu(foreground) {
                return Ok(false);
            }
            target.check()?;
            let mut bounds = RECT::default();
            DwmGetWindowAttribute(
                game,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut bounds).cast(),
                size_of::<RECT>() as u32,
            )
            .context("Cannot locate the selected game window.")?;
            if !matches_frame(bounds, size) {
                return Ok(false);
            }
            let previous = GetWindow(game, GW_HWNDPREV).ok();
            let topmost = GetWindowLongW(game, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
            // The menu sits above ordinary games. For a topmost game require
            // proof that we can fit immediately underneath its active menu.
            if foreground != game
                && topmost
                && previous != Some(foreground)
                && !(previous == Some(self.hwnd)
                    && GetWindow(self.hwnd, GW_HWNDPREV).ok() == Some(foreground))
            {
                return Ok(false);
            }
            let mut current = RECT::default();
            GetWindowRect(self.hwnd, &mut current)?;
            let base = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
            if previous != Some(self.hwnd) || current != bounds {
                // Insert behind the target's immediate predecessor. Never
                // promote the layer over the HUD, dialogs or other apps.
                let (after, flags) = match previous {
                    Some(hwnd) if hwnd == self.hwnd => (None, base | SWP_NOZORDER),
                    Some(hwnd) => (Some(hwnd), base),
                    None if GetTopWindow(None)? == game => {
                        (Some(if topmost { HWND_TOPMOST } else { HWND_TOP }), base)
                    }
                    None => return Ok(false),
                };
                SetWindowPos(
                    self.hwnd,
                    after,
                    bounds.left,
                    bounds.top,
                    size.0 as i32,
                    size.1 as i32,
                    flags,
                )?;
                GetWindowRect(self.hwnd, &mut current)?;
                if current != bounds || GetWindow(game, GW_HWNDPREV).ok() != Some(self.hwnd) {
                    return Ok(false);
                }
            }
            if GetForegroundWindow() != foreground {
                return Ok(false);
            }
            self.set_visible(true)?;
            Ok(true)
        }
    }
}

fn our_menu(hwnd: HWND) -> bool {
    let mut pid = 0;
    let mut title = [0u16; 32];
    // SAFETY: check ownership before reading the caption. Read the stored
    // string directly so the renderer never blocks on the UI's message loop.
    unsafe {
        if hwnd.is_invalid()
            || GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0
            || pid != std::process::id()
            || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 == 0
        {
            return false;
        }
        let n = InternalGetWindowText(hwnd, &mut title);
        n > 0
            && title[..n as usize]
                .iter()
                .copied()
                .eq("VectorPanel overlay".encode_utf16())
    }
}

fn matches_frame(rect: RECT, (width, height): (u32, u32)) -> bool {
    let (Ok(width), Ok(height)) = (i32::try_from(width), i32::try_from(height)) else {
        return false;
    };
    width > 0
        && height > 0
        && rect.right.checked_sub(rect.left) == Some(width)
        && rect.bottom.checked_sub(rect.top) == Some(height)
}

impl Drop for Layer {
    fn drop(&mut self) {
        // SAFETY: release the window before its class and restore this worker's
        // DPI context, including when creation failed after registration.
        unsafe {
            if !self.hwnd.is_invalid() {
                let _ = DestroyWindow(self.hwnd);
            }
            let _ = UnregisterClassW(PCWSTR(self.class.as_ptr()), Some(self.instance));
            if !self.previous_dpi.0.is_null() {
                let _ = SetThreadDpiAwarenessContext(self.previous_dpi);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Creates a hidden native filter host on this test thread only"]
    fn hidden_layer_lifetime_and_hit_testing() -> Result<()> {
        use windows::Win32::UI::HiDpi::{
            AreDpiAwarenessContextsEqual, GetThreadDpiAwarenessContext,
        };

        // SAFETY: all queries and synchronous messages target our hidden test
        // window on this thread. No game, foreground or desktop is accessed.
        unsafe {
            let previous = GetThreadDpiAwarenessContext();
            let layer = Layer::new()?;
            let hwnd = layer.hwnd();
            assert!(!IsWindowVisible(hwnd).as_bool());
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let required = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            assert_eq!(style & required.0, required.0);
            assert_eq!(
                SendMessageW(hwnd, WM_NCHITTEST, None, None).0,
                HTTRANSPARENT as isize
            );
            assert_eq!(
                SendMessageW(hwnd, WM_MOUSEACTIVATE, None, None).0,
                MA_NOACTIVATE as isize
            );
            drop(layer);
            assert!(!IsWindow(Some(hwnd)).as_bool());
            assert!(
                AreDpiAwarenessContextsEqual(previous, GetThreadDpiAwarenessContext()).as_bool()
            );
        }
        Ok(())
    }

    #[test]
    fn matches_only_exact_physical_frames_across_displays() {
        let bounds = RECT {
            left: -1920,
            top: -120,
            right: 0,
            bottom: 960,
        };
        assert!(matches_frame(bounds, (1920, 1080)));
        assert!(!matches_frame(bounds, (1280, 720)));
        assert!(!matches_frame(bounds, (1920, 1081)));
        assert!(!matches_frame(RECT::default(), (0, 0)));
        assert!(!matches_frame(
            RECT {
                right: i32::MAX,
                ..bounds
            },
            (1920, 1080)
        ));
    }
}
