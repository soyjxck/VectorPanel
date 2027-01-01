//! VectorPanel's HDR screenshots use full-range, PQ-encoded BT.2020 RGB.
//! Gallery textures and edited copies use tone-mapped, 8-bit sRGB.
use image::{Rgb, Rgba, RgbaImage};
use std::sync::LazyLock;

/// Read bounded PNG metadata only. Match the complete cICP chunk, including
/// CRC, before the first IDAT. The main decoder validates the image.
pub(super) fn tagged(data: &[u8]) -> bool {
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") || data.get(24..26) != Some(&[16, 2]) {
        return false;
    }
    let mut chunks = &data[8..];
    while chunks.len() >= 12 {
        let size = u32::from_be_bytes(chunks[..4].try_into().unwrap()) as usize;
        if size > chunks.len() - 12 || &chunks[4..8] == b"IDAT" {
            break;
        }
        if &chunks[4..8] == b"cICP" {
            return &chunks[8..12 + size] == b"\x09\x10\0\x01\x4d\x23\x23\xfe";
        }
        chunks = &chunks[12 + size..];
    }
    false
}

pub(super) fn sdr(image: &image::ImageBuffer<Rgb<u16>, Vec<u16>>) -> RgbaImage {
    // ST 2084 EOTF, in nits. The lookup tables avoid several powf calls
    // per channel when exporting a full-resolution edited screenshot.
    static NITS: LazyLock<Vec<f32>> = LazyLock::new(|| {
        (0..=65535)
            .map(|v| {
                let p = (v as f64 / 65535.).powf(32. / 2523.);
                let ratio = (p - 3424. / 4096.).max(0.) / (2413. / 128. - 2392. / 128. * p);
                (10000. * ratio.powf(16384. / 2610.)) as f32
            })
            .collect()
    });
    static SRGB: LazyLock<[u8; 4096]> = LazyLock::new(|| {
        std::array::from_fn(|i| {
            let v = i as f32 / 4095.;
            let encoded = if v <= 0.0031308 {
                12.92 * v
            } else {
                1.055 * v.powf(1. / 2.4) - 0.055
            };
            (encoded * 255.).round() as u8
        })
    });
    let nits = &*NITS;
    let srgb = &*SRGB;
    RgbaImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b] = image.get_pixel(x, y).0.map(|v| nits[v as usize]);
        // Convert to linear BT.709 before a shared highlight roll-off.
        let [r, g, b] = [
            1.66049 * r - 0.58764 * g - 0.07285 * b,
            -0.12455 * r + 1.1329 * g - 0.00835 * b,
            -0.01815 * r - 0.10058 * g + 1.11873 * b,
        ];
        let scale = 4095. / (80. + r.max(g).max(b));
        let channel = |v: f32| srgb[(v * scale).round().clamp(0., 4095.) as usize];
        Rgba([channel(r), channel(g), channel(b), 255])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grayscale_matches_pq_black_reference_white_and_peak() {
        let image =
            image::ImageBuffer::from_fn(3, 1, |x, _| Rgb([[0u16, 33297, 65535][x as usize]; 3]));
        let result = sdr(&image);
        assert_eq!(result[(0, 0)].0, [0, 0, 0, 255]);
        assert!((194..=199).contains(&result[(1, 0)][0]));
        assert!(result[(2, 0)][0] > 250);
    }
}
