//! A hidden top-level window receives Explorer's tray callbacks, including
//! TaskbarCreated broadcasts. Its message pump remains live while egui is hidden.
pub(crate) mod metrics;
use anyhow::{Context, Result, bail, ensure};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use sha2::{Digest, Sha256};
use std::{
    cell::{Cell, OnceCell},
    io,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, WPARAM},
        Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_STATISTICS, TokenStatistics},
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

const ICON: u32 = WM_APP + 1;
const ACTIVATE: u32 = WM_APP + 2;
const SCHEDULE: u32 = WM_APP + 3;
const QUERY_CAPTURE: u32 = WM_APP + 4;
const QUERY_HUD: u32 = WM_APP + 5;
static CAPTURE_STATUS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const RETRY: usize = 1;
const REFRESH: usize = 2;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Action {
    Open = 1,
    Updates,
    Settings,
    Drivers,
    Exit,
    Unavailable,
    Capture,
    Overlay,
    Filters,
    ReviewRecord,
    ReviewReplay,
    ReviewSave,
    ReviewStop,
}

impl Action {
    // Other processes may request navigation, never an exit or an installation.
    fn navigation(id: usize) -> Option<Self> {
        [
            Self::Open,
            Self::Updates,
            Self::Settings,
            Self::Drivers,
            Self::Capture,
            Self::Overlay,
            Self::Filters,
            Self::ReviewRecord,
            Self::ReviewReplay,
            Self::ReviewSave,
            Self::ReviewStop,
        ]
        .into_iter()
        .find(|action| *action as usize == id)
    }
}

// One name per Windows logon and installation path. FindWindowW also restricts
// discovery to the caller's desktop. Portable and development copies stay separate.
fn class_name() -> Result<Vec<u16>> {
    let mut token = null_mut();
    let mut stats = TOKEN_STATISTICS::default();
    let mut size = 0;
    // SAFETY: query only the fixed-size token statistics and close our handle.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let ok = GetTokenInformation(
            token,
            TokenStatistics,
            (&raw mut stats).cast(),
            size_of::<TOKEN_STATISTICS>() as u32,
            &mut size,
        );
        CloseHandle(token);
        ensure!(ok != 0, "Could not identify the Windows logon");
    }
    let path = std::env::current_exe()?.canonicalize()?;
    let mut hash = Sha256::new();
    hash.update(stats.AuthenticationId.HighPart.to_le_bytes());
    hash.update(stats.AuthenticationId.LowPart.to_le_bytes());
    // SAFETY: this reads the current process token's administrator status.
    hash.update([u8::from(unsafe { IsUserAnAdmin() } != 0)]);
    hash.update(path.as_os_str().as_encoded_bytes().to_ascii_lowercase());
    Ok(format!("VectorPanel.Tray.{:x}\0", hash.finalize())
        .encode_utf16()
        .collect())
}

pub fn open_existing(action: Action) -> bool {
    if Action::navigation(action as usize).is_none() {
        return false;
    }
    send_to_tray(ACTIVATE, action as usize) == Some(1)
}

pub fn publish_capture(
    mode: Option<crate::capture::Mode>,
    ready: bool,
    hud: bool,
    mic: bool,
    busy: bool,
) {
    use crate::capture::Mode;
    let mode = match mode {
        None => 0,
        Some(Mode::Record) => 1,
        Some(Mode::Replay) => 2,
        Some(Mode::Both) => 3,
    };
    let flags = mode
        | (u32::from(ready) << 2)
        | (u32::from(hud) << 3)
        | (u32::from(mic) << 4)
        | (u32::from(busy) << 5);
    CAPTURE_STATUS.store(flags, std::sync::atomic::Ordering::Relaxed);
}

pub fn capture_status() -> Option<serde_json::Value> {
    let flags = send_to_tray(QUERY_CAPTURE, 0)?.checked_sub(1)?;
    Some(serde_json::json!({
        "running":true,
        "mode":match flags & 3 {1=>"record",2=>"replay",3=>"both",_=>"idle"},
        "replay_ready":flags & 4!=0,
        "hud_enabled":flags & 8!=0,
        "microphone_enabled":flags & 16!=0,
        "review_blocked":flags & 32!=0,
    }))
}

