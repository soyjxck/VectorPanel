use super::{
    covers::{Art, Covers},
    *,
};
use crate::library::shelf::{self, Prefs};

#[derive(Default, Copy, Clone, PartialEq, Eq, Hash)]
enum View {
    #[default]
    All,
    Recent,
    Favourites,
    Hidden,
}

pub(super) struct Grid {
    pub prefs: Prefs,
    view: View,
    pub(super) covers: Covers,
    pending: Option<Program>,
    error: Option<String>,
    prefs_error: Option<String>,
    // With the game it is for. None if the file can't be used.
    cover: Picker<(String, Option<PathBuf>)>,
    folder: Picker,
}

impl Default for Grid {
    fn default() -> Self {
        let (prefs, prefs_error) = match Prefs::load() {
            Ok(prefs) => (prefs, None),
            Err(e) => (
                Prefs::default(),
                Some(format!(
                    "Could not open library preferences. Your next change starts a new file, and this one is kept as library.json.bad. {e:#}"
                )),
            ),
        };
        Self {
            prefs,
            prefs_error,
            error: None,
            view: View::All,
            covers: Default::default(),
            pending: None,
            cover: Default::default(),
            folder: Default::default(),
        }
    }
}

impl Grid {
    fn save(&mut self) {
        self.error = None;
        self.prefs_error = self
            .prefs
            .save()
            .err()
            .map(|e| format!("Could not save your library. {e:#}"));
    }
    pub(super) fn errors(&self, ui: &mut Ui) {
        ui.scope(|ui| {
            for error in self.prefs_error.iter().chain(&self.error) {
                status(ui, error, Tone::Error);
            }
        });
    }
    fn favourite(&mut self, id: String) {
        if !self.prefs.favourites.remove(&id) {
            self.prefs.favourites.insert(id);
        }
        self.save();
    }
    fn played(&mut self, id: &str) {
        if self.prefs.played(id) {
            self.save()
        }
    }
    fn launch(&mut self, program: &Program) {
        match shelf::launch(program) {
            Ok(()) => {
                self.error = None;
                self.played(&shelf::key(program));
            }
            Err(e) => self.error = Some(format!("Could not launch {}. {e:#}", program.name)),
        }
    }
    pub(super) fn confirm(&mut self, ctx: &Context) {
        let Some(program) = &self.pending else { return };
        let mut launch = false;
        let mut cancel = false;
        let closed = modal(ctx, "launch-local-game", |ui| {
            ui.label(heading(format!("Launch {}?", program.name), 20.));
            ui.label(note("Check the game executable before opening it. Some games require their store launcher."));
            ui.add(Label::new(&program.exe).wrap());
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    launch = primary(ui, "Launch").clicked();
                    cancel = regular(ui, "Cancel").clicked();
                })
            });
        });
        if closed || cancel {
            self.pending = None;
        } else if launch && let Some(p) = self.pending.take() {
            self.launch(&p);
        }
    }
    pub(super) fn actions(&mut self, ui: &mut Ui, program: &Program, cover: bool) {
        let id = shelf::key(program);
        if ui
            .button(if program.steam_id.is_some() {
                "Play on Steam"
            } else {
                "Launch…"
            })
            .clicked()
        {
            self.request_launch(program);
            ui.close();
        }
        if ui
            .button(if self.prefs.favourites.contains(&id) {
                "Remove from favourites"
            } else {
                "Add to favourites"
            })
            .clicked()
        {
            self.favourite(id.clone());
            ui.close();
        }
        if !cover {
            return;
        }
        if ui
            .add_enabled(!self.cover.busy(), Button::new("Choose cover…"))
            .clicked()
        {
            ui.close();
            if !cfg!(any(test, feature = "ui-smoke-test")) {
                let id = id.clone();
                self.cover.open(ui.ctx(), move || {
                    let path = rfd::FileDialog::new()
                        .set_title("Choose a landscape game cover")
                        .add_filter("Game artwork", &["jpg", "jpeg", "png"])
                        .pick_file()?;
                    let usable = shelf::local_file(&path).is_ok()
                        && path.metadata().is_ok_and(|m| m.len() <= 12 << 20);
                    Some((id, usable.then_some(path)))
                });
            }
        }
        if self.prefs.art.contains_key(&id) && ui.button("Reset cover").clicked() {
            self.prefs.art.remove(&id);
            self.save();
            ui.close();
        }
        if self.prefs.recent.contains(&id) && ui.button("Remove from recent").clicked() {
            self.prefs.recent.retain(|v| v != &id);
            self.save();
            ui.close();
        }
        if ui
            .button(if self.prefs.hidden.contains(&id) {
                "Show in library"
            } else {
                "Hide from library"
            })
            .clicked()
        {
            if !self.prefs.hidden.remove(&id) {
                self.prefs.hidden.insert(id);
            }
            self.save();
            ui.close();
        }
    }

    fn request_launch(&mut self, p: &Program) {
        if p.steam_id.is_some() {
            self.launch(p)
        } else {
            self.pending = Some(p.clone())
        }
    }
    fn filtered(&self, programs: &[Program], query: &str) -> Vec<usize> {
        let mut seen = HashSet::new();
        let mut indices = Vec::new();
        for (idx, p) in programs.iter().enumerate() {
            let id = shelf::key(p);
            if !p.game
                && p.source != "Added manually"
                && !self.prefs.favourites.contains(&id)
                && !self.prefs.recent.contains(&id)
                && !self.prefs.hidden.contains(&id)
            {
                continue;
            }
            if self.prefs.hidden.contains(&id) != (self.view == View::Hidden) {
                continue;
            }
            let order = match self.view {
                View::Favourites if !self.prefs.favourites.contains(&id) => continue,
                View::Recent => match self.prefs.recent.iter().position(|v| v == &id) {
                    Some(n) => n,
                    None => continue,
                },
                _ => usize::from(!self.prefs.favourites.contains(&id)),
            };
            if (match_text(query, &p.name)
                || match_text(query, &p.source)
                || match_text(query, &p.exe))
                && seen.insert(id)
            {
                indices.push((order, idx));
            }
        }
        indices.sort_unstable();
        indices.into_iter().map(|(_, idx)| idx).collect()
    }
}

