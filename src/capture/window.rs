//! Windows Graphics Capture for one user-selected HWND. Adapted from RustCap
//! rust/src/game_media/{target,runtime,capture,dummy}.rs (MIT, Copyright
//! 2018–2026 DevTechProfile). See THIRD_PARTY.md.
mod readback;
mod runtime;
mod target;
pub use readback::{FrameSource, Resized};
pub(crate) use readback::{GpuSource, Readback};
pub use target::{Choice, Target};
#[cfg(test)]
mod dummy;
#[cfg(test)]
pub(crate) use dummy::{synthetic_hdr_target, synthetic_test_target};

use anyhow::{Result, ensure};

/// The CPU copy preserves the exact format of the staging surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Bgra8,
    Rgba16Float,
}

impl PixelFormat {
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Bgra8 => 4,
            Self::Rgba16Float => 8,
        }
    }

    pub fn raw_name(self) -> &'static str {
        match self {
            Self::Bgra8 => "bgra",
            Self::Rgba16Float => "rgbaf16le",
        }
    }
}

/// Tightly packed top-down window pixels. FP16 always uses linear scRGB.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub pixels: Vec<u8>,
}

impl Frame {
    pub fn validate(&self, hdr: bool) -> Result<()> {
        let size = Size::checked(self.width.try_into()?, self.height.try_into()?)?;
        ensure!(
            (self.format == PixelFormat::Rgba16Float) == hdr
                && self.pixels.len() == size.width * size.height * self.format.bytes_per_pixel(),
            "The window supplied an unexpected frame format. Check capture and filter settings."
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Size {
    width: usize,
    height: usize,
}

impl Size {
    fn checked(width: i32, height: i32) -> Result<Self> {
        // Limit each BGRA8 buffer to 64 MiB and each FP16 buffer to 128 MiB.
        ensure!(
            (1..=8192).contains(&width)
                && (1..=8192).contains(&height)
                && width * height <= 16_777_216,
            "Choose a window up to 16 million pixels and 8192 pixels per side."
        );
        Ok(Self {
            width: width as usize,
            height: height as usize,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_crosses_threads_without_moving_an_apartment() {
        fn send_sync<T: Send + Sync + Clone + std::fmt::Debug>() {}
        send_sync::<Target>();
    }

    #[test]
    fn hdr_and_sdr_pixels_cannot_be_relabelled_or_truncated() {
        for format in [PixelFormat::Bgra8, PixelFormat::Rgba16Float] {
            let hdr = format == PixelFormat::Rgba16Float;
            let mut frame = Frame {
                width: 5,
                height: 3,
                format,
                pixels: vec![0; 15 * format.bytes_per_pixel()],
            };
            assert!(frame.validate(hdr).is_ok());
            assert!(frame.validate(!hdr).is_err());
            frame.pixels.pop();
            assert!(frame.validate(hdr).is_err());
        }
    }

    #[test]
    fn rejects_impossible_or_oversized_surfaces_before_allocation() {
        for (w, h) in [
            (0, 300),
            (-1, 1200),
            (8192, 8192),
            (8193, 1),
            (i32::MAX, i32::MAX),
        ] {
            assert!(Size::checked(w, h).is_err());
        }
        assert!(Size::checked(3840, 2160).is_ok());
        assert!(Size::checked(5120, 2880).is_ok());
        assert!(Size::checked(321, 193).is_ok());
    }
}
