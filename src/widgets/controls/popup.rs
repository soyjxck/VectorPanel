use super::*;
use std::hash::Hash;

pub(super) const POPUP: i32 = 200;

#[derive(Clone, Copy)]
struct Open {
    anchor: Rect,
    bounds: Rect,
    frame: u64,
}

// Combo boxes and right-click menus share the same clipped screen layer.
// Turn stale anchors into a closed menu if the owning view disappeared.
fn popup<R>(
    ctx: &Context,
    id: Id,
    owner: Id,
    trigger: Option<Rect>,
    width: f32,
    render: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let id = id.with("menu-state");
    let frame = ctx.frame_nr();
    let prior = ctx
        .data(|d| d.get_temp::<Open>(id))
        .filter(|p| p.frame.saturating_add(1) >= frame);
    let (anchor, h) = if let Some(anchor) = trigger {
        (anchor, 320.)
    } else {
        let prior = prior?;
        let close = ctx.input(|i| {
            i.key_pressed(Key::Escape)
                || i.pointer.any_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_none_or(|pos| !prior.bounds.contains(pos))
        });
        if close || ctx.blocked(POPUP) {
            if close {
                ctx.return_focus(owner);
            }
            ctx.data_mut(|d| d.remove::<Open>(id));
            ctx.request_repaint();
            return None;
        }
        (prior.anchor, prior.bounds.height())
    };
    let screen = ctx.content_rect().shrink(5.);
    let width = width.min(screen.width()).max(1.);
    let x = anchor.left().max(screen.left()).min(screen.right() - width);
    let above = anchor.top() - screen.top() - 4.;
    let below = screen.bottom() - anchor.bottom() - 4.;
    let on_top = below < h.min(320.) && above > below;
    let height = (if on_top { above } else { below }).clamp(1., 320.);
    let y = if on_top {
        anchor.top() - 4. - height.min(h)
    } else {
        anchor.bottom() + 4.
    };
    let bounds = Rect::from_min_size(pos2(x, y), vec2(width, height)).intersect(screen);
    ctx.block_below(POPUP);
    let mut panel = Ui::popup(ctx, id, bounds, POPUP);
    let v = panel.visuals();
    let body = Frame::new()
        .inner_margin(6)
        .corner_radius(12)
        .fill(v.window_fill)
        .stroke(v.window_stroke);
    let result = body
        .show(&mut panel, |ui| {
            ui.spacing_mut().item_spacing.y = 3.;
            ScrollArea::vertical()
                .max_height((height - 12.).max(1.))
                .auto_shrink([false, true])
                .id_salt(id)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    render(ui)
                })
                .inner
        })
        .inner;
    if panel.is_closed() {
        ctx.return_focus(owner);
        ctx.data_mut(|d| d.remove::<Open>(id));
        ctx.request_repaint();
    } else {
        let bounds = panel.min_rect().intersect(bounds);
        if prior.is_none_or(|p| p.bounds != bounds) {
            ctx.request_repaint();
        }
        ctx.data_mut(|d| {
            d.insert_temp(
                id,
                Open {
                    anchor,
                    bounds,
                    frame,
                },
            )
        });
    }
    Some(result)
}

pub struct ComboBox {
    id: Id,
    label: RichText,
    width: Option<f32>,
    truncate: bool,
    material: Glass,
}
impl ComboBox {
    pub fn from_id_salt(id: impl Hash) -> Self {
        Self {
            id: Id::new(id),
            label: RichText::default(),
            width: None,
            truncate: false,
            material: Glass::Button,
        }
    }
    /// Reserve backdrop sampling for prominent selectors outside dense lists.
    pub fn refractive(mut self) -> Self {
        self.material = Glass::Control;
        self
    }
    pub fn truncate(mut self) -> Self {
        self.truncate = true;
        self
    }
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }
    pub fn selected_text(mut self, label: impl Into<RichText>) -> Self {
        self.label = label.into();
        self
    }
    pub fn show_ui<R>(
        self,
        ui: &mut Ui,
        render: impl FnOnce(&mut Ui) -> R,
    ) -> InnerResponse<Option<R>> {
        let id = ui.make_persistent_id(self.id);
        let (font, ink) = self.label.resolve(ui, TextStyle::Button);
        let mut w = self.width.unwrap_or(ui.spacing().combo_width);
        let label = self.label.text;
        if !self.truncate {
            let measured = ui
                .painter()
                .layout_no_wrap(label.clone(), font.clone(), ink)
                .size()
                .x;
            w = w.max(measured + 42.);
        }
        let desired = size(ui, vec2(w, ui.spacing().interact_size.y));
        let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
        let trigger = resp.clicked().then_some(rect);
        let inner = if ui.is_enabled() && ui.is_rect_visible(rect) {
            popup(
                ui.ctx(),
                id,
                resp.id,
                trigger,
                rect.width().max(205.),
                render,
            )
        } else {
            None
        };
        let state = if inner.is_some() {
            &ui.visuals().widgets.open
        } else if resp.hovered() {
            &ui.visuals().widgets.hovered
        } else {
            &ui.visuals().widgets.inactive
        };
        let paint = ui.painter();
        if ui.visuals().liquid_glass {
            let active = inner.is_some() || (resp.hovered() && ui.ctx().active(resp.id));
            glass_control(ui, &resp, state.corner_radius, self.material, active);
        } else {
            paint.rect_filled(rect, state.corner_radius, state.weak_bg_fill);
        }
        focus_ring(ui, &resp, state.corner_radius);
        let text_rect = Rect::from_min_max(rect.min + vec2(12., 0.), rect.max - vec2(30., 0.));
        let text = galley(ui, label, font, ink, text_rect.width(), false);
        paint_line(paint, text_rect, text, ink, Align::Min);
        let tip = rect.right_center() - vec2(17., 0.);
        let direction = if inner.is_some() { -1. } else { 1. };
        for x in [-4., 4.] {
            paint.line_segment(
                [
                    tip + vec2(x, -direction * 2.),
                    tip + vec2(0., direction * 2.),
                ],
                Stroke::new(1.5, ink),
            );
        }
        InnerResponse {
            inner,
            response: resp.on_hover_cursor(CursorIcon::PointingHand),
        }
    }
}

