//! Temporary menu controls. A fresh thread owns all six registrations for a
//! single foreground game window. No input or commands come from the renderer.
use super::{Chord, Modifiers, Registration, verified};
use std::{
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
    Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        SystemInformation::GetTickCount64,
        Threading::{CreateEventW, SetEvent},
    },
    UI::{
        Input::KeyboardAndMouse::{MOD_ALT, MOD_NOREPEAT, RegisterHotKey, VK_1},
        WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, MSG, MWMO_INPUTAVAILABLE,
            MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_HOTKEY, QS_POSTMESSAGE,
        },
    },
};

const SLOTS: usize = 6;
const LEASE_MS: u64 = 1000;
const MAX_AGE_MS: u32 = 250;

fn now() -> u64 {
    // SAFETY: no pointers or external preconditions.
    unsafe { GetTickCount64() }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    pid: u32,
    window: isize,
}

impl Target {
    fn foreground(pid: u32) -> Option<Self> {
        if pid == 0 || pid == std::process::id() || cfg!(feature = "ui-smoke-test") {
            return None;
        }
        let mut owner = 0;
        // SAFETY: the HWND is opaque and owner is a writable PID.
        let window = unsafe { GetForegroundWindow() };
        if window.is_null()
            || unsafe { GetWindowThreadProcessId(window, &mut owner) } == 0
            || owner != pid
        {
            return None;
        }
        Some(Self {
            pid,
            window: window as isize,
        })
    }
}

fn chord(slot: usize) -> Chord {
    Chord {
        modifiers: Modifiers::Alt,
        key: VK_1 + slot as u16,
    }
}

fn register(slot: usize) -> Option<Registration> {
    // Keep independently random IDs in disjoint parts of the app range.
    let id = 1 + slot as i32 + SLOTS as i32 * (getrandom::u32().ok()? % 8191) as i32;
    // SAFETY: this new thread owns the registration. A conflict leaves the
    // original global binding alone and only disables this menu row.
    let ok = unsafe {
        RegisterHotKey(
            null_mut(),
            id,
            MOD_ALT | MOD_NOREPEAT,
            chord(slot).key.into(),
        )
    };
    (ok != 0).then(|| Registration(id))
}

struct Press {
    slot: usize,
    time: u32,
}

impl Press {
    fn fresh(&self, tick: u64) -> bool {
        // MSG.time is a 32-bit system tick count and wraps every ~49 days.
        (tick as u32).wrapping_sub(self.time) <= MAX_AGE_MS
    }
}

fn identify(
    keys: &[Option<Registration>; SLOTS],
    msg: &MSG,
    tick: u64,
    verify: impl FnOnce(&MSG, i32, Chord) -> bool,
) -> Option<Press> {
    let slot = keys.iter().position(|entry| {
        entry
            .as_ref()
            .is_some_and(|key| key.0 as usize == msg.wParam)
    })?;
    let press = Press {
        slot,
        time: msg.time,
    };
    (press.fresh(tick) && verify(msg, msg.wParam as i32, chord(slot))).then_some(press)
}

struct Session {
    target: Target,
    active: [bool; SLOTS],
    pending: mpsc::Receiver<Press>,
    stop: Arc<OwnedHandle>,
    renewed: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
}

impl Session {
    fn start(target: Target) -> Option<Self> {
        // SAFETY: unnamed manual-reset event shared with one worker.
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return None;
        }
        let stop = Arc::new(unsafe { OwnedHandle::from_raw_handle(event) });
        let signal = stop.clone();
        let renewed = Arc::new(AtomicU64::new(now()));
        let lease = renewed.clone();
        let (ready, started) = mpsc::sync_channel(1);
        let (send, pending) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("VectorPanel game menu".into())
            .spawn(move || {
                let mut msg = MSG::default();
                // SAFETY: initializes this worker's own thread message queue.
                unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, 0) };
                if Target::foreground(target.pid) != Some(target) {
                    return;
                }
                let keys = std::array::from_fn(register);
                if ready.send(keys.each_ref().map(Option::is_some)).is_err() {
                    return;
                }
                let handle = signal.as_raw_handle();
                loop {
                    // SAFETY: signal keeps the handle live. Periodically release
                    // all keys on focus loss or a stalled VectorPanel UI.
                    let wait = unsafe {
                        MsgWaitForMultipleObjectsEx(
                            1,
                            &handle,
                            50,
                            QS_HOTKEY | QS_POSTMESSAGE,
                            MWMO_INPUTAVAILABLE,
                        )
                    };
                    if (wait != WAIT_OBJECT_0 + 1 && wait != WAIT_TIMEOUT)
                        || Target::foreground(target.pid) != Some(target)
                        || now().saturating_sub(lease.load(Ordering::Acquire)) > LEASE_MS
                    {
                        break;
                    }
                    // SAFETY: only remove messages from this worker's own queue.
                    if wait != WAIT_TIMEOUT
                        && unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) } != 0
                        && let Some(press) = identify(&keys, &msg, now(), verified)
                    {
                        let _ = send.try_send(press);
                    }
                }
            })
            .ok()?;
        Some(Self {
            target,
            active: started.recv().ok()?,
            pending,
            stop,
            renewed,
            worker: Some(worker),
        })
    }

    fn live(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| !worker.is_finished())
    }

    fn renew(&self) -> bool {
        let tick = now();
        if self.live() && tick.saturating_sub(self.renewed.load(Ordering::Acquire)) <= LEASE_MS {
            self.renewed.store(tick, Ordering::Release);
            return true;
        }
        false
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: stop is still owned. Join before another session registers.
        if unsafe { SetEvent(self.stop.as_raw_handle()) } != 0
            && let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
    }
}