impl Programs {
    pub(in crate::ui) fn confirming_launch(&self) -> bool {
        self.grid.pending.is_some()
    }
    pub(in crate::ui) fn track_recent(&self) -> bool {
        self.grid.prefs.history && self.grid.prefs.follow
    }
    pub(in crate::ui) fn observed_game(&mut self, key: &str) {
        if self.track_recent()
            && let Some(game) = self.local.iter().find(|p| {
                (p.game || p.source == "Added manually")
                    && crate::running::key(&p.exe).as_deref() == Some(key)
            })
        {
            self.grid.played(&shelf::key(game));
        }
    }
    pub(super) fn library_settings(&mut self, ui: &mut Ui) {
        let mut remove = None;
        let mut refresh = false;
        let grid = &mut self.grid;
        ui.add_space(7.);
        rule(ui);
        ui.label(heading("Game library", 16.));
        grid.errors(ui);
        ui.label(note("Scan local game folders up to five levels deep. The library skips links, installers and common support folders."));
        for (i, folder) in grid.prefs.folders.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.add_sized(
                    [ui.available_width() - 110., 28.],
                    Label::new(folder.display().to_string()).truncate(),
                )
                .on_hover_text(folder.display().to_string());
                if regular(ui, "Remove").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(index) = remove {
            grid.prefs.folders.remove(index);
            refresh = true;
        }
        if ui
            .add_enabled_ui(!grid.folder.busy(), |ui| regular(ui, "Add game folder…"))
            .inner
            .clicked()
            && !cfg!(any(test, feature = "ui-smoke-test"))
        {
            grid.folder.open(ui.ctx(), || {
                rfd::FileDialog::new()
                    .set_title("Select a local games folder")
                    .pick_folder()
            });
        }
        if let Some(path) = grid.folder.take() {
            match grid.prefs.add_folder(path) {
                Ok(()) => refresh = true,
                Err(e) => grid.error = Some(format!("{e:#}")),
            }
        }
        let mut changed =
            toggle(ui, &mut grid.prefs.history, "Remember games launched here").changed();
        if grid.prefs.history {
            changed |= toggle(
                ui,
                &mut grid.prefs.follow,
                "Also remember games played outside VectorPanel",
            )
            .changed();
            ui.label(note("Recent stores the last 32 game IDs or executable paths on this PC. Outside launches count when a recognised game is in focus while VectorPanel runs."));
        }
        if !grid.prefs.recent.is_empty() && regular(ui, "Clear recent games").clicked() {
            grid.prefs.recent.clear();
            changed = true;
        }
        if changed || refresh {
            grid.save()
        }
        if refresh {
            self.local.retain(|p| p.source != "Game folder");
            self.loaded = false;
            self.installed_ids = None;
            self.scan();
        }
    }

