use super::*;
use std::{collections::HashMap, hash::Hash};

#[derive(Default, Debug, Copy, Clone, Eq, PartialEq, Hash)]
pub struct ViewportId(Id);
impl ViewportId {
    pub const ROOT: Self = Self(Id::ROOT);
    pub fn from_hash_of(key: impl Hash) -> Self {
        Self(Id::new(key))
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowLevel {
    AlwaysOnTop,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ViewportClass {
    Immediate,
    Deferred,
}
#[derive(Clone, Default, Debug)]
pub struct ViewportInfo {
    pub native_pixels_per_point: Option<f32>,
    pub inner_rect: Option<Rect>,
    pub outer_rect: Option<Rect>,
    pub focused: Option<bool>,
    pub minimized: Option<bool>,
    pub close_requested: bool,
}
impl ViewportInfo {
    pub fn close_requested(&self) -> bool {
        self.close_requested
    }
}

pub enum ViewportCommand {
    Clipboard(String),
    Url(String),
    Focus,
    Visible(bool),
    Minimized(bool),
    Close,
    CancelClose,
    #[cfg(feature = "ui-smoke-test")]
    Screenshot,
    SetTheme(Theme),
    OuterPosition(Pos2),
    InnerSize(Vec2),
}
#[derive(Clone, Default)]
pub struct ViewportBuilder {
    pub title: String,
    pub position: Option<Pos2>,
    pub inner_size: Option<Vec2>,
    pub active: Option<bool>,
    pub transparent: bool,
    pub taskbar: Option<bool>,
    pub mouse_passthrough: Option<bool>,
    pub window_level: Option<WindowLevel>,
    pub capture_excluded: bool,
}
impl ViewportBuilder {
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }
    pub fn with_position(mut self, p: impl Into<Pos2>) -> Self {
        self.position = Some(p.into());
        self
    }
    pub fn with_inner_size(mut self, size: impl Into<Vec2>) -> Self {
        self.inner_size = Some(size.into());
        self
    }
    pub fn with_taskbar(mut self, b: bool) -> Self {
        self.taskbar = Some(b);
        self
    }
    pub fn with_mouse_passthrough(mut self, b: bool) -> Self {
        self.mouse_passthrough = Some(b);
        self
    }
    pub fn with_always_on_top(mut self) -> Self {
        self.window_level = Some(WindowLevel::AlwaysOnTop);
        self
    }
    pub fn with_active(mut self, b: bool) -> Self {
        self.active = Some(b);
        self
    }
    /// Applied when the window opens, before it is first shown.
    pub fn with_capture_excluded(mut self, b: bool) -> Self {
        self.capture_excluded = b;
        self
    }
    pub fn with_transparent(mut self, b: bool) -> Self {
        self.transparent = b;
        self
    }
}
pub struct ViewportOutput {
    #[cfg(test)]
    pub class: ViewportClass,
    pub builder: ViewportBuilder,
    pub context: Context,
}
pub struct FrameOutput {
    pub viewport_output: HashMap<ViewportId, ViewportOutput>,
    #[cfg(test)]
    pub shapes: Vec<ClippedShape>,
}
impl Context {
    pub fn show_viewport_deferred(
        &self,
        id: ViewportId,
        builder: ViewportBuilder,
        draw: impl FnOnce(&Context, ViewportClass),
    ) {
        self.child(id, builder, ViewportClass::Deferred, draw);
    }
    pub fn show_viewport_immediate(
        &self,
        id: ViewportId,
        builder: ViewportBuilder,
        draw: impl FnOnce(&Context, ViewportClass),
    ) {
        self.child(id, builder, ViewportClass::Immediate, draw);
    }
}
