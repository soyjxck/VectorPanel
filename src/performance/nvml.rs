//! Subset of NVIDIA's public nvml.h for Win64. Resolve from the system directory
//! only. Unsupported metrics remain absent rather than being reported as zero.
use super::{PowerRange, Sample};
use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::{CStr, c_char, c_void},
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{FreeLibrary, HMODULE},
    System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
};

type Device = *mut c_void;
type Status = u32;
type Simple = unsafe extern "C" fn() -> Status;
type Value = unsafe extern "C" fn(Device, *mut u32) -> Status;
type Indexed = unsafe extern "C" fn(Device, u32, *mut u32) -> Status;
type Pair = unsafe extern "C" fn(Device, *mut u32, *mut u32) -> Status;
type Text = unsafe extern "C" fn(Device, *mut c_char, u32) -> Status;
type SetValue = unsafe extern "C" fn(Device, u32) -> Status;
type SetFan = unsafe extern "C" fn(Device, u32, u32) -> Status;
type GetCount = unsafe extern "C" fn(*mut u32) -> Status;
type GetDevice = unsafe extern "C" fn(u32, *mut Device) -> Status;
type GetUsage = unsafe extern "C" fn(Device, *mut Usage) -> Status;
type GetMemory = unsafe extern "C" fn(Device, *mut Memory) -> Status;

#[repr(C)]
#[derive(Default)]
struct Usage {
    gpu: u32,
    memory: u32,
}
#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}

fn check(status: Status) -> Result<()> {
    match status {
        0 => Ok(()),
        3 => bail!("This driver or GPU does not support the request."),
        4 => bail!(
            "NVIDIA denied permission. It normally requires administrator rights for this change."
        ),
        15 => bail!("The GPU is no longer accessible. Check your display driver."),
        other => bail!("NVIDIA returned NVML error {other}."),
    }
}

struct Library(HMODULE);
impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: open() owns one reference, released after nvmlShutdown.
        unsafe { FreeLibrary(self.0) };
    }
}

// SAFETY: Each name below uses its matching C declaration from nvml.h. Function
// pointers stay private to Driver, which owns the module for their lifetime.
macro_rules! symbol {
    ($lib:expr, $name:ident, $ty:ty) => {{
        let name = concat!(stringify!($name), "\0");
        unsafe {
            GetProcAddress($lib.0, name.as_ptr())
                .map(|ptr| std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(ptr))
        }
    }};
}

pub(super) struct Driver {
    _library: Library,
    shutdown: Simple,
    count: GetCount,
    device: GetDevice,
    name: Text,
    uuid: Text,
    usage: Option<GetUsage>,
    memory: Option<GetMemory>,
    temperature: Option<Indexed>,
    clock: Option<Indexed>,
    power: Option<Value>,
    limit: Option<Value>,
    default_limit: Option<Value>,
    limits: Option<Pair>,
    set_power: Option<SetValue>,
    fan_count: Option<Value>,
    fan_speed: Option<Indexed>,
    fan_bounds: Option<Pair>,
    fan_policy: Option<Indexed>,
    fan_target: Option<Indexed>,
    set_fan: Option<SetFan>,
    reset_fan: Option<SetValue>,
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: each Driver owns one successful nvmlInit_v2 reference.
        unsafe { (self.shutdown)() };
    }
}

