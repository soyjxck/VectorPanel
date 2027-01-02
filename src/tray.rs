//! A hidden top-level window receives Explorer's tray callbacks, including
//! TaskbarCreated broadcasts. Its message pump remains live while GPUI is hidden.
pub(crate) mod metrics;
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    cell::{Cell, OnceCell},
    io,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{
            CloseHandle, HWND, LPARAM, LRESULT, POINT, WAIT_ABANDONED, WAIT_OBJECT_0, WPARAM,
        },
        Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_STATISTICS, TokenStatistics},
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{CreateMutexW, GetCurrentProcess, OpenProcessToken, WaitForSingleObject},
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
fn instance_name(prefix: &str) -> Result<Vec<u16>> {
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
    Ok(format!("{prefix}.{:x}\0", hash.finalize())
        .encode_utf16()
        .collect())
}

fn class_name() -> Result<Vec<u16>> {
    instance_name("VectorPanel.Tray")
}

/// True if this is the only copy. Otherwise the running copy is asked to open.
/// Call it from the main thread, which owns the lock until the process ends.
pub fn claim(action: Action) -> bool {
    let Ok(name) = instance_name("Local\\VectorPanel.Instance") else {
        return !open_existing(action);
    };
    claim_or_activate(&name, || open_existing(action))
}

fn claim_or_activate(name: &[u16], mut activate: impl FnMut() -> bool) -> bool {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    assert_eq!(name.last(), Some(&0));
    // SAFETY: the name is NUL-terminated and valid through this call.
    let lock = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    if lock.is_null() {
        return !activate();
    }
    // SAFETY: this call to CreateMutexW returned one owned handle.
    let handle = unsafe { OwnedHandle::from_raw_handle(lock) };
    // The other copy may still be opening its tray window, or closing.
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        // SAFETY: handle owns the mutex for the duration of the wait.
        let wait = unsafe { WaitForSingleObject(lock, 100) };
        if matches!(wait, WAIT_OBJECT_0 | WAIT_ABANDONED) {
            // Keep the primary instance's lock for the lifetime of the process.
            std::mem::forget(handle);
            return true;
        }
        if activate() {
            return false;
        }
    }
    false
}

