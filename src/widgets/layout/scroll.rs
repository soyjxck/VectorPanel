use super::*;
use std::ops::Range;

#[derive(Clone, Copy, Default)]
struct ScrollState {
    offset: f32,
    overflow: bool,
}

#[derive(Clone, Copy)]
struct Reveal {
    rect: Rect,
    align: Option<Align>,
    // Also scroll the areas around the nearest one.
    nested: bool,
}

fn current_scroll() -> Id {
    Id::new("active-vertical-scroll")
}

impl Response {
    pub fn scroll_to_me(&self, align: Option<Align>) {
        self.reveal(align, false)
    }
    pub(super) fn scroll_to_focus(&self) {
        self.reveal(None, true)
    }
    fn reveal(&self, align: Option<Align>, nested: bool) {
        self.ctx.data_mut(|d| {
            if let Some(id) = d.get_temp::<Id>(current_scroll()) {
                d.insert_temp(
                    id,
                    Reveal {
                        rect: self.rect,
                        align,
                        nested,
                    },
                );
            }
        });
    }
}

/// A vertical viewport. Input is consumed inside-out, so a scrollable list
/// inside another card can finish scrolling before the containing page moves.
pub struct ScrollArea {
    salt: Option<Id>,
    height: f32,
    shrink: [bool; 2],
    offset: Option<f32>,
}

impl ScrollArea {
    pub fn vertical() -> Self {
        Self {
            salt: None,
            height: f32::INFINITY,
            shrink: [true, true],
            offset: None,
        }
    }
    pub fn id_salt(mut self, salt: impl Hash) -> Self {
        self.salt = Some(Id::new(salt));
        self
    }
    pub fn auto_shrink(mut self, shrink: [bool; 2]) -> Self {
        self.shrink = shrink;
        self
    }
    pub fn max_height(mut self, height: f32) -> Self {
        self.height = height.max(0.);
        self
    }
    pub fn vertical_scroll_offset(mut self, offset: f32) -> Self {
        self.offset = Some(offset.max(0.));
        self
    }

    pub fn show<R>(self, ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
        self.viewport(ui, |body, _, _| {
            let inner = f(body);
            (inner, body.min_rect().size())
        })
    }

    pub fn show_rows<R>(
        self,
        ui: &mut Ui,
        height: f32,
        rows: usize,
        f: impl FnOnce(&mut Ui, Range<usize>) -> R,
    ) -> InnerResponse<R> {
        self.viewport(ui, |body, offset, visible| {
            let spacing = body.spacing().item_spacing.y;
            let stride = (height + spacing).max(1.);
            let start = ((offset / stride).floor() as usize).min(rows);
            let end = (((offset + visible) / stride).ceil() as usize).min(rows);
            // Lay out one more row on each side for Tab to move to.
            let (start, end) = if body.ctx.any_focus() {
                (start.saturating_sub(1), (end + 1).min(rows))
            } else {
                (start, end)
            };
            body.cursor.y += start as f32 * stride;
            // The row IDs are tied to the list, not the first visible slot.
            body.auto = start;
            let inner = f(body, start..end);
            (
                inner,
                vec2(body.used.width(), (rows as f32 * stride - spacing).max(0.)),
            )
        })
    }

