//! A per-window display list. Layout code can insert a background around its
//! children before GPUI submits the scene to the Windows renderer.
mod glass;
mod images;
mod mesh;
pub mod text;

use super::{Context, CornerRadius};
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2, pos2, vec2};
use gpui::{
    App, Bounds, ContentMask, Corners, Hsla, PathBuilder, Pixels, Window, fill, point, px, size,
};
use std::sync::{Arc, Mutex, MutexGuard};

pub use glass::Glass;
pub use images::{ColorImage, TextureHandle, TextureId, TextureOptions};
pub use mesh::Mesh;
pub use text::{FontFamily, FontId, Galley, install_fonts, use_new_text_system, use_text_system};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stroke {
    pub width: f32,
    pub color: Color32,
}

impl Stroke {
    pub const NONE: Self = Self {
        width: 0.,
        color: Color32::TRANSPARENT,
    };

    pub fn new(width: f32, color: Color32) -> Self {
        Self { width, color }
    }

    fn visible(self) -> bool {
        self.color.a() > 0 && self.width > 0.
    }
}

#[derive(Clone, Copy, Debug)]
pub enum StrokeKind {
    Inside,
    Middle,
    Outside,
}

#[derive(Clone)]
pub struct TextShape {
    pos: Pos2,
    pub galley: Arc<Galley>,
}

impl TextShape {
    pub fn visual_bounding_rect(&self) -> Rect {
        Rect::from_min_size(self.pos, self.galley.size())
    }
}

#[derive(Clone)]
pub enum Shape {
    Text(TextShape),
    Quad {
        rect: Rect,
        radius: CornerRadius,
        fill: Color32,
        stroke: Stroke,
    },
    Glass {
        rect: Rect,
        radius: CornerRadius,
        material: Glass,
        dark: bool,
    },
    Circle {
        at: Pos2,
        radius: f32,
        fill: Color32,
        stroke: Stroke,
    },
    Path {
        points: Vec<Pos2>,
        closed: bool,
        fill: Color32,
        stroke: Stroke,
    },
    Image {
        image: TextureId,
        rect: Rect,
        uv: Rect,
        radius: CornerRadius,
    },
    Mesh(Mesh),
}

impl Shape {
    pub fn line(points: Vec<Pos2>, stroke: Stroke) -> Self {
        Self::Path {
            points,
            closed: false,
            fill: Color32::TRANSPARENT,
            stroke,
        }
    }
    pub fn closed_line(points: Vec<Pos2>, stroke: Stroke) -> Self {
        Self::convex_polygon(points, Color32::TRANSPARENT, stroke)
    }
    pub fn convex_polygon(points: Vec<Pos2>, fill: Color32, stroke: Stroke) -> Self {
        Self::Path {
            points,
            closed: true,
            fill,
            stroke,
        }
    }
    pub fn mesh(mesh: Mesh) -> Self {
        Self::Mesh(mesh)
    }
}

#[derive(Clone)]
pub struct ClippedShape {
    pub shape: Shape,
    pub clip_rect: Rect,
    layer: i32,
    opacity: f32,
}

#[derive(Default, Clone)]
pub struct PaintList(Arc<Mutex<Vec<ClippedShape>>>);

impl PaintList {
    fn ops(&self) -> MutexGuard<'_, Vec<ClippedShape>> {
        self.0.lock().unwrap_or_else(|err| err.into_inner())
    }
    pub(super) fn len(&self) -> usize {
        self.ops().len()
    }
    pub fn clear(&self) {
        self.ops().clear();
    }
    #[cfg(test)]
    pub fn shapes(&self) -> Vec<ClippedShape> {
        self.ops().clone()
    }
    pub fn underlay(&self, start: usize) {
        let mut ops = self.ops();
        if start < ops.len() {
            ops[start..].rotate_right(1);
        }
    }
}

#[derive(Clone)]
pub struct Painter {
    list: PaintList,
    clip: Rect,
    layer: i32,
    opacity: f32,
}

impl Painter {
    pub fn new(list: PaintList, clip: Rect) -> Self {
        Self {
            list,
            clip,
            layer: 0,
            opacity: 1.,
        }
    }

    pub fn clip_rect(&self) -> Rect {
        self.clip
    }

