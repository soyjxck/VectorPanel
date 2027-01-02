use super::*;

/// Only the static colour wash is rasterised here. GPUI samples it behind
/// the selected controls at their real bounds, including during a resize.
pub(super) fn image(dark: bool, glass: bool) -> ColorImage {
    if !glass {
        let c = colors(dark, false);
        let mut image = ColorImage::filled([128, 96], c.bg);
        for (i, pixel) in image.pixels.iter_mut().enumerate() {
            let x = ((i % 128) as f32 - 69.) / 83.;
            let y = ((i / 128) as f32 - 14.) / 60.;
            let t = (1. - x.hypot(y)).max(0.);
            *pixel = c.bg.lerp_to_gamma(c.glow, t * t * (3. - 2. * t));
        }
        return image;
    }

    // Centre and falloff radii in window coordinates. Leave the central
    // text area quiet, with reflected colour along the rail and lower edge.
    let (base, lights) = if dark {
        (
            0x0a121d,
            [
                (0.02, 0.04, 0.32, 0.77, 0x102b1b),
                (0.43, 0.47, 0.33, 0.62, 0x0d2328),
                (0.31, 0.10, 0.15, 0.18, 0x285132),
                (0.72, 0.24, 0.21, 0.24, 0x12464c),
                (0.99, 0.91, 0.32, 0.33, 0x151630),
                (0.56, 0.81, 0.24, 0.24, 0x103348),
                (0.30, 0.84, 0.17, 0.14, 0x155337),
            ],
        )
    } else {
        (
            0xf4f9fc,
            [
                (0.08, 0.10, 0.42, 0.70, 0xecfae8),
                (0.38, 0.42, 0.34, 0.35, 0xeff9f9),
                (0.15, 0.75, 0.25, 0.44, 0xeaf8f3),
                (0.79, 0.26, 0.23, 0.31, 0xdaf2fc),
                (0.98, 0.87, 0.43, 0.53, 0xe4e4fb),
                (0.59, 0.95, 0.30, 0.26, 0xe9eefa),
                (0.27, 0.91, 0.18, 0.16, 0xdef3ee),
            ],
        )
    };
    let rgb = |n: u32| [(n >> 16) as f32, ((n >> 8) & 255) as f32, (n & 255) as f32];
    let mut image = ColorImage::filled([192, 120], Color32::BLACK);
    for (i, pixel) in image.pixels.iter_mut().enumerate() {
        let mut channels = rgb(base);
        for (cx, cy, rx, ry, tint) in lights {
            let x = ((i % 192) as f32 / 191. - cx) / rx;
            let y = ((i / 192) as f32 / 119. - cy) / ry;
            let weight = (-x * x - y * y).exp();
            for (c, target) in channels.iter_mut().zip(rgb(tint)) {
                *c += (target - *c) * weight;
            }
        }
        let [r, g, b] = channels.map(|v| v.round() as u8);
        *pixel = Color32::from_rgb(r, g, b);
    }
    image
}

pub fn paint_backdrop(ctx: &Context, texture: &TextureHandle) {
    ctx.layer_painter(LayerId::background()).image(
        texture.id(),
        ctx.content_rect(),
        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
        Color32::WHITE,
    );
}
