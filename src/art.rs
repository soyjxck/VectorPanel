//! The driver page illustration is drawn in card space. The top and end faces,
//! fan rotors and PCIe edge all share the same parallel projection.
use crate::widgets::{Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, vec2};
use std::f32::consts::TAU;

const fn ink(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

const LED: Color32 = ink(0x95e219);
const EDGE: Color32 = ink(0x9ba2a6);
const STEEL: Color32 = ink(0x606668);
const DARK: Color32 = ink(0x0b0c0e);

pub fn graphics_card(p: &Painter, rect: Rect, dark: bool, glass: bool) {
    let scale = (rect.width() / 326.0).min(rect.height() / 160.0);
    if !scale.is_finite() || scale <= 0.0 {
        return;
    }
    let card = Card {
        p: p.with_clip_rect(p.clip_rect().intersect(rect)),
        origin: rect.center() - vec2(132.0, 2.0) * scale,
        scale,
    };
    if glass {
        // A soft pool of light follows the angle of the card on the open
        // canvas. The hardware itself still clips to the allotted area.
        card.reflection(p, rect, dark);
    } else {
        illumination(&card.p, rect, dark);
    }
    card.bracket();
    card.heatsink();
    card.shroud();
    for (i, center) in [48.0, 140.0, 232.0].into_iter().enumerate() {
        card.fan(center, i as f32 * 0.27);
    }
}

// Light slants behind the cooler. The strips fade to transparent on all
// four edges so they can sit directly on either theme's panel colour.
fn illumination(p: &Painter, rect: Rect, dark: bool) {
    let mut mesh = Mesh::default();
    let green = if dark { ink(0x76b900) } else { ink(0x71af00) };
    let strength = if dark { 1.0 } else { 0.62 };
    for (center, radius, intensity) in [
        (0.50, 0.36, 0.54),
        (0.22, 0.004, 0.44),
        (0.25, 0.016, 0.34),
        (0.30, 0.006, 0.65),
        (0.70, 0.006, 0.65),
        (0.75, 0.016, 0.34),
        (0.78, 0.004, 0.44),
    ] {
        for row in 0..=12 {
            let t = row as f32 / 12.;
            let x = center + 0.26 * (0.5 - t);
            let alpha = strength * intensity * (4. * t * (1. - t));
            for (col, weight) in [0., 0.4, 1., 0.4, 0.].into_iter().enumerate() {
                let u = x + (col as f32 * 0.5 - 1.) * radius;
                let index = mesh.vertices.len() as u32;
                mesh.colored_vertex(
                    rect.min + vec2(rect.width() * u, rect.height() * t),
                    green.gamma_multiply(alpha * weight),
                );
                if row > 0 && col > 0 {
                    mesh.add_triangle(index - 6, index - 5, index);
                    mesh.add_triangle(index - 6, index, index - 1);
                }
            }
        }
    }
    p.add(Shape::mesh(mesh));
}

struct Card {
    p: Painter,
    origin: Pos2,
    scale: f32,
}

impl Card {
    fn point(&self, x: f32, y: f32, z: f32) -> Pos2 {
        self.origin
            + self.scale
                * vec2(
                    0.965 * x + 0.10 * y - 0.26 * z,
                    -0.20 * x + 0.814 * y - 0.548 * z,
                )
    }

    fn reflection(&self, painter: &Painter, rect: Rect, dark: bool) {
        // Keep the glow inside the illustration. Fade it to zero before
        // the scroll clip even when the cooler is right against the top.
        let (tint, strength, offset) = if dark {
            (ink(0x38ce89), 0.46, 0.)
        } else {
            (ink(0x17616e), 0.36, 0.49)
        };
        let mut mesh = Mesh::default();
        let half = vec2(186., 80.) * self.scale;
        for row in 0..=12 {
            let y = row as f32 / 6. - 1.;
            for col in 0..=16 {
                let x = col as f32 / 8. - 1.;
                let d = (y + x * 0.47 - offset) * if dark { 1.1 } else { 2.6 };
                let alpha = strength * (1. - x * x) * (1. - y * y) * (1. - d * d).max(0.);
                let i = mesh.vertices.len() as u32;
                mesh.colored_vertex(
                    rect.center() + vec2(x, y) * half,
                    tint.gamma_multiply(alpha),
                );
                if row > 0 && col > 0 {
                    mesh.add_triangle(i - 18, i - 17, i);
                    mesh.add_triangle(i - 18, i, i - 1);
                }
            }
        }
        painter.add(Shape::mesh(mesh));
    }

    fn line(&self, pts: impl Into<Vec<Pos2>>, width: f32, color: Color32) {
        self.p.add(Shape::line(
            pts.into(),
            Stroke::new(width * self.scale, color),
        ));
    }

    fn plate(&self, pts: impl Into<Vec<Pos2>>, fill: Color32, edge: Color32) {
        self.p.add(Shape::convex_polygon(
            pts.into(),
            fill,
            Stroke::new(0.95 * self.scale, edge),
        ));
    }

    fn light(&self, pts: [Pos2; 2]) {
        for (width, strength) in [(10.0, 0.09), (5.0, 0.22), (1.8, 1.0)] {
            self.line(pts, width, LED.gamma_multiply(strength));
        }
    }

    fn bracket(&self) {
        let end = |y, z| self.point(-3.0, y, z);
        self.plate(
            [end(-3., 35.), end(-3., -1.), end(86., -1.), end(86., 35.)],
            ink(0x383c40),
            EDGE,
        );
        self.plate(
            [
                end(-3., 35.),
                end(-3., -1.),
                self.point(-15., -3., -1.),
                self.point(-15., -3., 35.),
            ],
            ink(0x505458),
            EDGE,
        );
        self.line(
            [self.point(-15., -3., 20.), self.point(-9., -3., 20.)],
            2.,
            DARK,
        );
        self.plate(
            [end(86., 24.), end(86., 8.), end(96., 8.), end(96., 24.)],
            STEEL,
            EDGE,
        );
        for y in [4., 21., 38., 55.] {
            self.line([end(y, 26.), end(y + 10., 26.)], 2.5, DARK);
        }
        for i in 0..15 {
            let y = 4. + i as f32 * 5.;
            self.line([end(y, 17.), end(y, 5.)], 1.25, DARK);
        }

        self.plate(
            [
                end(7., -1.),
                self.point(0., 7., 0.),
                self.point(0., 77., 0.),
                end(77., -1.),
            ],
            DARK,
            STEEL,
        );
        // Exposed edge connector with a keyed notch.
        for (left, count) in [(18., 10), (46., 37)] {
            let right = left + count as f32 * 2.4;
            let f = |x, y| self.point(x, y, 3.);
            self.plate(
                [f(left, 83.), f(right, 83.), f(right, 95.), f(left, 95.)],
                ink(0x453927),
                ink(0xa08755),
            );
            for i in 0..count {
                let x = left + 1.2 + i as f32 * 2.4;
                self.line([f(x, 87.), f(x, 94.)], 1.4, ink(0xf4c778));
            }
        }
    }

    fn heatsink(&self) {
        let t = |x, z| self.point(x, 0., z);
        let left = |z| self.point(0., 7., z);
        let right = |z| self.point(280., 8., z);
        self.plate(
            [left(0.), left(34.), t(7., 34.), t(7., 0.)],
            ink(0x414548),
            EDGE,
        );
        self.plate(
            [t(7., 0.), t(7., 34.), t(272., 34.), t(272., 0.)],
            ink(0x262829),
            EDGE,
        );
        self.plate(
            [t(272., 0.), t(272., 34.), right(34.), right(0.)],
            ink(0x36393b),
            STEEL,
        );
        self.line([t(7., 30.), t(272., 30.), right(30.)], 1.2, STEEL);
        for (x, count) in [(9., 10), (123., 15), (207., 21)] {
            let right = x + count as f32 * 2.75;
            self.plate(
                [t(x, 6.), t(x, 27.), t(right, 27.), t(right, 6.)],
                DARK,
                STEEL,
            );
            for i in 1..count {
                let u = x + i as f32 * 2.75;
                self.line([t(u, 7.), t(u, 26.)], 0.95, ink(0x757a7d));
            }
        }
        self.plate(
            [t(42., 8.), t(50., 26.), t(115., 26.), t(107., 8.)],
            DARK,
            STEEL,
        );
        self.light([t(50., 17.), t(92., 17.)]);
        for i in 0..3 {
            let x = 96. + i as f32 * 5.;
            self.line([t(x, 12.), t(x + 4., 22.)], 1.6, LED);
        }
        // Recessed power socket.
        self.plate(
            [t(172., 9.), t(172., 28.), t(198., 28.), t(198., 9.)],
            DARK,
            EDGE,
        );
        for i in 0..6 {
            let x = 175. + 4. * i as f32;
            self.line([t(x, 11.), t(x, 26.)], 0.9, STEEL);
        }
        self.line([t(173., 18.5), t(197., 18.5)], 1., STEEL);
    }

    fn shroud(&self) {
        let f = |x, y| self.point(x, y, 0.);
        let rim = [
            f(0., 7.),
            f(7., 0.),
            f(272., 0.),
            f(280., 8.),
            f(280., 76.),
            f(272., 84.),
            f(7., 84.),
            f(0., 77.),
        ];
        self.p.add(Shape::closed_line(
            rim.to_vec(),
            Stroke::new(7.0 * self.scale, LED.gamma_multiply(0.04)),
        ));
        self.plate(rim, ink(0x1b1d1f), EDGE);
        self.line([f(8., 0.), f(271., 0.)], 1.25, ink(0xe4e7e8));
        for x in [48., 140., 232.] {
            self.plate(
                [
                    f(x - 43., 24.),
                    f(x - 23., 4.),
                    f(x + 23., 4.),
                    f(x + 43., 24.),
                    f(x + 43., 60.),
                    f(x + 23., 80.),
                    f(x - 23., 80.),
                    f(x - 43., 60.),
                ],
                ink(0x2e3133),
                STEEL,
            );
            self.line([f(x - 43., 25.), f(x - 23., 4.), f(x + 17., 4.)], 1., EDGE);
            self.line(
                [f(x - 16., 80.), f(x + 23., 80.), f(x + 43., 60.)],
                1.,
                STEEL,
            );
        }
        // Paired chamfered braces separating the three fan wells.
        for x in [94., 186.] {
            for dir in [-1., 1.] {
                let g = |dx: f32, dy: f32| f(x + dir * dx, 42. + dir * dy);
                self.plate(
                    [g(-20., 40.), g(0., 15.), g(20., 40.)],
                    ink(0x383b3e),
                    STEEL,
                );
                self.light([g(-15., 38.), g(-2., 22.)]);
                self.line([g(-7., 38.), g(1., 28.)], 1., STEEL);
            }
        }
        for x in [10., 270.] {
            for y in [9., 75.] {
                self.p.circle(
                    f(x, y),
                    2.1 * self.scale,
                    DARK,
                    Stroke::new(0.85 * self.scale, STEEL),
                );
                self.line([f(x - 1., y + 1.), f(x + 1., y - 1.)], 0.8, EDGE);
            }
        }
    }

    fn fan(&self, x: f32, phase: f32) {
        let polar = |r: f32, angle: f32| {
            let (s, c) = angle.sin_cos();
            self.point(x + r * c, 42. + r * s, 0.)
        };
        let ring = |r: f32, fill, outline| {
            let points: Vec<_> = (0..56).map(|i| polar(r, TAU * i as f32 / 56.)).collect();
            self.plate(points, fill, outline);
        };
        ring(39.5, ink(0x343739), EDGE);
        ring(36.7, DARK, STEEL);

        // Each curved blade is a small triangle strip, lit along its leading edge.
        let mut blades = Mesh::default();
        let mut edges = Vec::with_capacity(9);
        for i in 0..9 {
            let base = TAU * i as f32 / 9. + phase;
            let mut edge = Vec::with_capacity(9);
            for j in 0..=8 {
                let t = j as f32 / 8.;
                let radius = 9. + 25.5 * t;
                let angle = base + 0.72 * t * t;
                let a = polar(radius, angle);
                let b = polar(radius, angle + 0.58 - 0.26 * t);
                let index = blades.vertices.len() as u32;
                blades.colored_vertex(a, ink(0x2f3133).lerp_to_gamma(ink(0x767a7d), t));
                blades.colored_vertex(b, ink(0x151719));
                if j > 0 {
                    blades.add_triangle(index - 2, index - 1, index);
                    blades.add_triangle(index, index - 1, index + 1);
                }
                edge.push(a);
            }
            edges.push(Shape::line(edge, Stroke::new(0.87 * self.scale, EDGE)));
        }
        self.p.add(Shape::mesh(blades));
        self.p.extend(edges);
        ring(11.7, ink(0x424549), EDGE);
        ring(8.5, ink(0x191b1d), STEEL);
        ring(3., ink(0x2a2d30), LED);
        for start in [3.25, 0.11] {
            let arc: Vec<_> = (0..12)
                .map(|i| polar(38.2, start + i as f32 * 0.105))
                .collect();
            self.line(arc, 1.3, LED);
        }
    }
}
