//! One explicit window (SDR or FP16 WGC) or display (GDI SDR or Desktop Duplication HDR)
//! snapshot without a cursor. Protected content, hardware planes and
//! exclusive fullscreen surfaces may appear blank. No background capture.
use crate::{
    capture::{Snapshot, storage::prepare_directory as prepare},
    filters::Capture,
};
use anyhow::{Context, Result, ensure};
use image::ImageEncoder;
#[cfg(test)]
use std::fs;
use std::{
    io::Write,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::*};

/// The overlay has already been hidden by the caller. The worker owns every
/// native resource and the temporary file until it publishes a complete PNG.
pub fn save(folder: &Path, selected: Snapshot) -> Result<PathBuf> {
    prepare(folder)?;
    let png = match selected {
        Snapshot::Hdr(display, ffmpeg) => {
            let screen = Screen::current(display.as_ref())?;
            let pixels = crate::capture::hdr::screenshot(folder, display.as_ref(), &ffmpeg)?;
            ensure!(
                Screen::current(display.as_ref())? == screen,
                "The selected display changed during HDR capture. Try again."
            );
            pixels
        }
        Snapshot::Display(display) => {
            let screen = Screen::current(display.as_ref())?;
            let pixels = grab(&screen)?;
            ensure!(
                Screen::current(display.as_ref())? == screen,
                "The selected display changed during capture. Try again."
            );
            encode(screen.width, screen.height, pixels)?
        }
        Snapshot::HdrWindow(target, effect, ffmpeg) => {
            crate::capture::hdr::window_screenshot(folder, target, effect, &ffmpeg)?
        }
        Snapshot::Window(target, effect) => {
            let mut source = Capture::new(target, false, effect)?;
            let frame = source
                .next(std::time::Duration::from_secs(3))?
                .context("The selected window did not produce a frame.")?;
            frame.validate(false)?;
            encode(
                frame.width.try_into()?,
                frame.height.try_into()?,
                frame.pixels,
            )?
        }
    };
    let suffix =
        getrandom::u32().map_err(|e| anyhow::anyhow!("Cannot choose a screenshot name. {e}"))?;
    let date = chrono::Local::now().format("%Y-%m-%d %H-%M-%S");
    let path = folder.join(format!("Screenshot {date} {suffix:08x}.png"));
    publish(&path, &png)?;
    Ok(path)
}

fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    let folder = path.parent().context("Missing screenshot folder")?;
    prepare(folder)?;
    let mut temp = tempfile::NamedTempFile::new_in(folder)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(path)
        .context("Could not save the screenshot without replacing a file")?;
    Ok(())
}

#[derive(PartialEq)]
struct Screen {
    monitor: HMONITOR,
    device: [u16; 32],
    width: i32,
    height: i32,
}

impl Screen {
    fn current(selected: Option<&crate::capture::Display>) -> Result<Self> {
        let (x, y, width, height) = crate::capture::screenshot_rect(selected)?;
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        // SAFETY: the position comes from the selected monitor. The sized output
        // includes the monitor's GDI name. The monitor handle is borrowed.
        let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONULL) };
        ensure!(
            !monitor.is_null()
                && unsafe { GetMonitorInfoW(monitor, &raw mut info.monitorInfo) } != 0
                && info.szDevice[0] != 0
                && info.szDevice.contains(&0),
            "No selected display is available."
        );
        let r = info.monitorInfo.rcMonitor;
        ensure!(
            r.left == x
                && r.top == y
                && r.right.checked_sub(x) == Some(i32::try_from(width)?)
                && r.bottom.checked_sub(y) == Some(i32::try_from(height)?),
            "The selected display changed. Try again."
        );
        byte_count(r.right - x, r.bottom - y)?;
        Ok(Self {
            monitor,
            device: info.szDevice,
            width: r.right - x,
            height: r.bottom - y,
        })
    }
}

fn byte_count(w: i32, h: i32) -> Result<usize> {
    // Limit the uncompressed 32-bit DIB to 128 MiB, including 8K UHD.
    ensure!(
        (1..=16384).contains(&w)
            && (1..=16384).contains(&h)
            && i64::from(w) * i64::from(h) <= 33_554_432,
        "Unsupported screenshot dimensions."
    );
    Ok(w as usize * h as usize * 4)
}

