use super::*;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
#[cfg(feature = "ui-smoke-test")]
use std::sync::Arc;

#[derive(Copy, Clone, Default, Debug, PartialEq, Eq, Hash)]
pub struct Id(u64);
impl Id {
    pub const ROOT: Self = Self(0);
    pub fn new(value: impl Hash) -> Self {
        let mut h = DefaultHasher::new();
        value.hash(&mut h);
        Self(h.finish())
    }
    pub fn with(self, value: impl Hash) -> Self {
        Self::new((self, value))
    }
}
#[derive(Copy, Clone, Default, Debug, PartialEq, Eq)]
pub enum CursorIcon {
    #[default]
    Default,
    PointingHand,
    Text,
    Grab,
    Grabbing,
    ResizeHorizontal,
}
#[derive(Default, Copy, Clone, Debug, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub command: bool,
}
impl Modifiers {
    pub const NONE: Self = Self {
        ctrl: false,
        shift: false,
        alt: false,
        command: false,
    };
}
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Key {
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Home,
    End,
    Backspace,
    Delete,
    Enter,
    Escape,
    A,
    Tab,
    Space,
}
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PointerButton {
    Primary,
    Secondary,
}
#[derive(Clone)]
pub enum Event {
    PointerMoved(Pos2),
    PointerGone,
    PointerButton {
        pos: Pos2,
        button: PointerButton,
        pressed: bool,
        modifiers: Modifiers,
    },
    Scroll(Vec2),
    Text(String),
    Composition(String),
    Copy,
    Cut,
    Paste(String),
    Key {
        key: Key,
        pressed: bool,
        modifiers: Modifiers,
        repeat: bool,
    },
    #[cfg(feature = "ui-smoke-test")]
    Screenshot {
        image: Arc<image::RgbaImage>,
    },
}
#[derive(Clone)]
pub struct TextInput {
    pub caret: Rect,
    pub selection: std::ops::Range<usize>,
    pub reversed: bool,
    pub composing: usize,
}
#[derive(Default)]
pub struct RawInput {
    pub screen_rect: Option<Rect>,
    pub events: Vec<Event>,
    pub viewports: HashMap<ViewportId, ViewportInfo>,
    pub viewport_id: ViewportId,
}
#[derive(Default)]
pub struct PointerState {
    pos: Option<Pos2>,
    pub(super) down: Option<PointerButton>,
    pub(super) pressed: Option<(PointerButton, Pos2)>,
    pub(super) released: Option<PointerButton>,
    delta: Vec2,
}
impl PointerState {
    pub fn hover_pos(&self) -> Option<Pos2> {
        self.pos
    }
    pub fn interact_pos(&self) -> Option<Pos2> {
        self.pos
    }
    pub fn any_pressed(&self) -> bool {
        self.pressed.is_some()
    }
    pub fn any_click(&self) -> bool {
        self.released.is_some()
    }
    pub fn primary_down(&self) -> bool {
        self.down == Some(PointerButton::Primary)
    }
    pub fn delta(&self) -> Vec2 {
        self.delta
    }
}
pub struct InputState {
    pub raw: RawInput,
    pub events: Vec<Event>,
    pub focused: bool,
    pub pointer: PointerState,
    pub smooth_scroll_delta: Vec2,
    pub modifiers: Modifiers,
}
impl Default for InputState {
    fn default() -> Self {
        Self {
            raw: RawInput::default(),
            events: Vec::new(),
            focused: true,
            pointer: PointerState::default(),
            smooth_scroll_delta: Vec2::ZERO,
            modifiers: Modifiers::NONE,
        }
    }
}
impl InputState {
    pub fn key_pressed(&self, k: Key) -> bool {
        self.events
            .iter()
            .any(|e| matches!(e,Event::Key{key,pressed:true,..} if *key==k))
    }
    pub fn viewport(&self) -> &ViewportInfo {
        &self.raw.viewports[&self.raw.viewport_id]
    }
    pub(super) fn begin(&mut self, mut raw: RawInput) {
        let vp = raw.viewports.entry(raw.viewport_id).or_default();
        let was_focused = self.focused;
        self.focused = vp.focused.unwrap_or(true);
        let p = &mut self.pointer;
        p.pressed = None;
        p.released = None;
        p.delta = Vec2::ZERO;
        if was_focused && !self.focused {
            p.down = None;
        }
        self.smooth_scroll_delta = Vec2::ZERO;
        self.events = std::mem::take(&mut raw.events);
        for event in &self.events {
            match *event {
                Event::PointerMoved(pos) => {
                    p.delta += pos - p.pos.unwrap_or(pos);
                    p.pos = Some(pos)
                }
                Event::PointerGone => {
                    p.pos = None;
                }
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } => {
                    self.modifiers = modifiers;
                    p.pos = Some(pos);
                    if pressed {
                        p.down = Some(button);
                        p.pressed = Some((button, pos))
                    } else {
                        p.released = Some(button);
                        p.down = None;
                    }
                }
                Event::Scroll(delta) => self.smooth_scroll_delta += delta,
                Event::Key { modifiers, .. } => self.modifiers = modifiers,
                _ => {}
            }
        }
        self.raw = raw;
    }
}

