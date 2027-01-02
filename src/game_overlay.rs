//! One-way data for an approved in-game renderer. The renderer signals
//! liveness and menu submission only. It cannot request input or capture.
pub mod policy;

use policy::{Catalog, Mode};
use std::{
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{
        ERROR_ALREADY_EXISTS, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
        WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
    System::{
        Memory::{
            CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
            PAGE_READWRITE, UnmapViewOfFile,
        },
        SystemInformation::GetTickCount64,
        Threading::{
            CreateMutexW, OpenEventW, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE,
            WaitForSingleObject,
        },
    },
    UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
};

pub const MENU: u32 = 1;
pub const HUD: u32 = 2;
pub const INDICATOR: u32 = 4;
pub const TOAST: u32 = 8;
pub const RECORDING: u32 = 16;
pub const RIGHT: u32 = 32;
pub const BOTTOM: u32 = 64;
pub const LOCAL_FPS: u32 = 128;

const MAGIC: u32 = 0x3150_4756;
const TTL: Duration = Duration::from_millis(1500);
const PROBE_INTERVAL: Duration = Duration::from_millis(200);
/// How long a renderer that stopped drawing may take to come back.
const INTERRUPTION: Duration = Duration::from_secs(5);

// Keep the layout in sync with the native DLL. No pointers or variable-length
// fields cross the process boundary. Change the namespace on any ABI change.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Row {
    pub key: [u8; 32],
    pub label: [u8; 64],
    pub detail: [u8; 96],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Frame {
    pub magic: u32,
    pub size: u32,
    pub pid: u32,
    pub flags: u32,
    pub tick_ms: u64,
    pub menu_hint: [u8; 64],
    pub indicator: [u8; 128],
    pub toast: [u8; 256],
    pub hud: [[u8; 64]; 8],
    pub rows: [Row; 6],
}

const _: () = assert!(size_of::<Frame>() == 2136);

impl Default for Frame {
    fn default() -> Self {
        Self {
            magic: MAGIC,
            size: size_of::<Self>() as u32,
            pid: 0,
            flags: 0,
            tick_ms: 0,
            menu_hint: [0; 64],
            indicator: [0; 128],
            toast: [0; 256],
            hud: [[0; 64]; 8],
            rows: [Row {
                key: [0; 32],
                label: [0; 64],
                detail: [0; 96],
            }; 6],
        }
    }
}

pub fn put<const N: usize>(dest: &mut [u8; N], text: &str) {
    dest.fill(0);
    let text = text.split_once('\0').map_or(text, |(head, _)| head);
    let count = text.floor_char_boundary(N.saturating_sub(1));
    for (out, byte) in dest[..count].iter_mut().zip(text.bytes()) {
        *out = if byte.is_ascii_control() { b' ' } else { byte };
    }
}

#[derive(Default)]
pub struct Bridge {
    focus: policy::Focus,
    link: Option<Link>,
    missed: Option<(u32, Instant)>,
    undrawn: Option<u32>,
    connected: Option<(u32, Instant)>,
}

impl Bridge {
    pub fn poll(&mut self, enabled: bool, games: &Catalog) -> (Mode, Option<u32>) {
        let pid = if enabled { foreground() } else { None };
        self.poll_focused(pid, games, Instant::now())
    }

    fn poll_focused(
        &mut self,
        pid: Option<u32>,
        games: &Catalog,
        now: Instant,
    ) -> (Mode, Option<u32>) {
        let mode = self.focus.mode(pid, games);
        let active = self.poll_allowed(pid, mode, now);
        (mode, active)
    }

    fn poll_allowed(&mut self, pid: Option<u32>, mode: Mode, now: Instant) -> Option<u32> {
        // The full image path must be approved before looking for any event.
        let pid = pid.filter(|_| mode != Mode::Desktop);
        let active = self.poll_at(pid, now);
        if let Some(pid) = active {
            self.connected = Some((pid, now));
        } else if self.undrawn.is_some() || self.connected.map(|(last, _)| last) != pid {
            self.connected = None;
        }
        active
    }

    /// The focused game's renderer stopped a moment ago and may come back.
    pub fn interrupted(&self, now: Instant) -> bool {
        self.link.is_none()
            && self
                .connected
                .is_some_and(|(_, at)| now.duration_since(at) < INTERRUPTION)
    }

    pub fn menu_failed(&self) -> bool {
        self.undrawn.is_some()
    }

    pub fn menu_ready(&self) -> bool {
        self.link
            .as_ref()
            .is_some_and(|link| link.menu.is_some_and(|m| m.confirmed))
    }

    fn poll_at(&mut self, pid: Option<u32>, now: Instant) -> Option<u32> {
        if self.undrawn != pid {
            self.undrawn = None;
        }
        let Some(pid) = pid else {
            self.link = None;
            self.missed = None;
            return None;
        };
        // Don't bounce straight back into a broken renderer that still
        // pulses. Allow a fresh attempt when the user refocuses this game.
        if self.undrawn.is_some() {
            return None;
        }
        if let Some(link) = &mut self.link {
            if link.pid == pid && link.alive(now) {
                if link.menu_alive(now) {
                    return Some(pid);
                }
                self.undrawn = Some(pid);
                self.link = None;
                return None;
            }
            self.link = None;
        }
        if self
            .missed
            .is_some_and(|(last, at)| last == pid && now.duration_since(at) < PROBE_INTERVAL)
        {
            return None;
        }
        self.missed = Some((pid, now));
        self.link = Some(Link::connect(pid, now)?);
        self.missed = None;
        Some(pid)
    }

    pub fn publish(&mut self, frame: &Frame) -> bool {
        let focused = foreground().filter(|&pid| self.focus.matches(pid));
        self.publish_at(focused, frame, Instant::now())
    }

    fn publish_at(&mut self, pid: Option<u32>, frame: &Frame, now: Instant) -> bool {
        let Some(link) = &mut self.link else {
            return false;
        };
        if Some(link.pid) != pid || now.duration_since(link.last_pulse) > TTL {
            self.link = None;
            return false;
        }
        // Discard any signal left over from a previous menu before writing
        // the first frame of this one. A non-menu frame ends the lease.
        let menu = frame.flags & MENU != 0;
        if !menu {
            link.menu = None;
        } else if link.menu.is_none() {
            link.consume_draw();
            // Even the first write may be contended. Retry for at most
            // one lease rather than losing the request or arming blind keys.
            link.menu = Some(MenuLease {
                since: now,
                confirmed: false,
            });
        }
        // The caller controls only display values. Stamp the header here.
        link.write(Frame {
            magic: MAGIC,
            size: size_of::<Frame>() as u32,
            pid: link.pid,
            tick_ms: unsafe { GetTickCount64() },
            ..*frame
        })
    }
}

fn foreground() -> Option<u32> {
    let mut pid = 0;
    // SAFETY: The OS validates this transient window handle. pid is writable.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    (pid != 0 && pid != std::process::id()).then_some(pid)
}

fn name(pid: u32, suffix: &str) -> Vec<u16> {
    format!("Local\\VectorPanel.Native.1.{pid}.{suffix}\0")
        .encode_utf16()
        .collect()
}

// SAFETY: Callers must pass a new owned handle from a NULL-on-failure API.
unsafe fn owned(handle: HANDLE) -> Option<OwnedHandle> {
    (!handle.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(handle) })
}

