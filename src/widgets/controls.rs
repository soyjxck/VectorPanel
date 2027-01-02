//! Controls shared by the GPUI main window, the overlay and the review dialog.
//! Each control measures using the active text system and paints into its Ui's
//! clipped layer. Per-frame state stays local unless the user is interacting.
use super::*;
use std::sync::Arc;

mod fields;
mod numbers;
mod popup;
#[cfg(test)]
mod tests;

pub use fields::TextEdit;
pub use numbers::{DragValue, Slider, SliderClamping};
pub use popup::{CollapsingHeader, ComboBox};

#[derive(Clone, Default)]
pub struct RichText {
    text: String,
    font: Option<FontId>,
    size: Option<f32>,
    ink: Option<Color32>,
    muted: bool,
}

impl<T: Into<String>> From<T> for RichText {
    fn from(text: T) -> Self {
        Self::new(text)
    }
}

impl RichText {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }
    pub fn font(mut self, font: FontId) -> Self {
        self.font = Some(font);
        self
    }
    pub fn size(mut self, size: f32) -> Self {
        self.size = Some(size);
        self
    }
    pub fn color(mut self, ink: Color32) -> Self {
        self.ink = Some(ink);
        self
    }
    pub fn weak(mut self) -> Self {
        self.muted = true;
        self
    }

    fn resolve(&self, ui: &Ui, style: TextStyle) -> (FontId, Color32) {
        let mut font = self.font.clone().unwrap_or_else(|| default_font(ui, style));
        if let Some(size) = self.size {
            font.size = size;
        }
        let ink = self.ink.unwrap_or_else(|| {
            if self.muted {
                ui.visuals().weak_text_color()
            } else {
                text_color(ui)
            }
        });
        (font, ink)
    }
}

fn default_font(ui: &Ui, style: TextStyle) -> FontId {
    ui.style()
        .override_font_id
        .clone()
        .or_else(|| ui.style().text_styles.get(&style).cloned())
        .unwrap_or_else(|| FontId::proportional(14.))
}
fn text_color(ui: &Ui) -> Color32 {
    ui.visuals().text_color()
}

fn width(ui: &Ui) -> f32 {
    let n = ui.forced_size().map(|v| v.x).unwrap_or_else(|| {
        if ui.is_wrapping() {
            ui.max_rect().width()
        } else {
            ui.available_width()
        }
    });
    n.max(1.)
}
fn size(ui: &Ui, desired: Vec2) -> Vec2 {
    ui.forced_size()
        .unwrap_or_else(|| vec2(desired.x.min(width(ui)), desired.y))
        .max(Vec2::splat(1.))
}
fn galley(
    ui: &Ui,
    text: String,
    font: FontId,
    ink: Color32,
    limit: f32,
    wrap: bool,
) -> Arc<Galley> {
    let p = ui.painter();
    if wrap {
        p.layout(text, font, ink, limit.max(1.))
    } else {
        let mut job = text::LayoutJob::simple_singleline(text, font, ink);
        job.wrap.max_width = limit.max(1.);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        p.layout_job(job)
    }
}

fn paint_line(p: &Painter, rect: Rect, text: Arc<Galley>, ink: Color32, align: Align) {
    let x = match align {
        Align::Min => rect.left(),
        Align::Center => rect.center().x - text.size().x * 0.5,
        Align::Max => rect.right() - text.size().x,
    };
    let y = rect.center().y - text.size().y * 0.5;
    p.with_clip_rect(rect.expand(1.))
        .galley(pos2(x, y), text, ink);
}

fn focus_ring(ui: &Ui, response: &Response, radius: impl Into<CornerRadius>) {
    if response.has_focus() {
        ui.painter().rect_stroke(
            response.rect.shrink(0.5),
            radius,
            Stroke::new(1.3, ui.visuals().hyperlink_color),
            StrokeKind::Inside,
        );
    }
}

fn glass_control(ui: &Ui, resp: &Response, radius: CornerRadius, material: Glass, active: bool) {
    let dark = ui.visuals().dark_mode;
    let p = ui.painter();
    p.glass(resp.rect, radius, material, dark);
    // Tint only the surface so the rim and keyboard focus stay visible.
    let tint = if active {
        Color32::from_black_alpha(if dark { 48 } else { 30 })
    } else if resp.hovered() {
        if dark {
            Color32::from_white_alpha(26)
        } else {
            Color32::from_black_alpha(14)
        }
    } else {
        return;
    };
    p.rect_filled(resp.rect.shrink(1.), radius, tint);
}