    pub(super) fn game_grid(&mut self, ui: &mut Ui, clean: bool) -> Option<usize> {
        let mut selected = None;
        let mut remove = None;
        let grid = &mut self.grid;
        match grid.cover.take() {
            Some((id, Some(path))) => {
                grid.prefs.art.insert(id, path);
                grid.covers = Default::default();
                grid.save();
            }
            Some((_, None)) => {
                grid.error = Some("Choose a local PNG or JPEG up to 12 MB.".into());
            }
            None => {}
        }
        ui.horizontal_wrapped(|ui| {
            for (view, name) in [
                (View::All, "All games"),
                (View::Favourites, "Favourites"),
                (View::Recent, "Recent"),
                (View::Hidden, "Hidden"),
            ] {
                if view == View::Hidden && grid.prefs.hidden.is_empty() && grid.view != View::Hidden
                {
                    continue;
                }
                if segment(ui, name, grid.view == view).clicked() {
                    grid.view = view;
                }
            }
            if self.scan.is_some() || self.opening.busy() {
                ui.spinner();
            }
        });
        grid.errors(ui);
        let q = self.query.trim().to_lowercase();
        let indices = grid.filtered(&self.local, &q);
        if indices.is_empty() && self.scan.is_none() {
            let hint = match grid.view {
                _ if !q.is_empty() => "No matches. Try a different search.",
                View::Favourites => {
                    "Star a game or right-click an installed program to add a favourite."
                }
                View::Recent => {
                    "Launch a game here or enable game history in Settings → Game detection."
                }
                View::Hidden => {
                    "Hidden games appear here. Hiding a game keeps its driver profile and all files."
                }
                View::All => "Add a program or choose a game folder in Settings → Game detection.",
            };
            status(ui, hint, Tone::Muted);
        }
        ui.add_space(4.);
        let gap = 12.;
        let available = (ui.available_width() - 12.).max(160.);
        let count = ((available + gap) / 229.).floor().max(1.) as usize;
        let width = (available - (count - 1) as f32 * gap) / count as f32;
        let image_h = (width / 2.14).clamp(85., 178.);
        let height = image_h + 83.;
        ui.spacing_mut().item_spacing.y = gap;
        ScrollArea::vertical()
            .id_salt(("library", &q, grid.view))
            .auto_shrink([false, false])
            .show_rows(ui, height, indices.len().div_ceil(count), |ui, rows| {
                for row in rows {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for &i in &indices[row * count..((row + 1) * count).min(indices.len())] {
                            if self.game_tile(ui, i, vec2(width, height), clean, &mut remove) {
                                selected = Some(i);
                            }
                        }
                    });
                }
            });
        if let Some(i) = remove {
            self.remove(i);
            return None;
        }
        selected
    }
    fn game_tile(
        &mut self,
        ui: &mut Ui,
        i: usize,
        size: Vec2,
        clean: bool,
        remove: &mut Option<usize>,
    ) -> bool {
        let p = &self.local[i];
        let mut selected = false;
        let id = shelf::key(p);
        let game = crate::catalog::matched(p);
        let icon = self.icons.get(ui.ctx(), &p.exe);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let width = size.x;
        let grid = &mut self.grid;
        let card = rect.with_max_y(rect.bottom() - 83.);
        let c = palette(ui);
        let art_id = ui.id().with(("art", &id));
        let star = card.right_top() + vec2(-21., 21.);
        let favourite = grid.prefs.favourites.contains(&id);
        // The first widget under the pointer takes a press, so the star comes
        // before the card it lies on.
        let pin = ui
            .interact(
                Rect::from_center_size(star, Vec2::splat(30.)),
                art_id.with("pin"),
                Sense::click(),
            )
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(if favourite {
                "Remove from favourites"
            } else {
                "Add to favourites"
            });
        let response = ui
            .interact(card, art_id, Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let paint = ui.painter();
        let hot = response.hovered() || response.has_focus();
        paint.rect_filled(rect, 14, if hot { c.hover } else { c.tile });
        let radius = CornerRadius {
            nw: 14,
            ne: 14,
            sw: 0,
            se: 0,
        };
        let art = Art {
            steam: p.steam_id,
            path: grid.prefs.art.get(&id).cloned(),
        };
        if let Some(handle) = grid.covers.get(ui.ctx(), art) {
            let ratio = handle.aspect_ratio() / card.aspect_ratio();
            let crop = vec2((1. / ratio).min(1.), ratio.min(1.));
            Image::new(handle)
                .uv(Rect::from_center_size(pos2(0.5, 0.5), crop))
                .corner_radius(radius)
                .paint_at(ui, card);
        } else {
            paint.rect_filled(card, radius, c.well);
            let centre = card.center();
            paint.circle_filled(centre, 35., c.selected);
            if let Some(icon) = icon {
                paint.image(
                    icon,
                    Rect::from_center_size(centre, Vec2::splat(40.)),
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    Color32::WHITE,
                );
            } else {
                paint.text(
                    centre,
                    Align2::CENTER_CENTER,
                    p.name.chars().next().unwrap_or('V'),
                    bold(25.),
                    c.green,
                );
            }
        }
        paint.circle_filled(star, 14., Color32::from_black_alpha(200));
        paint.text(
            star,
            Align2::CENTER_CENTER,
            if favourite { '\u{e735}' } else { '\u{e734}' },
            symbols(14.),
            if favourite || pin.hovered() {
                ACCENT
            } else {
                Color32::WHITE
            },
        );
        if pin.clicked() {
            grid.favourite(id.clone())
        }
        let mut job = text::LayoutJob::simple_singleline(p.name.clone(), bold(15.), c.text);
        job.wrap.max_width = width - 24.;
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let name = paint.layout_job(job);
        paint.galley(card.left_bottom() + vec2(12., 9.), name, c.text);
        if response.clicked() && clean {
            selected = true
        }
        if !pin.hovered() {
            response.clone().on_hover_text(format!(
                "{}  ·  {}\n{}\nClick for 3D settings. Right-click for artwork and more.",
                p.name, p.source, p.exe
            ));
        }
        for area in [&response, &pin] {
            area.context_menu(|ui| {
                grid.actions(ui, p, true);
                if ui.button("Copy executable path").clicked() {
                    ui.ctx().copy_text(p.exe.clone());
                    ui.close();
                }
                if p.source == "Added manually" && remove_item(ui) {
                    *remove = Some(i);
                }
            });
        }
        let buttons = Rect::from_min_max(
            card.left_bottom() + vec2(10., 39.),
            rect.right_bottom() - vec2(10., 10.),
        );
        let mut controls = ui.new_child(
            UiBuilder::new()
                .id_salt((&id, "commands"))
                .max_rect(buttons)
                .layout(Layout::left_to_right(Align::Center)),
        );
        {
            let ui = &mut controls;
            ui.spacing_mut().item_spacing.x = 6.;
            ui.spacing_mut().button_padding = vec2(9., 4.);
            if ui
                .add(
                    Button::new(heading("Play", 13.5).color(ON_ACCENT))
                        .fill(ACCENT)
                        .min_size(vec2(54., 35.))
                        .corner_radius(18),
                )
                .on_hover_text(if p.steam_id.is_some() {
                    "Play on Steam"
                } else {
                    "Review executable and launch"
                })
                .clicked()
            {
                grid.request_launch(p);
            }
            if ui
                .add_enabled_ui(clean, |ui| regular(ui, "3D"))
                .inner
                .on_hover_text("3D settings and DLSS overrides")
                .clicked()
            {
                selected = true
            }
            if let Some(game) = game {
                let label = if crate::game_settings::supports(&game.id) {
                    "Optimise"
                } else {
                    "Guide"
                };
                if regular(ui, label).clicked() {
                    self.preset = Some(game);
                }
            } else {
                ui.add(Label::new(note(&p.source)).truncate());
            }
        }

        selected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn steam_renderers_share_a_tile_and_history_but_keep_individual_settings() {
        let mut grid = Grid::default();
        let mut a = Program {
            name: "Example".to_owned(),
            exe: r"F:\One\game.exe".to_owned(),
            steam_id: Some(91),
            source: "Steam".to_owned(),
            game: true,
        };
        let mut games = vec![a.clone()];
        a.exe = r"F:\One\game_dx12.exe".into();
        games.push(a.clone());
        a.exe = r"F:\Two\game.exe".into();
        a.steam_id = None;
        games.push(a);
        let key = shelf::key(&games[2]);
        grid.favourite(key.clone());
        assert_eq!(grid.filtered(&games, ""), [2, 0]);
        assert_eq!(grid.filtered(&games, "dx12"), [1]);
        grid.view = View::Favourites;
        assert_eq!(grid.filtered(&games, ""), [2]);
        grid.view = View::Recent;
        grid.played(&key);
        grid.played("steam/91");
        assert_eq!(grid.filtered(&games, ""), [0, 2]);
        grid.prefs.hidden.insert(key);
        assert_eq!(grid.filtered(&games, ""), [0]);
        grid.view = View::Hidden;
        assert_eq!(grid.filtered(&games, ""), [2]);
    }

    // Returns the opened entry and every text with its centre.
    fn frame(
        ctx: &Context,
        programs: &mut Programs,
        events: Vec<Event>,
    ) -> (Option<usize>, Vec<(String, Pos2)>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(620., 520.))),
            events,
            ..Default::default()
        };
        let mut opened = None;
        let output = ctx.run(input, |ctx| {
            CentralPanel::default().show(ctx, |ui| opened = programs.game_grid(ui, true));
        });
        let texts = output.shapes.into_iter().filter_map(|s| match s.shape {
            Shape::Text(t) => Some((t.galley.text().into(), t.visual_bounding_rect().center())),
            _ => None,
        });
        (opened, texts.collect())
    }

    fn click(
        ctx: &Context,
        programs: &mut Programs,
        pos: Pos2,
        button: PointerButton,
    ) -> Option<usize> {
        let mut opened = None;
        for pressed in [true, false] {
            let press = Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            };
            opened = frame(ctx, programs, vec![Event::PointerMoved(pos), press]).0;
        }
        opened
    }

    fn find(ctx: &Context, programs: &mut Programs, text: &str) -> Option<Pos2> {
        let (_, texts) = frame(ctx, programs, vec![]);
        texts.into_iter().find(|(t, _)| t == text).map(|(_, p)| p)
    }

    #[test]
    fn the_star_and_the_card_take_their_own_clicks() {
        let ctx = Context::default();
        install(&ctx);
        let mut programs = Programs {
            local: vec![Program {
                name: "Example".into(),
                exe: r"F:\One\game.exe".into(),
                steam_id: None,
                source: "Added manually".into(),
                game: false,
            }],
            ..Default::default()
        };
        let key = shelf::key(&programs.local[0]);
        let star = find(&ctx, &mut programs, "\u{e734}").unwrap();
        let opened = click(&ctx, &mut programs, star, PointerButton::Primary);
        assert_eq!(opened, None);
        assert!(programs.grid.prefs.favourites.contains(&key));
        assert!(find(&ctx, &mut programs, "\u{e735}").is_some());
        let art = star - vec2(60., 0.);
        let opened = click(&ctx, &mut programs, art, PointerButton::Primary);
        assert_eq!(opened, Some(0));
        assert!(programs.grid.prefs.favourites.contains(&key));
        assert!(find(&ctx, &mut programs, "Remove from list").is_none());
        click(&ctx, &mut programs, star, PointerButton::Secondary);
        assert!(find(&ctx, &mut programs, "Remove from list").is_some());
        assert!(programs.grid.prefs.favourites.contains(&key));
    }
}
