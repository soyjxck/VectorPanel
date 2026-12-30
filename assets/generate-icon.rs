//! Regenerate with "rustc --edition 2024 -O assets/generate-icon.rs -o target/generate-icon.exe"
//! followed by "target/generate-icon.exe" from the project root.
mod icon;

fn main() -> std::io::Result<()> {
    const SIZES: [usize; 7] = [256, 96, 64, 48, 32, 24, 16];
    let mut ico = vec![0, 0, 1, 0, SIZES.len() as u8, 0];
    let mut offset = 6 + SIZES.len() * 16;
    let mut frames = Vec::new();
    for size in SIZES {
        // Windows DIBs store BGRA rows bottom-up followed by a 1-bit AND mask.
        let row_bytes = size.div_ceil(32) * 4;
        let mut mask = vec![0u8; size * row_bytes];
        let bytes = size * size * 4 + mask.len();
        let n = size as u32;
        ico.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend(((40 + bytes) as u32).to_le_bytes());
        ico.extend((offset as u32).to_le_bytes());
        offset += 40 + bytes;
        for field in [40, n, n * 2, (32 << 16) | 1, 0, bytes as u32, 0, 0, 0, 0] {
            frames.extend(field.to_le_bytes());
        }
        for (y, row) in icon::rgba(size).chunks_exact(size * 4).rev().enumerate() {
            for (x, pixel) in row.chunks_exact(4).enumerate() {
                frames.extend([pixel[2], pixel[1], pixel[0], pixel[3]]);
                if pixel[3] == 0 {
                    mask[y * row_bytes + x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        frames.extend(mask);
    }
    ico.extend(frames);
    std::fs::write("assets/vector-panel.ico", ico)
}
