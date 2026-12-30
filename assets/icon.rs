//! VectorPanel mark. Coordinates use a 256 × 256 canvas.

fn sample(x: f64, y: f64) -> Option<[u32; 3]> {
    // A green tile and a folded V remain legible even at 16 px.
    let dx = ((x - 128.).abs() - 96.).max(0.);
    let dy = ((y - 128.).abs() - 96.).max(0.);
    if dx * dx + dy * dy > 32. * 32. {
        return None;
    }
    if (54.0..204.0).contains(&y) {
        let edge = 22. + (y - 54.) * 0.5;
        if (edge..edge + 62.).contains(&(256. - x)) {
            return Some([0x0c, 0x0e, 0x09]);
        }
        if (edge..edge + 62.).contains(&x) {
            return Some([0x2a, 0x46, 0x02]);
        }
    }
    Some([0x76, 0xb9, 0x00])
}

/// Straight alpha RGBA8 for egui and the Windows icon generator.
pub fn rgba(size: usize) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(size * size * 4);
    const AA: usize = 8;
    let scale = 256.0 / (size * AA) as f64;
    for y in 0..size {
        for x in 0..size {
            let mut rgb = [0; 3];
            let mut covered = 0;
            for j in y * AA..(y + 1) * AA {
                for i in x * AA..(x + 1) * AA {
                    if let Some(color) = sample((i as f64 + 0.5) * scale, (j as f64 + 0.5) * scale)
                    {
                        for (sum, component) in rgb.iter_mut().zip(color) {
                            *sum += component;
                        }
                        covered += 1;
                    }
                }
            }
            pixels.extend(rgb.map(|v| ((v + covered / 2) / covered.max(1)) as u8));
            pixels.push(((covered * 255 + 32) / 64) as u8);
        }
    }
    pixels
}
