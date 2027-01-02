//! Selecting an executable only opens a draft. Opt-in is always explicit.
use crate::widgets::*;
use crate::{
    game_overlay::policy::{Catalog, Mode},
    ui::{picker::Picker, programs, theme::*},
};
use std::path::{Path, PathBuf};

const APPROVAL: &str =
    "I’ve confirmed this game includes and permits VectorPanel’s native renderer.";

pub(super) enum Rules {
    List(Picker),
    Library(String),
    Edit(Draft),
}

impl Default for Rules {
    fn default() -> Self {
        Self::List(Picker::default())
    }
}

pub(super) struct Draft {
    path: PathBuf,
    mode: Mode,
    approved: bool,
    error: Option<String>,
}

fn label(mode: Mode) -> &'static str {
    match mode {
        Mode::Desktop => "Desktop only",
        Mode::Automatic => "Automatic",
        Mode::InGameOnly => "In-game only",
    }
}

impl Draft {
    fn new(path: PathBuf, rules: &Catalog) -> Self {
        Self {
            mode: rules.mode(&path),
            path,
            approved: false,
            error: None,
        }
    }

    fn select(&mut self, mode: Mode) {
        if self.mode != mode {
            self.mode = mode;
            self.approved = false;
            self.error = None;
        }
    }

    fn can_save(&self) -> bool {
        self.mode == Mode::Desktop || self.approved
    }

    fn edit(&mut self, ui: &mut Ui, rules: &mut Catalog) -> Option<bool> {
        ui.label(heading(self.path.display().to_string(), 14.));
        ui.horizontal_wrapped(|ui| {
            for mode in [Mode::Desktop, Mode::Automatic, Mode::InGameOnly] {
                if segment(ui, label(mode), self.mode == mode).clicked() {
                    self.select(mode);
                }
            }
        });
        ui.label(note(match self.mode {
            Mode::Desktop => "Keep the menu outside this game. Use windowed or borderless mode to see it.",
            Mode::Automatic => "Use the game’s native integration when available. Fall back to the desktop menu in windowed or borderless mode.",
            Mode::InGameOnly => "Show the menu only through the game’s native integration. Without it, Alt+Z won’t open a menu.",
        }));
        if self.mode != Mode::Desktop {
            ui.label(note(
                "If you’re unsure about anti-cheat compatibility, keep Desktop only.",
            ));
            ui.checkbox(&mut self.approved, APPROVAL);
        }
        if let Some(error) = &self.error {
            status(ui, error, Tone::Error);
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled_ui(self.can_save(), |ui| primary(ui, "Save choice"))
                .inner
                .clicked()
            {
                match rules.set(self.path.clone(), self.mode) {
                    Ok(()) => return Some(true),
                    Err(error) => self.error = Some(format!("{error:#}")),
                }
            }
            if regular(ui, "Cancel").clicked() {
                return Some(false);
            }
            if rules.entries().iter().any(|e| e.path == self.path)
                && flat(ui, "Remove choice")
                    .on_hover_text("Restore the desktop default")
                    .clicked()
            {
                return Some(rules.remove(&self.path));
            }
            None
        })
        .inner
    }
}

impl Rules {
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        programs: &mut programs::Programs,
        rules: &mut Catalog,
    ) -> bool {
        rule(ui);
        ui.label(heading("Per-game overlay", 15.));
        match self {
            Self::Edit(draft) => {
                if let Some(changed) = draft.edit(ui, rules) {
                    *self = Self::default();
                    return changed;
                }
            }
            Self::Library(query) => {
                let entries = programs.overlay_programs(ui.ctx());
                if let Some(path) = library_picker(ui, entries, query) {
                    *self = Self::Edit(Draft::new(path, rules));
                } else if regular(ui, "Cancel").clicked() {
                    *self = Self::default();
                }
            }
            Self::List(picker) => {
                let mut library = false;
                // Leaving the list would lose the choice made in the dialog.
                let chosen = ui
                    .add_enabled_ui(!picker.busy(), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            library = regular(ui, "Choose from Games & apps").clicked();
                            if regular(ui, "Browse for .exe").clicked()
                                && !cfg!(feature = "ui-smoke-test")
                            {
                                picker.open(ui.ctx(), || {
                                    rfd::FileDialog::new()
                                        .set_title("Choose the game executable")
                                        .add_filter("Game executable", &["exe"])
                                        .pick_file()
                                });
                            }
                        });
                        saved_choices(ui, rules)
                    })
                    .inner;
                if let Some(path) = picker.take().or(chosen) {
                    *self = Self::Edit(Draft::new(path, rules));
                } else if library {
                    *self = Self::Library(String::new());
                }
            }
        }
        false
    }
}

fn saved_choices(ui: &mut Ui, rules: &Catalog) -> Option<PathBuf> {
    let entries = rules.entries();
    if entries.is_empty() {
        return None;
    }
    let narrow = ui.available_width() < 445.;
    let mut selected = None;
    ScrollArea::vertical()
        .id_salt("overlay-choices")
        .max_height(196.)
        .show_rows(
            ui,
            programs::row_height(narrow),
            entries.len(),
            |ui, rows| {
                for entry in &entries[rows] {
                    let path = entry.path.display().to_string();
                    let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
                    let mode = label(entry.mode);
                    let (title, tag) = if narrow {
                        (format!("{mode}  ·  {name}"), "")
                    } else {
                        (name.into_owned(), mode)
                    };
                    if programs::program_row(ui, &title, &path, tag, None, false)
                        .on_hover_text(format!("Edit or remove this choice\n{path}"))
                        .clicked()
                    {
                        selected = Some(entry.path.clone());
                    }
                }
            },
        );
    selected
}