pub struct Label {
    text: RichText,
    halign: Align,
    wrap: Option<bool>,
    selectable: bool,
    sense: Sense,
}
impl Label {
    pub fn new(text: impl Into<RichText>) -> Self {
        Self {
            text: text.into(),
            halign: Align::Min,
            wrap: None,
            selectable: false,
            sense: Sense::hover(),
        }
    }
    pub fn truncate(mut self) -> Self {
        self.wrap = Some(false);
        self
    }
    pub fn wrap(mut self) -> Self {
        self.wrap = Some(true);
        self
    }
    pub fn halign(mut self, halign: Align) -> Self {
        self.halign = halign;
        self
    }
    pub fn selectable(mut self, selectable: bool) -> Self {
        self.selectable = selectable;
        self
    }
    pub fn sense(mut self, sense: Sense) -> Self {
        self.sense = sense;
        self
    }
}
impl Widget for Label {
    fn ui(self, ui: &mut Ui) -> Response {
        let (font, ink) = self.text.resolve(ui, TextStyle::Body);
        let wrap = self.wrap.unwrap_or(!ui.is_horizontal() || ui.is_wrapping());
        let copy = self.selectable.then(|| self.text.text.clone());
        let text = galley(ui, self.text.text, font, ink, width(ui), wrap);
        let (rect, mut resp) = ui.allocate_exact_size(
            size(ui, text.size()),
            if self.selectable {
                Sense::click()
            } else {
                self.sense
            },
        );
        if let Some(copy) = copy {
            resp = resp.on_hover_cursor(CursorIcon::Text);
            if resp.has_focus() {
                ui.painter()
                    .rect_filled(rect, 3, ui.visuals().selection.bg_fill);
                if ui
                    .ctx()
                    .input(|i| i.events.iter().any(|e| matches!(e, Event::Copy)))
                {
                    ui.ctx().copy_text(copy);
                }
            }
        }
        paint_line(ui.painter(), rect, text, ink, self.halign);
        resp
    }
}

enum ButtonFrame {
    Default,
    Flat,
    Solid,
}

pub struct Button {
    text: RichText,
    min: Vec2,
    fill: Option<Color32>,
    stroke: Option<Stroke>,
    radius: Option<CornerRadius>,
    selected: Option<bool>,
    frame: ButtonFrame,
    truncate: bool,
}

impl Button {
    pub fn new(text: impl Into<RichText>) -> Self {
        Self {
            text: text.into(),
            min: Vec2::ZERO,
            fill: None,
            stroke: None,
            radius: None,
            selected: None,
            frame: ButtonFrame::Default,
            truncate: false,
        }
    }
    pub fn selectable(selected: bool, text: impl Into<RichText>) -> Self {
        Self {
            selected: Some(selected),
            ..Self::new(text)
        }
    }
    pub fn min_size(mut self, size: Vec2) -> Self {
        self.min = size;
        self
    }
    pub fn frame(mut self, frame: bool) -> Self {
        self.frame = if frame {
            ButtonFrame::Default
        } else {
            ButtonFrame::Flat
        };
        self
    }
    /// Keep the theme's state-specific fills for a primary action.
    pub fn solid(mut self) -> Self {
        self.frame = ButtonFrame::Solid;
        self
    }
    pub fn corner_radius(mut self, radius: impl Into<CornerRadius>) -> Self {
        self.radius = Some(radius.into());
        self
    }
    pub fn stroke(mut self, stroke: Stroke) -> Self {
        self.stroke = Some(stroke);
        self
    }
    pub fn fill(mut self, fill: Color32) -> Self {
        self.fill = Some(fill);
        self
    }
    pub fn truncate(mut self) -> Self {
        self.truncate = true;
        self
    }
}
impl Widget for Button {
    fn ui(self, ui: &mut Ui) -> Response {
        let menu = ui.layer() == popup::POPUP;
        let pad = if menu {
            vec2(10., 4.)
        } else {
            ui.spacing().button_padding
        };
        let (font, ink) = self.text.resolve(ui, TextStyle::Button);
        let text = galley(
            ui,
            self.text.text,
            font,
            ink,
            width(ui) - 2. * pad.x,
            !self.truncate && !ui.is_horizontal() && !menu,
        );
        let mut desired = (text.size() + 2. * pad).max(self.min);
        desired.y = desired.y.max(if menu {
            29.
        } else {
            ui.spacing().interact_size.y
        });
        if menu {
            desired.x = width(ui);
        }
        let (rect, resp) = ui.allocate_exact_size(size(ui, desired), Sense::click());
        resp.widget_info(|| match self.selected {
            Some(selected) => WidgetInfo::selected(
                WidgetType::SelectableLabel,
                resp.enabled(),
                selected,
                text.text(),
            ),
            None => WidgetInfo::labeled(WidgetType::Button, resp.enabled(), text.text()),
        });
        let style = ui.visuals();
        let pressed = resp.hovered() && ui.ctx().input(|i| i.pointer.primary_down());
        let state = if pressed {
            &style.widgets.active
        } else if resp.hovered() {
            &style.widgets.hovered
        } else {
            &style.widgets.inactive
        };
        let radius = self
            .radius
            .unwrap_or_else(|| if menu { 7.into() } else { state.corner_radius });
        let p = ui.painter();
        let ordinary = self.selected.is_none() && !menu;
        if let Some(fill) = self.fill {
            p.rect_filled(rect, radius, fill);
        } else if self.selected == Some(true) {
            p.rect_filled(rect, radius, style.selection.bg_fill);
        } else if style.liquid_glass && ordinary && matches!(self.frame, ButtonFrame::Default) {
            glass_control(ui, &resp, radius, Glass::Button, pressed);
        } else if resp.hovered() || (ordinary && !matches!(self.frame, ButtonFrame::Flat)) {
            p.rect_filled(rect, radius, state.weak_bg_fill);
        }
        if let Some(stroke) = self.stroke {
            p.rect_stroke(rect, radius, stroke, StrokeKind::Inside);
        }
        focus_ring(ui, &resp, radius);
        let align = if menu { Align::Min } else { Align::Center };
        let ink = if self.selected == Some(true) {
            style.hyperlink_color
        } else {
            ink
        };
        paint_line(
            p,
            rect.shrink2(vec2(pad.x.min(rect.width() * 0.3), 0.)),
            text,
            ink,
            align,
        );
        if menu && self.selected.is_some() && resp.clicked() {
            ui.close();
        }
        resp.on_hover_cursor(CursorIcon::PointingHand)
    }
}