#[derive(Clone)]
pub struct Response {
    pub id: Id,
    pub ctx: Context,
    pub rect: Rect,
    pub(super) enabled: bool,
    pub(super) hover: bool,
    pub(super) click: Option<PointerButton>,
    pub(super) drag: bool,
    pub(super) start: bool,
    pub(super) stop: bool,
    pub(super) changed: bool,
    pub(super) pointer: Option<Pos2>,
}
impl Response {
    pub fn clicked(&self) -> bool {
        self.click == Some(PointerButton::Primary)
    }
    pub fn secondary_clicked(&self) -> bool {
        self.click == Some(PointerButton::Secondary)
    }
    pub fn hovered(&self) -> bool {
        self.hover && self.enabled
    }
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    pub fn has_focus(&self) -> bool {
        self.ctx.has_focus(self.id)
    }
    pub fn lost_focus(&self) -> bool {
        self.ctx.lost_focus(self.id)
    }
    pub fn request_focus(&self) {
        self.ctx.request_focus(self.id)
    }
    pub fn surrender_focus(&self) {
        self.ctx.surrender_focus(self.id)
    }
    pub fn dragged(&self) -> bool {
        self.drag
    }
    pub fn drag_started(&self) -> bool {
        self.start
    }
    pub fn drag_stopped(&self) -> bool {
        self.stop
    }
    pub fn drag_delta(&self) -> Vec2 {
        if self.drag {
            self.ctx.input(|i| i.pointer.delta())
        } else {
            Vec2::ZERO
        }
    }
    pub fn interact_pointer_pos(&self) -> Option<Pos2> {
        self.pointer
    }
    pub fn changed(&self) -> bool {
        self.changed
    }
    pub fn mark_changed(&mut self) {
        self.changed = true
    }
    pub fn is_pointer_button_down_on(&self) -> bool {
        self.ctx.active(self.id) && self.ctx.input(|i| i.pointer.primary_down())
    }
    pub fn on_hover_cursor(self, c: CursorIcon) -> Self {
        if self.dragged() && matches!(c, CursorIcon::Grab) {
            self.ctx.set_cursor_icon(CursorIcon::Grabbing)
        } else if self.hovered() {
            self.ctx.set_cursor_icon(c)
        }
        self
    }
    pub fn on_hover_text(self, text: impl Into<String>) -> Self {
        if self.hovered() {
            self.ctx.tooltip(self.id, text.into());
        }
        self
    }
    pub fn on_disabled_hover_text(self, text: impl Into<String>) -> Self {
        if self.hover && !self.enabled {
            self.ctx.tooltip(self.id, text.into());
        }
        self
    }
    pub fn widget_info(&self, info: impl FnOnce() -> WidgetInfo) {
        self.ctx.annotate(self.id, info())
    }
    pub fn labelled_by(self, label: Id) -> Self {
        self.ctx.associate(self.id, label);
        self
    }
}
pub enum WidgetType {
    Button,
    SelectableLabel,
    Checkbox,
}
pub struct WidgetInfo {
    pub kind: WidgetType,
    pub enabled: bool,
    pub selected: Option<bool>,
    pub label: String,
}
impl WidgetInfo {
    pub(super) fn keyboard_hint(&self) -> Option<String> {
        if !self.enabled || self.label.is_empty() {
            return None;
        }
        let action = match (&self.kind, self.selected) {
            (WidgetType::Checkbox, Some(true)) => "Uncheck",
            (WidgetType::Checkbox, _) => "Check",
            (WidgetType::SelectableLabel, Some(true)) => "Selected",
            (WidgetType::SelectableLabel, _) => "Select",
            (WidgetType::Button, _) => "Activate",
        };
        Some(format!("{action} {}   ·   Enter", self.label))
    }
    pub fn labeled(kind: WidgetType, enabled: bool, label: impl ToString) -> Self {
        Self {
            kind,
            enabled,
            selected: None,
            label: label.to_string(),
        }
    }
    pub fn selected(kind: WidgetType, enabled: bool, selected: bool, label: impl ToString) -> Self {
        Self {
            kind,
            enabled,
            selected: Some(selected),
            label: label.to_string(),
        }
    }
}