fn library_picker(
    ui: &mut Ui,
    entries: &[crate::library::Program],
    query: &mut String,
) -> Option<PathBuf> {
    programs::search(
        ui,
        query,
        "Search games, apps or paths",
        ui.available_width(),
    );
    let filter = query.trim().to_lowercase();
    let matches: Vec<_> = entries
        .iter()
        .filter(|p| {
            Path::new(&p.exe).is_absolute()
                && (filter.is_empty()
                    || p.name.to_lowercase().contains(&filter)
                    || p.exe.to_lowercase().contains(&filter))
        })
        .collect();
    if matches.is_empty() {
        ui.label(note(
            "No matching programs yet. You can also browse for a game executable.",
        ));
        return None;
    }
    let mut choice = None;
    ScrollArea::vertical()
        .id_salt(("overlay-picker", &filter))
        .max_height(235.)
        .show_rows(ui, programs::row_height(true), matches.len(), |ui, rows| {
            for index in rows {
                let p = matches[index];
                if programs::program_row(ui, &p.name, &p.exe, "", None, false)
                    .on_hover_text(&p.exe)
                    .clicked()
                {
                    choice = Some(PathBuf::from(&p.exe));
                }
            }
        });
    choice
}

#[cfg(test)]
mod tests {
    use super::*;

    // Locate each control by its rendered text, independent of font size or wrapping.
    fn click(ctx: &Context, text: &str, mut show: impl FnMut(&mut Ui) -> bool) -> bool {
        let mut changed = false;
        let mut frame = |events| {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(620., 520.))),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                CentralPanel::default().show(ctx, |ui| changed |= show(ui));
            })
        };
        let pos = frame(vec![])
            .shapes
            .into_iter()
            .find_map(|s| match s.shape {
                Shape::Text(t) if t.galley.text() == text => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Missing control {text}"));
        for pressed in [true, false] {
            frame(vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                },
            ]);
        }
        changed
    }

    #[test]
    fn library_search_selects_the_exact_installation() {
        let ctx = Context::default();
        crate::ui::theme::install(&ctx);
        let entries =
            [r"C:\Game\play.exe", r"D:\Games\Game\play.exe"].map(|exe| crate::library::Program {
                name: "Sample".into(),
                exe: exe.into(),
                game: true,
                source: "Test".into(),
                steam_id: None,
            });
        let mut query = String::from(r"d:\games");
        let mut selected = None;
        assert!(click(&ctx, "Sample", |ui| {
            selected = library_picker(ui, &entries, &mut query);
            selected.is_some()
        }));
        assert_eq!(selected, Some(PathBuf::from(&entries[1].exe)));
    }

    #[test]
    fn editing_requires_approval_and_removal_reverts_to_desktop() {
        let ctx = Context::default();
        crate::ui::theme::install(&ctx);
        let mut programs = programs::Programs::default();
        let mut rules = Catalog::default();
        let path = Path::new(r"C:\Game\game.exe");
        let mut view = Rules::Edit(Draft::new(path.into(), &rules));
        let mut press =
            |text, rules: &mut Catalog| click(&ctx, text, |ui| view.show(ui, &mut programs, rules));
        assert!(!press("Automatic", &mut rules));
        assert!(!press("Save choice", &mut rules));
        assert!(rules.entries().is_empty());
        assert!(!press(APPROVAL, &mut rules));
        assert!(press("Save choice", &mut rules));
        assert_eq!(rules.mode(path), Mode::Automatic);
        assert!(!press("game.exe", &mut rules));
        assert!(!press("Desktop only", &mut rules));
        assert!(!press("Cancel", &mut rules));
        assert_eq!(rules.mode(path), Mode::Automatic);
        assert!(!press("game.exe", &mut rules));
        assert!(press("Remove choice", &mut rules));
        assert!(rules.entries().is_empty());
        assert_eq!(rules.mode(path), Mode::Desktop);
    }

    #[test]
    fn approval_is_scoped_to_the_selected_executable_and_mode() {
        let rules = Catalog::default();
        let mut edit = Draft::new(r"C:\Game\game.exe".into(), &rules);
        assert_eq!(edit.mode, Mode::Desktop);
        assert!(edit.can_save());
        edit.select(Mode::Automatic);
        assert!(!edit.can_save());
        edit.approved = true;
        assert!(edit.can_save());
        edit.select(Mode::InGameOnly);
        assert!(!edit.can_save());
        edit.approved = true;
        let mut other = Draft::new(r"D:\Game\game.exe".into(), &rules);
        other.select(Mode::InGameOnly);
        assert!(!other.can_save());
        edit.select(Mode::Desktop);
        assert!(edit.can_save());
        assert_eq!(rules.mode(&edit.path), Mode::Desktop);
        assert!(rules.entries().is_empty());
    }
}
