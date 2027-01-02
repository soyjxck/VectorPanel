//! Independent opt-in shortcuts. Each enabled chord owns a sleeping Windows queue.
//! Disabling one drops its pending press and releases only that registration.
mod chord;
mod elevation;
pub mod game;
use crate::widgets;
use anyhow::{Context, Result};
pub use chord::{Chord, Modifiers};
use serde::{Deserialize, Serialize};
use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};
use windows_sys::Win32::{
    Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, HWND, WAIT_OBJECT_0},
    System::{
        SystemInformation::GetTickCount64,
        Threading::{CreateEventW, INFINITE, SetEvent},
    },
    UI::{
        Input::{
            GetCurrentInputMessageSource, IMO_HARDWARE, IMO_INJECTED, INPUT_MESSAGE_SOURCE,
            KeyboardAndMouse::{
                GetAsyncKeyState, GetKeyState, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
                RegisterHotKey, UnregisterHotKey, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
            },
        },
        WindowsAndMessaging::{
            GetWindowThreadProcessId, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
            PM_REMOVE, PeekMessageW, PostMessageW, QS_HOTKEY, QS_POSTMESSAGE, WM_HOTKEY, WM_PAINT,
        },
    },
};

// A press the UI could not handle in time must not act later.
const MAX_DELAY_MS: u64 = 1500;

fn now() -> u64 {
    // SAFETY: no pointers or external preconditions.
    unsafe { GetTickCount64() }
}

// MSG.time wraps after about 49 days. Count any delay in the worker queue
// against the same deadline as time spent waiting for the UI thread.
fn press_time(tick: u64, stamp: u32) -> Option<u64> {
    let age = u64::from((tick as u32).wrapping_sub(stamp));
    (age <= MAX_DELAY_MS).then(|| tick.saturating_sub(age))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Action {
    // The General settings switch is the only source of consent for Alt+Z.
    #[serde(skip)]
    Menu,
    Screenshot,
    Photo,
    Filters,
    Mark,
    Metrics,
    Save,
    Replay,
    Record,
}

// RegisterHotKey messages can be posted to a thread by another application.
// Validate the entire message *and* the current chord. Windows doesn't always
// report a source for WM_HOTKEY, so never rely on the origin flag alone.
fn matches_press(
    msg: &MSG,
    id: i32,
    chord: Chord,
    injected: bool,
    down: impl Fn(u16) -> bool,
) -> bool {
    let modifiers = chord.modifiers.mask();
    matches_message(msg, id, chord, injected)
        && down(chord.key)
        && down(VK_MENU) == (modifiers & MOD_ALT != 0)
        && down(VK_CONTROL) == (modifiers & MOD_CONTROL != 0)
        && down(VK_SHIFT) == (modifiers & MOD_SHIFT != 0)
        && !down(VK_LWIN)
        && !down(VK_RWIN)
}

fn matches_message(msg: &MSG, id: i32, chord: Chord, injected: bool) -> bool {
    !injected
        && msg.hwnd.is_null()
        && msg.message == WM_HOTKEY
        && msg.wParam == id as usize
        && (msg.lParam as usize & !(MOD_NOREPEAT as usize))
            == ((usize::from(chord.key) << 16) | chord.modifiers.mask() as usize)
}

#[derive(PartialEq, Eq, Debug)]
enum Verification {
    Ignore,
    Confirmed,
    Unconfirmed,
}

fn verify(msg: &MSG, id: i32, chord: Chord) -> Verification {
    let mut source = INPUT_MESSAGE_SOURCE::default();
    // SAFETY: source is writable. Only check the active chord in direct response
    // to a matching message. Never sample keys on a timer or use the sticky bit.
    let known = unsafe { GetCurrentInputMessageSource(&mut source) } != 0;
    let injected = known && source.originId == IMO_INJECTED;
    if !matches_message(msg, id, chord, injected) {
        return Verification::Ignore;
    }
    if matches_press(msg, id, chord, injected, |key| unsafe {
        GetAsyncKeyState(i32::from(key)) < 0
    }) {
        return Verification::Confirmed;
    }
    if !elevation::foreground_outranks_us() {
        return Verification::Ignore;
    }
    // An elevated game can hide asynchronous key state. Require Windows to
    // corroborate the registered message, either by hardware origin or by
    // the keyboard state associated with this worker's message queue.
    if (known && source.originId == IMO_HARDWARE)
        || matches_press(msg, id, chord, injected, |key| unsafe {
            GetKeyState(i32::from(key)) < 0
        })
    {
        Verification::Confirmed
    } else {
        Verification::Unconfirmed
    }
}

fn verified(msg: &MSG, id: i32, chord: Chord) -> bool {
    verify(msg, id, chord) == Verification::Confirmed
}

// Like rustcap's Hotkey guard, this never leaves the owning worker.
struct Registration(i32);

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: this worker owns the successful thread registration.
        unsafe { UnregisterHotKey(null_mut(), self.0) };
    }
}

// The time of the newest unhandled press, or 0.
#[derive(Default)]
struct Pending(AtomicU64);

impl Pending {
    /// True when the UI has to be woken for this press.
    fn set(&self, tick: u64) -> bool {
        self.0.swap(tick.max(1), Ordering::AcqRel) == 0
    }

