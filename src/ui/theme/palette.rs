use crate::widgets::{Color32, Ui};

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

// The signature green is a fill. Text and small indicators use a shade
// chosen for contrast against the surface they sit on.
pub const ACCENT: Color32 = rgb(0x76b900);
pub const ACCENT_HOVER: Color32 = rgb(0x8bd414);
pub const ACCENT_PRESSED: Color32 = rgb(0x69a600);
pub const ON_ACCENT: Color32 = rgb(0x0a1004);

pub struct Palette {
    pub bg: Color32,
    pub glow: Color32,
    pub surface: Color32,
    pub well: Color32,
    pub tile: Color32,
    pub border: Color32,
    pub hover: Color32,
    pub soft: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub muted: Color32,
    pub selected: Color32,
    pub green: Color32,
    pub amber: Color32,
    pub error: Color32,
}

const DARK: Palette = Palette {
    bg: rgb(0x0a0b0c),
    glow: rgb(0x292d30),
    surface: rgb(0x17191b),
    well: rgb(0x0e1011),
    tile: rgb(0x25282b),
    border: rgb(0x303337),
    hover: rgb(0x34383b),
    soft: rgb(0x42474b),
    text: rgb(0xf7f9fa),
    dim: rgb(0xc3c6ca),
    muted: rgb(0xa5abb1),
    selected: rgb(0x253515),
    green: rgb(0x9ddd36),
    amber: rgb(0xffc253),
    error: rgb(0xff8475),
};

const LIGHT: Palette = Palette {
    bg: rgb(0xe9edf0),
    glow: rgb(0xf7f9fa),
    surface: Color32::WHITE,
    well: rgb(0xf1f3f5),
    tile: rgb(0xe2e7eb),
    border: rgb(0xdce0e4),
    hover: rgb(0xd3dbe1),
    soft: rgb(0xbfc8ce),
    text: rgb(0x14181b),
    dim: rgb(0x39434c),
    muted: rgb(0x525e68),
    selected: rgb(0xe4f3cb),
    green: rgb(0x365d00),
    amber: rgb(0x874800),
    error: rgb(0xa92722),
};

pub fn colors(dark: bool) -> &'static Palette {
    if dark { &DARK } else { &LIGHT }
}

pub fn palette(ui: &Ui) -> &'static Palette {
    colors(ui.visuals().dark_mode)
}

// Resolve at render time so a message that is still on screen when the
// appearance changes uses the same colours as newly created messages.
#[derive(Clone, Copy)]
pub enum Tone {
    Muted,
    Info,
    Success,
    Warning,
    Error,
}

impl Tone {
    pub fn color(self, ui: &Ui) -> Color32 {
        let c = palette(ui);
        match self {
            Self::Muted => c.muted,
            Self::Info => c.dim,
            Self::Success => c.green,
            Self::Warning => c.amber,
            Self::Error => c.error,
        }
    }
}
