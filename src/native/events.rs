use crate::widgets::{self as w, Context, Event, Key, Modifiers, PointerButton};
use gpui::{
    App, Bounds, CursorStyle, MouseButton, Pixels, Point, UTF16Selection, Window, point, px, size,
};
use std::ops::Range;

fn modifiers(m: gpui::Modifiers) -> Modifiers {
    Modifiers {
        ctrl: m.control,
        shift: m.shift,
        alt: m.alt,
        command: m.control,
    }
}
fn pos(p: Point<Pixels>) -> w::Pos2 {
    w::pos2(p.x.into(), p.y.into())
}
fn button(context: &Context, p: Point<Pixels>, b: MouseButton, m: gpui::Modifiers, pressed: bool) {
    let button = match b {
        MouseButton::Left => PointerButton::Primary,
        MouseButton::Right => PointerButton::Secondary,
        _ => return,
    };
    context.enqueue(Event::PointerButton {
        pos: pos(p),
        button,
        modifiers: modifiers(m),
        pressed,
    });
}
pub fn mouse(win: &mut Window, ctx: &Context) {
    use w::CursorIcon::*;
    win.set_window_cursor_style(match ctx.cursor() {
        Default => CursorStyle::Arrow,
        PointingHand => CursorStyle::PointingHand,
        Text => CursorStyle::IBeam,
        Grab => CursorStyle::OpenHand,
        Grabbing => CursorStyle::ClosedHand,
        ResizeHorizontal => CursorStyle::ResizeLeftRight,
    });
    let c = ctx.clone();
    win.on_mouse_event(move |e: &gpui::MouseMoveEvent, phase, _, _| {
        if phase.bubble() {
            c.enqueue(Event::PointerMoved(pos(e.position)))
        }
    });
    let c = ctx.clone();
    win.on_mouse_event(move |_: &gpui::MouseExitEvent, phase, _, _| {
        if phase.bubble() {
            c.enqueue(Event::PointerGone)
        }
    });
    let c = ctx.clone();
    win.on_mouse_event(move |e: &gpui::MouseDownEvent, phase, _, _| {
        if phase.bubble() {
            button(&c, e.position, e.button, e.modifiers, true)
        }
    });
    let c = ctx.clone();
    win.on_mouse_event(move |e: &gpui::MouseUpEvent, phase, _, _| {
        if phase.bubble() {
            button(&c, e.position, e.button, e.modifiers, false)
        }
    });
    let c = ctx.clone();
    win.on_mouse_event(move |e: &gpui::ScrollEvent, phase, win, _| {
        if phase.bubble() {
            let d = e.delta.pixel_delta(gpui::px(22.), win.viewport_size());
            c.enqueue(Event::PointerMoved(pos(e.position)));
            c.enqueue(Event::Scroll(w::vec2(d.x.into(), d.y.into())));
        }
    });
}
pub fn key(event: &gpui::KeyDownEvent, cx: &mut gpui::App, context: &Context) {
    let k = &event.keystroke;
    let m = modifiers(k.modifiers);
    if m.ctrl && !m.alt {
        match k.key.as_str() {
            "x" => context.enqueue(Event::Cut),
            "c" => context.enqueue(Event::Copy),
            "v" => {
                if let Some(text) = cx
                    .read_clipboard(gpui::ClipboardKind::Standard)
                    .and_then(|i| i.text())
                {
                    context.enqueue(Event::Paste(text))
                }
            }
            _ => {}
        }
    }
    let key = match k.key.as_str() {
        "left" => Some(Key::ArrowLeft),
        "right" => Some(Key::ArrowRight),
        "up" => Some(Key::ArrowUp),
        "down" => Some(Key::ArrowDown),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "backspace" => Some(Key::Backspace),
        "delete" => Some(Key::Delete),
        "enter" | "return" => Some(Key::Enter),
        "escape" => Some(Key::Escape),
        "tab" => Some(Key::Tab),
        "space" => Some(Key::Space),
        "a" => Some(Key::A),
        _ => None,
    };
    if let Some(key) = key {
        context.enqueue(Event::Key {
            key,
            pressed: true,
            modifiers: m,
            repeat: event.is_held,
        })
    }
}

/// Windows delivers committed characters via GPUI's platform input handler.
/// KeyDown above is reserved for navigation and commands, avoiding duplicates.
pub struct Field(pub Context, pub w::TextInput);
impl gpui::InputHandler for Field {
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut App,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.1.selection.clone(),
            reversed: self.1.reversed,
        })
    }
    fn marked_text_range(&mut self, _: &mut Window, _: &mut App) -> Option<Range<usize>> {
        let start = self.1.selection.start;
        (self.1.composing > 0).then_some(start..start + self.1.composing)
    }
    // Do not mirror field contents (including passwords) into native state.
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<String> {
        None
    }
    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        _: &mut App,
    ) {
        self.0.enqueue(Event::Text(text.to_owned()))
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        s: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut App,
    ) {
        self.0.enqueue(Event::Composition(s.to_owned()))
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut App) {
        self.0.enqueue(Event::Composition(String::new()))
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<Bounds<Pixels>> {
        let r = self.1.caret;
        Some(Bounds::new(
            point(px(r.min.x), px(r.min.y)),
            size(px(r.width()), px(r.height())),
        ))
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<usize> {
        None
    }
}