    fn take(&self, tick: impl FnOnce() -> u64) -> bool {
        let time = self.0.swap(0, Ordering::AcqRel);
        time != 0 && tick().saturating_sub(time) <= MAX_DELAY_MS
    }
}

pub struct Shortcut {
    pending: Arc<Pending>,
    unconfirmed: Arc<Pending>,
    stop: Arc<OwnedHandle>,
    worker: Option<JoinHandle<()>>,
}

impl Shortcut {
    pub fn register(
        ctx: &widgets::Context,
        hwnd: isize,
        action: Action,
        chord: Chord,
    ) -> Result<Self> {
        if action == Action::Menu {
            anyhow::ensure!(chord == Chord::MENU, "The overlay uses Alt+Z.");
        } else if let Some(reason) = chord.conflict() {
            anyhow::bail!(reason);
        }
        Self::start(ctx, hwnd, chord).map_err(|error| {
            let conflict = error.downcast_ref::<io::Error>().and_then(io::Error::raw_os_error)
                == Some(ERROR_HOTKEY_ALREADY_REGISTERED as i32);
            if conflict {
                anyhow::anyhow!("{chord} is already in use. Free it in the NVIDIA App or the other app using it, then try again.")
            } else {
                error.context(format!("Windows could not register {chord}"))
            }
        })
    }

    fn start(ctx: &widgets::Context, hwnd: isize, chord: Chord) -> Result<Self> {
        // Use a fresh application-range ID even when a thread ID gets recycled.
        let id = 1
            + (getrandom::u32().map_err(|e| anyhow::anyhow!("Cannot allocate shortcut ID. {e}"))?
                % 0xbfff) as i32;
        // SAFETY: unnamed, initially nonsignaled manual-reset event. Both owners
        // keep the handle valid until the wait and shutdown signal have finished.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let stop = Arc::new(unsafe { OwnedHandle::from_raw_handle(event) });
        let signal = stop.clone();
        let pending = Arc::new(Pending::default());
        let flag = pending.clone();
        let unconfirmed = Arc::new(Pending::default());
        let warning = unconfirmed.clone();
        let ctx = ctx.clone();
        let (ready, started) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name(format!("VectorPanel {chord}"))
            .spawn(move || {
                // SAFETY: the null HWND binds this registration to this fresh thread.
                // It never reuses or unregisters another thread's registration.
                let mut msg = MSG::default();
                unsafe {
                    PeekMessageW(&mut msg, null_mut(), 0, 0, 0);
                    if RegisterHotKey(
                        null_mut(),
                        id,
                        chord.modifiers.mask() | MOD_NOREPEAT,
                        chord.key.into(),
                    ) == 0
                    {
                        let _ = ready.send(Err(io::Error::last_os_error()));
                        return;
                    }
                }
                let _guard = Registration(id);
                if ready.send(Ok(())).is_ok() {
                    let handle = signal.as_raw_handle();
                    loop {
                        // SAFETY: one owned handle. Waiting on an event also lets
                        // shutdown win if the message queue is busy or full.
                        let wait = unsafe {
                            MsgWaitForMultipleObjectsEx(
                                1,
                                &handle,
                                INFINITE,
                                QS_HOTKEY | QS_POSTMESSAGE,
                                MWMO_INPUTAVAILABLE,
                            )
                        };
                        if wait != WAIT_OBJECT_0 + 1 {
                            break;
                        }
                        // SAFETY: only inspect this worker's own thread messages.
                        if unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } == 0 {
                            continue;
                        }
                        let Some(pressed) = press_time(now(), msg.time) else {
                            continue;
                        };
                        let event = match verify(&msg, id, chord) {
                            Verification::Confirmed => &flag,
                            Verification::Unconfirmed => &warning,
                            Verification::Ignore => continue,
                        };
                        if event.set(pressed) {
                            wake(&ctx, hwnd);
                        }
                    }
                }
            })?;
        let this = Self {
            pending,
            unconfirmed,
            stop,
            worker: Some(worker),
        };
        started.recv().context("Shortcut worker did not start")??;
        Ok(this)
    }

    pub fn registered(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }

    pub fn pressed(&self) -> bool {
        self.registered() && self.pending.take(now)
    }

    pub fn unconfirmed(&self) -> bool {
        self.registered() && self.unconfirmed.take(now)
    }
}

fn wake(ctx: &widgets::Context, window: isize) {
    ctx.request_repaint_of(widgets::ViewportId::ROOT);
    // A hidden main window needs a native paint as well. Recheck ownership
    // in case the handle was recycled during shutdown.
    let hwnd = window as HWND;
    let mut pid = 0;
    // SAFETY: the PID output is valid and the paint message has no payload.
    unsafe {
        if !hwnd.is_null()
            && GetWindowThreadProcessId(hwnd, &mut pid) != 0
            && pid == std::process::id()
        {
            PostMessageW(hwnd, WM_PAINT, 0, 0);
        }
    }
}

impl Drop for Shortcut {
    fn drop(&mut self) {
        // SAFETY: the owned event is live. Never block waiting for a signal
        // that Windows failed to deliver.
        if unsafe { SetEvent(self.stop.as_raw_handle()) } != 0
            && let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests;