impl Ui {
    pub fn label(&mut self, text: impl Into<RichText>) -> Response {
        self.add(Label::new(text))
    }
    pub fn monospace(&mut self, text: impl Into<RichText>) -> Response {
        self.label(text.into().font(default_font(self, TextStyle::Monospace)))
    }
    pub fn button(&mut self, text: impl Into<RichText>) -> Response {
        self.add(Button::new(text))
    }
    pub fn selectable_label(&mut self, selected: bool, text: impl Into<RichText>) -> Response {
        self.add(Button::selectable(selected, text).truncate())
    }
    pub fn selectable_value<T: PartialEq>(
        &mut self,
        value: &mut T,
        candidate: T,
        text: impl Into<RichText>,
    ) -> Response {
        let mut response = self.selectable_label(*value == candidate, text);
        if response.clicked() && *value != candidate {
            *value = candidate;
            response.mark_changed();
        }
        response
    }
    pub fn link(&mut self, label: impl Into<RichText>) -> Response {
        let text = label.into().color(self.visuals().hyperlink_color);
        self.add(Label::new(text).sense(Sense::click()))
            .on_hover_cursor(CursorIcon::PointingHand)
    }
    pub fn hyperlink_to(&mut self, label: impl Into<RichText>, url: impl AsRef<str>) -> Response {
        let response = self.link(label);
        if response.clicked() {
            self.ctx().open_url(url.as_ref());
        }
        response
    }
    pub fn checkbox(&mut self, value: &mut bool, label: impl Into<RichText>) -> Response {
        let label = label.into();
        let (font, ink) = label.resolve(self, TextStyle::Body);
        let text = galley(self, label.text, font, ink, width(self) - 25., true);
        let desired = vec2(
            text.size().x + 25.,
            text.size().y.max(self.spacing().interact_size.y),
        );
        let (rect, mut resp) = self.allocate_exact_size(size(self, desired), Sense::click());
        if resp.clicked() {
            *value = !*value;
            resp.mark_changed();
        }
        resp.widget_info(|| {
            WidgetInfo::selected(WidgetType::Checkbox, resp.enabled(), *value, text.text())
        });
        let p = self.painter();
        // Leaves room for the focus ring, which a scroll area would clip.
        let center = rect.left_center() + vec2(10., 0.);
        let v = self.visuals();
        let state = if resp.hovered() {
            &v.widgets.hovered
        } else {
            &v.widgets.inactive
        };
        let mark = Rect::from_center_size(center, Vec2::splat(16.));
        let radius = state.corner_radius;
        if *value {
            p.rect_filled(mark, radius, v.hyperlink_color);
            let stroke = Stroke::new(
                1.8,
                if v.dark_mode {
                    Color32::BLACK
                } else {
                    Color32::WHITE
                },
            );
            let tip = center + vec2(-1., 3.);
            p.line_segment([center + vec2(-4., 0.), tip], stroke);
            p.line_segment([tip, center + vec2(4., -3.)], stroke);
        } else {
            let outline = if state.bg_stroke.width > 0. {
                state.bg_stroke
            } else {
                Stroke::new(1., v.widgets.noninteractive.fg_stroke.color)
            };
            p.rect_filled(mark, radius, state.bg_fill);
            p.rect_stroke(mark, radius, outline, StrokeKind::Inside);
        }
        if resp.has_focus() {
            p.rect_stroke(
                mark.expand(2.),
                radius,
                Stroke::new(1., v.hyperlink_color),
                StrokeKind::Inside,
            );
        }
        paint_line(
            p,
            Rect::from_min_max(rect.min + vec2(25., 0.), rect.max),
            text,
            ink,
            Align::Min,
        );
        resp.on_hover_cursor(CursorIcon::PointingHand)
    }
    pub fn separator(&mut self) -> Response {
        let horizontal = self.is_horizontal();
        let desired = if horizontal {
            vec2(4., self.spacing().interact_size.y)
        } else {
            vec2(self.available_width(), 4.)
        };
        let (rect, response) = self.allocate_exact_size(desired, Sense::hover());
        self.painter().line_segment(
            if horizontal {
                [rect.center_top(), rect.center_bottom()]
            } else {
                [rect.left_center(), rect.right_center()]
            },
            Stroke::new(1., self.visuals().widgets.inactive.bg_fill),
        );
        response
    }
    pub fn spinner(&mut self) -> Response {
        self.add(Spinner::new())
    }
}