impl Response {
    pub fn context_menu<R>(&self, render: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let trigger = self.secondary_clicked().then(|| {
            let position = self.interact_pointer_pos().unwrap_or(self.rect.center());
            Rect::from_min_size(position, Vec2::ZERO)
        });
        popup(&self.ctx, self.id, self.id, trigger, 248., render)
    }
}

pub struct CollapsingHeader {
    text: RichText,
    id: Id,
    open: bool,
}
impl CollapsingHeader {
    pub fn new(label: impl Into<RichText>) -> Self {
        let text = label.into();
        Self {
            id: Id::new(&text.text),
            text,
            open: false,
        }
    }
    pub fn id_salt(mut self, id: impl Hash) -> Self {
        self.id = Id::new(id);
        self
    }
    pub fn default_open(mut self, value: bool) -> Self {
        self.open = value;
        self
    }
    pub fn show<R>(
        self,
        ui: &mut Ui,
        render: impl FnOnce(&mut Ui) -> R,
    ) -> InnerResponse<Option<R>> {
        let id = ui.make_persistent_id(self.id.with("collapsing"));
        let mut expanded = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(self.open);
        let mut label = self.text;
        label
            .text
            .insert_str(0, if expanded { "▾  " } else { "▸  " });
        let response = ui.add(Button::new(label).frame(false));
        if response.clicked() {
            expanded = !expanded;
            ui.data_mut(|d| d.insert_temp(id, expanded));
            ui.ctx().request_repaint();
        }
        let inner = expanded.then(|| ui.push_id(id, render).inner);
        InnerResponse { inner, response }
    }
}

impl Ui {
    pub fn collapsing<R>(
        &mut self,
        label: impl Into<RichText>,
        render: impl FnOnce(&mut Ui) -> R,
    ) -> InnerResponse<Option<R>> {
        CollapsingHeader::new(label).show(self, render)
    }
    pub fn color_edit_button_srgb(&mut self, rgb: &mut [u8; 3]) -> Response {
        let (rect, mut resp) = self.allocate_exact_size(vec2(40., 28.), Sense::click());
        let original = *rgb;
        let [r, g, b] = *rgb;
        self.painter()
            .rect_filled(rect, 8, Color32::from_rgb(r, g, b));
        self.painter().rect_stroke(
            rect,
            8,
            Stroke::new(1., self.visuals().widgets.inactive.bg_fill),
            StrokeKind::Inside,
        );
        focus_ring(self, &resp, 8);
        if self.is_enabled() && self.is_rect_visible(rect) {
            popup(
                self.ctx(),
                resp.id,
                resp.id,
                resp.clicked().then_some(rect),
                258.,
                |ui| {
                    ui.label(format!("#{r:02X}{g:02X}{b:02X}"));
                    for (name, channel) in ["R", "G", "B"].into_iter().zip(rgb.iter_mut()) {
                        ui.horizontal(|ui| {
                            ui.label(name);
                            ui.spacing_mut().slider_width = 130.;
                            ui.add(Slider::new(channel, 0..=255));
                        });
                    }
                },
            );
        }
        if *rgb != original {
            resp.mark_changed();
        }
        resp.on_hover_cursor(CursorIcon::PointingHand)
    }
}
