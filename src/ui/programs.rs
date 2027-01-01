mod covers;
mod grid;
use super::{icons::Icons, theme::*};
use crate::widgets::*;
use crate::{
    library::{self, Program, Sources},
    profiles::{self, DriverProfile, Snapshot},
    updater::data_dir,
};
use anyhow::{Context as _, Result};
use std::{collections::HashSet, fs, path::Path, sync::mpsc, thread, time::Duration};

#[derive(Default, Clone, Copy, PartialEq, Eq, Hash)]
enum Filter {
    #[default]
    Library,
    Installed,
    Games,
    Apps,
    Profiles,
}

enum Discovery {
    Local(Vec<Program>, Option<String>),
    Profiles(Result<Vec<DriverProfile>>),
}

#[derive(Default)]
pub struct Programs {
    pub(super) preset: Option<&'static crate::catalog::Game>,
    installed_ids: Option<HashSet<&'static str>>,
    sources: Sources,
    local: Vec<Program>,
    driver: Vec<DriverProfile>,
    scan: Option<mpsc::Receiver<Discovery>>,
    loaded: bool,
    icons: Icons,
    grid: grid::Grid,
    filter: Filter,
    query: String,
    error: Option<String>,
    driver_error: Option<String>,
}

// Keep explicit program selections separate from optional library history.
fn manual_paths() -> Result<Vec<String>> {
    let path = data_dir()?.join("programs.json");
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).context("Invalid saved program list")?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}
fn remember(exe: &str) -> Result<()> {
    let mut paths = manual_paths()?;
    if paths.iter().any(|p| p.eq_ignore_ascii_case(exe)) {
        return Ok(());
    }
    paths.push(exe.into());
    save_manual(&paths)
}

fn forget(exe: &str) -> Result<()> {
    let mut paths = manual_paths()?;
    paths.retain(|p| !p.eq_ignore_ascii_case(exe));
    save_manual(&paths)
}

fn save_manual(paths: &[String]) -> Result<()> {
    let dir = data_dir()?;
    fs::create_dir_all(&dir)?;
    let tmp = tempfile::NamedTempFile::new_in(&dir)?;
    serde_json::to_writer_pretty(tmp.as_file(), paths)?;
    tmp.as_file().sync_all()?;
    tmp.persist(dir.join("programs.json"))?;
    Ok(())
}

fn add_manual(list: &mut Vec<Program>, exe: &str) {
    let path = Path::new(exe);
    if !path.is_absolute()
        || profiles::program_name(exe).is_err()
        || list.iter().any(|p| p.exe.eq_ignore_ascii_case(exe))
        || !path.is_file()
    {
        return;
    }
    let name = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    list.push(Program {
        steam_id: None,
        name,
        exe: exe.into(),
        game: false,
        source: "Added manually".into(),
    });
}
fn sort(list: &mut [Program]) {
    list.sort_by_cached_key(|p| (p.name.to_lowercase(), p.exe.to_lowercase()));
}
fn match_text(filter: &str, text: &str) -> bool {
    filter.is_empty() || text.to_lowercase().contains(filter)
}

impl Programs {
    pub(super) fn overlay_programs(&mut self, ctx: &Context) -> &[Program] {
        self.start();
        self.poll(ctx);
        &self.local
    }

    pub(super) fn set_sources(&mut self, sources: &Sources) {
        if self.sources != *sources {
            self.sources = *sources;
            self.local.retain(|p| p.source == "Added manually");
            self.installed_ids = None;
            self.loaded = false;
        }
    }