#[derive(Default)]
pub struct Keys {
    requested: Option<u32>,
    session: Option<Session>,
}

impl Keys {
    /// Pass None as soon as the menu closes or the game disconnects.
    pub fn set_target(&mut self, pid: Option<u32>) {
        if self.requested != pid {
            self.session = None;
            self.requested = pid;
            self.session = pid.and_then(Target::foreground).and_then(Session::start);
        } else {
            self.refresh();
        }
    }

    fn refresh(&mut self) {
        if let Some(session) = &self.session
            && (Target::foreground(session.target.pid) != Some(session.target) || !session.renew())
        {
            // Don't re-arm from a stale frame. Require a fresh menu open.
            self.session = None;
        }
    }

    pub fn available(&self, index: usize) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.active.get(index) == Some(&true) && session.live())
    }

    pub fn poll(&mut self) -> Option<usize> {
        self.refresh();
        let press = self.session.as_ref()?.pending.try_recv().ok()?;
        (press.fresh(now()) && self.available(press.slot)).then_some(press.slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay_key::matches_press;
    use std::mem::ManuallyDrop;
    use windows_sys::Win32::UI::{
        Input::KeyboardAndMouse::{MOD_CONTROL, VK_MENU},
        WindowsAndMessaging::WM_HOTKEY,
    };

    fn message(slot: usize) -> MSG {
        MSG {
            message: WM_HOTKEY,
            wParam: 27 + slot,
            lParam: ((u32::from(chord(slot).key) << 16) | MOD_ALT) as isize,
            time: 100,
            ..Default::default()
        }
    }

    #[test]
    fn only_registered_rows_and_matching_chords_can_trigger() {
        // Synthetic IDs must never reach UnregisterHotKey.
        let keys = ManuallyDrop::new(std::array::from_fn(|slot| {
            (slot != 2).then(|| Registration(27 + slot as i32))
        }));
        let check = |msg: &MSG, injected, alt| {
            identify(&keys, msg, 105, |msg, id, chord| {
                matches_press(msg, id, chord, injected, |k| {
                    (k == VK_MENU && alt) || k == chord.key
                })
            })
            .map(|press| press.slot)
        };
        for slot in 0..SLOTS {
            assert_eq!(chord(slot).to_string(), format!("Alt+{}", slot + 1));
            let msg = message(slot);
            assert_eq!(check(&msg, false, true), (slot != 2).then_some(slot));
            assert_eq!(check(&msg, true, true), None);
            assert_eq!(check(&msg, false, false), None);
        }
        let mut msg = message(0);
        msg.wParam += 1;
        assert_eq!(check(&msg, false, true), None);
        msg.wParam -= 1;
        msg.lParam |= MOD_CONTROL as isize;
        assert_eq!(check(&msg, false, true), None);
        assert_eq!(check(&message(SLOTS), false, true), None);
    }

    #[test]
    fn stale_input_is_rejected_on_both_sides_of_the_queue_even_at_tick_wrap() {
        let keys = ManuallyDrop::new(std::array::from_fn(|slot| {
            Some(Registration(27 + slot as i32))
        }));
        let mut msg = message(1);
        msg.time = u32::MAX - 80;
        let tick = u64::from(u32::MAX) + 1;
        let pending = identify(&keys, &msg, tick, |_, _, _| true).unwrap();
        assert!(!pending.fresh(tick + u64::from(MAX_AGE_MS)));
        assert!(
            identify(&keys, &msg, tick + u64::from(MAX_AGE_MS), |_, _, _| {
                panic!("stale messages must not request a key-state check")
            })
            .is_none()
        );
        assert!(!pending.fresh(u64::from(msg.time) - 1));
    }

    #[test]
    fn inactive_and_invalid_targets_never_arm_or_report_actions() {
        let mut keys = Keys::default();
        for target in [None, Some(0), Some(std::process::id()), None] {
            keys.set_target(target);
            assert!(!keys.available(0));
            assert!(!keys.available(usize::MAX));
            assert_eq!(keys.poll(), None);
            assert!(keys.session.is_none());
        }
    }
}