    fn viewport<R>(
        self,
        ui: &mut Ui,
        f: impl FnOnce(&mut Ui, f32, f32) -> (R, Vec2),
    ) -> InnerResponse<R> {
        let auto = ui.take_id();
        let id = self.salt.map_or(auto, |salt| ui.id.with(salt));
        let state = ui
            .data(|d| d.get_temp::<ScrollState>(id))
            .unwrap_or_default();
        let previous = self.offset.unwrap_or(state.offset);
        let room = ui.cursor();
        // Inside a scrolling page, bounded lists keep their own natural
        // height even when appended below the outer viewport's lower edge.
        let height = if ui.in_scroll && self.height.is_finite() {
            self.height
        } else {
            room.height().min(self.height)
        };
        let bar = if state.overflow {
            ui.spacing().scroll.floating_allocated_width.max(7.)
        } else {
            0.
        };
        let view = Rect::from_min_size(room.min, vec2((room.width() - bar).max(0.), height));
        let mut body = ui.child(
            id,
            view.translate(vec2(0., -previous)),
            Layout::top_down(Align::Min),
        );
        body.in_scroll = true;
        body.clip = ui.clip.intersect(view);
        body.painter = ui.painter_at(body.clip);
        let ancestor = ui.data_mut(|d| {
            let ancestor = d.get_temp::<Id>(current_scroll());
            d.insert_temp(current_scroll(), id);
            ancestor
        });
        let (inner, content) = f(&mut body, previous, height);
        let reveal = ui.data_mut(|d| {
            if let Some(parent) = ancestor {
                d.insert_temp(current_scroll(), parent);
            } else {
                d.remove::<Id>(current_scroll());
            }
            let request = d.get_temp::<Reveal>(id);
            d.remove::<Reveal>(id);
            request
        });

        let width = if self.shrink[0] {
            (content.x + bar).min(room.width())
        } else {
            room.width()
        };
        let height = if self.shrink[1] {
            content.y.min(height)
        } else {
            height
        };
        let viewport = Rect::from_min_size(room.min, vec2(width, height));
        let range = (content.y - height).max(0.);
        let overflow = range > 0.25;
        let mut offset = previous;
        if let Some(Reveal { rect, align, .. }) = reveal {
            offset += match align {
                Some(Align::Center) => rect.center().y - viewport.center().y,
                Some(Align::Min) => rect.top() - viewport.top(),
                Some(Align::Max) => rect.bottom() - viewport.bottom(),
                None if rect.top() < viewport.top() => rect.top() - viewport.top(),
                None if rect.bottom() > viewport.bottom() => {
                    (rect.bottom() - viewport.bottom()).min(rect.top() - viewport.top())
                }
                None => 0.,
            }
        }
        if overflow && viewport.is_positive() {
            if ui.is_enabled() && !ui.ctx.blocked(ui.layer) {
                let area = ui.clip.intersect(viewport);
                ui.ctx.input_mut(|i| {
                    if i.pointer.hover_pos().is_some_and(|p| area.contains(p)) {
                        let before = offset.clamp(0., range);
                        offset = (before - i.smooth_scroll_delta.y).clamp(0., range);
                        i.smooth_scroll_delta.y += offset - before;
                    }
                });
            }
            if state.overflow {
                let rail = Rect::from_min_max(
                    viewport.right_top() - vec2(bar, 0.),
                    viewport.right_bottom(),
                );
                let thumb_height = (height * height / content.y).max(20.).min(height);
                let travel = height - thumb_height;
                let bar_id = id.with("scrollbar");
                let response = ui.interact(rail, bar_id, Sense::drag());
                // Preserve where the user grabbed the thumb. A track press
                // outside it instead centres the thumb under the pointer.
                let top = rail.top() + travel * (offset / range).clamp(0., 1.);
                if response.drag_started()
                    && let Some(pos) = response.interact_pointer_pos()
                {
                    let local = pos.y - top;
                    let grab = if (0.0..=thumb_height).contains(&local) {
                        local
                    } else {
                        thumb_height * 0.5
                    };
                    ui.data_mut(|d| d.insert_temp(bar_id, grab));
                }
                if travel > 0.
                    && (response.dragged() || response.drag_stopped())
                    && let Some(pos) = response.interact_pointer_pos()
                {
                    let grab = ui
                        .data(|d| d.get_temp::<f32>(bar_id))
                        .unwrap_or(thumb_height * 0.5);
                    offset = (pos.y - rail.top() - grab) / travel * range;
                }
                let w = ui.spacing().scroll.floating_width.max(3.).min(bar);
                let thumb = Rect::from_center_size(
                    rail.center_top()
                        + vec2(
                            0.,
                            thumb_height * 0.5 + travel * (offset / range).clamp(0., 1.),
                        ),
                    vec2(w, thumb_height),
                );
                let alpha = if response.dragged() || response.hovered() {
                    0.78
                } else {
                    0.34
                };
                ui.painter.rect_filled(
                    thumb,
                    3,
                    ui.visuals().weak_text_color().gamma_multiply(alpha),
                );
            }
        }
        offset = offset.clamp(0., range);
        if let Some(reveal) = reveal.filter(|r| r.nested && ui.in_scroll)
            && let Some(parent) = ancestor
        {
            let rect = reveal.rect.translate(vec2(0., previous - offset));
            ui.data_mut(|d| d.insert_temp(parent, Reveal { rect, ..reveal }));
        }
        if offset != previous || overflow != state.overflow {
            ui.ctx.request_repaint();
        }
        ui.data_mut(|d| d.insert_temp(id, ScrollState { offset, overflow }));
        ui.finish(id, viewport, inner)
    }
}
