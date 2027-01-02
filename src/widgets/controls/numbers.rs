use super::*;
use emath::Numeric;
use std::ops::RangeInclusive;

#[derive(Clone, Copy, Default)]
pub enum SliderClamping {
    #[default]
    Always,
    Edits,
}

/// Centralise formatting and range checks so clicking the track, dragging the
/// number, typing a value and using the keyboard all produce the same value.
pub struct DragValue<'a, T> {
    value: &'a mut T,
    min: f64,
    max: f64,
    speed: f64,
    step: Option<f64>,
    decimals: usize,
    fixed: bool,
    clamp_old: bool,
    prefix: String,
    suffix: String,
}

fn number_text(value: f64, decimals: usize, fixed: bool) -> String {
    let s = format!("{value:.decimals$}");
    if fixed || decimals == 0 {
        s
    } else {
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

#[derive(Clone)]
struct Draft {
    text: String,
    frame: u64,
}

impl<'a, T: Numeric> DragValue<'a, T> {
    pub fn new(value: &'a mut T) -> Self {
        Self {
            value,
            min: T::MIN.to_f64(),
            max: T::MAX.to_f64(),
            speed: if T::INTEGRAL { 1. } else { 0.1 },
            step: None,
            decimals: if T::INTEGRAL { 0 } else { 2 },
            fixed: false,
            clamp_old: true,
            prefix: String::new(),
            suffix: String::new(),
        }
    }
    pub fn range(mut self, range: RangeInclusive<T>) -> Self {
        self.min = range.start().to_f64();
        self.max = range.end().to_f64();
        self
    }
    pub fn suffix(mut self, s: impl Into<String>) -> Self {
        self.suffix = s.into();
        self
    }
    pub fn prefix(mut self, s: impl Into<String>) -> Self {
        self.prefix = s.into();
        self
    }
    pub fn speed(mut self, speed: f64) -> Self {
        self.speed = speed;
        self
    }
    pub fn max_decimals(mut self, n: usize) -> Self {
        self.decimals = n.min(12);
        self
    }
    pub fn clamp_existing_to_range(mut self, clamp: bool) -> Self {
        self.clamp_old = clamp;
        self
    }

    /// Accepts the field's own unit and a decimal comma. In a whole-number
    /// field a comma could be a thousands separator, so it is left alone.
    fn parse(&self, text: &str) -> Option<f64> {
        let text = text.trim();
        let text = text.strip_prefix(self.prefix.trim()).unwrap_or(text);
        let text = text.strip_suffix(self.suffix.trim()).unwrap_or(text).trim();
        if self.decimals > 0 && !text.contains('.') && text.matches(',').count() == 1 {
            text.replace(',', ".").parse().ok()
        } else {
            text.parse().ok()
        }
    }
    fn set(&mut self, mut next: f64) {
        if !next.is_finite() {
            return;
        }
        if let Some(step) = self.step {
            next = self.min + ((next - self.min) / step).round() * step;
        }
        let power = 10_f64.powi(self.decimals as i32);
        let rounded = (next * power).round() / power;
        *self.value = T::from_f64(rounded.clamp(self.min.min(self.max), self.min.max(self.max)));
    }
    fn adjust(&mut self, ui: &Ui, response: &Response) {
        if !response.enabled() || ui.ctx().blocked(ui.layer()) {
            return;
        }
        let current = self.value.to_f64();
        if self.clamp_old && !(self.min.min(self.max)..=self.min.max(self.max)).contains(&current) {
            self.set(current);
        }
        if response.has_focus() {
            let change = ui.ctx().input(|i| {
                i32::from(i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::ArrowUp))
                    - i32::from(i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::ArrowDown))
            });
            if change != 0 {
                self.set(current + self.speed * f64::from(change));
            }
        }
    }
    fn editable(&mut self, ui: &Ui, resp: &mut Response) {
        let frame = ui.ctx().frame_nr();
        let key = resp.id.with("number-draft");
        let mut draft = ui
            .data(|d| d.get_temp::<Draft>(key))
            .filter(|d| frame <= d.frame.saturating_add(1));
        let begin = draft.is_none()
            && (resp.clicked()
                || (resp.has_focus() && ui.ctx().input(|i| i.key_pressed(Key::Enter))));
        if begin {
            draft = Some(Draft {
                text: number_text(self.value.to_f64(), self.decimals, self.fixed),
                frame,
            });
            resp.request_focus();
        }
        if let Some(mut draft) = draft {
            let escape = ui.ctx().input(|i| i.key_pressed(Key::Escape));
            let mut field = resp.clone();
            if field.has_focus() && field.enabled() {
                TextEdit::singleline(&mut draft.text)
                    .char_limit(40)
                    .margin(Margin::symmetric(5, 2))
                    .draw(ui, &mut field, begin);
            }
            if field.has_focus() && field.enabled() {
                draft.frame = frame;
                ui.data_mut(|d| d.insert_temp(key, draft));
                return;
            }
            ui.data_mut(|d| d.remove::<Draft>(key));
            if !escape
                && field.enabled()
                && let Some(v) = self.parse(&draft.text)
            {
                self.set(v);
            }
            ui.ctx().request_repaint();
        } else {
            self.adjust(ui, resp);
            if resp.dragged() {
                let delta = resp.drag_delta();
                let speed = if ui.ctx().input(|i| i.modifiers.shift) {
                    self.speed * 0.1
                } else {
                    self.speed
                };
                let key = resp.id.with("drag-total");
                let mut total = if resp.drag_started() {
                    None
                } else {
                    ui.data(|d| d.get_temp::<f64>(key))
                }
                .unwrap_or_else(|| self.value.to_f64());
                total = (total + f64::from(delta.x - delta.y) * speed)
                    .clamp(self.min.min(self.max), self.min.max(self.max));
                ui.data_mut(|d| d.insert_temp(key, total));
                self.set(total);
            }
        }
        let rect = resp.rect;
        let v = ui.visuals();
        let fill = if resp.hovered() {
            v.widgets.hovered.weak_bg_fill
        } else {
            v.extreme_bg_color
        };
        let p = ui.painter();
        p.rect_filled(rect, 9, fill);
        focus_ring(ui, resp, 9);
        let digits = number_text(self.value.to_f64(), self.decimals, self.fixed);
        let value = format!("{}{}{}", self.prefix, digits, self.suffix);
        let font = default_font(ui, TextStyle::Button);
        let ink = text_color(ui);
        let text = galley(ui, value, font, ink, rect.width() - 6., false);
        paint_line(p, rect, text, ink, Align::Center);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
    }
}
impl<T: Numeric> Widget for DragValue<'_, T> {
    fn ui(mut self, ui: &mut Ui) -> Response {
        let original = *self.value;
        let desired = size(ui, vec2(86., ui.spacing().interact_size.y));
        let (_, mut resp) = ui.allocate_exact_size(desired, Sense::click_and_drag());
        self.editable(ui, &mut resp);
        if original != *self.value {
            resp.mark_changed();
        }
        resp
    }
}

