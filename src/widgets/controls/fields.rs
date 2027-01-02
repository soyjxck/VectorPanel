use super::*;
use std::ops::Range;

/// UTF-8 byte positions match GPUI's text layout. The shared UI state contains
/// only the selection and scroll offset, never a second copy of the edited text.
#[derive(Clone, Copy, Default)]
struct Cursor {
    anchor: usize,
    end: usize,
    scroll: Vec2,
}

impl Cursor {
    fn clamp(&mut self, s: &str) {
        self.anchor = s.floor_char_boundary(self.anchor.min(s.len()));
        self.end = s.floor_char_boundary(self.end.min(s.len()));
    }

    fn selection(self) -> Range<usize> {
        self.end.min(self.anchor)..self.end.max(self.anchor)
    }
    fn seek(&mut self, pos: usize, extend: bool) {
        self.end = pos;
        if !extend {
            self.anchor = pos;
        }
    }
    fn insert(&mut self, text: &mut String, inserted: &str, limit: usize, multiline: bool) -> bool {
        let range = self.selection();
        let retained = text[..range.start].chars().count() + text[range.end..].chars().count();
        let clean: String = inserted
            .chars()
            .filter(|&c| !c.is_control() || (multiline && c == '\n'))
            .take(limit.saturating_sub(retained))
            .collect();
        if (!inserted.is_empty() && clean.is_empty()) || text[range.clone()] == clean {
            return false;
        }
        text.replace_range(range.clone(), &clean);
        self.seek(range.start + clean.len(), false);
        true
    }
}

pub struct TextEdit<'a> {
    value: &'a mut String,
    width: f32,
    rows: usize,
    hint: RichText,
    margin: Margin,
    align: Align,
    frame: bool,
    multiline: bool,
    password: bool,
    limit: usize,
}