    pub fn with_clip_rect(&self, clip: Rect) -> Self {
        Self {
            clip: self.clip.intersect(clip),
            ..self.clone()
        }
    }
    pub fn with_layer(&self, layer: i32) -> Self {
        Self {
            layer,
            ..self.clone()
        }
    }
    pub fn with_opacity(&self, opacity: f32) -> Self {
        Self {
            opacity: opacity.clamp(0., 1.),
            ..self.clone()
        }
    }

    pub fn add(&self, shape: Shape) {
        self.list.ops().push(ClippedShape {
            shape,
            clip_rect: self.clip,
            opacity: self.opacity,
            layer: self.layer,
        });
    }

    pub fn extend(&self, shapes: impl IntoIterator<Item = Shape>) {
        self.list
            .ops()
            .extend(shapes.into_iter().map(|shape| ClippedShape {
                shape,
                clip_rect: self.clip,
                opacity: self.opacity,
                layer: self.layer,
            }));
    }

    pub fn rect_filled(&self, rect: Rect, radius: impl Into<CornerRadius>, fill: Color32) {
        self.add(Shape::Quad {
            rect,
            radius: radius.into(),
            fill,
            stroke: Stroke::NONE,
        });
    }

    pub fn glass(&self, rect: Rect, radius: impl Into<CornerRadius>, material: Glass, dark: bool) {
        self.add(Shape::Glass {
            rect,
            radius: radius.into(),
            material,
            dark,
        });
    }

    pub fn rect_stroke(
        &self,
        rect: Rect,
        radius: impl Into<CornerRadius>,
        stroke: Stroke,
        kind: StrokeKind,
    ) {
        let delta = match kind {
            StrokeKind::Outside => stroke.width,
            StrokeKind::Middle => stroke.width / 2.,
            StrokeKind::Inside => 0.,
        };
        self.add(Shape::Quad {
            rect: rect.expand(delta),
            radius: radius.into(),
            fill: Color32::TRANSPARENT,
            stroke,
        });
    }

    pub fn circle(&self, at: Pos2, radius: f32, fill: Color32, stroke: Stroke) {
        self.add(Shape::Circle {
            at,
            radius,
            fill,
            stroke,
        })
    }

    pub fn circle_filled(&self, at: Pos2, radius: f32, fill: Color32) {
        self.circle(at, radius, fill, Stroke::NONE)
    }

    pub fn circle_stroke(&self, at: Pos2, radius: f32, stroke: Stroke) {
        self.circle(at, radius, Color32::TRANSPARENT, stroke)
    }

    pub fn line_segment(&self, [a, b]: [Pos2; 2], stroke: Stroke) {
        if a.x == b.x || a.y == b.y {
            let r = Rect::from_two_pos(a, b);
            let half = stroke.width * 0.5;
            let d = if a.x == b.x {
                vec2(half, 0.)
            } else {
                vec2(0., half)
            };
            self.rect_filled(r.expand2(d), 0, stroke.color);
        } else {
            self.add(Shape::line(vec![a, b], stroke));
        }
    }

    pub fn hline(&self, range: impl Into<emath::Rangef>, y: f32, stroke: Stroke) {
        let x = range.into();
        self.line_segment([pos2(x.min, y), pos2(x.max, y)], stroke)
    }
    pub fn vline(&self, x: f32, range: impl Into<emath::Rangef>, stroke: Stroke) {
        let y = range.into();
        self.line_segment([pos2(x, y.min), pos2(x, y.max)], stroke)
    }

    pub fn text(
        &self,
        at: Pos2,
        align: Align2,
        text: impl ToString,
        font: FontId,
        ink: Color32,
    ) -> Rect {
        let g = self.layout_no_wrap(text.to_string(), font, ink);
        let rect = align.anchor_size(at, g.size());
        self.galley(rect.min, g, ink);
        rect
    }

    pub fn galley(&self, pos: Pos2, galley: Arc<Galley>, fallback: Color32) {
        let galley = galley.with_fallback(fallback, self.opacity);
        self.add(Shape::Text(TextShape { pos, galley }));
    }
}

fn origin(p: Pos2) -> gpui::Point<Pixels> {
    point(px(p.x), px(p.y))
}

