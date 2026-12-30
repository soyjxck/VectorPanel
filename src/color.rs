//! NVIDIA display output via the public NvAPI_Disp_ColorControl API. A preview
//! is a real change. A worker restores the previous output on timeout or close.
use anyhow::{Context, Result, ensure};
use nvidia_profile_sys as nv;
use std::{
    ffi::{CString, c_char},
    sync::mpsc,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

// nvidia-profile-sys links NVIDIA's static library but only declares the DRS
// subset. These signatures and NV_COLOR_DATA_V5 match NVIDIA's nvapi.h.
unsafe extern "C" {
    fn NvAPI_DISP_GetDisplayIdByDisplayName(name: *const c_char, id: *mut u32) -> i32;
    fn NvAPI_Disp_ColorControl(id: u32, color: *mut ColorData) -> i32;
}

#[repr(u8)]
#[derive(Clone, Copy)]
enum Command {
    Get = 1,
    Set = 2,
    IsSupported = 3,
    GetDefault = 4,
}

#[repr(C)]
struct ColorData {
    version: u32,
    size: u16,
    cmd: u8,
    data: Output,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Output {
    format: u8,
    colorimetry: u8,
    range: u8,
    bpc: u32,
    policy: u32,
    desktop_depth: u32,
}

const _: () = assert!(size_of::<ColorData>() == 24 && std::mem::offset_of!(ColorData, data) == 8);
const RGB: u8 = 0;
const AUTO: u8 = 0xff;
const USER: u32 = 0;
const BEST_QUALITY: u32 = 1;
const FORMATS: [&str; 4] = ["RGB", "YCbCr 4:2:2", "YCbCr 4:4:4", "YCbCr 4:2:0"];
const BITS: [u32; 6] = [0, 6, 8, 10, 12, 16];

impl Output {
    fn valid(self) -> bool {
        self.format < 4
            && (1..=5).contains(&self.bpc)
            && self.policy <= BEST_QUALITY
            && self.range <= 1
    }

    pub fn automatic(self) -> bool {
        self.policy == BEST_QUALITY
    }

    pub fn format(self) -> &'static str {
        FORMATS[self.format as usize]
    }

    pub fn bits(self) -> u32 {
        BITS[self.bpc as usize]
    }

    pub fn range(self) -> &'static str {
        if self.range == 0 { "Full" } else { "Limited" }
    }

    pub fn rgb(self) -> bool {
        self.format == RGB
    }

    pub fn summary(self) -> String {
        format!(
            "{}  ·  {} bpc  ·  {}",
            self.format(),
            self.bits(),
            self.range()
        )
    }

    fn matches(self, requested: Output) -> bool {
        self.format == requested.format
            && self.bpc == requested.bpc
            && self.range == requested.range
            && self.policy == requested.policy
            && (requested.colorimetry == AUTO || self.colorimetry == requested.colorimetry)
    }

    // Preserve the active colour space across bit depth and range changes.
    // A switch between RGB and YCbCr can require a different colour matrix.
    fn manual(self, format: u8, bpc: u32, range: u8) -> Output {
        let colorimetry = match (self.rgb(), format == RGB, self.colorimetry) {
            (true, false, 8) => 9, // BT.2020 RGB -> BT.2020 YCC
            (false, true, 9 | 10) => 8,
            (from, to, value) if from == to => value,
            _ => AUTO,
        };
        Output {
            format,
            colorimetry,
            bpc,
            range,
            policy: USER,
            desktop_depth: 0,
        }
    }
}

struct Driver {
    id: u32,
    device: CString,
}

impl Driver {
    fn open(device: &str) -> Result<Self> {
        let device = CString::new(device)?;
        // SAFETY: NVAPI maintains a reference count. Drop releases this reference.
        ensure!(
            unsafe { nv::NvAPI_Initialize() } == nv::NVAPI_OK,
            "NVIDIA driver unavailable."
        );
        let mut driver = Self { id: 0, device };
        driver.id = driver.display_id()?;
        Ok(driver)
    }

    fn display_id(&self) -> Result<u32> {
        let mut id = 0;
        // SAFETY: the device name is NUL-terminated and id points to writable storage.
        let result = unsafe { NvAPI_DISP_GetDisplayIdByDisplayName(self.device.as_ptr(), &mut id) };
        ensure!(
            result == nv::NVAPI_OK && id != 0,
            "NVIDIA does not control this display."
        );
        Ok(id)
    }

    fn command(&self, cmd: Command, data: Output) -> Result<Output> {
        let size = size_of::<ColorData>() as u16;
        let mut request = ColorData {
            version: (5 << 16) | u32::from(size),
            size,
            cmd: cmd as u8,
            data,
        };
        // SAFETY: NVAPI is initialised, the structure is writable and its size
        // and version describe the V5 ABI. No pointers escape this call.
        let result = unsafe { NvAPI_Disp_ColorControl(self.id, &mut request) };
        ensure!(
            result == nv::NVAPI_OK,
            "NVIDIA colour control unavailable (code {result})."
        );
        // NV_DESKTOP_COLOR_DEPTH_DEFAULT keeps the Windows desktop/HDR mode.
        // Never feed a GET_DEFAULT desktop format back into SET.
        request.data.desktop_depth = 0;
        Ok(request.data)
    }

    fn current(&self) -> Result<Output> {
        ensure!(
            self.display_id()? == self.id,
            "Display changed. Refresh and try again."
        );
        let current = self.command(Command::Get, Output::default())?;
        ensure!(
            current.valid(),
            "NVIDIA did not report a usable output format for this display."
        );
        Ok(current)
    }

