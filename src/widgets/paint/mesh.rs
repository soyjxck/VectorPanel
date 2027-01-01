//! The driver page uses four small vertex-coloured meshes. GPUI's path fills
//! have a uniform paint, so rasterise these triangles once at display scale and
//! reuse native image tiles until the card changes size or theme.
use super::{ColorImage, bounds};
use ecolor::Color32;
use emath::{Pos2, Rect, Vec2, pos2};
use gpui::{RenderImage, Window};
use std::{cell::RefCell, collections::VecDeque, sync::Arc};

#[derive(Clone, Default, PartialEq)]
pub struct Mesh {
    pub vertices: Vec<(Pos2, Color32)>,
    indices: Vec<[u32; 3]>,
}

struct Tile {
    mesh: Mesh,
    scale: f32,
    image: Arc<RenderImage>,
    rect: Rect,
}

thread_local! {
    static TILES: RefCell<VecDeque<Tile>>=const {RefCell::new(VecDeque::new())};
}

impl Mesh {
    pub fn colored_vertex(&mut self, pt: Pos2, color: Color32) {
        self.vertices.push((pt, color));
    }
    pub fn add_triangle(&mut self, a: u32, b: u32, c: u32) {
        self.indices.push([a, b, c]);
    }

    pub(super) fn paint(&self, window: &mut Window) {
        let scale = window.scale_factor();
        TILES.with(|tiles| {
            let mut tiles = tiles.borrow_mut();
            let tile = if let Some(known) = tiles
                .iter()
                .find(|tile| tile.scale == scale && tile.mesh == *self)
            {
                known
            } else {
                let Some((rect, image)) = self.raster(scale) else {
                    return;
                };
                if tiles.len() >= 8 {
                    tiles.pop_front();
                }
                tiles.push_back(Tile {
                    mesh: self.clone(),
                    scale,
                    image: image.into_image(),
                    rect,
                });
                tiles.back().unwrap()
            };
            let rect = bounds(tile.rect);
            let _ =
                window.paint_image(rect, rect, Default::default(), tile.image.clone(), 0, false);
        });
    }

    fn raster(&self, scale: f32) -> Option<(Rect, ColorImage)> {
        let mut rect = Rect::NOTHING;
        for (p, _) in &self.vertices {
            rect.extend_with(*p)
        }
        if !rect.is_positive() || !rect.is_finite() || scale <= 0. {
            return None;
        }
        let scale = scale.min(1536. / rect.width().max(rect.height()));
        let [w, h] = [rect.width(), rect.height()].map(|n| (n * scale).ceil() as usize);
        let mut image = ColorImage::filled([w, h], Color32::TRANSPARENT);
        let cross = |u: Vec2, v: Vec2| u.x * v.y - u.y * v.x;
        for tri in &self.indices {
            let vertices = tri.map(|idx| self.vertices[idx as usize]);
            let [a, b, c] = vertices.map(|(p, _)| (p - rect.min) * scale);
            let [ca, cb, cc] = vertices.map(|(_, c)| c.to_array().map(f32::from));
            let ab = b - a;
            let ac = c - a;
            let area = cross(ab, ac);
            if area.abs() < 1e-5 {
                continue;
            }
            let lo = a.min(b).min(c).floor();
            let hi = a.max(b).max(c).ceil();
            for y in lo.y as usize..(hi.y as usize).min(h) {
                for x in lo.x as usize..(hi.x as usize).min(w) {
                    let at = pos2(x as f32 + 0.5, y as f32 + 0.5).to_vec2() - a;
                    let u = cross(at, ac) / area;
                    let v = cross(ab, at) / area;
                    let w0 = 1. - u - v;
                    if u.min(v).min(w0) < -1e-5 {
                        continue;
                    }
                    let sample = |i: usize| (ca[i] * w0 + cb[i] * u + cc[i] * v).round() as u8;
                    let p = &mut image.pixels[y * w + x];
                    let color = Color32::from_rgba_premultiplied(
                        sample(0),
                        sample(1),
                        sample(2),
                        sample(3),
                    );
                    *p = p.blend(color);
                }
            }
        }
        Some((rect, image))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coloured_triangle_preserves_dpi_and_transparent_regions() {
        let mut mesh = Mesh::default();
        mesh.colored_vertex(pos2(5., 10.), Color32::RED);
        mesh.colored_vertex(pos2(9., 10.), Color32::GREEN);
        mesh.colored_vertex(pos2(5., 14.), Color32::BLUE);
        mesh.add_triangle(0, 1, 2);
        let (rect, image) = mesh.raster(2.).unwrap();
        assert_eq!(rect, Rect::from_min_max(pos2(5., 10.), pos2(9., 14.)));
        assert_eq!(image.size, [8, 8]);
        assert_eq!(image.pixels[0], Color32::from_rgb(223, 16, 16));
        assert_eq!(image.pixels[63], Color32::TRANSPARENT);
        assert!(mesh.raster(0.).is_none());
    }
}
