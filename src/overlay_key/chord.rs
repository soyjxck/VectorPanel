//! Restrict the picker and the persisted configuration to the same safe chords.
//! As in RustBurner, protect common app shortcuts, AltGr text and reserved keys.
use serde::{Deserialize, Serialize};
use std::fmt;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Modifiers {
    Alt,
    AltShift,
    CtrlShift,
    CtrlAlt,
    CtrlAltShift,
}

impl Modifiers {
    pub const ALL: [Self; 5] = [
        Self::Alt,
        Self::AltShift,
        Self::CtrlShift,
        Self::CtrlAlt,
        Self::CtrlAltShift,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Alt => "Alt",
            Self::AltShift => "Alt+Shift",
            Self::CtrlShift => "Ctrl+Shift",
            Self::CtrlAlt => "Ctrl+Alt",
            Self::CtrlAltShift => "Ctrl+Alt+Shift",
        }
    }

    pub(super) fn mask(self) -> u32 {
        match self {
            Self::Alt => MOD_ALT,
            Self::AltShift => MOD_ALT | MOD_SHIFT,
            Self::CtrlShift => MOD_CONTROL | MOD_SHIFT,
            Self::CtrlAlt => MOD_CONTROL | MOD_ALT,
            Self::CtrlAltShift => MOD_CONTROL | MOD_ALT | MOD_SHIFT,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chord {
    pub modifiers: Modifiers,
    pub key: u16,
}

impl Chord {
    pub const MENU: Self = Self {
        modifiers: Modifiers::Alt,
        key: VK_Z,
    };

    pub fn keys() -> impl Iterator<Item = u16> {
        (VK_F1..=VK_F24)
            .filter(|&key| key != VK_F12)
            .chain(VK_A..=VK_Z)
            .chain(VK_0..=VK_9)
    }

    pub fn key_name(key: u16) -> String {
        match key {
            VK_F1..=VK_F24 => format!("F{}", key - VK_F1 + 1),
            VK_A..=VK_Z | VK_0..=VK_9 => char::from(key as u8).to_string(),
            _ => "Unknown".into(),
        }
    }

    pub fn conflict(self) -> Option<&'static str> {
        use Modifiers::*;
        match (self.modifiers, self.key) {
            (Alt, VK_Z) => Some("Alt+Z is reserved for the overlay in General settings."),
            (CtrlShift, VK_F8 | VK_F9) => {
                Some("Ctrl+Shift+F8 and Ctrl+Shift+F9 are reserved for active captures.")
            }
            (Alt, VK_F4) => Some("Alt+F4 closes the active window. Choose another shortcut."),
            (_, VK_F12) => Some("Windows reserves F12 for debuggers."),
            (_, VK_F1..=VK_F24) => None,
            (CtrlAlt | CtrlAltShift, VK_A..=VK_Z | VK_0..=VK_9) => {
                Some("Use a function key with Ctrl+Alt to leave AltGr available for typing.")
            }
            (_, VK_A..=VK_Z | VK_0..=VK_9) => None,
            _ => Some("Choose a letter, number or function key."),
        }
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}+{}", self.modifiers.label(), Self::key_name(self.key))
    }
}
