use super::*;

#[derive(Clone, Copy)]
enum FrameFill {
    Solid(Color32),
    Glass(Glass, bool),
}

/// The content controls determine the size of a card. Put its background
/// immediately before the card's own commands, without re-running the closure.
#[derive(Clone, Copy)]
pub struct Frame {
    margin: Margin,
    fill: FrameFill,
    stroke: Stroke,
    radius: CornerRadius,
}

impl Frame {
    pub const NONE: Self = Self {
        margin: Margin::ZERO,
        fill: FrameFill::Solid(Color32::TRANSPARENT),
        stroke: Stroke::NONE,
        radius: CornerRadius::ZERO,
    };
    pub fn new() -> Self {
        Self::NONE
    }
    pub fn central_panel(style: &Style) -> Self {
        Self::new().fill(style.visuals.panel_fill)
    }
    pub fn inner_margin(mut self, m: impl Into<Margin>) -> Self {
        self.margin = m.into();
        self
    }
    pub fn fill(mut self, fill: Color32) -> Self {
        self.fill = FrameFill::Solid(fill);
        self
    }
    pub fn glass(mut self, material: Glass, dark: bool) -> Self {
        self.fill = FrameFill::Glass(material, dark);
        self
    }
    pub fn stroke(mut self, stroke: Stroke) -> Self {
        self.stroke = stroke;
        self
    }
    pub fn corner_radius(mut self, radius: impl Into<CornerRadius>) -> Self {
        self.radius = radius.into();
        self
    }

    fn inset(self, bounds: Rect) -> Rect {
        Rect::from_min_size(
            bounds.min + self.margin.left_top(),
            (bounds.size() - self.margin.sum()).max(Vec2::ZERO),
        )
    }
    fn outset(self, rect: Rect) -> Rect {
        Rect::from_min_max(
            rect.min - self.margin.left_top(),
            rect.max + self.margin.right_bottom(),
        )
    }

    // A visible fill contributes exactly one display-list entry. Even a lens
    // must move behind its content as a unit before the GPU samples the scene.
    fn paint_fill(&self, painter: &Painter, bounds: Rect) -> bool {
        match self.fill {
            FrameFill::Solid(color) if color.a() == 0 => return false,
            FrameFill::Solid(color) => painter.rect_filled(bounds, self.radius, color),
            FrameFill::Glass(material, dark) => painter.glass(bounds, self.radius, material, dark),
        }
        true
    }
    fn paint(&self, painter: &Painter, bounds: Rect) {
        self.paint_fill(painter, bounds);
        if self.stroke.width > 0. {
            painter.rect_stroke(bounds, self.radius, self.stroke, StrokeKind::Inside);
        }
    }
    pub fn begin(self, parent: &mut Ui) -> Prepared {
        let id = parent.take_id();
        let bounds = self.inset(parent.cursor());
        let content_ui = parent.child(id, bounds, parent.layout);
        Prepared {
            content_ui,
            frame: self,
            start: parent.ctx.paint_list().len(),
        }
    }
    pub fn show<R>(self, ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        let mut panel = self.begin(ui);
        let inner = f(&mut panel.content_ui);
        let response = panel.end(ui);
        InnerResponse { inner, response }
    }

    fn panel<R>(
        self,
        ctx: &Context,
        id: Id,
        bounds: Rect,
        f: impl FnOnce(&mut Ui) -> R,
    ) -> InnerResponse<R> {
        self.paint(&Painter::new(ctx.paint_list(), bounds), bounds);
        let mut ui = Ui::popup(ctx, id, self.inset(bounds), 0);
        let inner = f(&mut ui);
        InnerResponse {
            inner,
            response: ui.interact(bounds, id, Sense::hover()),
        }
    }
}

pub struct Prepared {
    pub content_ui: Ui,
    frame: Frame,
    start: usize,
}

impl Prepared {
    pub fn end(self, parent: &mut Ui) -> Response {
        let bounds = self.frame.outset(self.content_ui.used);
        let frame = self.frame;
        if frame.paint_fill(&parent.painter, bounds) {
            parent.ctx.paint_list().underlay(self.start);
        }
        if frame.stroke.width > 0. {
            parent
                .painter
                .rect_stroke(bounds, frame.radius, frame.stroke, StrokeKind::Inside);
        }
        parent.advance(bounds);
        parent.interact(bounds, self.content_ui.id, Sense::hover())
    }
}