    pub(super) fn detection(&mut self, ui: &mut Ui, sources: &mut Sources) -> bool {
        self.poll(ui.ctx());
        let mut changed = false;
        ui.label(note(
            "Choose where to look for programs. Manual entries and NVIDIA profiles stay available.",
        ));
        let columns = (ui.available_width() / 190.).floor().clamp(1., 3.) as usize;
        ui.columns(columns, |cols| {
            for (i, (value, label)) in [
                (&mut sources.steam, "Steam"),
                (&mut sources.epic, "Epic Games"),
                (&mut sources.gog, "GOG"),
                (&mut sources.xbox, "Xbox"),
                (&mut sources.ubisoft, "Ubisoft Connect"),
                (&mut sources.store, "Microsoft Store"),
                (&mut sources.shortcuts, "Start menu"),
                (&mut sources.desktop, "Desktop apps"),
                (&mut sources.running, "Open windows"),
            ]
            .into_iter()
            .enumerate()
            {
                changed |= toggle(&mut cols[i % columns], value, label).changed();
            }
        });
        if self.sources != *sources {
            self.set_sources(sources);
            self.scan();
        }
        ui.horizontal(|ui| {
            if self.scan.is_some() {
                ui.spinner();
                ui.label(note("Scanning programs…"));
            } else if self.loaded {
                let games = self.local.iter().filter(|p| p.game).count();
                ui.label(note(format!(
                    "{} programs found   ·   {games} marked as games",
                    self.local.len()
                )));
            } else {
                ui.label(note("Scans run locally on this PC."));
            }
            right(ui, |ui| {
                if ui
                    .add_enabled_ui(self.scan.is_none(), |ui| regular(ui, "Rescan"))
                    .inner
                    .clicked()
                {
                    self.scan();
                    ui.ctx().request_repaint();
                }
            });
        });
        if let Some(error) = &self.error {
            status(ui, error, Tone::Error);
        }
        self.library_settings(ui);
        changed
    }