fn send_to_tray(message: u32, value: usize) -> Option<usize> {
    let class = class_name().ok()?;
    let mut acknowledged = 0;
    // SAFETY: the class name is NUL-terminated, and the only payload is a
    // numeric request. Never wait indefinitely on an unresponsive app.
    unsafe {
        let window = FindWindowW(class.as_ptr(), null());
        (!window.is_null()
            && SendMessageTimeoutW(
                window,
                message,
                value,
                0,
                SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                1500,
                &mut acknowledged,
            ) != 0)
            .then_some(acknowledged)
    }
}

enum Event {
    Action(Action),
    Balloon,
}

pub struct Tray {
    hwnd: isize,
    interval: Cell<usize>,
    activity: Cell<Option<&'static str>>,
    events: Receiver<Event>,
    balloon: Cell<Action>,
    shutdown: Sender<()>,
    worker: Option<JoinHandle<()>>,
}

impl Tray {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Result<Self> {
        let RawWindowHandle::Win32(window) = cc.window_handle()?.as_raw() else {
            bail!("The main window is unavailable");
        };
        let main_window = window.hwnd.get();
        let (send, events) = mpsc::channel();
        let (shutdown, stop) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("VectorPanel tray".into())
            .spawn(move || {
                if let Err(err) = run(main_window, send, stop, &ready) {
                    let _ = ready.send(Err(err));
                }
            })?;
        let hwnd = started.recv().context("Tray thread did not start")??;
        Ok(Self {
            hwnd,
            interval: Cell::new(0),
            activity: Cell::new(None),
            events,
            balloon: Cell::new(Action::Updates),
            shutdown,
            worker: Some(worker),
        })
    }

    // Hidden Win32 windows don't receive winit's ordinary redraw requests.
    // Schedule no work when automatic checks are off and no jobs are pending.
    pub fn schedule(&self, hidden: bool, busy: bool, automatic: bool, interactive: bool) {
        let delay = match (hidden, busy, automatic) {
            (true, _, _) if interactive => 33,
            (true, true, _) => 500,
            (true, false, true) => 60_000,
            _ => 0,
        };
        if self.interval.get() != delay {
            // SAFETY: this is an integer-only timer request to our tray window.
            if unsafe { PostMessageW(self.hwnd as HWND, SCHEDULE, delay, 0) } != 0 {
                self.interval.set(delay);
            }
        }
    }

    pub fn set_activity(&self, label: Option<&'static str>) {
        if self.activity.get() != label {
            let mut data = icon_data(self.hwnd as HWND);
            data.uFlags = NIF_TIP | NIF_SHOWTIP;
            data.szTip = label.map_or_else(
                || wide("VectorPanel"),
                |s| wide(&format!("VectorPanel · {s}")),
            );
            // SAFETY: the shell copies the bounded text before returning.
            if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } != 0 {
                self.activity.set(label);
            }
        }
    }

    pub fn poll(&self) -> Option<Action> {
        match self.events.try_recv().ok()? {
            Event::Action(action) => Some(action),
            Event::Balloon => Some(self.balloon.get()),
        }
    }

    pub fn notify(&self, title: &str, body: &str, target: Action) -> Result<()> {
        ensure!(
            Action::navigation(target as usize).is_some(),
            "Invalid notification action"
        );
        let mut data = icon_data(self.hwnd as HWND);
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_INFO | NIIF_RESPECT_QUIET_TIME;
        data.szInfoTitle = wide(title);
        data.szInfo = wide(body);
        // SAFETY: the shell copies these fixed-size buffers synchronously.
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } == 0 {
            bail!("Windows could not display a VectorPanel notification")
        }
        self.balloon.set(target);
        Ok(())
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if self.shutdown.send(()).is_ok() {
            // SAFETY: these messages carry no pointers. Only our private
            // shutdown channel authorizes a tray window to act on WM_CLOSE.
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_CANCELMODE, 0, 0);
                if PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0) == 0 {
                    // Never block the main window waiting on an undelivered request.
                    return;
                }
            }
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