pub struct Spinner(f32);
impl Spinner {
    pub fn new() -> Self {
        Self(20.)
    }
    pub fn size(self, size: f32) -> Self {
        Self(size)
    }
}
impl Widget for Spinner {
    fn ui(self, ui: &mut Ui) -> Response {
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(self.0), Sense::hover());
        let phase = (ui.ctx().frame_nr() % 12) as f32;
        let p = ui.painter();
        for i in 0..12 {
            let angle = (phase + i as f32) * std::f32::consts::TAU / 12.;
            let color = ui
                .visuals()
                .hyperlink_color
                .gamma_multiply((i + 1) as f32 / 12.);
            p.circle_filled(
                rect.center() + vec2(angle.cos(), angle.sin()) * self.0 * 0.4,
                self.0 * 0.08,
                color,
            );
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(66));
        response
    }
}

pub struct ProgressBar {
    value: f32,
    height: f32,
    fill: Option<Color32>,
}
impl ProgressBar {
    pub fn new(value: f32) -> Self {
        Self {
            value: value.clamp(0., 1.),
            height: 8.,
            fill: None,
        }
    }
    pub fn desired_height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }
    pub fn fill(mut self, fill: Color32) -> Self {
        self.fill = Some(fill);
        self
    }
}
impl Widget for ProgressBar {
    fn ui(self, ui: &mut Ui) -> Response {
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), self.height), Sense::hover());
        let p = ui.painter();
        let radius = (self.height * 0.5) as u8;
        p.rect_filled(rect, radius, ui.visuals().widgets.inactive.bg_fill);
        if self.value > 0. {
            let mut filled = rect;
            filled.set_width(rect.width() * self.value);
            p.rect_filled(
                filled,
                radius,
                self.fill.unwrap_or(ui.visuals().hyperlink_color),
            );
        }
        response
    }
}

pub struct Image<'a> {
    handle: &'a TextureHandle,
    uv: Rect,
    radius: CornerRadius,
}
impl<'a> Image<'a> {
    pub fn new(handle: &'a TextureHandle) -> Self {
        Self {
            handle,
            uv: Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            radius: 0.into(),
        }
    }
    pub fn uv(mut self, uv: Rect) -> Self {
        self.uv = uv;
        self
    }
    pub fn corner_radius(mut self, radius: impl Into<CornerRadius>) -> Self {
        self.radius = radius.into();
        self
    }
    pub fn paint_at(self, ui: &Ui, rect: Rect) {
        ui.painter()
            .rounded_image(self.handle.id(), rect, self.uv, Color32::WHITE, self.radius);
    }
}