    pub fn start(&mut self) {
        if !self.loaded && self.scan.is_none() {
            self.scan();
        }
    }
    pub fn refresh_profiles(&mut self) {
        self.loaded = false;
    }
    fn scan(&mut self) {
        if self.scan.is_some() {
            return;
        }
        self.error = None;
        self.driver_error = None;
        let (tx, rx) = mpsc::channel();
        self.scan = Some(rx);
        self.loaded = true;
        let t = tx.clone();
        thread::spawn(move || {
            let _ = t.send(Discovery::Profiles(profiles::driver_profiles()));
        });
        let sources = self.sources;
        let folders = self.grid.prefs.folders.clone();
        thread::spawn(move || {
            let mut list = library::discover_in(sources, &folders);
            let error = match manual_paths() {
                Ok(paths) => {
                    for exe in paths {
                        add_manual(&mut list, &exe);
                    }
                    sort(&mut list);
                    None
                }
                Err(e) => Some(format!("Unable to read added programs. {e:#}")),
            };
            let _ = tx.send(Discovery::Local(list, error));
        });
    }
    pub(super) fn installed(&mut self, ctx: &Context) -> Option<&HashSet<&'static str>> {
        self.start();
        self.poll(ctx);
        if self.scan.is_some() && self.local.is_empty() {
            return None;
        }
        Some(self.installed_ids.get_or_insert_with(|| {
            self.local
                .iter()
                .filter_map(crate::catalog::matched)
                .map(|g| g.id.as_str())
                .collect()
        }))
    }
    pub(super) fn installed_game(&self, exe: &str) -> Option<&'static crate::catalog::Game> {
        if let Some(p) = self.local.iter().find(|p| p.exe.eq_ignore_ascii_case(exe)) {
            crate::catalog::matched(p)
        } else {
            crate::catalog::for_exe(exe)
        }
    }
    fn poll(&mut self, ctx: &Context) {
        if let Some(rx) = &self.scan {
            loop {
                match rx.try_recv() {
                    // If preferences changed mid-scan, drain this worker and run
                    // one replacement scan using the latest selection.
                    Ok(_) if !self.loaded => continue,
                    Ok(Discovery::Local(v, error)) => {
                        self.installed_ids = None;
                        self.local = v;
                        self.error = error;
                    }
                    Ok(Discovery::Profiles(Ok(v))) => self.driver = v,
                    Ok(Discovery::Profiles(Err(e))) => {
                        self.driver_error = Some(format!("Could not read NVIDIA profiles. {e:#}"))
                    }
                    Err(mpsc::TryRecvError::Empty) => {
                        ctx.request_repaint_after(Duration::from_millis(80));
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.scan = None;
                        if !self.loaded {
                            self.scan();
                            ctx.request_repaint();
                        }
                        break;
                    }
                }
            }
        }
    }
    fn browse(&mut self) -> Result<Option<(String, Snapshot)>> {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Choose the game's rendering executable")
            .add_filter("Windows applications", &["exe"])
            .pick_file()
        else {
            return Ok(None);
        };
        let exe = path
            .to_str()
            .context("Invalid Unicode in executable path")?;
        let snapshot = profiles::read(Some(exe))?;
        if !self.local.iter().any(|p| p.exe.eq_ignore_ascii_case(exe)) {
            remember(exe)?;
            add_manual(&mut self.local, exe);
            self.installed_ids = None;
        }
        sort(&mut self.local);
        let name = self
            .local
            .iter()
            .find(|p| p.exe.eq_ignore_ascii_case(exe))
            .map_or_else(|| snapshot.profile.clone(), |p| p.name.clone());
        self.filter = Filter::Installed;
        self.query.clear();
        Ok(Some((name, snapshot)))
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        clean: bool,
        current: Option<&Snapshot>,
    ) -> Option<(String, Snapshot)> {
        self.start();
        self.poll(ui.ctx());
        let mut result = None;
        title(ui, "Games & apps", "", |ui| {
            ui.add_enabled_ui(clean, |ui| {
                if primary(ui, "Add program…").clicked() {
                    match self.browse() {
                        Ok(v) => result = v,
                        Err(e) => self.error = Some(format!("{e:#}")),
                    }
                }
            });
            ui.add_enabled_ui(self.scan.is_none(), |ui| {
                if regular(ui, "Rescan").clicked() {
                    self.scan();
                }
            });
        });
        if result.is_some() {
            return result;
        }
        let response = card(ui)
            .inner_margin(16)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 7.;
                    for (kind, label) in [
                        (Filter::Library, "Library"),
                        (Filter::Installed, "Installed"),
                        (Filter::Games, "Games"),
                        (Filter::Apps, "Apps"),
                        (Filter::Profiles, "NVIDIA profiles"),
                    ] {
                        if segment(ui, label, kind == self.filter).clicked() {
                            self.filter = kind;
                            self.query.clear();
                        }
                    }
                    if ui.available_width() < 160. {
                        ui.end_row();
                    }
                    search(ui, &mut self.query, "Search name or .exe", 246.);
                });
                ui.add_space(4.);
                if !clean {
                    status(
                        ui,
                        "Review or discard the pending 3D settings before switching programs.",
                        Tone::Warning,
                    );
                }
                self.rows(ui, clean, current, false)
            })
            .inner;
        self.grid.confirm(ui.ctx());
        response
    }

    pub fn side_list(
        &mut self,
        ui: &mut Ui,
        clean: bool,
        current: Option<&Snapshot>,
    ) -> Option<(String, Snapshot)> {
        self.start();
        self.poll(ui.ctx());
        card(ui)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let options = [
                        (Filter::Library, "Library games"),
                        (Filter::Installed, "All programs"),
                        (Filter::Games, "Games"),
                        (Filter::Apps, "Apps"),
                        (Filter::Profiles, "NVIDIA profiles"),
                    ];
                    let label = options.iter().find(|(k, _)| *k == self.filter).unwrap().1;
                    let indicator = if self.scan.is_some() || !clean {
                        30.
                    } else {
                        0.
                    };
                    ComboBox::from_id_salt("quick-scope")
                        .width(ui.available_width() - indicator)
                        .truncate()
                        .selected_text(heading(label, 13.5))
                        .show_ui(ui, |ui| {
                            for (filter, label) in options {
                                if ui
                                    .selectable_value(&mut self.filter, filter, label)
                                    .clicked()
                                {
                                    self.query.clear();
                                }
                            }
                        });
                    if self.scan.is_some() {
                        ui.add(Spinner::new().size(18.));
                    } else if !clean {
                        dot(ui, Tone::Warning);
                    }
                });
                search(ui, &mut self.query, "Search programs", ui.available_width());
                ui.add_space(3.);
                self.rows(ui, clean, current, true)
            })
            .inner
    }

    fn rows(
        &mut self,
        ui: &mut Ui,
        clean: bool,
        current: Option<&Snapshot>,
        narrow: bool,
    ) -> Option<(String, Snapshot)> {
        let mut result = None;
        if let Some(e) = &self.error {
            status(ui, e, Tone::Error);
        }
        if self.filter == Filter::Library && !narrow {
            return self.game_grid(ui, clean).and_then(|i| {
                let p = &self.local[i];
                match profiles::read(Some(&p.exe)) {
                    Ok(profile) => Some((p.name.clone(), profile)),
                    Err(e) => {
                        self.error = Some(format!("Could not open {}. {e:#}", p.name));
                        None
                    }
                }
            });
        }
        if !narrow && let Some(msg) = self.grid.error.as_ref() {
            status(ui, msg, Tone::Error);
        }
        let driver = self.filter == Filter::Profiles;
        if driver && let Some(e) = &self.driver_error {
            status(ui, e, Tone::Error);
        }
        let q = self.query.trim().to_lowercase();
        let indices: Vec<_> = if driver {
            self.driver
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    match_text(&q, &p.name) || p.executables.iter().any(|e| match_text(&q, e))
                })
                .map(|(i, _)| i)
                .collect()
        } else {
            self.local
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    (match self.filter {
                        Filter::Games => p.game,
                        Filter::Library => {
                            p.game
                                || p.source == "Added manually"
                                || self.grid.prefs.favourites.contains(&library::shelf::key(p))
                        }
                        Filter::Apps => !p.game,
                        _ => true,
                    }) && (match_text(&q, &p.name)
                        || match_text(&q, &p.exe)
                        || match_text(&q, &p.source))
                })
                .map(|(i, _)| i)
                .collect()
        };
        if !narrow {
            ui.horizontal(|ui| {
                if self.scan.is_some() {
                    ui.spinner();
                    ui.label(note("Scanning programs and driver profiles…"));
                } else {
                    let (kind, hint) = if driver {
                        (
                            "profiles",
                            "Includes profiles for programs that aren’t installed on this PC.",
                        )
                    } else {
                        (
                            "executables",
                            "Choose a program to edit its 3D settings and DLSS overrides.",
                        )
                    };
                    ui.label(heading(format!("{} {kind}", indices.len()), 14.));
                    ui.label(note(hint));
                }
            });
            ui.add_space(5.);
        }
        if indices.is_empty() && self.scan.is_none() {
            status(
                ui,
                "No matches. Try another name, or add an executable.",
                Tone::Muted,
            );
        }
        ui.spacing_mut().item_spacing.y = 6.;
        let mut selected = None;
        let mut remove = None;
        let id = ("program-list", narrow, self.filter, &q);
        let height = row_height(narrow);
        let mut scroll = ScrollArea::vertical().id_salt(id);
        if narrow && let Some(s) = current {
            let target = ui.id().with("initial-program");
            let previous = ui.data(|d| d.get_temp::<String>(target));
            if previous.as_ref() != Some(&s.profile)
                && let Some(index) = indices.iter().position(|&i| {
                    if driver {
                        self.driver[i].name == s.profile
                    } else {
                        Some(&self.local[i].exe) == s.exe.as_ref()
                    }
                })
            {
                if previous.is_none() {
                    scroll = scroll.vertical_scroll_offset(
                        index.saturating_sub(2) as f32 * (height + ui.spacing().item_spacing.y),
                    );
                }
                ui.data_mut(|d| d.insert_temp(target, s.profile.clone()));
            }
        }
        scroll
            .auto_shrink([false, false])
            .show_rows(ui, height, indices.len(), |ui, range| {
                for row in range {
                    let i = indices[row];
                    let response = if driver {
                        let p = &self.driver[i];
                        let detail = p.executables.join(", ");
                        let active = current.is_some_and(|s| s.profile == p.name);
                        program_row(
                            ui,
                            &p.name,
                            &detail,
                            if narrow {
                                ""
                            } else if p.custom {
                                "User profile"
                            } else {
                                "NVIDIA"
                            },
                            None,
                            active,
                        )
                        .on_hover_text(format!("{}\n{detail}", p.name))
                    } else {
                        let p = &self.local[i];
                        let active = current.is_some_and(|s| s.exe.as_ref() == Some(&p.exe));
                        let exe = profiles::program_name(&p.exe).unwrap_or(&p.exe);
                        let icon = self.icons.get(ui.ctx(), &p.exe);
                        if !narrow && let Some(game) = crate::catalog::matched(p) {
                            ui.horizontal(|ui| {
                                let width = ui.available_width() - 103.;
                                let response = ui.allocate_ui_with_layout(
                                    vec2(width, height),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.set_width(width);
                                        program_row(ui, &p.name, exe, &p.source, icon, active)
                                    },
                                ).inner;
                                if regular(ui, "Presets")
                                    .on_hover_text(format!("Browse graphics presets for {}", game.title))
                                    .clicked()
                                {
                                    self.preset = Some(game);
                                }
                                response
                            }).inner
                        } else {
                            let source = if narrow { "" } else { &p.source };
                            program_row(ui, &p.name, exe, source, icon, active)
                        }
                        .on_hover_text(format!("{}\n{}", p.name, p.exe))
                    };
                    if !driver {
                        let p = &self.local[i];
                        response.context_menu(|ui| {
                            if !narrow {self.grid.actions(ui,p,false);}
                            if ui.button("Copy executable path").clicked() {
                                ui.ctx().copy_text(p.exe.clone());
                                ui.close();
                            }
                            if p.source == "Added manually"
                                && ui.button("Remove from list")
                                    .on_hover_text("Forget the shortcut. The executable and its NVIDIA profile stay on disk.")
                                    .clicked()
                            {
                                remove = Some(i);
                                ui.close();
                            }
                        });
                    }
                    if !clean {
                        response.on_hover_text("Review or discard pending edits first.");
                    } else if response.clicked() {
                        selected = Some(i);
                    }
                }
            });
        if let Some(i) = remove {
            match forget(&self.local[i].exe) {
                Ok(()) => {
                    self.local.remove(i);
                    self.installed_ids = None;
                    self.error = None;
                }
                Err(e) => self.error = Some(format!("Could not update the program list. {e:#}")),
            }
            return None;
        }
        if let Some(i) = selected {
            let (name, snapshot) = if driver {
                let name = &self.driver[i].name;
                (name, profiles::named(name))
            } else {
                let p = &self.local[i];
                (&p.name, profiles::read(Some(&p.exe)))
            };
            match snapshot {
                Ok(profile) => {
                    result = Some((name.clone(), profile));
                    self.error = None;
                }
                Err(e) => self.error = Some(format!("Could not open {name}. {e:#}")),
            }
        }
        result
    }

    #[cfg(feature = "ui-smoke-test")]
    pub(super) fn ready(&self) -> bool {
        self.loaded && self.scan.is_none()
    }
    #[cfg(feature = "ui-smoke-test")]
    pub(super) fn sample(&self) -> Option<(String, Snapshot)> {
        self.local
            .iter()
            .find(|p| p.game)
            .or(self.local.first())
            .and_then(|p| Some((p.name.clone(), profiles::read(Some(&p.exe)).ok()?)))
    }
}