pub fn open_existing(action: Action) -> bool {
    if Action::navigation(action as usize).is_none() {
        return false;
    }
    if let Some(window) = tray_window() {
        let mut pid = 0;
        // SAFETY: Windows checks the handle. Without this permission it may
        // leave the reopened window behind the others.
        unsafe {
            GetWindowThreadProcessId(window, &mut pid);
            AllowSetForegroundWindow(pid);
        }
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

fn tray_window() -> Option<HWND> {
    let class = class_name().ok()?;
    // SAFETY: the class name is NUL-terminated.
    let window = unsafe { FindWindowW(class.as_ptr(), null()) };
    (!window.is_null()).then_some(window)
}

fn send_to_tray(message: u32, value: usize) -> Option<usize> {
    let window = tray_window()?;
    let mut acknowledged = 0;
    // SAFETY: the only payload is a numeric request. Never wait indefinitely
    // on an unresponsive app.
    unsafe {
        (SendMessageTimeoutW(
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
    icon: Arc<AtomicBool>,
    interval: Cell<usize>,
    activity: Cell<Option<&'static str>>,
    events: Receiver<Event>,
    balloon: Cell<Action>,
    shutdown: Sender<()>,
    worker: Option<JoinHandle<()>>,
}

impl Tray {
    pub fn new(cc: &crate::native::CreationContext<'_>) -> Result<Self> {
        let context = cc.context.clone();
        let (send, events) = mpsc::channel();
        let (shutdown, stop) = mpsc::channel();
        let (ready, started) = mpsc::channel();
        let icon = Arc::new(AtomicBool::new(false));
        let shown = icon.clone();
        let worker = thread::Builder::new()
            .name("VectorPanel tray".into())
            .spawn(move || {
                if let Err(err) = run(context, send, stop, shown, &ready) {
                    let _ = ready.send(Err(err));
                }
            })?;
        let hwnd = started.recv().context("Tray thread did not start")??;
        Ok(Self {
            hwnd,
            icon,
            interval: Cell::new(0),
            activity: Cell::new(None),
            events,
            balloon: Cell::new(Action::Updates),
            shutdown,
            worker: Some(worker),
        })
    }

    /// Only hide the window while this is true. The tray window itself stays
    /// open without an icon, so a second launch still finds this copy.
    pub fn visible(&self) -> bool {
        self.icon.load(Ordering::Relaxed)
    }

    // Tray timers also wake the model when Windows suppresses painting.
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
        if !self.visible() {
            self.activity.set(None);
            return;
        }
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

#[derive(Clone, Copy)]
struct Retry {
    failures: u8,
    reported: bool,
}

impl Retry {
    /// The time in ms until the next attempt, and whether to tell the app now.
    fn failed(&mut self) -> (u32, bool) {
        self.failures = self.failures.saturating_add(1);
        if self.failures <= 5 {
            return (1000, false);
        }
        (30_000, !std::mem::replace(&mut self.reported, true))
    }
}

struct Owner {
    context: crate::widgets::Context,
    send: Sender<Event>,
    stop: Receiver<()>,
    taskbar_created: u32,
    icon: Arc<AtomicBool>,
    retry: Cell<Retry>,
    closing: Cell<bool>,
}

thread_local! {
    // Immutable after setup. Win32 can reenter the callback from TrackPopupMenu.
    static OWNER: OnceCell<Owner> = const { OnceCell::new() };
}

impl Owner {
    fn wake(&self) {
        self.context.request_repaint();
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
        let added = add_icon(hwnd);
        self.icon.store(added, Ordering::Relaxed);
        if added {
            self.retry.set(Retry {
                failures: 0,
                reported: false,
            });
            self.wake();
            return;
        }
        let mut retry = self.retry.get();
        let (delay, report) = retry.failed();
        self.retry.set(retry);
        let waiting = unsafe { SetTimer(hwnd, RETRY, delay, None) } != 0;
        if report || !waiting {
            self.lost();
        }
    }

    // A hidden application must always have a way back to the UI.
    fn lost(&self) {
        self.icon.store(false, Ordering::Relaxed);
        self.emit(Event::Action(Action::Unavailable));
    }
}

fn run(
    context: crate::widgets::Context,
    send: Sender<Event>,
    stop: Receiver<()>,
    icon: Arc<AtomicBool>,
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
                context,
                send,
                stop,
                taskbar_created,
                icon,
                // The app reads the first result itself.
                retry: Cell::new(Retry {
                    failures: 0,
                    reported: true,
                }),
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
        OWNER.with(|slot| {
            if let Some(owner) = slot.get() {
                owner.recreate(hwnd);
            }
        });
        if ready.send(Ok(hwnd as isize)).is_ok() {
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
                    owner.lost();
                }
            });
        }
        Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
        DestroyWindow(hwnd);
        UnregisterClassW(name.as_ptr(), instance);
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
                        owner.lost();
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
                WM_TIMER if wp == RETRY => owner.recreate(hwnd),
                _ if msg == owner.taskbar_created => {
                    let mut retry = owner.retry.get();
                    retry.failures = 0;
                    owner.retry.set(retry);
                    owner.recreate(hwnd);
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
    fn simultaneous_launches_choose_one_owner_even_before_the_tray_is_ready() {
        use std::sync::Barrier;
        let name =
            instance_name(&format!("Local\\VectorPanel.Test.{}", std::process::id())).unwrap();
        let launch = Barrier::new(2);
        let finish = Barrier::new(2);
        thread::scope(|scope| {
            let start = || {
                launch.wait();
                let mut attempts = 0;
                let owner = claim_or_activate(&name, || {
                    attempts += 1;
                    attempts == 2
                });
                // Neither thread can release its mutex by exiting early.
                finish.wait();
                (owner, attempts)
            };
            let other = scope.spawn(start);
            let mut results = [start(), other.join().unwrap()];
            results.sort();
            assert_eq!(results, [(false, 2), (true, 0)]);
        });
    }

    #[test]
    fn shell_strings_are_terminated_without_splitting_scalars() {
        assert_eq!(wide::<4>("ab😀"), [97, 98, 0, 0]);
        assert_eq!(wide::<4>("a😀b"), [97, 0xd83d, 0xde00, 0]);
        assert_eq!(wide::<3>("a\0b"), [97, 0, 0]);
    }

    #[test]
    fn a_missing_icon_is_reported_once_and_retried_for_good() {
        let mut retry = Retry {
            failures: 0,
            reported: false,
        };
        for _ in 0..5 {
            assert_eq!(retry.failed(), (1000, false));
        }
        assert_eq!(retry.failed(), (30_000, true));
        for _ in 0..300 {
            assert_eq!(retry.failed(), (30_000, false));
        }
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
