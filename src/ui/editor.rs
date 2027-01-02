use super::{
    draft::{Action, Draft, resettable},
    job::Job,
    programs::search,
    theme::*,
};
use crate::widgets::*;
use crate::{
    backups,
    profiles::{self, Change, Group, Setting, Snapshot, Spec},
    updater::data_dir,
};
use anyhow::Context as _;

#[derive(Default)]
pub struct Editor {
    pub current: Option<Snapshot>,
    pub changes: Vec<Change>,
    pub review: bool,
    pub error: Option<String>,
    pub message: Option<String>,
    pub filter: String,
    pub group: Option<Group>,
    pub(super) draft: Draft,
    pub(super) label: Option<String>,
    /// Overrides in the staged backup that this driver or GPU doesn't offer.
    pub(super) skipped: Vec<&'static str>,
    loading: Job<Loaded>,
    saving: Job<(Snapshot, bool)>,
}

struct Loaded {
    snapshot: Snapshot,
    /// Open it as another profile with this search text, instead of a reload.
    search: Option<String>,
}

impl Editor {
    pub fn open(&mut self, name: String, profile: Snapshot) {
        if self.changes.is_empty() {
            *self = Self {
                current: Some(profile),
                label: Some(name),
                ..Self::default()
            };
        }
    }
    pub fn reload(&mut self) {
        if !self.changes.is_empty() {
            return;
        }
        let current = self.current.clone();
        self.message = None;
        self.loading = Job::read(move || {
            let snapshot = current
                .as_ref()
                .map_or_else(|| profiles::read(None), profiles::reload)
                .context("Could not reload the profile")?;
            Ok(Loaded {
                snapshot,
                search: None,
            })
        });
    }
    /// Open the profile of a program, or the global one, with a search filled in.
    pub(super) fn find(&mut self, exe: Option<String>, search: &str) {
        let search = Some(search.to_owned());
        self.loading = Job::read(move || {
            let snapshot =
                profiles::read(exe.as_deref()).context("Could not read the driver profile")?;
            Ok(Loaded { snapshot, search })
        });
    }
    pub(super) fn loading(&self) -> bool {
        self.loading.busy()
    }
    pub(super) fn saving(&self) -> bool {
        self.saving.busy()
    }
    /// Call every frame, also while hidden. True when a save created a profile.
    pub(super) fn poll(&mut self, ctx: &Context) -> bool {
        // An edit made during a reload belongs to the values it was made on.
        if let Some(result) = self.loading.take(ctx)
            && self.changes.is_empty()
        {
            match result {
                Ok(Loaded {
                    snapshot,
                    search: Some(search),
                }) => {
                    self.open(snapshot.profile.clone(), snapshot);
                    self.filter = search;
                }
                Ok(Loaded { snapshot, .. }) => {
                    self.current = Some(snapshot);
                    self.error = None;
                }
                Err(e) => self.error = Some(format!("{e:#}")),
            }
        }
        match self.saving.take(ctx) {
            Some(Ok((updated, created))) => {
                self.current = Some(updated);
                self.discard();
                self.message = Some(
                    "Changes verified. Restart affected applications to use the new settings."
                        .into(),
                );
                created
            }
            Some(Err(e)) => {
                self.error = Some(format!("{e:#}"));
                false
            }
            None => false,
        }
    }
    fn discard(&mut self) {
        self.changes.clear();
        self.draft = Draft::default();
        self.skipped.clear();
        self.error = None;
        self.message = None;
    }
    fn global(&mut self) {
        if self.changes.is_empty() {
            *self = Self::default();
            self.reload();
        }
    }
    pub(super) fn backup(&self, driver: &str, automatic: bool) -> anyhow::Result<()> {
        let Some(snapshot) = &self.current else {
            anyhow::bail!("Load a profile to back up its settings.")
        };
        backups::save(&data_dir()?.join("backups"), driver, snapshot, automatic)
    }
    fn apply(&mut self, driver: &str) {
        let Some(snapshot) = self.current.clone() else {
            return;
        };
        let (driver, changes) = (driver.to_owned(), self.changes.clone());
        self.error = None;
        self.message = None;
        self.saving = Job::write(move || {
            backups::save(&data_dir()?.join("backups"), &driver, &snapshot, true)?;
            profiles::apply(&snapshot, &changes)
        });
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        driver: &str,
        programs: &mut super::programs::Programs,
        dsr: &mut super::dsr::Panel,
    ) -> bool {
        // The save works on a copy of the staged edits, so they can't change now.
        if self.saving() {
            ui.disable();
        }
        let mut browse = false;
        let clean = self.changes.is_empty();
        let global = self
            .current
            .as_ref()
            .is_none_or(|s| !s.named && s.exe.is_none());
        title(ui, "3D settings", "", |ui| {
            ui.add_enabled_ui(clean, |ui| {
                if regular(ui, "Reload").clicked() {
                    self.reload();
                }
                if ui
                    .add_enabled(
                        self.current.is_some(),
                        Button::new(heading("Back up", 13.5)).min_size(vec2(40., 35.)),
                    )
                    .clicked()
                {
                    self.message = None;
                    self.error = None;
                    match self.backup(driver, false) {
                        Ok(()) => self.message = Some("Saved this profile to Backups.".into()),
                        Err(e) => self.error = Some(format!("Backup failed. {e:#}")),
                    }
                }
                ui.separator();
                if segment(ui, "Program settings", !global)
                    .on_hover_text("Choose a game or app to override global defaults.")
                    .clicked()
                {
                    browse = true;
                }
                if segment(ui, "Global settings", global)
                    .on_hover_text("These defaults apply unless a program overrides them.")
                    .clicked()
                    && !global
                {
                    programs.cancel_open();
                    self.global();
                }
            })
            .response
            .on_disabled_hover_text("Review or discard pending changes first.");
        });
        // Always one scope, so the ids below it stay the same and a drag or the
        // scroll position survives a message that appears or goes away.
        ui.scope(|ui| {
            if self.saving() {
                status(ui, "Saving driver settings…", Tone::Info);
            } else if let Some(e) = &self.error {
                status(ui, e, Tone::Error);
            } else if let Some(msg) = &self.message {
                status(ui, msg, Tone::Success);
            } else if self.current.is_none() && self.loading() {
                status(ui, "Opening the driver profile…", Tone::Info);
            }
        });
        let per_game = self
            .current
            .as_ref()
            .is_some_and(|s| s.exe.is_some() || s.named);
        if per_game && ui.available_width() >= 870. {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 14.;
                let width = (ui.available_width() * 0.245).clamp(210., 310.);
                let candidate = ui
                    .allocate_ui_with_layout(
                        vec2(width, ui.available_height()),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(width);
                            programs.side_list(ui, clean, self.current.as_ref())
                        },
                    )
                    .inner;
                if let Some((name, snap)) = candidate {
                    let group = self.group;
                    self.open(name, snap);
                    self.group = group;
                }
                ui.allocate_ui_with_layout(
                    ui.available_size(),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 9.;
                        self.controls(ui, dsr);
                    },
                );
            });
        } else {
            self.controls(ui, dsr);
        }
        browse
    }

    fn controls(&mut self, ui: &mut Ui, dsr: &mut super::dsr::Panel) {
        let clean = self.changes.is_empty();
        let Some(snap) = &self.current else {
            return;
        };
        let program = snap.exe.is_some() || snap.named;
        let tools = |ui: &mut Ui,
                     filter: &mut String,
                     group: Option<Group>,
                     dsr: &mut super::dsr::Panel| {
            right(ui, |ui| {
                if group == Some(Group::Dsr) {
                    if regular(ui, "Refresh displays").clicked() {
                        dsr.reset();
                        dsr.refresh();
                    }
                } else {
                    search(ui, filter, "Search settings", 218.);
                }
            });
        };
        if program {
            let name = self.label.as_ref().unwrap_or(&snap.profile);
            let detail = match &snap.exe {
                Some(exe) if name == &snap.profile => {
                    profiles::program_name(exe).unwrap_or(exe).to_owned()
                }
                Some(exe) => format!(
                    "{}   ·   {}",
                    profiles::program_name(exe).unwrap_or(exe),
                    snap.profile
                ),
                None => "NVIDIA driver profile".into(),
            };
            ui.horizontal(|ui| {
                let w = ui.available_width() - 242.;
                let title_width = ui.fonts_mut(|f| {
                    f.layout_no_wrap(name.clone(), bold(18.), Color32::PLACEHOLDER)
                        .size()
                        .x
                        + 8.
                });
                let occupied = title_width.min(w * 0.58);
                ui.add_sized(
                    [occupied, 26.],
                    Label::new(heading(name, 18.)).halign(Align::Min).truncate(),
                )
                .on_hover_text(name);
                ui.allocate_ui_with_layout(
                    vec2(w - occupied, 26.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(Label::new(note(detail)).truncate())
                            .on_hover_text(snap.exe.as_ref().unwrap_or(&snap.profile));
                    },
                );
                tools(ui, &mut self.filter, self.group, dsr);
            });
        }
        let has_dlss = snap
            .settings
            .iter()
            .any(|s| profiles::spec(s.id).is_some_and(|s| s.group == Group::Dlss));
        if !has_dlss && self.group == Some(Group::Dlss) {
            self.group = None;
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            for (group, title) in [
                (None, "All"),
                (Some(Group::Dlss), "DLSS"),
                (Some(Group::Dsr), "DSR"),
                (Some(Group::Performance), "Performance"),
                (Some(Group::Quality), "Quality"),
                (Some(Group::Display), "Display"),
                (Some(Group::Advanced), "Advanced"),
            ] {
                if group == Some(Group::Dlss) && !has_dlss {
                    continue;
                }
                if segment(ui, title, group == self.group).clicked() {
                    self.group = group;
                    self.filter.clear();
                }
            }
            if !program {
                tools(ui, &mut self.filter, self.group, dsr);
            }
        });
        ui.add_space(5.);
        if self.group == Some(Group::Dsr) {
            if !clean {
                status(
                    ui,
                    "Review or discard the pending driver edits before configuring a display rule.",
                    Tone::Warning,
                );
                ui.horizontal(|ui| {
                    if primary(ui, "Review changes").clicked() {
                        self.review = true;
                    }
                    if flat(ui, "Discard").clicked() {
                        self.changes.clear();
                        self.draft = Default::default();
                        self.skipped.clear();
                    }
                });
            } else if snap.named {
                status(
                    ui,
                    "Game rules need a local executable. Choose the installed game from Games & apps.",
                    Tone::Warning,
                );
            } else {
                let name = self.label.as_deref().unwrap_or(&snap.profile);
                dsr.show_in_profile(ui, snap.exe.as_deref().map(|path| (path, name)));
            }
            return;
        }
        let filter = self.filter.trim().to_lowercase();
        let settings: Vec<_> = snap
            .settings
            .iter()
            .filter_map(|s| Some((profiles::spec(s.id)?, s)))
            .filter(|(spec, _)| {
                !spec.hidden
                    && self.group.is_none_or(|g| g == spec.group)
                    && (filter.is_empty()
                        || spec.name.to_lowercase().contains(&filter)
                        || spec.description.to_lowercase().contains(&filter)
                        || (spec.group == Group::Dlss && "dlss".contains(&filter)))
            })
            .collect();
        let reset: Vec<_> = settings
            .iter()
            .filter(|(_, s)| resettable(s, snap))
            .map(|(_, s)| (s.id, Action::Reset))
            .collect();
        let mut edits = vec![];
        let mut panel = card(ui).inner_margin(Margin::symmetric(14, 12)).begin(ui);
        {
            let ui = &mut panel.content_ui;
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add_space(2.);
                if self.group == Some(Group::Dlss) {
                    ui.label(note(
                        "Requires in-game DLSS support. Linked overrides appear in Review changes.",
                    ));
                } else {
                    ui.label(heading(format!("{} settings", settings.len()), 15.));
                    let count = reset.len();
                    let label = if count == 1 {
                        "1 override".to_owned()
                    } else {
                        format!("{count} overrides")
                    };
                    badge(
                        ui,
                        &label,
                        if count == 0 {
                            Tone::Muted
                        } else {
                            Tone::Success
                        },
                    );
                    if program {
                        ui.label(note("Reset restores the NVIDIA preset or global value."));
                    }
                }
            });
            rule(ui);
            // Reserve the action bar so long lists scroll below the category controls.
            let height = (ui.available_height() - 40. - 3. * ui.spacing().item_spacing.y).max(60.);
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), height),
                Layout::top_down(Align::Min),
                |ui| {
                    ScrollArea::vertical()
                        .id_salt(("setting-list", &snap.profile, &filter, self.group))
                        .auto_shrink([false, false])
                        .max_height(height)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 0.;
                            if settings.is_empty() {
                                ui.label(note(
                                    "No matches. Check the category or try a different search.",
                                ));
                            }
                            for (index, (spec, s)) in settings.into_iter().enumerate() {
                                if index > 0 {
                                    rule(ui);
                                }
                                let pending = self.changes.iter().find(|c| c.id == s.id);
                                let owner = self.draft.source(s.id);
                                if let Some(next) =
                                    setting_row(ui, spec, s, pending, resettable(s, snap), owner)
                                {
                                    edits.push((s.id, next));
                                }
                            }
                        });
                },
            );

            rule(ui);
            ui.horizontal(|ui| {
                if clean {
                    if ui
                    .add_enabled_ui(!reset.is_empty(), |ui| regular(ui, "Reset shown overrides"))
                    .inner
                    .on_hover_text(
                        "Stage resets for the overrides in this list. Review them before saving.",
                    )
                    .clicked()
                {
                    edits = reset;
                }
                } else {
                    badge(
                        ui,
                        &format!("{} pending", self.changes.len()),
                        Tone::Warning,
                    );
                }
                right(ui, |ui| {
                    if ui
                        .add_enabled_ui(!clean, |ui| primary(ui, "Review changes"))
                        .inner
                        .clicked()
                    {
                        self.review = true;
                    }
                    if !clean && flat(ui, "Discard").clicked() {
                        self.changes.clear();
                        self.draft = Draft::default();
                        self.skipped.clear();
                        self.error = None;
                        self.message = None;
                    }
                });
            });
        }
        panel.end(ui);
        if !edits.is_empty() {
            self.message = None;
            self.error = self
                .draft
                .stage(snap, &mut self.changes, &edits)
                .err()
                .map(|e| format!("{e:#}"));
        }
    }
    pub fn confirm(&mut self, ctx: &Context, driver: &str) {
        let Some(snap) = &self.current else { return };
        let mut apply_now = false;
        let dismissed = modal(ctx, "review-profile", |ui| {
            ui.label(heading("Review driver changes", 22.));
            ui.label(
                heading(
                    if !snap.named && snap.exe.is_none() {
                        "Global profile".into()
                    } else {
                        snap.profile.clone()
                    },
                    15.,
                )
                .color(palette(ui).dim),
            );
            if let Some(path) = &snap.exe {
                ui.add(Label::new(note(path)).truncate())
                    .on_hover_text(path);
            }
            if snap.named || snap.exe.is_some() {
                ui.label(note(
                    "This NVIDIA profile may be shared by multiple programs.",
                ));
            }
            ui.add_space(5.);
            ScrollArea::vertical().max_height(240.).show(ui, |ui| {
                for c in &self.changes {
                    let Some(s) = snap.settings.iter().find(|s| s.id == c.id) else {
                        continue;
                    };
                    let Some(spec) = profiles::spec(c.id) else {
                        continue;
                    };
                    rule(ui);
                    let owner = self.draft.source(s.id);
                    let name = if let Some(linked) = profiles::spec(owner).filter(|_| owner != s.id)
                    {
                        format!("{}   ·   linked to {}", spec.name, linked.name)
                    } else {
                        spec.name.into()
                    };
                    ui.label(heading(name, 14.));
                    let after = c
                        .value
                        .map(|v| describe(spec, v))
                        .unwrap_or_else(|| "Driver default / inherited".into());
                    let before = current_text(spec, s);
                    let source = if s.overridden {
                        ""
                    } else {
                        " (inherited or preset)"
                    };
                    ui.label(note(format!("{before}{source}    →    {after}")));
                }
            });
            if !self.skipped.is_empty() {
                status(ui, &unavailable(&self.skipped), Tone::Warning);
            }
            ui.add_space(8.);
            ui.label(note(
                "VectorPanel will back up your settings before applying changes. Resetting an override restores the NVIDIA preset or inherited value.",
            ));
            ui.add_space(8.);
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    apply_now = primary(ui, "Apply changes").clicked();
                    if flat(ui, "Cancel").clicked() {
                        self.review = false;
                    }
                })
            });
        });
        if dismissed || apply_now {
            self.review = false;
        }
        if apply_now {
            self.apply(driver);
        }
    }
}