#[derive(Clone, Copy)]
struct MenuLease {
    since: Instant,
    confirmed: bool,
}

struct Link {
    pid: u32,
    last_pulse: Instant,
    pulse: OwnedHandle,
    drawn: OwnedHandle,
    menu: Option<MenuLease>,
    lock: OwnedHandle,
    _mapping: OwnedHandle,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl Link {
    fn connect(pid: u32, now: Instant) -> Option<Self> {
        // SAFETY: Names are NUL terminated, all handles are owned and
        // non-inheritable, and both waits here and below have zero timeout.
        unsafe {
            let pulse = owned(OpenEventW(
                SYNCHRONIZATION_SYNCHRONIZE,
                0,
                name(pid, "Pulse").as_ptr(),
            ))?;
            if WaitForSingleObject(pulse.as_raw_handle(), 0) != WAIT_OBJECT_0 {
                return None;
            }
            // A native renderer creates both events before its first pulse.
            // A successful mapping write alone must never enable menu keys.
            let drawn = owned(OpenEventW(
                SYNCHRONIZATION_SYNCHRONIZE,
                0,
                name(pid, "MenuDrawn").as_ptr(),
            ))?;
            let lock_name = name(pid, "Lock");
            let raw = CreateMutexW(null(), 0, lock_name.as_ptr());
            let already_exists = GetLastError() == ERROR_ALREADY_EXISTS;
            let lock = owned(raw)?;
            if already_exists {
                return None;
            }
            let mapping = create_mapping(pid)?;
            let view = MapViewOfFile(
                mapping.as_raw_handle(),
                FILE_MAP_WRITE,
                0,
                0,
                size_of::<Frame>(),
            );
            if view.Value.is_null() {
                return None;
            }
            Some(Self {
                pid,
                last_pulse: now,
                pulse,
                drawn,
                menu: None,
                lock,
                _mapping: mapping,
                view,
            })
        }
    }

    fn alive(&mut self, now: Instant) -> bool {
        // SAFETY: The link owns the event for the duration of this call.
        match unsafe { WaitForSingleObject(self.pulse.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => {
                self.last_pulse = now;
                true
            }
            WAIT_TIMEOUT => now.duration_since(self.last_pulse) <= TTL,
            _ => false,
        }
    }

    fn consume_draw(&self) -> bool {
        // SAFETY: this link owns a synchronized event. Never wait on the renderer.
        unsafe { WaitForSingleObject(self.drawn.as_raw_handle(), 0) == WAIT_OBJECT_0 }
    }

    fn menu_alive(&mut self, now: Instant) -> bool {
        let Some(menu) = self.menu else { return true };
        if self.consume_draw() {
            self.menu = Some(MenuLease {
                since: now,
                confirmed: true,
            });
            return true;
        }
        now.duration_since(menu.since) <= TTL
    }

    fn write(&self, frame: Frame) -> bool {
        let lock = self.lock.as_raw_handle();
        // SAFETY: A full, aligned, writable view lives until Drop. Whichever
        // side owns this mutex has exclusive access. Overwrite all bytes even
        // after abandonment. Never wait for a stalled game or retain a borrow.
        unsafe {
            if !matches!(WaitForSingleObject(lock, 0), WAIT_OBJECT_0 | WAIT_ABANDONED) {
                return false;
            }
            self.view.Value.cast::<Frame>().write_volatile(frame);
            ReleaseMutex(lock) != 0
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        // Invalidate even if a reader still holds a handle. A busy reader
        // drops its own handles and also rejects frames older than the TTL.
        self.write(Frame::default());
        // SAFETY: The single successful mapping is released exactly once.
        unsafe { UnmapViewOfFile(self.view) };
    }
}

fn create_mapping(pid: u32) -> Option<OwnedHandle> {
    // Grant only FILE_MAP_READ (0x4) to subsequent opens by the owner.
    // The creating handle retains write access. Never adopt someone else's
    // section or trust its size, permissions, or underlying file.
    let mut attrs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    let name = name(pid, "Frame");
    // SAFETY: All arguments remain alive until creation returns. The security
    // descriptor converter allocates with LocalAlloc and is paired below.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            windows_sys::w!("D:P(A;;0x4;;;OW)"),
            SDDL_REVISION_1,
            &mut attrs.lpSecurityDescriptor,
            null_mut(),
        ) == 0
        {
            return None;
        }
        let mapping = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            &attrs,
            PAGE_READWRITE,
            0,
            size_of::<Frame>() as u32,
            name.as_ptr(),
        );
        let already_exists = GetLastError() == ERROR_ALREADY_EXISTS;
        LocalFree(attrs.lpSecurityDescriptor);
        owned(mapping).filter(|_| !already_exists)
    }
}

#[cfg(test)]
mod tests;