fn bounds(rect: Rect) -> Bounds<Pixels> {
    Bounds::new(origin(rect.min), size(px(rect.width()), px(rect.height())))
}

fn radii(r: CornerRadius, rect: Rect) -> Corners<Pixels> {
    let max = rect.width().min(rect.height()) * 0.5;
    let v = |r: u8| px(f32::from(r).min(max));
    Corners {
        top_left: v(r.nw),
        top_right: v(r.ne),
        bottom_left: v(r.sw),
        bottom_right: v(r.se),
    }
}

fn ink(color: Color32, opacity: f32) -> Hsla {
    let mut rgba = color.to_srgba_unmultiplied();
    rgba[3] = (f32::from(rgba[3]) * opacity).round() as u8;
    gpui::rgba(u32::from_be_bytes(rgba)).into()
}

fn path(builder: &mut PathBuilder, points: &[Pos2], closed: bool) {
    if let Some((start, rest)) = points.split_first() {
        builder.move_to(origin(*start));
        for pt in rest {
            builder.line_to(origin(*pt));
        }
        if closed {
            builder.close();
        }
    }
}

impl ClippedShape {
    fn paint(&self, window: &mut Window, cx: &mut App) {
        let color = |value| ink(value, self.opacity);
        let quad = |rect: Rect,
                    radius: Corners<Pixels>,
                    bg: Color32,
                    stroke: Stroke,
                    window: &mut Window| {
            if rect.is_positive() && self.clip_rect.intersects(rect) {
                window.paint_quad(
                    fill(bounds(rect), color(bg))
                        .corner_radii(radius)
                        .border_color(color(stroke.color))
                        .border_widths(px(stroke.width)),
                );
            }
        };
        match &self.shape {
            Shape::Text(t) => {
                if self.clip_rect.intersects(t.visual_bounding_rect()) {
                    t.galley.paint(t.pos, window, cx)
                }
            }
            Shape::Quad {
                rect,
                radius,
                fill,
                stroke,
            } => quad(*rect, radii(*radius, *rect), *fill, *stroke, window),
            Shape::Glass {
                rect,
                radius,
                material,
                dark,
            } => {
                if rect.is_positive() && self.clip_rect.intersects(*rect) {
                    material.paint(
                        window,
                        bounds(*rect),
                        radii(*radius, *rect),
                        *dark,
                        self.opacity,
                    );
                }
            }
            Shape::Circle {
                at,
                radius,
                fill,
                stroke,
            } => {
                let r = radius + stroke.width * 0.5;
                quad(
                    Rect::from_center_size(*at, Vec2::splat(2. * r)),
                    px(r).into(),
                    *fill,
                    *stroke,
                    window,
                )
            }
            Shape::Path {
                points,
                closed,
                fill,
                stroke,
            } => {
                if fill.a() > 0 && points.len() > 2 {
                    let mut builder = PathBuilder::fill();
                    path(&mut builder, points, true);
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, color(*fill))
                    }
                }
                if stroke.visible() && points.len() > 1 {
                    let mut builder = PathBuilder::stroke(px(stroke.width));
                    path(&mut builder, points, *closed);
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, color(stroke.color))
                    }
                }
            }
            Shape::Image {
                image,
                rect,
                uv,
                radius,
            } => image.paint(*rect, *uv, *radius, window),
            Shape::Mesh(m) => m.paint(window),
        }
    }
}

/// Called from the paint callback of the GPUI canvas. Group neighbouring
/// commands sharing a clip into a single native content mask.
pub fn paint_scene(list: &PaintList, window: &mut Window, cx: &mut App) {
    let mut ops = list.ops();
    ops.sort_by_key(|op| op.layer);
    let screen = Rect::from_min_size(
        Pos2::ZERO,
        vec2(
            f32::from(window.viewport_size().width),
            f32::from(window.viewport_size().height),
        ),
    );
    for group in ops.chunk_by(|a, b| a.clip_rect == b.clip_rect) {
        let clip = group[0].clip_rect.intersect(screen);
        if !clip.is_positive() {
            continue;
        }
        window.with_content_mask(
            Some(ContentMask {
                bounds: bounds(clip),
            }),
            |window| {
                for op in group {
                    if op.opacity > 0. {
                        op.paint(window, cx)
                    }
                }
            },
        );
    }
}