impl<'a> TextEdit<'a> {
    pub fn singleline(value: &'a mut String) -> Self {
        Self {
            value,
            width: 220.,
            rows: 1,
            hint: RichText::default(),
            margin: Margin::symmetric(10, 5),
            align: Align::Center,
            frame: true,
            multiline: false,
            password: false,
            limit: usize::MAX,
        }
    }
    pub fn multiline(value: &'a mut String) -> Self {
        Self {
            rows: 3,
            align: Align::Min,
            multiline: true,
            ..Self::singleline(value)
        }
    }
    pub fn hint_text(mut self, hint: impl Into<RichText>) -> Self {
        self.hint = hint.into();
        self
    }
    pub fn desired_width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
    pub fn desired_rows(mut self, rows: usize) -> Self {
        self.rows = rows.max(1);
        self
    }
    pub fn char_limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }
    pub fn frame(mut self, frame: bool) -> Self {
        self.frame = frame;
        self
    }
    pub fn margin(mut self, margin: Margin) -> Self {
        self.margin = margin;
        self
    }
    pub fn vertical_align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }
    pub fn password(mut self, enabled: bool) -> Self {
        self.password = enabled;
        self
    }

    fn display_index(&self, byte: usize) -> usize {
        if self.password {
            self.value[..byte].chars().count() * '•'.len_utf8()
        } else {
            byte
        }
    }
    fn source_index(&self, byte: usize) -> usize {
        if self.password {
            self.value
                .char_indices()
                .nth(byte / '•'.len_utf8())
                .map_or(self.value.len(), |i| i.0)
        } else {
            self.value.floor_char_boundary(byte.min(self.value.len()))
        }
    }
    fn layout(&self, ui: &Ui, width: f32) -> Arc<Galley> {
        let shown = if self.password {
            "•".repeat(self.value.chars().count())
        } else {
            self.value.clone()
        };
        ui.painter().layout(
            shown,
            default_font(ui, TextStyle::Body),
            text_color(ui),
            if self.multiline {
                width.max(1.)
            } else {
                f32::INFINITY
            },
        )
    }
    fn origin(&self, rect: Rect, text: &Galley) -> Pos2 {
        let extra = (rect.height() - text.size().y).max(0.);
        rect.min
            + vec2(
                0.,
                match self.align {
                    Align::Min => 0.,
                    Align::Center => extra * 0.5,
                    Align::Max => extra,
                },
            )
    }
    fn keyboard(&mut self, resp: &mut Response, cursor: &mut Cursor, text: &Galley) {
        let events = resp.ctx.input(|i| i.events.clone());
        for event in events {
            let selection = cursor.selection();
            let changed = match event {
                Event::Text(t) | Event::Paste(t) if !t.is_empty() => {
                    cursor.insert(self.value, &t, self.limit, self.multiline)
                }
                Event::Copy | Event::Cut if !self.password && !selection.is_empty() => {
                    resp.ctx.copy_text(self.value[selection].to_owned());
                    matches!(event, Event::Cut)
                        && cursor.insert(self.value, "", self.limit, self.multiline)
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    let shift = modifiers.shift;
                    // AltGr arrives as Ctrl+Alt and types characters such as ą.
                    let ctrl = (modifiers.command || modifiers.ctrl) && !modifiers.alt;
                    let left = || {
                        self.value[..cursor.end]
                            .char_indices()
                            .next_back()
                            .map_or(0, |v| v.0)
                    };
                    let right = || {
                        self.value[cursor.end..]
                            .chars()
                            .next()
                            .map_or(cursor.end, |c| cursor.end + c.len_utf8())
                    };
                    match key {
                        Key::Enter if self.multiline => {
                            cursor.insert(self.value, "\n", self.limit, true)
                        }
                        Key::Escape | Key::Enter => {
                            resp.surrender_focus();
                            break;
                        }
                        Key::A if ctrl => {
                            cursor.anchor = 0;
                            cursor.end = self.value.len();
                            false
                        }
                        Key::Backspace | Key::Delete => {
                            if selection.is_empty() {
                                cursor.anchor = if key == Key::Backspace {
                                    left()
                                } else {
                                    right()
                                };
                            }
                            cursor.insert(self.value, "", self.limit, self.multiline)
                        }
                        Key::ArrowLeft | Key::ArrowRight => {
                            let backwards = key == Key::ArrowLeft;
                            let at = match (backwards, shift || selection.is_empty()) {
                                (true, false) => selection.start,
                                (false, false) => selection.end,
                                (true, true) => left(),
                                (false, true) => right(),
                            };
                            cursor.seek(at, shift);
                            false
                        }
                        Key::Home | Key::End | Key::ArrowUp | Key::ArrowDown => {
                            let mut target = text.cursor_pos(self.display_index(cursor.end));
                            let next = match key {
                                Key::Home if ctrl => 0,
                                Key::End if ctrl => self.value.len(),
                                _ => {
                                    match key {
                                        Key::Home => target.x = 0.,
                                        Key::End => target.x = text.size().x + 2.,
                                        Key::ArrowUp => target.y -= text.line_height(),
                                        _ => target.y += text.line_height(),
                                    }
                                    target.y += text.line_height() * 0.5;
                                    self.source_index(text.closest_index(target))
                                }
                            };
                            cursor.seek(next, shift);
                            false
                        }
                        _ => false,
                    }
                }
                _ => false,
            };
            if changed {
                resp.mark_changed();
            }
        }
    }

    /// Also used for direct numeric entry, in the bounds of the drag control.
    pub(super) fn draw(mut self, ui: &Ui, resp: &mut Response, select_all: bool) {
        let active = resp.has_focus() && ui.is_enabled() && !ui.ctx().blocked(ui.layer());
        let key = resp.id.with("text-selection");
        let mut cursor = ui.data(|d| d.get_temp::<Cursor>(key)).unwrap_or_default();
        cursor.clamp(self.value);
        let rect = resp.rect;
        if self.frame {
            let v = ui.visuals();
            let fill = v.text_edit_bg_color.unwrap_or(v.extreme_bg_color);
            ui.painter().rect_filled(rect, 10, fill);
            focus_ring(ui, resp, 10);
        }
        let field = Rect::from_min_max(
            rect.min + self.margin.left_top(),
            rect.max - self.margin.right_bottom(),
        );
        if !field.is_positive() {
            return;
        }
        let painter = ui.painter_at(field);
        let mut text = self.layout(ui, field.width());
        if active {
            if select_all {
                cursor.anchor = 0;
                cursor.end = self.value.len();
            } else if let Some(point) = resp.interact_pointer_pos() {
                let pressed = ui.ctx().input(|i| i.pointer.any_pressed());
                if (pressed && resp.hovered()) || resp.dragged() || resp.drag_stopped() {
                    let at = point - cursor.scroll - self.origin(field, &text).to_vec2();
                    let extend = !pressed || ui.ctx().input(|i| i.modifiers.shift);
                    cursor.seek(self.source_index(text.closest_index(at)), extend);
                }
            }
            if !select_all {
                self.keyboard(resp, &mut cursor, &text);
            }
            if resp.changed() {
                text = self.layout(ui, field.width());
            }
        } else {
            cursor.scroll = Vec2::ZERO;
        }
        let caret = text.cursor_pos(self.display_index(cursor.end));
        let line = text.line_height();
        if active {
            let visible = field.size() - vec2(2., line);
            let target = caret.to_vec2() + cursor.scroll;
            cursor.scroll += target.clamp(Vec2::ZERO, visible.max(Vec2::ZERO)) - target;
            cursor.scroll = cursor.scroll.clamp(
                (field.size() - text.size() - vec2(2., 0.)).min(Vec2::ZERO),
                Vec2::ZERO,
            );
        }
        let origin = self.origin(field, &text) + cursor.scroll;
        if active && cursor.anchor != cursor.end {
            let range = cursor.selection();
            let start = text.cursor_pos(self.display_index(range.start));
            let end = text.cursor_pos(self.display_index(range.end));
            let mut y = start.y;
            while y <= end.y + 0.1 {
                let x0 = if y == start.y { start.x } else { 0. };
                let x1 = if y + 0.1 >= end.y {
                    end.x
                } else {
                    text.size().x
                };
                let mark = Rect::from_min_max(origin + vec2(x0, y), origin + vec2(x1, y + line));
                painter.rect_filled(mark, 1, ui.visuals().selection.bg_fill);
                y += line;
            }
        }
        if self.value.is_empty() {
            let (font, _) = self.hint.resolve(ui, TextStyle::Body);
            let ink = self
                .hint
                .ink
                .unwrap_or_else(|| ui.visuals().weak_text_color());
            let hint = galley(ui, self.hint.text, font, ink, field.width(), false);
            painter.galley(origin, hint, ink);
        } else {
            painter.galley(origin, text, text_color(ui));
        }
        if active && resp.has_focus() {
            let at = origin + caret.to_vec2();
            // Only commit the final IME result to the page model. Keep the
            // pre-edit display separate from settings and filter values.
            let ime_id = key.with("preedit");
            let mut composition = ui
                .data(|d| d.get_temp::<String>(ime_id))
                .unwrap_or_default();
            ui.ctx().input(|i| {
                for event in &i.events {
                    match event {
                        Event::Composition(s) if !self.password => composition.clone_from(s),
                        Event::Text(_)
                        | Event::Paste(_)
                        | Event::PointerButton { pressed: true, .. } => composition.clear(),
                        _ => {}
                    }
                }
            });
            let sel = cursor.selection();
            let units = |byte| self.value[..byte].encode_utf16().count();
            ui.ctx().set_text_input(TextInput {
                caret: Rect::from_min_size(at, vec2(1., line)),
                selection: units(sel.start)..units(sel.end),
                reversed: cursor.end < cursor.anchor,
                composing: composition.encode_utf16().count(),
            });
            if !composition.is_empty() {
                let ink = ui.visuals().hyperlink_color;
                let preview = painter.layout(
                    composition.clone(),
                    default_font(ui, TextStyle::Body),
                    ink,
                    f32::INFINITY,
                );
                let mark = Rect::from_min_size(at, preview.size());
                painter.rect_filled(mark, 0, ui.visuals().extreme_bg_color);
                painter.galley(at, preview, ink);
                painter.line_segment(
                    [mark.left_bottom(), mark.right_bottom()],
                    Stroke::new(1., ink),
                );
                ui.data_mut(|d| d.insert_temp(ime_id, composition));
            } else {
                ui.data_mut(|d| d.remove::<String>(ime_id));
            }
            painter.line_segment(
                [at, at + vec2(0., line)],
                Stroke::new(1.3, ui.visuals().hyperlink_color),
            );
            ui.data_mut(|d| d.insert_temp(key, cursor));
        } else {
            ui.data_mut(|d| d.remove::<Cursor>(key));
            ui.data_mut(|d| d.remove::<String>(key.with("preedit")));
        }
    }
}
impl Widget for TextEdit<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let height = (default_font(ui, TextStyle::Body).size * 1.25).round() * self.rows as f32
            + self.margin.sum().y;
        let desired = size(
            ui,
            vec2(self.width, height.max(ui.spacing().interact_size.y)),
        );
        let (_, mut response) = ui.allocate_exact_size(desired, Sense::click_and_drag());
        self.draw(ui, &mut response, false);
        response.on_hover_cursor(CursorIcon::Text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_selection_and_count_limit_by_characters() {
        let mut text = "Été 水".to_owned();
        let mut cursor = Cursor {
            anchor: 3,
            end: 5,
            ..Default::default()
        };
        assert!(cursor.insert(&mut text, "ç🙂", 5, false));
        assert_eq!(text, "Étç 水");
        assert_eq!(cursor.end, 5);
        assert!(!cursor.insert(&mut text, "\n", 8, false));
        assert_eq!(text, "Étç 水");
    }

    #[test]
    fn password_offsets_do_not_reveal_character_widths() {
        let mut password = "a🙂é".to_string();
        let field = TextEdit::singleline(&mut password).password(true);
        assert_eq!(field.display_index(5), 6);
        assert_eq!(field.source_index(6), 5);
        assert_eq!(field.source_index(999), 7);
    }
}