pub(super) fn search(ui: &mut Ui, query: &mut String, hint: &str, width: f32) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(width.min(ui.available_width()), 34.), Sense::hover());
    ui.painter().rect_filled(rect, 17, palette(ui).well);
    let mut field = rect;
    if !query.is_empty() {
        field.max.x -= 30.;
    }
    let edit = ui.place(
        field,
        TextEdit::singleline(query)
            .frame(false)
            .margin(Margin {
                left: 34,
                right: 4,
                top: 0,
                bottom: 0,
            })
            .vertical_align(Align::Center)
            .hint_text(note(hint)),
    );
    let p = ui.painter();
    if edit.has_focus() {
        p.rect_stroke(rect, 17, Stroke::new(1.5_f32, ACCENT), StrokeKind::Inside);
    } else if !ui.visuals().dark_mode {
        p.rect_stroke(
            rect,
            17,
            Stroke::new(1_f32, palette(ui).soft),
            StrokeKind::Inside,
        );
    }
    let origin = rect.left_center() + vec2(17., -1.);
    let stroke = Stroke::new(
        1.5_f32,
        if edit.has_focus() {
            palette(ui).green
        } else {
            palette(ui).muted
        },
    );
    p.circle_stroke(origin, 5., stroke);
    p.line_segment([origin + vec2(3.5, 3.5), origin + vec2(7., 7.)], stroke);
    if !query.is_empty() {
        let center = rect.right_center() - vec2(16., 0.);
        let clear = ui.interact(
            Rect::from_center_size(center, Vec2::splat(24.)),
            response.id.with("clear"),
            Sense::click(),
        );
        clear.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), "Clear search")
        });
        if clear.hovered() || clear.has_focus() {
            p.circle_filled(center, 11., palette(ui).hover);
        }
        for slope in [-4., 4.] {
            let offset = vec2(4., slope);
            p.line_segment(
                [center - offset, center + offset],
                Stroke::new(1.5_f32, palette(ui).dim),
            );
        }
        if clear.on_hover_text("Clear search").clicked() {
            query.clear();
            edit.request_focus();
        }
    }
}