pub struct Slider<'a, T> {
    number: DragValue<'a, T>,
    show_value: bool,
    snap: bool,
}
impl<'a, T: Numeric> Slider<'a, T> {
    pub fn new(value: &'a mut T, range: RangeInclusive<T>) -> Self {
        Self {
            number: DragValue::new(value).range(range),
            show_value: true,
            snap: true,
        }
    }
    pub fn suffix(mut self, s: impl Into<String>) -> Self {
        self.number.suffix = s.into();
        self
    }
    pub fn show_value(mut self, show: bool) -> Self {
        self.show_value = show;
        self
    }
    pub fn clamping(mut self, mode: SliderClamping) -> Self {
        self.number.clamp_old = matches!(mode, SliderClamping::Always);
        self
    }
    pub fn fixed_decimals(mut self, n: usize) -> Self {
        self.number.fixed = true;
        self.max_decimals(n)
    }
    pub fn max_decimals(mut self, n: usize) -> Self {
        self.number.decimals = n.min(12);
        self
    }
    pub fn step_by(mut self, n: f64) -> Self {
        if n.is_finite() && n > 0. {
            self.number.step = Some(n);
            self.number.speed = n;
        }
        self
    }
    pub fn smart_aim(mut self, snap: bool) -> Self {
        self.snap = snap;
        self
    }
}
impl<T: Numeric> Widget for Slider<'_, T> {
    fn ui(mut self, ui: &mut Ui) -> Response {
        let n = &mut self.number;
        let original = *n.value;
        let spacing = ui.spacing();
        let field = if self.show_value {
            76. + spacing.item_spacing.x
        } else {
            0.
        };
        let desired = size(
            ui,
            vec2(spacing.slider_width + field, spacing.interact_size.y),
        );
        let (rect, whole) = ui.allocate_exact_size(desired, Sense::hover());
        let mut bar = rect;
        let field = field.min(rect.width() * 0.65);
        bar.max.x -= field;
        let mut resp = ui
            .interact(bar, whole.id.with("track"), Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::PointingHand);
        let travel = bar
            .x_range()
            .shrink((bar.height() * 0.4).min(bar.width() * 0.4));
        let span = (travel.max - travel.min).max(1.);
        n.adjust(ui, &resp);
        if (resp.is_pointer_button_down_on()
            || resp.clicked()
            || resp.dragged()
            || resp.drag_stopped())
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let t = f64::from(((pos.x - travel.min) / span).clamp(0., 1.));
            let value = n.min + (n.max - n.min) * t;
            if self.snap || T::INTEGRAL || n.step.is_some() {
                n.set(value);
            } else {
                *n.value = T::from_f64(value);
            }
        }
        if self.show_value {
            let mut slot = rect;
            slot.min.x = bar.max.x + ui.spacing().item_spacing.x.min(field * 0.2);
            let mut edit = ui.interact(slot, whole.id.with("value"), Sense::click_and_drag());
            n.editable(ui, &mut edit);
        }
        let v = ui.visuals();
        let frac = if n.min == n.max {
            0.
        } else {
            ((n.value.to_f64() - n.min) / (n.max - n.min)).clamp(0., 1.) as f32
        };
        let center = pos2(travel.min + span * frac, bar.center().y);
        let rail = Rect::from_center_size(
            bar.center(),
            vec2(bar.width(), ui.spacing().slider_rail_height),
        );
        let p = ui.painter();
        p.rect_filled(rail, 3, v.widgets.inactive.bg_fill);
        p.rect_filled(
            Rect::from_min_max(rail.min, pos2(center.x, rail.max.y)),
            3,
            v.hyperlink_color,
        );
        let hot = resp.hovered() || resp.has_focus() || resp.dragged();
        p.circle(
            center,
            if hot { 10. } else { 9. },
            v.hyperlink_color,
            Stroke::new(2., v.window_fill),
        );
        if original != *n.value {
            resp.mark_changed();
        }
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_edits_respect_precision_boundaries_and_signed_ranges() {
        let mut v = -3_i32;
        let mut n = DragValue::new(&mut v).range(-32..=32);
        n.set(-8.6);
        assert_eq!(*n.value, -9);
        n.set(50.);
        assert_eq!(*n.value, 32);
        n.set(f64::NAN);
        assert_eq!(*n.value, 32);
        let mut seconds = 0_f64;
        let mut slider = Slider::new(&mut seconds, 0.0..=1.0)
            .step_by(0.001)
            .fixed_decimals(3);
        slider.number.set(0.1237);
        assert_eq!(seconds, 0.124);
        assert_eq!(number_text(250., 0, false), "250");
        assert_eq!(number_text(0.12, 3, true), "0.120");
        assert_eq!(number_text(-7.1, 2, false), "-7.1");
    }

    #[test]
    fn typed_numbers_may_have_their_unit_and_a_decimal_comma() {
        let mut v = 0_f64;
        let n = DragValue::new(&mut v).prefix("× ").suffix(" %");
        for text in ["12,5", "12.5", " 12,5% ", "12.5 %", "×12,5"] {
            assert_eq!(n.parse(text), Some(12.5), "{text}");
        }
        for text in ["", "%", "1,2,3", "1,234.5", "5 px"] {
            assert_eq!(n.parse(text), None, "{text}");
        }
        let mut v = 0_i32;
        let n = DragValue::new(&mut v).suffix(" px");
        assert_eq!(n.parse("1920px"), Some(1920.));
        assert_eq!(n.parse("1,920"), None);
    }
}
