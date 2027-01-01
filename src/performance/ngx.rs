//! Read-only driver feedback for one running game. This API describes NGX
//! overrides. Never infer an in-game model from a file or a saved DRS value.
//! https://github.com/NVIDIA/nvapi/blob/main/nvapi.h#L19654-L19734
//! https://github.com/NVIDIA/nvapi/blob/main/nvapi_interface.h#L429
use super::frames::{Game, process::alive};
use nvidia_profile_sys as nv;
use std::{
    ffi::c_void,
    mem::{offset_of, transmute},
    ptr::null_mut,
    sync::{
        Arc, Mutex,
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
};

const INITIALIZED: u64 = 1;
const ENABLED: u64 = 1 << 1;
const EXISTS: u64 = 1 << 2;
const LOADED: u64 = 1 << 3;
const SELECTED: u64 = 1 << 4;
const PRESET: u64 = 1 << 5;
const PERF_MODE: u64 = 1 << 6;
const SCALING_RATIO: u64 = 1 << 7;
const CREATED: u64 = 1 << 9;
const EVALUATE: u64 = 1 << 10;
const FG_MODE: u64 = 1 << 13;
const DLAA: u64 = 1 << 14;
const MULTI_FRAME: u64 = 1 << 15;
const FAILED: u64 = 1 << 16;
const DENIED: u64 = 1 << 17;
const PROFILE_ERROR: u64 = 1 << 18;
const NOT_FOUND: u64 = 1 << 19;
const LOAD_ERROR: u64 = 1 << 20;
const ERRORS: u64 = FAILED | DENIED | PROFILE_ERROR | NOT_FOUND | LOAD_ERROR;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Unknown,
    Initialized,
    Enabled,
    Available,
    Loaded,
    Selected,
    Created,
    Evaluated,
    Error(&'static str),
}

impl Phase {
    fn from_flags(flags: u64) -> Self {
        // Some drivers retain earlier success bits alongside later errors.
        for (flag, phase) in [
            (DENIED, Self::Error("Override denied")),
            (PROFILE_ERROR, Self::Error("Profile error")),
            (NOT_FOUND, Self::Error("Override missing")),
            (LOAD_ERROR, Self::Error("Load failed")),
            (FAILED, Self::Error("Override failed")),
            (EVALUATE, Self::Evaluated),
            (CREATED, Self::Created),
            (SELECTED, Self::Selected),
            (LOADED, Self::Loaded),
            (ENABLED, Self::Enabled),
            (INITIALIZED, Self::Initialized),
            (EXISTS, Self::Available),
        ] {
            if flags & flag != 0 {
                return phase;
            }
        }
        Self::Unknown
    }

    pub fn evaluated(self) -> Option<u8> {
        (self == Self::Evaluated).then_some(1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Feedback {
    pub sr: Phase,
    pub rr: Phase,
    pub fg: Phase,
    // NGX exposes a single set of SR/RR fields for this process.
    pub preset: Option<u32>,
    pub mode: Option<u32>,
    pub dlaa: bool,
    pub scale: Option<f32>,
    pub fg_preset: Option<u32>,
    pub fg_mode: Option<u32>,
    pub fg_count_target: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    Reading,
    Unavailable,
    GameUnavailable,
    NoFeedback,
    Stale,
    Failed(i32),
    Report(Feedback),
}

// V1 and V2 have the same layout through frameGenerationMode. V1 ends
// with two reserved u32s, V2 with ten. Always zero the entire allocation.
#[derive(Default)]
#[repr(C, align(8))]
struct Packet {
    version: u32,
    pid: u32,
    sr: u64,
    rr: u64,
    fg: u64,
    scale: f32,
    mode: u32,
    preset: u32,
    fg_count: u32,
    fg_preset: u32,
    fg_mode: u32,
    reserved: [u64; 5],
}

const V1: u32 = 0x10040;
const V2: u32 = 0x20060;
const _: () = {
    assert!(size_of::<Packet>() == 96);
    assert!(offset_of!(Packet, sr) == 8 && offset_of!(Packet, scale) == 32);
    assert!(offset_of!(Packet, fg_mode) == 52 && offset_of!(Packet, reserved) == 56);
};

impl Packet {
    fn decode(self) -> Status {
        if self.sr | self.rr | self.fg == 0 {
            return Status::NoFeedback;
        }
        let valid = |mask: u64| if mask & ERRORS == 0 { mask } else { 0 };
        let shared = valid(self.sr) | valid(self.rr);
        let fg = valid(self.fg);
        Status::Report(Feedback {
            sr: Phase::from_flags(self.sr),
            rr: Phase::from_flags(self.rr),
            fg: Phase::from_flags(self.fg),
            preset: (shared & PRESET != 0).then_some(self.preset),
            mode: (shared & PERF_MODE != 0).then_some(self.mode),
            dlaa: shared & DLAA != 0,
            scale: (shared & SCALING_RATIO != 0 && self.scale.is_finite() && self.scale > 0.)
                .then_some(self.scale),
            fg_preset: (fg & PRESET != 0).then_some(self.fg_preset),
            fg_mode: (fg & FG_MODE != 0).then_some(self.fg_mode),
            fg_count_target: (fg & MULTI_FRAME != 0 && self.fg_count > 0).then_some(self.fg_count),
        })
    }
}

fn query(pid: u32, version: &mut u32, mut get: impl FnMut(&mut Packet) -> i32) -> Status {
    if pid == 0 {
        return Status::GameUnavailable;
    }
    loop {
        let mut packet = Packet {
            version: *version,
            pid,
            ..Default::default()
        };
        match get(&mut packet) {
            0 if packet.pid == pid && packet.version == *version => return packet.decode(),
            0 => return Status::NoFeedback,
            -9 if *version == V2 => *version = V1, // NVAPI_INCOMPATIBLE_STRUCT_VERSION
            -121 => return Status::NoFeedback,     // NVAPI_DATA_NOT_FOUND
            -3 | -104 => return Status::Unavailable, // NO_IMPLEMENTATION / NOT_SUPPORTED
            status => return Status::Failed(status),
        }
    }
}

type Query = unsafe extern "C" fn(u32) -> *const c_void;
type GetState = unsafe extern "C" fn(*mut Packet) -> i32;

struct Driver(HMODULE);
impl Driver {
    fn open() -> Option<Self> {
        if !cfg!(target_arch = "x86_64") {
            return None;
        }
        // SAFETY: fixed system module. The successful reference and matching
        // NVAPI initialization remain owned by the worker through its last read.
        unsafe {
            let dll = LoadLibraryExW(
                windows_sys::w!("nvapi64.dll"),
                null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            if dll.is_null() {
                return None;
            }
            if nv::NvAPI_Initialize() != nv::NVAPI_OK {
                FreeLibrary(dll);
                return None;
            }
            Some(Self(dll))
        }
    }

    fn reader(&self) -> Option<impl Fn(&mut Packet) -> i32 + '_> {
        // SAFETY: 0x3fd96fba is the published GetNGXOverrideState interface.
        // The closure borrows the loaded library, and the packet is writable.
        unsafe {
            let query: Query = transmute(GetProcAddress(
                self.0,
                c"nvapi_QueryInterface".as_ptr().cast(),
            )?);
            let addr = query(0x3fd9_6fba);
            if addr.is_null() {
                return None;
            }
            let read = transmute::<*const c_void, GetState>(addr);
            Some(move |packet: &mut Packet| read(packet))
        }
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: paired with Driver::open after all calls on this worker.
        unsafe {
            nv::NvAPI_Unload();
            FreeLibrary(self.0);
        }
    }
}

struct Latest {
    at: Instant,
    state: Status,
}
impl Latest {
    fn current(&self, now: Instant) -> Status {
        if now.duration_since(self.at) >= Duration::from_secs(3)
            && matches!(
                self.state,
                Status::Report(_) | Status::Reading | Status::NoFeedback
            )
        {
            Status::Stale
        } else {
            self.state
        }
    }
}

/// One worker only while a target is selected and performance data is needed.
/// Its lifetime is independent of the fan control worker and PresentMon.
pub struct Monitor {
    pub game: Game,
    latest: Arc<Mutex<Latest>>,
    _stop: Sender<()>,
}

impl Monitor {
    pub fn start(game: Game) -> std::io::Result<Self> {
        let (stop, running) = mpsc::channel();
        let latest = Arc::new(Mutex::new(Latest {
            at: Instant::now(),
            state: Status::Reading,
        }));
        let share = latest.clone();
        let target = game.clone();
        thread::Builder::new()
            .name("ngx-feedback".into())
            .spawn(move || {
                let publish = |state| {
                    if let Ok(mut data) = share.lock() {
                        *data = Latest {
                            at: Instant::now(),
                            state,
                        };
                    }
                };
                let Ok(process) = target.open() else {
                    return publish(Status::GameUnavailable);
                };
                let Some(driver) = Driver::open() else {
                    return publish(Status::Unavailable);
                };
                let Some(get) = driver.reader() else {
                    return publish(Status::Unavailable);
                };
                let mut version = V2;
                while alive(&process) {
                    let state = query(target.pid, &mut version, &get);
                    if !alive(&process) {
                        break;
                    }
                    publish(state);
                    if !matches!(
                        running.recv_timeout(Duration::from_secs(1)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        return;
                    }
                }
                publish(Status::GameUnavailable);
            })?;
        Ok(Self {
            game,
            latest,
            _stop: stop,
        })
    }

    pub fn status(&self) -> Status {
        self.latest
            .lock()
            .map_or(Status::Stale, |data| data.current(Instant::now()))
    }
}

#[cfg(test)]
mod tests;