impl Driver {
    pub fn open() -> Result<Self> {
        // SAFETY: the filename is a constant NUL-terminated UTF-16 string.
        let dll = unsafe {
            LoadLibraryExW(
                windows_sys::w!("nvml.dll"),
                null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        ensure!(
            !dll.is_null(),
            "NVML is unavailable. Check the NVIDIA display driver."
        );
        let lib = Library(dll);
        let init = symbol!(lib, nvmlInit_v2, Simple).context("NVML initialization unavailable.")?;
        let shutdown = symbol!(lib, nvmlShutdown, Simple).context("NVML shutdown unavailable.")?;
        let count =
            symbol!(lib, nvmlDeviceGetCount_v2, GetCount).context("GPU count unavailable.")?;
        let device = symbol!(lib, nvmlDeviceGetHandleByIndex_v2, GetDevice)
            .context("GPU selection unavailable.")?;
        let name = symbol!(lib, nvmlDeviceGetName, Text).context("GPU name unavailable.")?;
        let uuid = symbol!(lib, nvmlDeviceGetUUID, Text).context("GPU identity unavailable.")?;
        // SAFETY: all required functions exist and the library is live.
        check(unsafe { init() })?;
        Ok(Self {
            shutdown,
            count,
            device,
            name,
            uuid,
            usage: symbol!(lib, nvmlDeviceGetUtilizationRates, GetUsage),
            memory: symbol!(lib, nvmlDeviceGetMemoryInfo, GetMemory),
            temperature: symbol!(lib, nvmlDeviceGetTemperature, Indexed),
            clock: symbol!(lib, nvmlDeviceGetClockInfo, Indexed),
            power: symbol!(lib, nvmlDeviceGetPowerUsage, Value),
            limit: symbol!(lib, nvmlDeviceGetPowerManagementLimit, Value),
            default_limit: symbol!(lib, nvmlDeviceGetPowerManagementDefaultLimit, Value),
            limits: symbol!(lib, nvmlDeviceGetPowerManagementLimitConstraints, Pair),
            set_power: symbol!(lib, nvmlDeviceSetPowerManagementLimit, SetValue),
            fan_count: symbol!(lib, nvmlDeviceGetNumFans, Value),
            fan_speed: symbol!(lib, nvmlDeviceGetFanSpeed_v2, Indexed),
            fan_bounds: symbol!(lib, nvmlDeviceGetMinMaxFanSpeed, Pair),
            fan_policy: symbol!(lib, nvmlDeviceGetFanControlPolicy_v2, Indexed),
            fan_target: symbol!(lib, nvmlDeviceGetTargetFanSpeed, Indexed),
            set_fan: symbol!(lib, nvmlDeviceSetFanSpeed_v2, SetFan),
            reset_fan: symbol!(lib, nvmlDeviceSetDefaultFanSpeed_v2, SetValue),
            _library: lib,
        })
    }

    fn devices(&self) -> Result<Vec<Board<'_>>> {
        let mut count = 0;
        // SAFETY: all outputs are initialized and valid for the duration of each call.
        check(unsafe { (self.count)(&mut count) })?;
        ensure!(
            (1..=128).contains(&count),
            "No supported NVIDIA GPU detected."
        );
        let mut boards = Vec::new();
        for i in 0..count {
            let mut device = null_mut();
            if unsafe { (self.device)(i, &mut device) } == 0 && !device.is_null() {
                boards.push(Board {
                    driver: self,
                    device,
                });
            }
        }
        ensure!(!boards.is_empty(), "No accessible NVIDIA GPU detected.");
        Ok(boards)
    }

    pub fn samples(&self) -> Result<Vec<Sample>> {
        let samples: Vec<_> = self
            .devices()?
            .iter()
            .filter_map(|b| b.sample().ok())
            .collect();
        ensure!(!samples.is_empty(), "Could not identify any NVIDIA GPU.");
        Ok(samples)
    }

    pub fn find(&self, uuid: &str) -> Result<Board<'_>> {
        self.devices()?
            .into_iter()
            .find(|board| board.text(self.uuid).as_deref() == Some(uuid))
            .context("The selected GPU is no longer available.")
    }
}

pub(super) struct Board<'a> {
    driver: &'a Driver,
    device: Device,
}

