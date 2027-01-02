//! Alt+Z belongs to General settings. Every other action has its own opt-in.
use super::theme::*;
use crate::overlay_key::{Action, Chord, Modifiers, Shortcut};
use crate::settings;
use crate::widgets::{ComboBox, Context, Ui};
use anyhow::{Result, ensure};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    VK_F1, VK_F2, VK_F3, VK_F9, VK_F10, VK_F11, VK_R,
};

const FILE: &str = "shortcuts.json";
const ACTIONS: [Action; 8] = [
    Action::Screenshot,
    Action::Photo,
    Action::Filters,
    Action::Metrics,
    Action::Save,
    Action::Mark,
    Action::Replay,
    Action::Record,
];

fn label(action: Action) -> &'static str {
    match action {
        Action::Menu => "Overlay menu",
        Action::Screenshot => "Take a screenshot",
        Action::Photo => "Take and edit a photo",
        Action::Filters => "Open game filters",
        Action::Mark => "Mark a highlight",
        Action::Metrics => "Show or hide GPU stats",
        Action::Save => "Save instant replay",
        Action::Replay => "Start or stop instant replay",
        Action::Record => "Start or stop recording",
    }
}

fn default_chord(action: Action) -> Chord {
    use Modifiers::*;
    let (modifiers, key) = match action {
        Action::Menu => return Chord::MENU,
        Action::Screenshot => (Alt, VK_F1),
        Action::Photo => (Alt, VK_F2),
        Action::Filters => (Alt, VK_F3),
        Action::Mark => (Alt, VK_F11),
        Action::Metrics => (Alt, VK_R),
        Action::Save => (Alt, VK_F10),
        Action::Replay => (AltShift, VK_F10),
        Action::Record => (Alt, VK_F9),
    };
    Chord { modifiers, key }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Binding {
    enabled: bool,
    chord: Chord,
}

// Store by action name so adding or reordering controls can never transfer consent.
type Settings = BTreeMap<Action, Binding>;

fn defaults() -> Settings {
    ACTIONS
        .into_iter()
        .map(|action| {
            (
                action,
                Binding {
                    enabled: false,
                    chord: default_chord(action),
                },
            )
        })
        .collect()
}

fn conflict(settings: &Settings, action: Action, chord: Chord) -> Option<String> {
    if let Some(message) = chord.conflict() {
        return Some(message.into());
    }
    settings.iter().find_map(|(&other, binding)| {
        (other != action && binding.enabled && binding.chord == chord).then(|| {
            format!(
                "{chord} is assigned to “{}”. Choose another shortcut.",
                label(other)
            )
        })
    })
}

fn decode(bytes: &[u8]) -> Result<Settings> {
    let saved = serde_json::from_slice::<Settings>(bytes)?;
    let mut settings = defaults();
    for (action, binding) in saved {
        ensure!(
            ACTIONS.contains(&action) && Chord::keys().any(|k| k == binding.chord.key),
            "Unknown shortcut or key."
        );
        if binding.enabled
            && let Some(message) = conflict(&settings, action, binding.chord)
        {
            anyhow::bail!(message);
        }
        settings.insert(action, binding);
    }
    Ok(settings)
}

fn path() -> Result<PathBuf> {
    Ok(crate::updater::data_dir()?.join(FILE))
}

fn load(path: &Path) -> Result<Settings> {
    Ok(settings::load_with(path, decode)?.unwrap_or_else(defaults))
}

pub(super) struct State {
    hwnd: isize,
    settings: Settings,
    active: BTreeMap<Action, Shortcut>,
    errors: BTreeMap<Action, String>,
    file_error: Option<String>,
}

impl State {
    pub(super) fn new(cc: &crate::native::CreationContext<'_>, alt_z: bool) -> Self {
        let hwnd = match cc.window_handle().map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::Win32(window)) => window.hwnd.get(),
            _ => 0,
        };
        let mut state = Self {
            hwnd,
            settings: defaults(),
            active: BTreeMap::new(),
            errors: BTreeMap::new(),
            file_error: None,
        };
        if !cfg!(feature = "ui-smoke-test") {
            state.register(&cc.context, alt_z);
            match path().and_then(|path| load(&path)) {
                Ok(settings) => {
                    state.settings = settings;
                    for action in ACTIONS {
                        let binding = state.settings[&action];
                        if binding.enabled {
                            state.bind(&cc.context, action, binding.chord);
                        }
                    }
                }
                Err(e) => {
                    state.file_error = Some(format!(
                        "Custom shortcuts are off. Your next change starts a new {FILE} and keeps the old file as {FILE}.bad. {e:#}"
                    ))
                }
            }
        }
        state
    }

    fn bind(&mut self, ctx: &Context, action: Action, chord: Chord) {
        match Shortcut::register(ctx, self.hwnd, action, chord) {
            Ok(shortcut) => {
                self.active.insert(action, shortcut);
            }
            Err(e) => {
                self.errors.insert(action, format!("{e:#}"));
            }
        }
    }

    pub(super) fn register(&mut self, ctx: &Context, enabled: bool) {
        self.active.remove(&Action::Menu);
        self.errors.remove(&Action::Menu);
        if enabled && !cfg!(feature = "ui-smoke-test") {
            self.bind(ctx, Action::Menu, Chord::MENU);
        }
    }

    pub(super) fn registered(&self) -> bool {
        self.active
            .get(&Action::Menu)
            .is_some_and(Shortcut::registered)
    }

    pub(super) fn registration_error(&self) -> Option<&str> {
        self.errors.get(&Action::Menu).map(String::as_str)
    }

    pub(super) fn hint(&self, action: Action) -> Option<String> {
        if !self.active.get(&action)?.registered() {
            return None;
        }
        Some(if action == Action::Menu {
            Chord::MENU.to_string()
        } else {
            self.settings.get(&action)?.chord.to_string()
        })
    }

    pub(super) fn poll(&self) -> Option<Action> {
        self.active
            .iter()
            .find_map(|(&action, shortcut)| shortcut.pressed().then_some(action))
    }

    pub(super) fn unconfirmed(&self) -> bool {
        self.active.values().any(Shortcut::unconfirmed)
    }

    fn update(&mut self, ctx: &Context, action: Action, next: Binding) {
        if cfg!(feature = "ui-smoke-test") {
            return;
        }
        self.errors.remove(&action);
        self.active.remove(&action);
        if next.enabled {
            if let Some(message) = conflict(&self.settings, action, next.chord) {
                self.errors.insert(action, message);
                return;
            }
            self.bind(ctx, action, next.chord);
            if !self.active.contains_key(&action) {
                return;
            }
        }
        self.settings.insert(action, next);
        let saved = path().and_then(|path| settings::save(&path, &self.settings));
        self.file_error = saved.err().map(|e| {
            // A failed save must never leave a new capture trigger armed.
            self.active.remove(&action);
            self.settings.get_mut(&action).unwrap().enabled = false;
            format!("Could not save {FILE}. This shortcut is off for now. Previous settings may return after restart. {e:#}")
        });
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.;
            ui.label(heading("Global shortcuts", 18.));
            ui.label(note("Shortcuts work while VectorPanel is running, even in the tray. Windows may block them over apps running as administrator. Turn a shortcut off to change its keys. Manage Alt+Z in Settings → General."));
            ui.label(note("Capture shortcuts act without asking again. They use the chosen game window or the entire selected display, including notifications. Recording and replay include any enabled audio sources."));
            if let Some(message) = &self.file_error {
                status(ui, message, Tone::Error);
            }
            for action in ACTIONS {
                let current = self.settings[&action];
                let mut next = current;
                rule(ui);
                ui.push_id(action as u8, |ui| {
                    let narrow = ui.available_width() < 575.;
                    ui.horizontal_wrapped(|ui| {
                        toggle(ui, &mut next.enabled, label(action));
                        if narrow {
                            ui.add_enabled_ui(!current.enabled, |ui| {
                                reset(ui, action, &mut next.chord);
                            });
                        } else {
                            right(ui, |ui| {
                                ui.add_enabled_ui(!current.enabled, |ui| {
                                    reset(ui, action, &mut next.chord);
                                    picker(ui, &mut next.chord);
                                });
                            });
                        }
                    });
                    if narrow {
                        ui.horizontal(|ui| {
                            right(ui, |ui| {
                                ui.add_enabled_ui(!current.enabled, |ui| picker(ui, &mut next.chord));
                            });
                        });
                    }
                });
                if next != current {
                    self.update(ui.ctx(), action, next);
                }
                let binding = self.settings[&action];
                if let Some(error) = self.errors.get(&action) {
                    status(ui, &format!("Shortcut inactive. {error}"), Tone::Warning);
                } else if !binding.enabled {
                    if let Some(reason) = conflict(&self.settings, action, binding.chord) {
                        status(ui, &reason, Tone::Warning);
                    }
                } else if self.hint(action).is_none() {
                    status(ui, "Shortcut inactive. Switch it off and on to retry.", Tone::Warning);
                }
            }
            ui.label(note("During capture, Ctrl+Shift+F8 saves a replay and Ctrl+Shift+F9 stops capture when available."));
        });
    }
}