/// For a backup with overrides that can't be restored here.
pub(super) fn unavailable(skipped: &[&str]) -> String {
    format!(
        "Not available with this driver or GPU, so not restored: {}.",
        skipped.join(", ")
    )
}

fn describe(spec: &Spec, value: u32) -> String {
    if let Some((_, name)) = spec.choices.iter().find(|(v, _)| value == *v) {
        return (*name).into();
    }
    if let Some((min, max, unit)) = spec.numeric
        && (min..=max).contains(&value)
    {
        return format!("{value} {unit}");
    }
    format!("Custom (0x{value:08X})")
}

pub(super) fn current_text(spec: &Spec, s: &Setting) -> String {
    if s.implicit {
        "Driver default".into()
    } else {
        describe(spec, s.value)
    }
}

fn setting_row(
    ui: &mut Ui,
    spec: &Spec,
    s: &Setting,
    change: Option<&Change>,
    can_reset: bool,
    owner: u32,
) -> Option<Action> {
    let mut action = None;
    let staged = change.is_some();
    let reset = change.is_some_and(|c| c.value.is_none());
    let value = change.and_then(|p| p.value).unwrap_or(s.value);
    let locked = s.overridden && !spec.allows(s.value);
    let width = ui.available_width();
    ui.push_id(spec.id, |ui| {
        Frame::new()
            .fill(if staged {
                palette(ui).amber.gamma_multiply(0.08)
            } else {
                palette(ui).surface
            })
            .inner_margin(Margin::symmetric(9, 9))
            .corner_radius(14)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 2.;
                ui.horizontal(|ui| {
                    let info_width = (ui.available_width() - 316.).max(100.);
                    ui.allocate_ui_with_layout(
                        vec2(info_width, 44.),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(info_width);
                            ui.spacing_mut().interact_size.y = 20.;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.;
                                ui.add(Label::new(heading(spec.name, 14.5)).truncate())
                                    .on_hover_text(spec.name);
                                if staged || can_reset {
                                    dot(ui, if staged { Tone::Warning } else { Tone::Success });
                                }
                            });
                            let desc = if owner != s.id && staged {
                                "Linked change. Undo also removes the edit that requested it."
                            } else if locked {
                                "Unsupported custom override. Preserved as read-only."
                            } else {
                                spec.description
                            };
                            let label = Label::new(note(desc).size(12.5));
                            ui.add(if width > 820. {
                                label.truncate()
                            } else {
                                label.wrap()
                            })
                            .on_hover_text(desc);
                        },
                    );
                    right(ui, |ui| {
                        let button = if staged { "Undo" } else { "Reset" };
                        if ui
                            .add_enabled(
                                staged || can_reset && !locked,
                                Button::new(note(button))
                                    .frame(false)
                                    .min_size(vec2(51., 30.)),
                            )
                            .on_hover_text(if staged {
                                if owner != s.id {
                                    "Undo the edit that changed this value"
                                } else {
                                    "Undo this edit"
                                }
                            } else {
                                "Remove this override"
                            })
                            .clicked()
                        {
                            action = Some(if staged { Action::Undo } else { Action::Reset });
                        }
                        ui.add_enabled_ui(!locked && !reset, |ui| {
                            if reset {
                                ui.label(note("Reset to default").color(palette(ui).amber));
                                return;
                            }
                            let label = if staged {
                                describe(spec, value)
                            } else {
                                current_text(spec, s)
                            };
                            let mut width = 226.;
                            let number = spec.numeric.filter(|(min, max, _)| {
                                (*min..=*max).contains(&value)
                                    && (staged || !s.implicit || spec.default.is_some())
                            });
                            if let Some((min, max, unit)) = number
                                && !locked
                            {
                                let mut n = value;
                                if ui
                                    .add_sized(
                                        [86., 32.],
                                        DragValue::new(&mut n)
                                            .range(min..=max)
                                            .speed(1.)
                                            .suffix(format!(" {unit}")),
                                    )
                                    .on_hover_text(format!(
                                        "Drag or click to enter {min}–{max} {unit}"
                                    ))
                                    .changed()
                                {
                                    action = Some(Action::Set(n));
                                }
                                if spec.choices.is_empty() {
                                    if !staged && s.implicit {
                                        ui.label(note("Driver default"));
                                    }
                                    return;
                                }
                                width = 126.;
                            }
                            let label = if number.is_some() && !locked {
                                "Custom".into()
                            } else {
                                label
                            };
                            ComboBox::from_id_salt("value")
                                .selected_text(label.as_str())
                                .width(width)
                                .truncate()
                                .show_ui(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 4.;
                                    for &(v, option) in spec.choices {
                                        if ui.selectable_label(v == value, option).clicked() {
                                            action = Some(Action::Set(v));
                                        }
                                    }
                                    if let Some((min, max, unit)) = spec.numeric
                                        && ui
                                            .selectable_label(
                                                number.is_some(),
                                                format!("Custom ({min}–{max} {unit})"),
                                            )
                                            .clicked()
                                    {
                                        let initial = if unit == "FPS" {
                                            60
                                        } else if min == 0 {
                                            50
                                        } else {
                                            67
                                        };
                                        action = Some(Action::Set(if number.is_some() {
                                            value
                                        } else {
                                            initial.clamp(min, max)
                                        }));
                                    }
                                })
                                .response
                                .on_hover_text(label);
                        });
                    });
                });
            });
    });
    action
}