pub(super) fn row_height(narrow: bool) -> f32 {
    if narrow { 54. } else { 60. }
}

pub(super) fn program_row(
    ui: &mut Ui,
    name: &str,
    detail: &str,
    source: &str,
    icon: Option<TextureId>,
    selected: bool,
) -> Response {
    let narrow = source.is_empty();
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), row_height(narrow)),
        Sense::click(),
    );
    response
        .widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, name));
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let p = ui.painter();
    let hovered = response.hovered() || response.has_focus();
    let c = palette(ui);
    let (fill, ink, dim) = if selected {
        (c.selected, c.green, c.text)
    } else if hovered {
        (c.hover, c.text, c.dim)
    } else {
        (c.tile, c.text, c.muted)
    };
    let radius = if narrow { 16 } else { 18 };
    p.rect_filled(rect, radius, fill);
    if selected {
        p.rect_stroke(
            rect,
            radius,
            Stroke::new(1.5_f32, ACCENT),
            StrokeKind::Inside,
        );
    }
    let center = rect.left_center() + vec2(if narrow { 22. } else { 31. }, 0.);
    let tile = Rect::from_center_size(center, Vec2::splat(if narrow { 26. } else { 34. }));
    if let Some(id) = icon {
        p.image(
            id,
            tile,
            Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
            Color32::WHITE,
        );
    } else {
        let ch = name.chars().next().unwrap_or('•');
        p.rect_filled(tile, 9, palette(ui).well);
        p.text(
            center,
            Align2::CENTER_CENTER,
            ch.to_uppercase().to_string(),
            bold(16.),
            palette(ui).text,
        );
    }
    let x = tile.right() + if narrow { 9. } else { 14. };
    let width = rect.right() - x - if narrow { 9. } else { 175. };
    let label = |value: &str, font, color, offset| {
        let mut job = text::LayoutJob::simple_singleline(value.to_owned(), font, color);
        job.wrap.max_width = width;
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let text = p.layout_job(job);
        p.galley(pos2(x, center.y + offset - text.size().y / 2.), text, color);
    };
    label(name, bold(if narrow { 13.5 } else { 15. }), ink, -9.5);
    label(detail, FontId::proportional(12.5), dim, 10.);
    if !narrow {
        p.text(
            rect.right_center() - vec2(44., 0.),
            Align2::RIGHT_CENTER,
            source,
            FontId::proportional(13.),
            dim,
        );
        p.text(
            rect.right_center() - vec2(21., 0.),
            Align2::CENTER_CENTER,
            '\u{e76c}',
            symbols(12.),
            if hovered { ink } else { dim },
        );
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_changes_discard_stale_results_without_removing_manual_entries() {
        let (tx, rx) = mpsc::channel();
        let mut programs = Programs {
            scan: Some(rx),
            loaded: true,
            installed_ids: Some(HashSet::from(["old"])),
            ..Default::default()
        };
        let path = std::env::current_exe().unwrap();
        add_manual(&mut programs.local, path.to_str().unwrap());
        let mut old = programs.local[0].clone();
        old.source = "Steam".into();
        programs.local.push(old.clone());
        programs.set_sources(&Sources {
            steam: false,
            ..Default::default()
        });
        tx.send(Discovery::Local(vec![old], None)).unwrap();
        programs.poll(&Context::default());
        assert!(programs.scan.is_some());
        assert!(!programs.loaded);
        assert!(programs.installed_ids.is_none());
        assert_eq!(programs.local.len(), 1);
        assert_eq!(programs.local[0].source, "Added manually");
        assert!(!programs.sources.steam);
    }

    #[test]
    fn manual_entries_are_real_and_deduplicated() {
        let mut v = vec![];
        let path = std::env::current_exe().unwrap();
        let exe = path.to_str().unwrap();
        add_manual(&mut v, "missing.exe");
        assert!(v.is_empty());
        add_manual(&mut v, exe);
        add_manual(&mut v, &exe.to_lowercase());
        assert_eq!(v.len(), 1);
        assert!(match_text(".exe", &v[0].exe));
    }
}