pub struct SidePanel {
    id: Id,
    width: f32,
    frame: Frame,
}
impl SidePanel {
    pub fn left(id: impl Hash) -> Self {
        Self {
            id: Id::new(id),
            width: 120.,
            frame: Frame::NONE,
        }
    }
    pub fn exact_width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
    pub fn frame(mut self, frame: Frame) -> Self {
        self.frame = frame;
        self
    }
    pub fn show<R>(self, ctx: &Context, f: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        let area = ctx.available_rect();
        let split = (area.min.x + self.width).clamp(area.left(), area.right());
        ctx.set_available_rect(area.with_min_x(split));
        self.frame.panel(ctx, self.id, area.with_max_x(split), f)
    }
}

#[derive(Default)]
pub struct CentralPanel {
    frame: Option<Frame>,
}
impl CentralPanel {
    pub fn frame(mut self, frame: Frame) -> Self {
        self.frame = Some(frame);
        self
    }
    pub fn show<R>(self, ctx: &Context, f: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        self.frame
            .unwrap_or_else(|| Frame::central_panel(&ctx.style()))
            .panel(ctx, Id::new("central-panel"), ctx.available_rect(), f)
    }
}

pub struct Modal {
    id: Id,
    frame: Frame,
    backdrop: Color32,
}

pub struct ModalResponse {
    close: bool,
}
impl ModalResponse {
    pub fn should_close(&self) -> bool {
        self.close
    }
}

impl Modal {
    pub fn new(id: Id) -> Self {
        Self {
            id,
            frame: Frame::NONE,
            backdrop: Color32::from_black_alpha(160),
        }
    }
    pub fn frame(mut self, frame: Frame) -> Self {
        self.frame = frame;
        self
    }
    pub fn backdrop_color(mut self, color: Color32) -> Self {
        self.backdrop = color;
        self
    }
    pub fn show(self, ctx: &Context, f: impl FnOnce(&mut Ui)) -> ModalResponse {
        const LAYER: i32 = 100;
        let screen = ctx.content_rect();
        let max = (screen.size() - Vec2::splat(24.)).max(Vec2::ZERO);
        let size_id = self.id.with("modal-size");
        let previous = ctx.data(|d| d.get_temp::<Vec2>(size_id));
        let size = previous
            .unwrap_or(vec2(475. + self.frame.margin.sum().x, 170.))
            .min(max);
        let outer = Rect::from_center_size(screen.center(), size);
        let painter = Painter::new(ctx.paint_list(), screen).with_layer(LAYER);
        painter.rect_filled(screen, 0, self.backdrop);
        ctx.block_below(LAYER);
        let bounds = Rect::from_min_size(outer.min, vec2(outer.width(), max.y));
        let mut panel = Ui::popup(ctx, self.id, bounds, LAYER);
        let actual = self
            .frame
            .show(&mut panel, |ui| {
                ScrollArea::vertical()
                    .id_salt("modal-body")
                    .max_height(ui.available_height())
                    .auto_shrink([false, true])
                    .show(ui, f);
            })
            .response
            .rect;
        if previous != Some(actual.size()) {
            ctx.data_mut(|d| d.insert_temp(size_id, actual.size()));
            ctx.request_repaint();
        }
        // Closing from outside the dialog needs a complete outside click.
        // A release that opened the modal must never close it again.
        let outside = ctx.input(|i| {
            i.pointer
                .hover_pos()
                .is_some_and(|pos| !actual.contains(pos))
        });
        let backdrop = ctx.interact(
            screen,
            self.id.with("backdrop"),
            Sense::click(),
            outside,
            LAYER,
        );
        let esc = !ctx.blocked(LAYER) && ctx.input(|i| i.key_pressed(Key::Escape));
        ModalResponse {
            close: panel.is_closed() || backdrop.clicked() || esc,
        }
    }
}