#[derive(Default)]
struct Resources {
    display: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl Drop for Resources {
    fn drop(&mut self) {
        // SAFETY: all non-null handles were created on this thread. Deselect
        // the bitmap before destroying either it or its containing DC.
        unsafe {
            if !self.previous.is_null() {
                SelectObject(self.memory, self.previous);
            }
            if !self.memory.is_null() {
                DeleteDC(self.memory);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.display.is_null() {
                DeleteDC(self.display);
            }
        }
    }
}

fn grab(screen: &Screen) -> Result<Vec<u8>> {
    let (w, h) = (screen.width, screen.height);
    let len = byte_count(w, h)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(len)?;
    let mut resources = Resources::default();
    let name = screen.device.as_ptr();
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = null_mut();
    // SAFETY: scope both DCs to this thread and the named monitor. Each row
    // of a top-down 32-bit DIB is exactly w*4 bytes and already DWORD-aligned.
    unsafe {
        resources.display = CreateDCW(name, name, null(), null());
        ensure!(
            !resources.display.is_null()
                && GetDeviceCaps(resources.display, HORZRES as i32) == w
                && GetDeviceCaps(resources.display, VERTRES as i32) == h,
            "The selected display is unavailable or changed size."
        );
        resources.memory = CreateCompatibleDC(resources.display);
        ensure!(
            !resources.memory.is_null(),
            "Could not create the screenshot surface."
        );
        resources.bitmap = CreateDIBSection(
            resources.display,
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            null_mut(),
            0,
        );
        ensure!(
            !resources.bitmap.is_null() && !bits.is_null(),
            "Could not allocate screenshot memory."
        );
        let pixels = bits.cast::<u8>();
        pixels.write_bytes(0, len);
        resources.previous = SelectObject(resources.memory, resources.bitmap);
        ensure!(
            !resources.previous.is_null(),
            "Could not select the screenshot surface."
        );
        ensure!(
            BitBlt(
                resources.memory,
                0,
                0,
                w,
                h,
                resources.display,
                0,
                0,
                SRCCOPY | CAPTUREBLT
            ) != 0
                && GdiFlush() != 0,
            "Windows could not capture the selected display."
        );
        rgba.extend_from_slice(std::slice::from_raw_parts(pixels, len));
    }
    Ok(rgba)
}

fn encode(w: i32, h: i32, mut rgba: Vec<u8>) -> Result<Vec<u8>> {
    ensure!(
        byte_count(w, h)? == rgba.len(),
        "The screenshot is incomplete."
    );
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    let mut output = Vec::new();
    image::codecs::png::PngEncoder::new(&mut output).write_image(
        &rgba,
        w as u32,
        h as u32,
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_pixels_are_opaque_rgb_in_top_down_order() {
        let png = encode(1, 2, vec![23, 42, 17, 0, 110, 53, 97, 1]).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (1, 2));
        assert_eq!(img.as_raw().as_slice(), [17, 42, 23, 255, 97, 53, 110, 255]);
        assert!(encode(2, 2, vec![0; 15]).is_err());
        assert!(byte_count(7680, 4320).is_ok());
        for (w, h) in [(-1, 10), (10, 0), (16384, 16384), (i32::MAX, 1)] {
            assert!(byte_count(w, h).is_err());
        }
    }

    #[test]
    fn synthetic_file_cannot_replace_an_existing_capture() -> Result<()> {
        let temp = tempfile::tempdir_in(std::path::absolute("target")?)?;
        let path = temp.path().join("screens").join("sample.png");
        let png = encode(1, 1, vec![77; 4])?;
        publish(&path, &png)?;
        assert!(publish(&path, b"other").is_err());
        assert_eq!(fs::read(&path)?, png);
        assert_eq!(fs::read_dir(path.parent().unwrap())?.count(), 1);
        assert!(prepare(Path::new(r"..\shared")).is_err());
        assert!(prepare(Path::new(r"\\remote\share")).is_err());
        assert!(prepare(&temp.path().join("file:stream")).is_err());
        Ok(())
    }
}
