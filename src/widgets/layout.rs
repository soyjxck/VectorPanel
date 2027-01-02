//! Layout for the immediate controls drawn into a GPUI canvas. Geometry is in
//! logical pixels. Each child shares the window's paint queue and input state,
//! but gets its own cursor, ID namespace, clipping region and style overrides.
use super::*;
use std::{cell::Cell, hash::Hash, rc::Rc, sync::Arc};

mod panels;
mod scroll;
#[cfg(test)]
mod tests;
pub use panels::*;
pub use scroll::ScrollArea;

#[derive(Clone, Copy, Default)]
pub struct Sense {
    pub click: bool,
    pub drag: bool,
}

impl Sense {
    pub fn hover() -> Self {
        Self::default()
    }
    pub fn click() -> Self {
        Self {
            click: true,
            drag: false,
        }
    }
    pub fn click_and_drag() -> Self {
        Self {
            click: true,
            drag: true,
        }
    }
    pub fn drag() -> Self {
        Self {
            click: false,
            drag: true,
        }
    }
}

pub trait Widget {
    fn ui(self, ui: &mut Ui) -> Response;
}

pub struct InnerResponse<R> {
    pub inner: R,
    pub response: Response,
}

#[derive(Clone, Copy, PartialEq)]
enum Direction {
    Down,
    Right,
    Left,
}

#[derive(Clone, Copy)]
pub struct Layout {
    direction: Direction,
    align: Align,
    wrap: bool,
}

impl Layout {
    pub fn top_down(align: Align) -> Self {
        Self {
            direction: Direction::Down,
            align,
            wrap: false,
        }
    }
    pub fn left_to_right(align: Align) -> Self {
        Self {
            direction: Direction::Right,
            align,
            wrap: false,
        }
    }
    pub fn right_to_left(align: Align) -> Self {
        Self {
            direction: Direction::Left,
            align,
            wrap: false,
        }
    }
    fn origin(self, bounds: Rect) -> Pos2 {
        match self.direction {
            Direction::Left => bounds.right_top(),
            Direction::Right => bounds.left_top(),
            Direction::Down => match self.align {
                Align::Min => bounds.left_top(),
                Align::Center => bounds.center_top(),
                Align::Max => bounds.right_top(),
            },
        }
    }
}

#[derive(Default)]
pub struct UiBuilder {
    salt: Option<Id>,
    bounds: Option<Rect>,
    layout: Option<Layout>,
}

impl UiBuilder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn id_salt(mut self, salt: impl Hash) -> Self {
        self.salt = Some(Id::new(salt));
        self
    }
    pub fn max_rect(mut self, bounds: Rect) -> Self {
        self.bounds = Some(bounds);
        self
    }
    pub fn layout(mut self, layout: Layout) -> Self {
        self.layout = Some(layout);
        self
    }
}

pub struct Ui {
    ctx: Context,
    style: Arc<Style>,
    painter: Painter,
    layout: Layout,
    id: Id,
    auto: usize,
    layer: i32,
    bounds: Rect,
    used: Rect,
    clip: Rect,
    cursor: Pos2,
    row_height: f32,
    in_scroll: bool,
    enabled: bool,
    opacity: f32,
    close: Rc<Cell<bool>>,
    forced: Option<Vec2>,
}

impl Ui {
    pub fn popup(ctx: &Context, id: Id, bounds: Rect, layer: i32) -> Self {
        let layout = Layout::top_down(Align::Min);
        let cursor = layout.origin(bounds);
        let clip = bounds.intersect(ctx.content_rect());
        Self {
            ctx: ctx.clone(),
            style: ctx.style(),
            painter: Painter::new(ctx.paint_list(), clip).with_layer(layer),
            layout,
            id,
            auto: 0,
            layer,
            bounds,
            clip,
            cursor,
            used: Rect::from_min_size(cursor, Vec2::ZERO),
            row_height: 0.,
            in_scroll: false,
            enabled: true,
            opacity: 1.,
            close: Rc::default(),
            forced: None,
        }
    }

    pub fn ctx(&self) -> &Context {
        &self.ctx
    }
    pub fn id(&self) -> Id {
        self.id
    }
    pub fn layer(&self) -> i32 {
        self.layer
    }
    pub fn next_auto_id(&self) -> Id {
        self.id.with(self.auto)
    }
    pub fn make_persistent_id(&self, salt: impl Hash) -> Id {
        self.id.with(salt)
    }
    fn take_id(&mut self) -> Id {
        let id = self.next_auto_id();
        self.auto += 1;
        id
    }
    pub fn data<R>(&self, read: impl FnOnce(&Data) -> R) -> R {
        self.ctx.data(read)
    }
    pub fn data_mut<R>(&self, edit: impl FnOnce(&mut Data) -> R) -> R {
        self.ctx.data_mut(edit)
    }

