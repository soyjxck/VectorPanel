//! Glass is a single background command. The GPUI backdrop samples only the
//! content behind it, then we paint the tint and edge before the foreground.
use gpui::{
    Bounds, BoxShadow, Corners, GlassShape, Hsla, LiquidGlass, Pixels, Refraction, Window, fill,
    linear_color_stop, linear_gradient, px, rgba,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glass {
    Rail,
    Panel,
    Selected,
    Control,
    Dock,
    Button,
}

impl Glass {
    // Avoid a framebuffer copy per row or button. Reserve refraction for the
    // raised selection, key controls and the floating dock.
    fn lens(self) -> Option<LiquidGlass> {
        let (displacement, rim_width, blur_radius, dispersion, highlight) = match self {
            Self::Dock => (22., 20., 11., 0.07, 0.96),
            Self::Selected => (15., 18., 2.5, 0.13, 0.92),
            Self::Control => (10., 14., 2.5, 0.1, 0.7),
            Self::Rail | Self::Panel | Self::Button => return None,
        };
        Some(LiquidGlass {
            refraction: Refraction {
                displacement,
                rim_width,
                blur_radius,
                dispersion,
            },
            highlight,
            ..Default::default()
        })
    }

    // Straight RGBA, top and bottom gradient stops followed by the rim.
    fn tint(self, dark: bool) -> [u32; 3] {
        match (self, dark) {
            (Self::Rail, true) => [0x09191036, 0x18222c55, 0xffffff20],
            (Self::Rail, false) => [0xffffff55, 0xf4fbff4d, 0xffffffc0],
            (Self::Panel, true) => [0x2b3b464d, 0x18223170, 0xd1ebff24],
            (Self::Panel, false) => [0xffffff97, 0xfafcff76, 0xffffffbe],
            (Self::Selected, true) => [0xaeff9440, 0x98eeb221, 0xc6ffbd65],
            (Self::Selected, false) => [0xd9f6aadf, 0xe5fac496, 0xffffffff],
            (Self::Control | Self::Button, true) => [0xe0f4ff24, 0xf0f6ff0e, 0xffffff1c],
            (Self::Control | Self::Button, false) => [0xffffffcc, 0xf8fbff60, 0xffffffd8],
            (Self::Dock, true) => [0xb5e9ff1f, 0xb3bbee0e, 0xe1fcff48],
            (Self::Dock, false) => [0xffffffac, 0xffffff60, 0xffffffe0],
        }
    }

    pub(super) fn paint(
        self,
        window: &mut Window,
        bounds: Bounds<Pixels>,
        corner_radii: Corners<Pixels>,
        dark: bool,
        opacity: f32,
    ) {
        let color = |value| Hsla::from(rgba(value)).opacity(opacity);
        let [top, bottom, edge] = self.tint(dark);
        let tint = linear_gradient(
            180.,
            linear_color_stop(color(top), 0.),
            linear_color_stop(color(bottom), 1.),
        );
        let large = matches!(self, Self::Panel | Self::Rail | Self::Dock);
        let shadow = BoxShadow::new(
            px(0.),
            px(if large { 5. } else { 3. }),
            color(if dark {
                0x02081122
            } else if large {
                0x2338650c
            } else {
                0x23386518
            }),
        )
        .blur_radius(px(if large { 12. } else { 7. }))
        .spread_radius(px(if large { -4. } else { -1. }));
        window.paint_drop_shadows(bounds, corner_radii, &[shadow]);
        // GPUI's backdrop uses the canvas opacity. A disabled widget within
        // the canvas gets the faded tint and rim without a full-strength lens.
        if opacity >= 1.
            && let Some(lens) = self.lens()
        {
            window.paint_liquid_glass(
                &[GlassShape {
                    bounds,
                    corner_radii,
                }],
                lens,
            );
        }
        window.paint_quad(
            fill(bounds, tint)
                .corner_radii(corner_radii)
                .border_widths(px(1.))
                .border_color(color(edge)),
        );
        if !matches!(self, Self::Rail | Self::Panel) {
            let rim = BoxShadow::new(
                px(0.),
                px(1.),
                color(if dark { 0xffffff38 } else { 0xffffffc9 }),
            )
            .blur_radius(px(1.5))
            .inset();
            window.paint_inset_shadows(bounds, corner_radii, &[rim]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_surfaces_need_no_backdrop_snapshot() {
        for material in [Glass::Rail, Glass::Panel, Glass::Button] {
            assert!(material.lens().is_none());
        }
        let dock = Glass::Dock.lens().unwrap();
        for material in [Glass::Control, Glass::Selected] {
            let compact = material.lens().unwrap();
            assert!(compact.refraction.blur_radius < dock.refraction.blur_radius);
        }
    }
}
