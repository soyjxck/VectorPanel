//! CPU-side edits use premultiplied colour. Convert once to GPUI's straight
//! BGRA8 frames at upload. Replaced textures live until pending frames retire.
use super::{Context, CornerRadius, Painter, Shape, bounds, radii};
use ecolor::Color32;
use emath::{Rect, Vec2, vec2};
use gpui::{ImageFrame, RenderImage, Window};
use std::{sync::Arc, time::Duration};

#[derive(Clone, Debug, PartialEq)]
pub struct ColorImage {
    pub size: [usize; 2],
    pub pixels: Vec<Color32>,
    pub source_size: Vec2,
}

impl ColorImage {
    fn new(size: [usize; 2], pixels: Vec<Color32>) -> Self {
        assert_eq!(size[0].checked_mul(size[1]), Some(pixels.len()));
        Self {
            size,
            pixels,
            source_size: vec2(size[0] as f32, size[1] as f32),
        }
    }
    pub fn filled(size: [usize; 2], color: Color32) -> Self {
        Self::new(size, vec![color; size[0] * size[1]])
    }
    pub fn from_rgb(size: [usize; 2], bytes: &[u8]) -> Self {
        Self::new(
            size,
            bytes
                .as_chunks::<3>()
                .0
                .iter()
                .map(|p| Color32::from_rgb(p[0], p[1], p[2]))
                .collect(),
        )
    }
    pub fn from_rgba_unmultiplied(size: [usize; 2], bytes: &[u8]) -> Self {
        Self::new(
            size,
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]))
                .collect(),
        )
    }
    pub fn from_rgba_premultiplied(size: [usize; 2], bytes: &[u8]) -> Self {
        Self::new(
            size,
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3]))
                .collect(),
        )
    }

    pub(super) fn into_image(self) -> Arc<RenderImage> {
        let bytes = self
            .pixels
            .into_iter()
            .flat_map(|color| {
                let [r, g, b, a] = color.to_srgba_unmultiplied();
                [b, g, r, a]
            })
            .collect();
        let frame = ImageFrame::from_bgra(
            self.size[0] as u32,
            self.size[1] as u32,
            bytes,
            Duration::ZERO,
        )
        .expect("nonempty image with matching dimensions");
        Arc::new(RenderImage::from_frames([frame]))
    }
}

pub struct TextureOptions;
impl TextureOptions {
    pub const LINEAR: Self = Self;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureId(Arc<RenderImage>);

#[derive(Clone)]
pub struct TextureHandle {
    id: TextureId,
    size: [usize; 2],
}

impl TextureHandle {
    pub fn new(image: ColorImage) -> Self {
        Self {
            size: image.size,
            id: TextureId(image.into_image()),
        }
    }
    pub fn set(&mut self, image: ColorImage, _: TextureOptions) {
        *self = Self::new(image);
    }
    pub fn size(&self) -> [usize; 2] {
        self.size
    }
    pub fn size_vec2(&self) -> Vec2 {
        let [w, h] = self.size();
        vec2(w as f32, h as f32)
    }
    pub fn aspect_ratio(&self) -> f32 {
        self.size[0] as f32 / self.size[1] as f32
    }
    pub fn id(&self) -> TextureId {
        self.id.clone()
    }
}

impl Context {
    pub fn load_texture(
        &self,
        _: impl Into<String>,
        image: ColorImage,
        _: TextureOptions,
    ) -> TextureHandle {
        TextureHandle::new(image)
    }
}

impl Painter {
    pub fn image(&self, id: TextureId, rect: Rect, uv: Rect, tint: Color32) {
        self.rounded_image(id, rect, uv, tint, CornerRadius::default())
    }
    pub fn rounded_image(
        &self,
        id: TextureId,
        rect: Rect,
        uv: Rect,
        tint: Color32,
        radius: CornerRadius,
    ) {
        if tint.a() > 0 && rect.is_positive() && uv.is_positive() {
            self.add(Shape::Image {
                image: id,
                rect,
                uv,
                radius,
            });
        }
    }
}

impl TextureId {
    pub(super) fn paint(&self, rect: Rect, uv: Rect, radius: CornerRadius, window: &mut Window) {
        // Keep original pixels for zoom and crop. GPUI clips image_bounds to
        // the requested destination, including any rounded corners.
        let full = rect.size() / uv.size();
        let image = Rect::from_min_size(rect.min - uv.min.to_vec2() * full, full);
        if !image.is_finite() || !image.is_positive() {
            return;
        }
        let _ = window.paint_image(
            bounds(rect),
            bounds(image),
            radii(radius, rect),
            self.0.clone(),
            0,
            false,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaced_texture_does_not_mutate_an_in_flight_frame() {
        let mut handle = TextureHandle::new(ColorImage::from_rgb([1, 1], &[201, 78, 34]));
        let previous = handle.id();
        handle.set(
            ColorImage::from_rgba_premultiplied([1, 1], &[0, 0, 128, 128]),
            TextureOptions::LINEAR,
        );
        let current = handle.id();
        assert_ne!(previous, current);
        assert_eq!(previous.0.as_bytes(0).unwrap(), &[34, 78, 201, 255]);
        assert_eq!(current.0.as_bytes(0).unwrap(), &[255, 0, 0, 128]);
    }
}