    pub fn style(&self) -> &Style {
        &self.style
    }
    pub fn style_mut(&mut self) -> &mut Style {
        Arc::make_mut(&mut self.style)
    }
    pub fn spacing(&self) -> &Spacing {
        &self.style.spacing
    }
    pub fn spacing_mut(&mut self) -> &mut Spacing {
        &mut self.style_mut().spacing
    }
    pub fn visuals(&self) -> &Visuals {
        &self.style.visuals
    }
    pub fn visuals_mut(&mut self) -> &mut Visuals {
        &mut self.style_mut().visuals
    }
    pub fn fonts_mut<R>(&self, measure: impl FnOnce(&Painter) -> R) -> R {
        measure(&self.painter)
    }
    pub fn painter(&self) -> &Painter {
        &self.painter
    }
    pub fn painter_at(&self, rect: Rect) -> Painter {
        self.painter.with_clip_rect(self.clip.intersect(rect))
    }
    pub fn set_opacity(&mut self, opacity: f32) {
        self.opacity = opacity.clamp(0., 1.);
        self.painter = Painter::new(self.ctx.paint_list(), self.clip)
            .with_layer(self.layer)
            .with_opacity(self.opacity);
    }
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }
    pub fn disable(&mut self) {
        if self.enabled {
            self.enabled = false;
            self.set_opacity(self.opacity * self.visuals().disabled_alpha);
        }
    }
    pub fn close(&self) {
        self.close.set(true)
    }
    pub fn is_closed(&self) -> bool {
        self.close.get()
    }

    pub fn is_horizontal(&self) -> bool {
        self.layout.direction != Direction::Down
    }
    pub fn is_wrapping(&self) -> bool {
        self.layout.wrap
    }
    pub fn clip_rect(&self) -> Rect {
        self.clip
    }
    pub fn is_rect_visible(&self, rect: Rect) -> bool {
        self.clip.intersects(rect)
    }
    pub fn min_rect(&self) -> Rect {
        self.used
    }
    pub fn max_rect(&self) -> Rect {
        self.bounds
    }
    #[cfg(test)]
    pub fn next_widget_position(&self) -> Pos2 {
        self.cursor
    }
    pub fn cursor(&self) -> Rect {
        let mut free = self.bounds;
        free.min.y = self.cursor.y;
        match self.layout.direction {
            Direction::Left => free.max.x = self.cursor.x.max(self.bounds.left()),
            Direction::Right => free.min.x = self.cursor.x.min(self.bounds.right()),
            Direction::Down => {}
        }
        free.max = free.max.max(free.min);
        free
    }
    pub fn available_size_before_wrap(&self) -> Vec2 {
        self.cursor().size()
    }
    pub fn available_size(&self) -> Vec2 {
        self.available_size_before_wrap()
    }
    pub fn available_width(&self) -> f32 {
        self.available_size().x
    }
    pub fn available_height(&self) -> f32 {
        self.available_size().y
    }
    pub fn forced_size(&self) -> Option<Vec2> {
        self.forced
    }

    pub fn set_max_width(&mut self, width: f32) {
        // A preferred width (e.g. the 475 px confirmation panel) must
        // still fit a narrow overlay or a viewport with a scrollbar.
        let width = width.clamp(0., self.bounds.width().max(0.));
        if self.layout.direction == Direction::Left {
            self.bounds.min.x = self.bounds.max.x - width;
        } else {
            self.bounds.max.x = self.bounds.min.x + width;
        }
    }
    pub fn set_width(&mut self, width: f32) {
        self.set_max_width(width);
        self.used.min.x = self.used.min.x.min(self.bounds.min.x);
        self.used.max.x = self.used.max.x.max(self.bounds.max.x);
    }
    pub fn set_height(&mut self, height: f32) {
        self.bounds.max.y = self.bounds.min.y + height.max(0.);
        self.used.max.y = self.used.max.y.max(self.bounds.max.y);
        if self.is_horizontal() {
            self.row_height = self.row_height.max(height);
        }
    }
    pub fn add_space(&mut self, points: f32) {
        match self.layout.direction {
            Direction::Down => self.cursor.y += points,
            Direction::Right => self.cursor.x += points,
            Direction::Left => self.cursor.x -= points,
        }
    }
    pub fn end_row(&mut self) {
        if self.is_horizontal() {
            self.cursor.x = self.layout.origin(self.bounds).x;
            self.cursor.y += self.row_height + self.spacing().item_spacing.y;
            self.row_height = 0.;
        }
    }
    fn maybe_wrap(&mut self, width: f32) {
        if self.layout.wrap && self.row_height > 0. && width > self.available_width() + 0.25 {
            self.end_row();
        }
    }
    /// Resolve placement before advancing the cursor so a child can expand
    /// vertically if its text occupies more than the initial row height.
    fn placement(&mut self, size: Vec2) -> Rect {
        self.maybe_wrap(size.x);
        let size = vec2(size.x.clamp(0., self.available_width()), size.y.max(0.));
        let mut start = self.cursor;
        let fraction = match self.layout.align {
            Align::Min => 0.,
            Align::Center => 0.5,
            Align::Max => 1.,
        };
        if self.is_horizontal() {
            // An explicitly sized child (such as the theme switch) can be
            // shorter than a normal row. A child below a scroll boundary
            // still needs its full row height for stable offscreen layout.
            let mut line = self.row_height.max(self.spacing().interact_size.y);
            if !self.in_scroll && self.bounds.height() > 0. {
                line = line.min(self.bounds.height());
            }
            start.x = start.x.clamp(self.bounds.left(), self.bounds.right());
            start.y += (line - size.y).max(0.) * fraction;
            if self.layout.direction == Direction::Left {
                start.x -= size.x;
            }
        } else {
            start.x -= size.x * fraction;
        }
        Rect::from_min_size(start, size)
    }

    fn advance(&mut self, rect: Rect) {
        self.used = self.used.union(rect);
        let gap = self.spacing().item_spacing;
        if self.is_horizontal() {
            self.row_height = self.row_height.max(rect.bottom() - self.cursor.y);
            self.cursor.x = if self.layout.direction == Direction::Left {
                rect.left() - gap.x
            } else {
                rect.right() + gap.x
            };
        } else {
            self.cursor.y = rect.bottom() + gap.y;
        }
    }

    pub fn interact(&self, rect: Rect, id: Id, sense: Sense) -> Response {
        // The hit area must respect ancestor scroll clips. Keep the full
        // rectangle in the response for pointer-to-value calculations.
        let area = rect.intersect(self.clip);
        let mut response = self.ctx.interact(
            area,
            id,
            sense,
            self.enabled && area.is_positive(),
            self.layer,
        );
        response.rect = rect;
        if self.in_scroll && self.enabled && sense.click {
            let in_column = rect.left() < self.clip.right() && rect.right() > self.clip.left();
            if !area.is_positive() && rect.is_positive() && in_column {
                self.ctx.tab_stop(id, self.layer);
            }
            if self.ctx.take_reveal(id) {
                response.scroll_to_focus();
            }
        }
        response
    }
    pub fn allocate_exact_size(&mut self, size: Vec2, sense: Sense) -> (Rect, Response) {
        let id = self.take_id();
        let rect = self.placement(size);
        self.advance(rect);
        (rect, self.interact(rect, id, sense))
    }
    pub fn add(&mut self, widget: impl Widget) -> Response {
        widget.ui(self)
    }
    pub fn add_sized(&mut self, size: impl Into<Vec2>, widget: impl Widget) -> Response {
        let previous = self.forced.replace(size.into());
        let response = widget.ui(self);
        self.forced = previous;
        response
    }
    pub fn add_enabled(&mut self, enabled: bool, widget: impl Widget) -> Response {
        self.add_enabled_ui(enabled, |ui| ui.add(widget)).inner
    }
    pub fn place(&mut self, rect: Rect, widget: impl Widget) -> Response {
        let mut ui = self.new_child(
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::top_down(Align::Min)),
        );
        ui.add_sized(rect.size(), widget)
    }

    fn child(&self, id: Id, bounds: Rect, layout: Layout) -> Ui {
        let bounds = Rect::from_min_max(bounds.min, bounds.min.max(bounds.max));
        let cursor = layout.origin(bounds);
        Ui {
            ctx: self.ctx.clone(),
            style: self.style.clone(),
            painter: self.painter.clone(),
            layout,
            id,
            auto: 0,
            layer: self.layer,
            bounds,
            used: Rect::from_min_size(cursor, Vec2::ZERO),
            clip: self.clip,
            cursor,
            row_height: 0.,
            in_scroll: self.in_scroll,
            enabled: self.enabled,
            opacity: self.opacity,
            close: self.close.clone(),
            forced: None,
        }
    }

    pub fn new_child(&mut self, options: UiBuilder) -> Ui {
        let auto = self.take_id();
        let id = options.salt.map_or(auto, |s| self.id.with(s));
        let mut child = self.child(
            id,
            options.bounds.unwrap_or_else(|| self.cursor()),
            options.layout.unwrap_or(self.layout),
        );
        child.clip = child.clip.intersect(child.bounds);
        child.painter = self.painter_at(child.clip);
        child
    }

    fn finish<R>(&mut self, id: Id, rect: Rect, inner: R) -> InnerResponse<R> {
        self.advance(rect);
        InnerResponse {
            inner,
            response: self.interact(rect, id, Sense::hover()),
        }
    }

    pub fn allocate_ui_with_layout<R>(
        &mut self,
        size: Vec2,
        layout: Layout,
        f: impl FnOnce(&mut Ui) -> R,
    ) -> InnerResponse<R> {
        let id = self.take_id();
        let rect = self.placement(size);
        let mut ui = self.child(id, rect, layout);
        let inner = f(&mut ui);
        self.finish(id, rect.union(ui.used), inner)
    }
    #[cfg(feature = "ui-smoke-test")]
    pub fn allocate_ui<R>(&mut self, size: Vec2, f: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        self.allocate_ui_with_layout(size, self.layout, f)
    }
    pub fn with_layout<R>(
        &mut self,
        layout: Layout,
        f: impl FnOnce(&mut Ui) -> R,
    ) -> InnerResponse<R> {
        let id = self.take_id();
        let mut ui = self.child(id, self.cursor(), layout);
        if self.is_horizontal() && ui.is_horizontal() {
            ui.row_height = self.row_height;
        }
        let inner = f(&mut ui);
        self.finish(id, ui.used, inner)
    }
    fn scoped<R>(&mut self, id: Id, f: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        // Scopes (including disabled controls) continue the surrounding flow.
        // Use the original row edges so a wrapped group can start a new row.
        let mut ui = self.child(id, self.bounds, self.layout);
        ui.cursor = self.cursor;
        let x = self.cursor.x.clamp(self.bounds.left(), self.bounds.right());
        ui.used = Rect::from_min_size(pos2(x, self.cursor.y), Vec2::ZERO);
        ui.row_height = self.row_height;
        let inner = f(&mut ui);
        self.cursor = ui.cursor;
        self.row_height = ui.row_height;
        self.used = self.used.union(ui.used);
        InnerResponse {
            inner,
            response: self.interact(ui.used, id, Sense::hover()),
        }
    }
    pub fn scope<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        let id = self.take_id();
        self.scoped(id, f)
    }
    pub fn push_id<R>(
        &mut self,
        salt: impl Hash,
        f: impl FnOnce(&mut Ui) -> R,
    ) -> InnerResponse<R> {
        self.auto += 1;
        self.scoped(self.id.with(salt), f)
    }
    pub fn add_enabled_ui<R>(
        &mut self,
        enabled: bool,
        f: impl FnOnce(&mut Ui) -> R,
    ) -> InnerResponse<R> {
        self.scope(|ui| {
            if !enabled {
                ui.disable();
            }
            f(ui)
        })
    }
    pub fn horizontal<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        self.with_layout(Layout::left_to_right(Align::Center), f)
    }
    pub fn horizontal_top<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        self.with_layout(Layout::left_to_right(Align::Min), f)
    }
    pub fn horizontal_wrapped<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        let mut layout = Layout::left_to_right(Align::Center);
        layout.wrap = true;
        self.with_layout(layout, f)
    }
    pub fn vertical<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        self.with_layout(Layout::top_down(Align::Min), f)
    }
    pub fn vertical_centered<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        self.with_layout(Layout::top_down(Align::Center), f)
    }
    pub fn centered_and_justified<R>(&mut self, f: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        self.with_layout(Layout::top_down(Align::Center), |ui| {
            ui.forced = Some(ui.available_size());
            f(ui)
        })
    }
    pub fn columns<R>(&mut self, n: usize, f: impl FnOnce(&mut [Ui]) -> R) -> R {
        let id = self.take_id();
        let area = self.cursor();
        let gap = self.spacing().item_spacing.x;
        let w = ((area.width() - gap * n.saturating_sub(1) as f32) / n.max(1) as f32).max(0.);
        let mut columns: Vec<_> = (0..n)
            .map(|i| {
                let bounds = Rect::from_min_size(
                    area.min + vec2((w + gap) * i as f32, 0.),
                    vec2(w, area.height()),
                );
                self.child(id.with(i), bounds, Layout::top_down(Align::Min))
            })
            .collect();
        let result = f(&mut columns);
        let height = columns.iter().map(|c| c.used.height()).fold(0.0, f32::max);
        self.advance(Rect::from_min_size(area.min, vec2(area.width(), height)));
        result
    }
}
