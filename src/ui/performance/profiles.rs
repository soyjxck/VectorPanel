//! Named HUD layouts can be linked by exact executable path. A game-specific
//! edit applies to its named layout, preserving the user's default layout.
use super::{hud::Layout, *};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Profiles {
    named: BTreeMap<String, Layout>,
    pub(super) bindings: BTreeMap<String, String>,
    #[serde(skip)]
    name: String,
}

impl Profiles {
    pub(super) fn empty(&self) -> bool {
        self.named.is_empty() && self.bindings.is_empty()
    }

    fn linked(&self, game: Option<&Path>) -> Option<&String> {
        self.bindings.get(game?.to_str()?)
    }

    pub(super) fn active(&self, game: Option<&Path>) -> Option<&Layout> {
        self.named.get(self.linked(game)?)
    }

    pub(super) fn edit<'a>(
        &'a mut self,
        game: Option<&Path>,
        base: &'a mut Layout,
    ) -> &'a mut Layout {
        let name = game
            .and_then(Path::to_str)
            .and_then(|path| self.bindings.get(path));
        name.and_then(|k| self.named.get_mut(k)).unwrap_or(base)
    }

    /// The layout can be gone by the time a game is chosen for it.
    pub(super) fn link(&mut self, name: String, game: String) -> bool {
        let exists = self.named.contains_key(&name);
        if exists {
            self.bindings.insert(game, name);
        }
        exists
    }

    pub(super) fn controls(
        &mut self,
        ui: &mut Ui,
        game: Option<&Path>,
        base: &mut Layout,
        picker: &mut Picker<(String, String)>,
    ) -> bool {
        let mut changed = false;
        card(ui)
            .inner_margin(Margin::symmetric(18, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(heading("HUD layouts", 17.));
                if let Some(name) = self.linked(game) {
                    ui.label(note(format!("Editing {name} for this game")));
                }
                ui.horizontal_wrapped(|ui| {
                    if !self.named.is_empty() {
                        ComboBox::from_id_salt("hud-presets")
                            .selected_text(if self.name.is_empty() {
                                "Saved layouts"
                            } else {
                                &self.name
                            })
                            .width(146.)
                            .truncate()
                            .show_ui(ui, |ui| {
                                for title in self.named.keys() {
                                    ui.selectable_value(&mut self.name, title.clone(), title);
                                }
                            });
                    }
                    ui.add(
                        TextEdit::singleline(&mut self.name)
                            .desired_width(155.)
                            .char_limit(36)
                            .hint_text("Layout name"),
                    );
                    let name = self.name.trim().to_owned();
                    let exists = self.named.contains_key(&name);
                    if ui
                        .add_enabled_ui(!name.is_empty(), |ui| {
                            regular(ui, if exists { "Update" } else { "Save layout" })
                        })
                        .inner
                        .clicked()
                    {
                        self.named
                            .insert(name.clone(), self.active(game).unwrap_or(base).clone());
                        changed = true;
                    }
                    if exists {
                        let linked = game
                            .and_then(Path::to_str)
                            .filter(|key| self.bindings.contains_key(*key));
                        if regular(
                            ui,
                            if linked.is_some() {
                                "Use for this game"
                            } else {
                                "Load"
                            },
                        )
                        .clicked()
                        {
                            if let Some(path) = linked {
                                self.bindings.insert(path.to_owned(), name.clone());
                            } else {
                                *base = self.named[&name].clone();
                            }
                            changed = true;
                        }
                        if ui
                            .add_enabled_ui(!picker.busy(), |ui| flat(ui, "Link game…"))
                            .inner
                            .clicked()
                        {
                            let name = name.clone();
                            picker.open(ui.ctx(), move || {
                                let path = rfd::FileDialog::new()
                                    .set_title("Choose a game for this HUD layout")
                                    .add_filter("Game executable", &["exe"])
                                    .pick_file()?;
                                Some((name, crate::running::key(path.to_str()?)?))
                            });
                        }
                        // A second click never confirms for another layout.
                        if ui
                            .push_id(&name, |ui| {
                                flat_twice(ui, "Remove layout", "Remove it and its links?")
                            })
                            .inner
                        {
                            self.named.remove(&name);
                            self.bindings.retain(|_, linked| linked != &name);
                            self.name.clear();
                            changed = true;
                        }
                    }
                });
                if !self.bindings.is_empty() {
                    ui.collapsing(format!("Linked games ({})", self.bindings.len()), |ui| {
                        self.bindings.retain(|path, name| {
                            let mut keep = true;
                            ui.horizontal_wrapped(|ui| {
                                let exe = Path::new(path)
                                    .file_name()
                                    .and_then(|f| f.to_str())
                                    .unwrap_or(path);
                                if flat(ui, "Unlink").clicked() {
                                    keep = false;
                                    changed = true;
                                }
                                ui.add(Label::new(note(format!("{exe} · {name}"))).truncate())
                                    .on_hover_text(path);
                            });
                            keep
                        });
                    });
                }
            });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_only_to_a_layout_that_still_exists() {
        let mut profiles = Profiles::default();
        let game = r"c:\games\game.exe";
        assert!(!profiles.link("Racing".into(), game.into()) && profiles.empty());
        profiles.named.insert("Racing".into(), Layout::default());
        assert!(profiles.link("Racing".into(), game.into()));
        assert_eq!(profiles.bindings[game], "Racing");
    }

    #[test]
    fn same_name_elsewhere_uses_global_layout() {
        let mut profiles = Profiles::default();
        let mut custom = Layout::default();
        custom.display = Some("secondary".into());
        profiles.named.insert("Racing".into(), custom.clone());
        profiles
            .bindings
            .insert(r"c:\games\game.exe".into(), "Racing".into());
        assert!(profiles.active(Some(Path::new(r"c:\games\game.exe"))) == Some(&custom));
        assert!(
            profiles
                .active(Some(Path::new(r"c:\users\game.exe")))
                .is_none()
        );
        assert!(profiles.active(None).is_none());
    }
}