    fn supported(&self, output: Output) -> bool {
        output.valid() && self.command(Command::IsSupported, output).is_ok()
    }

    fn set(&self, output: Output) -> Result<()> {
        ensure!(
            self.display_id()? == self.id,
            "Display changed. Check your colour settings."
        );
        ensure!(
            self.supported(output),
            "The driver no longer supports this output."
        );
        self.command(Command::Set, output)?;
        ensure!(
            self.current()?.matches(output),
            "NVIDIA did not apply the requested colour settings."
        );
        Ok(())
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        // SAFETY: pairs with the successful initialisation in open().
        unsafe {
            nv::NvAPI_Unload();
        }
    }
}

#[derive(Clone)]
pub struct Display {
    device: String,
    id: u32,
    pub current: Output,
    pub choices: Vec<Output>,
}

impl Display {
    pub fn read(device: &str) -> Result<Self> {
        let driver = Driver::open(device)?;
        let current = driver.current()?;
        ensure!(
            driver.supported(current),
            "NVIDIA cannot verify the current colour settings for rollback."
        );
        let mut choices = Vec::new();
        if let Ok(mut default) = driver.command(Command::GetDefault, Output::default()) {
            default.policy = BEST_QUALITY;
            if driver.supported(default) {
                choices.push(default);
            }
        }
        for format in [RGB, 2, 1, 3] {
            // Only RGB has a selectable dynamic range. Preserve the existing
            // YCbCr range where possible, otherwise request video range.
            let ranges: &[u8] = if format == RGB {
                &[0, 1]
            } else if current.rgb() {
                &[1]
            } else {
                &[current.range]
            };
            for bpc in 1..=5 {
                for &range in ranges {
                    let mode = current.manual(format, bpc, range);
                    if driver.supported(mode) {
                        choices.push(mode);
                    }
                }
            }
        }
        Ok(Self {
            device: device.into(),
            id: driver.id,
            current,
            choices,
        })
    }
}

pub struct Preview {
    _lease: crate::display::Lease,
    pub until: Instant,
    decision: Option<mpsc::Sender<bool>>,
    worker: Option<JoinHandle<Result<bool>>>,
}

impl Preview {
    pub fn begin(display: &Display, target: Output) -> Result<Self> {
        let lease = crate::display::Lease::acquire()?;
        ensure!(
            display.current != target && display.choices.contains(&target),
            "Select a supported colour setting."
        );
        let previous = display.current;
        let driver = Driver::open(&display.device)?;
        ensure!(
            driver.id == display.id && driver.current()? == previous && driver.supported(previous),
            "Display settings changed. Refresh before previewing colours."
        );
        let (tx, rx) = mpsc::channel();
        let (ready, start) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("colour-preview".into())
            .spawn(move || {
                if let Err(error) = driver.set(target) {
                    let status = if driver.current().ok() == Some(previous) {
                        Err(error)
                    } else {
                        driver
                            .set(previous)
                            .context("Could not restore the previous colour settings")
                            .and(Err(error))
                    };
                    let _ = ready.send(status);
                    return Ok(false);
                }
                let until = Instant::now() + Duration::from_secs(15);
                let _ = ready.send(Ok(until));
                let keep =
                    rx.recv_timeout(until.saturating_duration_since(Instant::now())) == Ok(true);
                ensure!(
                    driver.current()?.matches(target),
                    "Display output changed again. Check your colour settings."
                );
                if !keep {
                    driver
                        .set(previous)
                        .context("Could not restore the previous colour settings")?;
                }
                Ok(keep)
            })?;
        let until = start.recv()??;
        Ok(Self {
            until,
            decision: Some(tx),
            worker: Some(worker),
            _lease: lease,
        })
    }

    pub fn finish(mut self, keep: bool) -> Result<bool> {
        let _ = self
            .decision
            .take()
            .unwrap()
            .send(keep && Instant::now() < self.until);
        self.worker
            .take()
            .unwrap()
            .join()
            .map_err(|_| anyhow::anyhow!("Colour preview ended unexpectedly."))?
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.decision.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_colours_preserve_the_desktop_and_map_bt2020() {
        let original = Output {
            format: RGB,
            colorimetry: 8,
            bpc: 4,
            range: 0,
            policy: BEST_QUALITY,
            desktop_depth: 5,
        };
        let yuv = original.manual(2, 3, 1);
        assert_eq!(yuv.summary(), "YCbCr 4:4:4  ·  10 bpc  ·  Limited");
        assert_eq!(yuv.colorimetry, 9);
        assert_eq!(yuv.manual(RGB, 3, 0).colorimetry, 8);
        assert_eq!(yuv.desktop_depth, 0);
        assert!(!yuv.automatic());
        assert!(!original.matches(original.manual(RGB, 4, 0)));
    }

    #[test]
    fn invalid_driver_values_are_ineligible() {
        let o = Output {
            bpc: 2,
            ..Default::default()
        };
        assert!(o.valid());
        assert!(!Output { bpc: 6, ..o }.valid());
        assert!(!Output { policy: 255, ..o }.valid());
        assert!(!Output { format: AUTO, ..o }.valid());
    }

    #[test]
    #[ignore = "read-only, requires an active NVIDIA display"]
    fn read_display_colours() -> Result<()> {
        let display = Display::read(r"\\.\DISPLAY1")?;
        println!(
            "{} / {} supported outputs",
            display.current.summary(),
            display.choices.len()
        );
        assert!(!display.choices.is_empty());
        assert!(
            display
                .choices
                .iter()
                .all(|mode| mode.valid() && mode.desktop_depth == 0)
        );
        Ok(())
    }
}