fn reset(ui: &mut Ui, action: Action, chord: &mut Chord) {
    if flat(ui, "Reset").clicked() {
        *chord = default_chord(action);
    }
}

fn picker(ui: &mut Ui, chord: &mut Chord) {
    ComboBox::from_id_salt("key")
        .width(68.)
        .selected_text(Chord::key_name(chord.key))
        .show_ui(ui, |ui| {
            for key in Chord::keys() {
                ui.selectable_value(&mut chord.key, key, Chord::key_name(key));
            }
        });
    ui.label("+");
    ComboBox::from_id_salt("modifiers")
        .width(144.)
        .selected_text(chord.modifiers.label())
        .show_ui(ui, |ui| {
            for modifiers in Modifiers::ALL {
                ui.selectable_value(&mut chord.modifiers, modifiers, modifiers.label());
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_distinct_and_all_disabled() {
        let settings = decode(b"{}").unwrap();
        assert_eq!(settings.len(), ACTIONS.len());
        assert!(!settings.contains_key(&Action::Menu));
        for action in ACTIONS {
            let binding = settings[&action];
            assert!(!binding.enabled);
            assert!(binding.chord.conflict().is_none());
            assert_eq!(
                settings
                    .values()
                    .filter(|x| x.chord == binding.chord)
                    .count(),
                1
            );
        }
    }

    #[test]
    fn existing_shortcuts_do_not_grant_photo_permission() {
        let mut previous = defaults();
        previous.remove(&Action::Photo);
        previous.remove(&Action::Filters);
        previous.remove(&Action::Mark);
        previous.get_mut(&Action::Screenshot).unwrap().enabled = true;
        let current = decode(&serde_json::to_vec(&previous).unwrap()).unwrap();
        assert!(current[&Action::Screenshot].enabled);
        assert!(!current[&Action::Photo].enabled);
        assert_eq!(current[&Action::Photo].chord.to_string(), "Alt+F2");
        assert!(!current[&Action::Filters].enabled && !current[&Action::Mark].enabled);
        assert_eq!(current[&Action::Filters].chord.to_string(), "Alt+F3");
        assert_eq!(current[&Action::Mark].chord.to_string(), "Alt+F11");
    }

    #[test]
    fn only_the_named_action_is_armed_after_a_round_trip() {
        let mut saved = defaults();
        let replay = saved.get_mut(&Action::Replay).unwrap();
        replay.chord.modifiers = Modifiers::CtrlAltShift;
        replay.enabled = true;
        let restored = decode(&serde_json::to_vec(&saved).unwrap()).unwrap();
        assert_eq!(restored, saved);
        assert_eq!(
            restored[&Action::Replay].chord.to_string(),
            "Ctrl+Alt+Shift+F10"
        );
        assert_eq!(restored.values().filter(|x| x.enabled).count(), 1);
    }

    #[test]
    fn invalid_or_ambiguous_consent_fails_closed() {
        for invalid in [
            r#"{"Menu":{"enabled":true,"chord":{"key":90,"modifiers":"Alt"}}}"#,
            r#"{"Record":{"chord":{"key":120,"modifiers":"Alt"}}}"#,
            r#"{"Replay":{"enabled":true,"chord":{"key":90,"modifiers":"Alt"}}}"#,
            r#"{"Save":{"enabled":true,"chord":{"key":119,"modifiers":"CtrlShift"}}}"#,
            r#"{"Screenshot":{"enabled":true,"chord":{"key":32,"modifiers":"Alt"}}}"#,
        ] {
            assert!(decode(invalid.as_bytes()).is_err(), "{invalid}");
        }
        let mut both = defaults();
        let same = Binding {
            enabled: true,
            chord: default_chord(Action::Screenshot),
        };
        both.insert(Action::Screenshot, same);
        both.insert(Action::Record, same);
        assert!(decode(&serde_json::to_vec(&both).unwrap()).is_err());
    }

    #[test]
    fn a_rejected_file_is_kept_when_a_shortcut_changes() -> Result<()> {
        let dir = tempfile::tempdir_in(std::path::absolute("target")?)?;
        let path = dir.path().join(FILE);
        assert_eq!(load(&path)?, defaults());
        let newer = br#"{"Teleport":{"enabled":true,"chord":{"key":120,"modifiers":"Alt"}}}"#;
        std::fs::write(&path, newer)?;
        assert!(load(&path).is_err());
        settings::save(&path, &defaults())?;
        assert_eq!(std::fs::read(dir.path().join("shortcuts.json.bad"))?, newer);
        assert_eq!(load(&path)?, defaults());
        Ok(())
    }

    fn inactive() -> State {
        State {
            hwnd: 0,
            settings: defaults(),
            active: BTreeMap::new(),
            errors: BTreeMap::new(),
            file_error: None,
        }
    }

    #[test]
    fn compact_layout_fits_without_enabling_anything() {
        use crate::widgets::{CentralPanel, Frame, Pos2, RawInput, Rect, vec2};
        let ctx = Context::default();
        install(&ctx);
        let mut state = inactive();
        for width in [660., 410., 300.] {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    state.show(ui);
                    assert!(ui.min_rect().width() <= width + 1., "overflow at {width}");
                });
            });
        }
        assert_eq!(state.settings, defaults());
        assert!(state.active.is_empty());
    }

    #[test]
    fn configured_but_unregistered_bindings_have_no_hints_or_actions() {
        let mut state = inactive();
        state.settings.get_mut(&Action::Record).unwrap().enabled = true;
        assert_eq!(state.hint(Action::Record), None);
        assert_eq!(state.hint(Action::Menu), None);
        assert_eq!(state.poll(), None);
    }
}