// Leave room for a terminator and never split a UTF-16 surrogate pair.
fn wide<const N: usize>(text: &str) -> [u16; N] {
    let mut out = [0; N];
    let mut pos = 0;
    for ch in text.chars() {
        if ch == '\0' || pos + ch.len_utf16() >= N {
            break;
        }
        pos += ch.encode_utf16(&mut out[pos..]).len();
    }
    out
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

fn add_icon(hwnd: HWND) -> bool {
    let mut data = icon_data(hwnd);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = ICON;
    data.szTip = wide("VectorPanel");
    // SAFETY: build.rs sets the app icon to resource 1. LR_SHARED makes
    // Windows own the icon handle, including after an Explorer restart.
    unsafe {
        data.hIcon = LoadImageW(
            GetModuleHandleW(null()),
            std::ptr::without_provenance(1),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        );
        if data.hIcon.is_null()
            || (Shell_NotifyIconW(NIM_ADD, &data) == 0 && Shell_NotifyIconW(NIM_MODIFY, &data) == 0)
        {
            return false;
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION, &data);
    }
    true
}

struct Owner {
    main_window: isize,
    send: Sender<Event>,
    stop: Receiver<()>,
    taskbar_created: u32,
    retries: Cell<u8>,
    closing: Cell<bool>,
}

thread_local! {
    // Immutable after setup. Win32 can reenter the callback from TrackPopupMenu.
    static OWNER: OnceCell<Owner> = const { OnceCell::new() };
}

impl Owner {
    fn wake(&self) {
        // SAFETY: The main window receives a normal, pointer-free paint event.
        // Check process ownership in case shutdown recycled the handle.
        unsafe {
            let hwnd = self.main_window as HWND;
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == std::process::id() {
                PostMessageW(hwnd, WM_PAINT, 0, 0);
            }
        }
    }

    fn emit(&self, event: Event) {
        if self.send.send(event).is_ok() {
            self.wake();
        }
    }

    fn recreate(&self, hwnd: HWND) {
        // Explorer may broadcast TaskbarCreated before it accepts tray icons.
        // SAFETY: this timer belongs to our own window and uses WM_TIMER.
        unsafe {
            KillTimer(hwnd, RETRY);
        }
        if add_icon(hwnd) {
            self.retries.set(0);
        } else if self.retries.get() < 5 && unsafe { SetTimer(hwnd, RETRY, 1000, None) } != 0 {
            self.retries.set(self.retries.get() + 1);
        } else {
            // A hidden application must always have a way back to the UI.
            self.emit(Event::Action(Action::Unavailable));
        }
    }
}

fn run(
    main_window: isize,
    send: Sender<Event>,
    stop: Receiver<()>,
    ready: &Sender<Result<isize>>,
) -> Result<()> {
    let name = class_name()?;
    // SAFETY: the class name is alive until UnregisterClassW. This thread
    // alone owns the hidden window and pumps messages until shutdown.
    unsafe {
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        ensure!(taskbar_created != 0, "Cannot listen for Explorer restarts");
        OWNER.with(|slot| {
            let _ = slot.set(Owner {
                main_window,
                send,
                stop,
                taskbar_created,
                retries: Cell::new(0),
                closing: Cell::new(false),
            });
        });
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        ensure!(
            RegisterClassW(&class) != 0,
            "Cannot register the tray window"
        );
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            name.as_ptr(),
            w!("VectorPanel tray"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            UnregisterClassW(name.as_ptr(), instance);
            bail!("Cannot create the tray window");
        }
        let registered = add_icon(hwnd);
        if registered && ready.send(Ok(hwnd as isize)).is_ok() {
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // If the message pump exits unexpectedly, wake any hidden UI.
            OWNER.with(|slot| {
                if let Some(owner) = slot.get()
                    && !owner.closing.get()
                {
                    owner.emit(Event::Action(Action::Unavailable));
                }
            });
        }
        Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
        DestroyWindow(hwnd);
        UnregisterClassW(name.as_ptr(), instance);
        ensure!(
            registered,
            "Windows could not add the VectorPanel tray icon"
        );
    }
    Ok(())
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: called only by Windows on our message pump thread. Incoming
    // LPARAM/WPARAM values are treated as integers, never as pointers.
    unsafe {
        OWNER.with(|slot| {
            let Some(owner) = slot.get() else {
                return DefWindowProcW(hwnd, msg, wp, lp);
            };
            match msg {
                WM_CLOSE => {
                    if owner.stop.try_recv().is_ok() {
                        owner.closing.set(true);
                        EndMenu();
                        PostQuitMessage(0);
                    }
                }
                SCHEDULE if matches!(wp, 0 | 33 | 500 | 60_000) => {
                    KillTimer(hwnd, REFRESH);
                    if wp != 0 && SetTimer(hwnd, REFRESH, wp as u32, None) == 0 {
                        owner.emit(Event::Action(Action::Unavailable));
                    }
                }
                WM_TIMER if wp == REFRESH => owner.wake(),
                QUERY_CAPTURE => {
                    return 1 + CAPTURE_STATUS.load(std::sync::atomic::Ordering::Relaxed) as isize;
                }
                QUERY_HUD => return metrics::query(wp),
                ACTIVATE => {
                    if let Some(action) = Action::navigation(wp) {
                        owner.emit(Event::Action(action));
                        return 1;
                    }
                }
                // Version 4 packs the icon ID into the high word. Handle
                // legacy right-button release only when no ID is present.
                ICON => match (lp as u16 as u32, lp >> 16) {
                    (NIN_SELECT | NIN_KEYSELECT | WM_LBUTTONUP, _) => {
                        owner.emit(Event::Action(Action::Open))
                    }
                    (WM_CONTEXTMENU, _) | (WM_RBUTTONUP, 0) => {
                        if let Some(action) = menu(hwnd) {
                            owner.emit(Event::Action(action));
                        }
                    }
                    (NIN_BALLOONUSERCLICK, _) => owner.emit(Event::Balloon),
                    _ => {}
                },
                _ if msg == owner.taskbar_created || (msg == WM_TIMER && wp == RETRY) => {
                    owner.recreate(hwnd)
                }
                _ => return DefWindowProcW(hwnd, msg, wp, lp),
            }
            0
        })
    }
}

fn menu(hwnd: HWND) -> Option<Action> {
    // SAFETY: all menu labels are static and NUL-terminated. TrackPopupMenu
    // returns the command synchronously. Always release the private menu.
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return Some(Action::Open);
        }
        AppendMenuW(
            menu,
            MF_STRING,
            Action::Open as usize,
            w!("Open VectorPanel"),
        );
        SetMenuDefaultItem(menu, Action::Open as u32, 0);
        AppendMenuW(
            menu,
            MF_STRING,
            Action::Overlay as usize,
            w!("Open overlay"),
        );
        AppendMenuW(menu, MF_STRING, Action::Updates as usize, w!("Updates"));
        AppendMenuW(menu, MF_STRING, Action::Capture as usize, w!("Capture"));
        AppendMenuW(
            menu,
            MF_STRING,
            Action::Filters as usize,
            w!("Game filters"),
        );
        AppendMenuW(menu, MF_STRING, Action::Settings as usize, w!("Settings"));
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, Action::Exit as usize, w!("Exit"));
        let mut point = POINT::default();
        GetCursorPos(&mut point);
        SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            0,
            hwnd,
            null(),
        ) as usize;
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        if choice == Action::Exit as usize {
            Some(Action::Exit)
        } else {
            Action::navigation(choice)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_strings_are_terminated_without_splitting_scalars() {
        assert_eq!(wide::<4>("ab😀"), [97, 98, 0, 0]);
        assert_eq!(wide::<4>("a😀b"), [97, 0xd83d, 0xde00, 0]);
        assert_eq!(wide::<3>("a\0b"), [97, 0, 0]);
    }

    #[test]
    fn activation_never_accepts_an_exit_request() {
        assert_eq!(Action::navigation(1), Some(Action::Open));
        assert_eq!(Action::navigation(2), Some(Action::Updates));
        assert_eq!(Action::navigation(3), Some(Action::Settings));
        assert_eq!(Action::navigation(9), Some(Action::Filters));
        for id in [
            0,
            Action::Exit as usize,
            Action::Unavailable as usize,
            usize::MAX,
        ] {
            assert_eq!(Action::navigation(id), None);
        }
    }
}