impl Board<'_> {
    fn text(&self, call: Text) -> Option<String> {
        let mut bytes = [0_u8; 128];
        // SAFETY: NVML receives the actual byte length and writes at most that many bytes.
        check(unsafe { call(self.device, bytes.as_mut_ptr().cast(), bytes.len() as u32) }).ok()?;
        let text = CStr::from_bytes_until_nul(&bytes).ok()?.to_string_lossy();
        (!text.is_empty()).then(|| text.into_owned())
    }

    fn value(&self, call: Option<Value>) -> Option<u32> {
        let mut out = 0;
        // SAFETY: the board borrows a live driver and valid output storage.
        (unsafe { call?(self.device, &mut out) } == 0).then_some(out)
    }

    fn indexed(&self, call: Option<Indexed>, index: u32) -> Option<u32> {
        let mut out = 0;
        // SAFETY: index is a sensor, clock or fan ID and the output is writable.
        (unsafe { call?(self.device, index, &mut out) } == 0).then_some(out)
    }

    fn bounds(&self, call: Option<Pair>) -> Option<(u32, u32)> {
        let (mut lo, mut hi) = (0, 0);
        // SAFETY: both outputs point to independent, writable u32 values.
        (unsafe { call?(self.device, &mut lo, &mut hi) } == 0).then_some((lo, hi))
    }

    fn range(&self) -> Option<PowerRange> {
        self.driver.set_power?;
        let (min_mw, max_mw) = self.bounds(self.driver.limits)?;
        let default_mw = self.value(self.driver.default_limit)?;
        let range = PowerRange {
            min_mw,
            default_mw,
            max_mw,
        };
        range.valid().then_some(range)
    }

    pub fn fan_state(&self, fan: u32) -> Option<(u32, u32)> {
        Some((
            self.indexed(self.driver.fan_policy, fan)?,
            self.indexed(self.driver.fan_target, fan)?,
        ))
    }

    fn automatic_fans(&self, count: u32) -> Option<bool> {
        self.driver.set_fan?;
        self.driver.reset_fan?;
        let (min, max) = self.bounds(self.driver.fan_bounds)?;
        if count == 0 || min > 100 || max != 100 {
            return None;
        }
        let mut automatic = true;
        for fan in 0..count {
            let (policy, _) = self.fan_state(fan)?;
            automatic &= policy == 0;
        }
        Some(automatic)
    }

    pub fn sample(&self) -> Result<Sample> {
        let d = self.driver;
        let name = self.text(d.name).context("GPU name unavailable.")?;
        let uuid = self.text(d.uuid).context("GPU identity unavailable.")?;
        let mut usage = Usage::default();
        let mut memory = Memory::default();
        // SAFETY: these are the v1 C layouts, paired with their unversioned getters.
        let gpu_percent = d
            .usage
            .and_then(|f| (unsafe { f(self.device, &mut usage) } == 0).then_some(usage.gpu));
        let memory_ok = d
            .memory
            .is_some_and(|f| unsafe { f(self.device, &mut memory) } == 0);
        let count = self.value(d.fan_count).filter(|n| *n <= 16).unwrap_or(0);
        Ok(Sample {
            name,
            uuid,
            gpu_percent,
            temperature_c: self.indexed(d.temperature, 0),
            graphics_mhz: self.indexed(d.clock, 0),
            memory_mhz: self.indexed(d.clock, 2),
            memory_used_bytes: memory_ok.then_some(memory.used),
            memory_total_bytes: memory_ok.then_some(memory.total),
            power_mw: self.value(d.power),
            power_limit_mw: self.value(d.limit),
            power_range: self.range(),
            fan_percent: (0..count).map(|i| self.indexed(d.fan_speed, i)).collect(),
            automatic_fans: self.automatic_fans(count),
            boost_left: false,
        })
    }

    pub fn power(&self, target: u32) -> Result<u32> {
        let set = self.driver.set_power.context("Power tuning unavailable.")?;
        // SAFETY: caller checked a new identity and range read. The parameter is mW.
        check(unsafe { set(self.device, target) })?;
        let readback = self
            .value(self.driver.limit)
            .context("Power change sent. Could not verify the current limit.")?;
        ensure!(
            target.abs_diff(readback) <= 1,
            "The reported limit differs from the request. Check the current limit."
        );
        Ok(readback)
    }

    pub fn boost(&self, fan: u32) -> Result<()> {
        let set = self.driver.set_fan.context("Fan boost unavailable.")?;
        // SAFETY: caller validated the fan count and automatic policy on this board.
        check(unsafe { set(self.device, fan, 100) })
    }

    pub fn auto(&self, fan: u32) -> Result<()> {
        let set = self
            .driver
            .reset_fan
            .context("Automatic fan control unavailable.")?;
        // SAFETY: fan is a previously boosted index on the same GPU.
        check(unsafe { set(self.device, fan) })?;
        ensure!(
            self.indexed(self.driver.fan_policy, fan) == Some(0),
            "Could not verify automatic fan control."
        );
        Ok(())
    }
}
