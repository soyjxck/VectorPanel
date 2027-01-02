//! System sensors, sampled on the hardware worker. PDH queries adapted from
//! RustBurner rust/platform/src/sensors/native.rs (MIT, Copyright (c) 2026
//! Afterglow contributors). Optional read-only RustBurner telemetry complements
//! Windows processor and memory counters and never participates in GPU writes.
mod wire;
use serde::Deserialize;
use std::ptr::{null, null_mut};
use windows_sys::Win32::System::{
    Performance::*,
    SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
};

#[derive(Clone, Debug, Default)]
pub struct Readings {
    pub load: Option<f64>,
    pub mhz: Option<f64>,
    pub ram_gib: Option<f64>,
    pub temperature: Option<f64>,
    pub power: Option<f64>,
    pub feed: Option<u32>,
    pub feed_error: Option<&'static str>,
}

pub(super) struct Processor {
    query: PDH_HQUERY,
    idle: Option<PDH_HCOUNTER>,
    frequency: Option<PDH_HCOUNTER>,
    previous: bool,
}

impl Processor {
    pub(super) fn open() -> Option<Self> {
        let mut query = null_mut();
        // SAFETY: null selects live local values and the query pointer is writable.
        if unsafe { PdhOpenQueryW(null(), 0, &mut query) } != 0 || query.is_null() {
            return None;
        }
        let add = |name| {
            let mut counter = null_mut();
            // SAFETY: the names below are static, NUL-terminated UTF-16.
            let status = unsafe { PdhAddEnglishCounterW(query, name, 0, &mut counter) };
            (status == 0 && !counter.is_null()).then_some(counter)
        };
        Some(Self {
            query,
            idle: add(windows_sys::w!(
                r"\Processor Information(_Total)\% Idle Time"
            )),
            // Processor Frequency stays near the base clock on CPUs that boost
            // by themselves. Older Windows versions have nothing better.
            frequency: add(windows_sys::w!(
                r"\Processor Information(_Total)\Actual Frequency"
            ))
            .or_else(|| {
                add(windows_sys::w!(
                    r"\Processor Information(_Total)\Processor Frequency"
                ))
            }),
            previous: false,
        })
    }

    fn read(&mut self, data: &mut Readings) {
        const NO_CAP_100: PDH_FMT = 0x8000;
        let number = |counter: Option<PDH_HCOUNTER>| {
            let mut value = PDH_FMT_COUNTERVALUE::default();
            // SAFETY: handle lifetime follows the worker-owned PDH query.
            let result = unsafe {
                PdhGetFormattedCounterValue(
                    counter?,
                    PDH_FMT_DOUBLE | NO_CAP_100,
                    null_mut(),
                    &mut value,
                )
            };
            if result != 0
                || !matches!(value.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA)
            {
                return None;
            }
            // SAFETY: PDH returned a valid double, per the requested format.
            Some(unsafe { value.Anonymous.doubleValue })
        };
        // SAFETY: only the worker accesses this open query.
        let ok = unsafe { PdhCollectQueryData(self.query) } == 0;
        let previous = std::mem::replace(&mut self.previous, ok);
        if ok {
            if previous {
                data.load = number(self.idle)
                    .filter(|v| (-0.1..=100.1).contains(v))
                    .map(|v| (100. - v).clamp(0., 100.));
            }
            data.mhz = number(self.frequency).filter(|v| (1.0..=20_000.).contains(v));
        }
    }
}

impl Drop for Processor {
    fn drop(&mut self) {
        // SAFETY: this query owns its counters and is closed once.
        unsafe { PdhCloseQuery(self.query) };
    }
}

pub(super) fn read(cpu: &mut Option<Processor>, feed: Option<u32>) -> Readings {
    let mut data = Readings {
        feed,
        ..Default::default()
    };
    if let Some(cpu) = cpu {
        cpu.read(&mut data)
    }
    let mut memory = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the struct has its documented size and is writable.
    if unsafe { GlobalMemoryStatusEx(&mut memory) } != 0 && memory.ullTotalPhys > 0 {
        data.ram_gib = memory
            .ullTotalPhys
            .checked_sub(memory.ullAvailPhys)
            .map(|v| v as f64 / 1_073_741_824.);
    }
    if let Some(index) = feed {
        match rustburner(index) {
            Ok(packet) => {
                data.temperature = packet.cpu_temp_c.filter(|v| (-273.15..=300.).contains(v));
                data.power = packet.cpu_power_w.filter(|v| (0.0..=20_000.).contains(v));
                if data.temperature.is_none() && data.power.is_none() {
                    data.feed_error = Some(
                        "RustBurner is connected. Enable HWiNFO CPU sensors in RustBurner to share temperature and power.",
                    );
                }
            }
            Err(e) => data.feed_error = Some(e),
        }
    }
    data
}

#[derive(Deserialize)]
struct Frame {
    poll_ms: u64,
    sample: Sample,
}
#[derive(Deserialize)]
struct Sample {
    index: u32,
    time_ms: i64,
    system: Host,
}
#[derive(Deserialize)]
struct Host {
    sampled_at_ms: i64,
    cpu_temp_c: Option<f64>,
    cpu_power_w: Option<f64>,
}

fn rustburner(index: u32) -> Result<Host, &'static str> {
    let view = wire::View::open(&wire::name(index)).map_err(|_| {
        "Enable sensor sharing in RustBurner → Settings → Integrations and check the GPU number."
    })?;
    let packet = wire::packets(&view, 1)
        .ok()
        .and_then(|mut p| p.pop())
        .ok_or("Waiting for RustBurner samples.")?;
    decode(&packet, index, chrono::Utc::now().timestamp_millis())
}

fn decode(bytes: &[u8], index: u32, now: i64) -> Result<Host, &'static str> {
    let frame: Frame =
        serde_json::from_slice(bytes).map_err(|_| "Waiting for RustBurner CPU readings.")?;
    let sample = frame.sample;
    if sample.index != index || !(100..=5000).contains(&frame.poll_ms) {
        return Err("Invalid RustBurner measurement.");
    }
    let fresh =
        |stamp: i64, max: i64| stamp > 0 && (-250..=max).contains(&now.saturating_sub(stamp));
    if !fresh(sample.time_ms, (3 * frame.poll_ms as i64).max(2500))
        || !fresh(sample.system.sampled_at_ms, 3500)
    {
        return Err("RustBurner readings expired.");
    }
    Ok(sample.system)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_wrong_or_stale_feeds() {
        let packet = br#"{"poll_ms":500,"sample":{"index":0,"time_ms":10000,
          "system":{"sampled_at_ms":7000,"cpu_temp_c":36.5,"cpu_power_w":0.0}}}"#;
        let host = decode(packet, 0, 10001).unwrap();
        assert_eq!((host.cpu_temp_c, host.cpu_power_w), (Some(36.5), Some(0.)));
        assert!(decode(packet, 1, 10001).is_err());
        assert!(decode(packet, 0, 11000).is_err());
        assert!(decode(packet, 0, 9500).is_err());
    }
}
