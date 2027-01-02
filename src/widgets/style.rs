use super::*;
use std::collections::HashMap;

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}
pub type SystemTheme = Theme;
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum TextStyle {
    Body,
    Button,
    Small,
    Heading,
    Monospace,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Margin {
    pub left: i8,
    pub right: i8,
    pub top: i8,
    pub bottom: i8,
}
impl Margin {
    pub const ZERO: Self = Self::same(0);
    pub const fn same(x: i8) -> Self {
        Self::symmetric(x, x)
    }
    pub const fn symmetric(x: i8, y: i8) -> Self {
        Self {
            left: x,
            right: x,
            top: y,
            bottom: y,
        }
    }
    pub fn sum(self) -> Vec2 {
        self.left_top() + self.right_bottom()
    }
    pub fn left_top(self) -> Vec2 {
        vec2(self.left as f32, self.top as f32)
    }
    pub fn right_bottom(self) -> Vec2 {
        vec2(self.right as f32, self.bottom as f32)
    }
}
impl From<i8> for Margin {
    fn from(a: i8) -> Self {
        Self::same(a)
    }
}
impl From<f32> for Margin {
    fn from(a: f32) -> Self {
        Self::same(a.round() as i8)
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct CornerRadius {
    pub nw: u8,
    pub ne: u8,
    pub sw: u8,
    pub se: u8,
}
impl CornerRadius {
    pub const ZERO: Self = Self::same(0);
    pub const fn same(x: u8) -> Self {
        Self {
            nw: x,
            ne: x,
            sw: x,
            se: x,
        }
    }
}
impl From<u8> for CornerRadius {
    fn from(x: u8) -> Self {
        Self::same(x)
    }
}
impl From<f32> for CornerRadius {
    fn from(x: f32) -> Self {
        Self::same(x.round() as u8)
    }
}
#[derive(Clone, Default)]
pub struct ScrollStyle {
    pub floating_width: f32,
    pub floating_allocated_width: f32,
}
#[derive(Clone)]
pub struct Spacing {
    pub item_spacing: Vec2,
    pub button_padding: Vec2,
    pub interact_size: Vec2,
    pub combo_width: f32,
    pub slider_width: f32,
    pub menu_margin: Margin,
    pub slider_rail_height: f32,
    pub scroll: ScrollStyle,
}
impl Default for Spacing {
    fn default() -> Self {
        Self {
            item_spacing: vec2(8., 6.),
            button_padding: vec2(12., 5.),
            interact_size: vec2(32., 30.),
            combo_width: 160.,
            slider_width: 120.,
            menu_margin: Margin::same(7),
            slider_rail_height: 6.,
            scroll: ScrollStyle {
                floating_width: 5.,
                floating_allocated_width: 8.,
            },
        }
    }
}
#[derive(Clone, Copy, Default)]
pub struct WidgetVisuals {
    pub weak_bg_fill: Color32,
    pub bg_fill: Color32,
    pub bg_stroke: Stroke,
    pub fg_stroke: Stroke,
    pub corner_radius: CornerRadius,
    pub expansion: f32,
}
#[derive(Default, Clone)]
pub struct Widgets {
    pub noninteractive: WidgetVisuals,
    pub inactive: WidgetVisuals,
    pub hovered: WidgetVisuals,
    pub active: WidgetVisuals,
    pub open: WidgetVisuals,
}
#[derive(Default, Clone)]
pub struct Selection {
    pub bg_fill: Color32,
    pub stroke: Stroke,
}
#[derive(Default, Clone)]
pub struct Visuals {
    pub dark_mode: bool,
    pub liquid_glass: bool,
    pub override_text_color: Option<Color32>,
    pub weak_text_color: Option<Color32>,
    pub hyperlink_color: Color32,
    pub panel_fill: Color32,
    pub window_fill: Color32,
    pub window_corner_radius: CornerRadius,
    pub menu_corner_radius: CornerRadius,
    pub interact_cursor: Option<CursorIcon>,
    pub window_stroke: Stroke,
    pub slider_trailing_fill: bool,
    pub selection: Selection,
    pub extreme_bg_color: Color32,
    pub text_edit_bg_color: Option<Color32>,
    pub faint_bg_color: Color32,
    pub warn_fg_color: Color32,
    pub error_fg_color: Color32,
    pub disabled_alpha: f32,
    pub widgets: Widgets,
}
impl Visuals {
    pub fn text_color(&self) -> Color32 {
        self.override_text_color.unwrap_or(if self.dark_mode {
            Color32::WHITE
        } else {
            Color32::BLACK
        })
    }
    pub fn weak_text_color(&self) -> Color32 {
        self.weak_text_color
            .unwrap_or_else(|| self.text_color().gamma_multiply(0.7))
    }
}
#[derive(Default, Clone)]
pub struct Interaction {
    pub tooltip_delay: f32,
}
#[derive(Clone)]
pub struct Style {
    pub text_styles: HashMap<TextStyle, FontId>,
    pub override_font_id: Option<FontId>,
    pub spacing: Spacing,
    pub visuals: Visuals,
    pub interaction: Interaction,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            text_styles: HashMap::from([
                (TextStyle::Body, FontId::proportional(14.)),
                (TextStyle::Button, FontId::proportional(14.)),
                (TextStyle::Heading, FontId::proportional(21.)),
                (TextStyle::Small, FontId::proportional(12.)),
                (TextStyle::Monospace, FontId::monospace(13.)),
            ]),
            override_font_id: None,
            spacing: Spacing::default(),
            visuals: Visuals {
                dark_mode: true,
                disabled_alpha: 0.55,
                ..Default::default()
            },
            interaction: Interaction {
                tooltip_delay: 0.32,
            },
        }
    }
}
