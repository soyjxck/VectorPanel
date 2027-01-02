//! Independent of the NVAPI profile editor. These are game-owned settings.
use super::{programs::search, theme::*};
use crate::widgets::*;
use crate::{
    catalog::{
        self, Game, Setting,
        optimize::{self, Plan, Resources},
    },
    display,
    game_settings::{self, Config, Review, Store},
    updater::Updater,
};
use anyhow::{Result, anyhow};
use std::{
    collections::HashSet,
    sync::mpsc::{self, Receiver, TryRecvError},
};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
enum Choice {
    #[default]
    Empty,
    Optimized(usize),
    Nvidia(usize, String),
    Community(usize),
    History(usize),
    Guide,
}

impl Choice {
    fn name(&self, game: &Game, plan: Option<&Plan>) -> String {
        match self {
            Self::Empty => "Current settings".into(),
            Self::Optimized(step) => {
                let plan = plan.expect("a local suggestion requires a matching plan");
                format!(
                    "VectorPanel · {} · {} · {}",
                    plan.variants[*step].label,
                    game.nvidia.as_ref().unwrap().results[plan.gpu].gpu,
                    plan.mode.replace('x', " × ")
                )
            }
            Self::Nvidia(gpu, mode) => format!(
                "{} · {}",
                game.nvidia.as_ref().unwrap().results[*gpu].gpu,
                mode.replace('x', " × ")
            ),
            Self::Community(i) => game.profiles[*i].name.clone(),
            Self::History(i) => game.historical.as_ref().unwrap().profiles[*i].name.clone(),
            Self::Guide => "NVIDIA guide".into(),
        }
    }
    fn rows(&self, game: &Game, plan: Option<&Plan>) -> Vec<Setting> {
        match self {
            Self::Empty => vec![],
            Self::Optimized(step) => plan
                .expect("a local suggestion requires a matching plan")
                .variants[*step]
                .rows
                .clone(),
            Self::Nvidia(i, mode) => {
                let n = game.nvidia.as_ref().unwrap();
                n.rows(&n.results[*i], mode)
            }
            Self::Community(i) => game.profiles[*i].settings.clone(),
            Self::History(i) => game.historical.as_ref().unwrap().profiles[*i]
                .settings
                .clone(),
            Self::Guide => game.vendor_tips.clone(),
        }
    }
}

fn reference(game: &Game, gpu: &str, mode: &str) -> Choice {
    if let Some(n) = &game.nvidia {
        if let Some((i, mode)) = optimize::best(n, gpu, mode) {
            return Choice::Nvidia(i, mode);
        }
        // Without a match, start from the weakest card on record.
        let i = [gpu, "rtx 3060", "rtx 4070"]
            .into_iter()
            .find_map(|name| {
                n.results
                    .iter()
                    .position(|r| catalog::gpu_key(&r.gpu) == name)
            })
            .unwrap_or(0);
        let r = &n.results[i];
        let mode = [mode, "2560x1440", "1920x1080"]
            .into_iter()
            .find(|m| r.modes.contains_key(*m))
            .unwrap_or_else(|| r.modes.first_key_value().unwrap().0);
        Choice::Nvidia(i, mode.into())
    } else {
        Choice::Community(0)
    }
}

// A settings file can be stored online only, so reading it can take long.
#[derive(Default)]
enum Load {
    #[default]
    Idle,
    Wanted,
    Running(Receiver<Result<Option<Config>>>),
}

#[derive(Default)]
pub struct Panel {
    game: Option<&'static Game>,
    search: String,
    installed_only: bool,
    editing_only: bool,
    gpu: String,
    mode: String,
    resources: Resources,
    plan: Option<Plan>,
    choice: Choice,
    rows: Vec<Setting>,
    config: Option<Config>,
    load: Load,
    store: Option<Store>,
    unavailable: Option<String>,
    checked: Vec<bool>,
    skipped: HashSet<String>,
    review: Option<Review>,
    message: Option<(String, Tone)>,
    compare: Choice,
    other: Vec<Setting>,
    differences: bool,
    reset_scroll: bool,
}

impl Panel {
    pub(super) fn proposed(args: &serde_json::Value) -> anyhow::Result<Self> {
        use anyhow::{Context as _, bail, ensure};
        let game = catalog::games()
            .iter()
            .find(|g| args["game"] == g.id)
            .context("Choose an exact catalogue game ID.")?;
        ensure!(
            game_settings::supports(&game.id),
            "File editing is unavailable for this game."
        );
        let choice = match (
            args.get("gpu"),
            args.get("resolution"),
            args.get("community"),
        ) {
            (Some(gpu), Some(resolution), None) => {
                let mode = resolution.as_str().context("Invalid resolution")?;
                let index = game
                    .nvidia
                    .as_ref()
                    .and_then(|n| {
                        n.results
                            .iter()
                            .position(|r| gpu == &r.gpu && r.modes.contains_key(mode))
                    })
                    .context("This GPU and resolution pair is unavailable.")?;
                Choice::Nvidia(index, mode.into())
            }
            (None, None, Some(name)) => Choice::Community(
                game.profiles
                    .iter()
                    .position(|p| name == &p.name)
                    .context("Unknown community preset.")?,
            ),
            _ => bail!("Choose either a GPU and resolution or one community preset."),
        };
        let mut panel = Self {
            game: Some(game),
            choice,
            ..Default::default()
        };
        panel.reload();
        panel.finish(Config::open(&game.id, &[]));
        let config = panel
            .config
            .as_ref()
            .context("Close the game and verify that its local settings are readable.")?;
        if let Some(only) = args.get("labels") {
            let labels = only
                .as_array()
                .context("Specify a list of setting names.")?;
            ensure!(
                (1..=100).contains(&labels.len()),
                "Specify between 1 and 100 labels."
            );
            for label in labels {
                ensure!(
                    panel
                        .rows
                        .iter()
                        .zip(&panel.checked)
                        .any(|(row, allowed)| *allowed && label == &row.label),
                    "Each selected label must match an editable difference in game_settings."
                );
            }
            for (row, checked) in panel.rows.iter().zip(&mut panel.checked) {
                *checked &= labels.iter().any(|label| label == &row.label);
            }
        }
        panel.review = Some(config.review(&panel.rows, &panel.checked)?);
        Ok(panel)
    }

    pub(super) fn review_result(&self) -> Option<&(String, Tone)> {
        self.message.as_ref()
    }

    pub fn open(&mut self, selected: Option<&'static Game>, driver: &Updater) {
        let gpu = driver
            .gpus
            .get(driver.selected)
            .map(|g| catalog::gpu_key(&g.name))
            .unwrap_or_default();
        let mode = display::screens()
            .into_iter()
            .find(|s| s.primary)
            .map(|s| format!("{}x{}", s.current.width, s.current.height))
            .unwrap_or_default();
        let resources = Resources::detect(driver.gpus.get(driver.selected).map_or(0, |g| g.memory));
        let changed = self.gpu != gpu || self.mode != mode || self.resources != resources;
        self.resources = resources;
        self.gpu = gpu;
        self.mode = mode;
        if let Some(game) = selected {
            self.search.clear();
            self.installed_only = false;
            self.editing_only = false;
            self.select(game);
        } else if changed {
            if let Some(game) = self.game {
                self.select(game);
            }
        } else {
            self.reload();
        }
    }
    fn select(&mut self, game: &'static Game) {
        if self.game.is_none_or(|old| old.id != game.id) {
            self.store = None;
        }
        self.game = Some(game);
        self.plan = game
            .nvidia
            .as_ref()
            .and_then(|n| optimize::build(n, &self.gpu, &self.mode, self.resources));
        self.choice = self.plan.as_ref().map_or_else(
            || reference(game, &self.gpu, &self.mode),
            |plan| Choice::Optimized(plan.suggested),
        );
        self.reload();
    }
    fn reload(&mut self) {
        let Some(game) = self.game else { return };
        self.rows = self.choice.rows(game, self.plan.as_ref());
        self.message = None;
        self.review = None;
        self.compare = Choice::Empty;
        self.other.clear();
        self.differences = false;
        self.reset_scroll = true;
        self.unavailable = None;
        self.config = None;
        self.skipped.clear();
        if game_settings::supports(&game.id) {
            self.load = Load::Wanted;
            self.select_differences();
        } else {
            self.finish(Ok(None));
        }
    }
    fn loading(&self) -> bool {
        !matches!(self.load, Load::Idle)
    }
    fn start(&mut self, ctx: &Context) {
        let (Load::Wanted, Some(game)) = (&self.load, self.game) else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let (ctx, store) = (ctx.clone(), self.store);
        // If the thread can't start, tx is dropped and poll reports it.
        let _ = std::thread::Builder::new()
            .name("game-settings".into())
            .spawn(move || {
                let _ = tx.send(Config::open_copy(&game.id, &[], store));
                ctx.request_repaint();
            });
        self.load = Load::Running(rx);
    }
    fn poll(&mut self) {
        let Load::Running(rx) = &self.load else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(anyhow!("Could not read the game settings. Choose Reload."))
            }
        };
        self.finish(result);
    }
    fn finish(&mut self, result: Result<Option<Config>>) {
        self.load = Load::Idle;
        // The quality level may have changed since the file was requested.
        let result = result.and_then(|mut config| {
            if let Some(config) = &mut config {
                config.remap(&self.rows)?;
            }
            Ok(config)
        });
        self.config = match result {
            Ok(Some(config)) => Some(config),
            Ok(None) => {
                self.unavailable = Some("Guide only. Apply these settings in the game.".to_owned());
                None
            }
            Err(e) => {
                self.unavailable = Some(format!("{e:#}"));
                None
            }
        };
        self.select_differences();
    }
    fn select_differences(&mut self) {
        self.checked = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| self.editable(i) && !self.skipped.contains(&row.label))
            .collect();
    }
    fn adjust(&mut self, game: &Game) {
        self.review = None;
        self.message = None;
        self.rows = self.choice.rows(game, self.plan.as_ref());
        if let Some(config) = &mut self.config
            && let Err(error) = config.remap(&self.rows)
        {
            self.config = None;
            self.unavailable = Some(format!("{error:#}"));
        }
        self.select_differences();
        if self.choice == self.compare {
            self.compare = Choice::Empty;
            self.other.clear();
        }
        if self.config.is_none() && self.compare == Choice::Empty {
            self.differences = false;
        }
    }
    fn editable(&self, i: usize) -> bool {
        self.config
            .as_ref()
            .and_then(|c| c.mappings[i].as_ref())
            .is_some_and(|m| m.changed())
    }
    pub fn reviewing(&self) -> bool {
        self.review.is_some()
    }

    fn request(&mut self, restore: bool) {
        let Some(config) = &self.config else { return };
        let result = if restore {
            config.restore_review()
        } else {
            config.review(&self.rows, &self.checked)
        };
        match result {
            Ok(review) => self.review = Some(review),
            Err(e) => self.message = Some((format!("{e:#}"), Tone::Error)),
        }
    }

    pub fn show(&mut self, ui: &mut Ui, installed: Option<&HashSet<&'static str>>) {
        let Some(installed) = installed else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(note("Finding installed games…"));
            });
            return;
        };
        if self.game.is_none()
            && let Some(game) = catalog::games()
                .iter()
                .find(|g| installed.contains(g.id.as_str()))
                .or_else(|| catalog::games().first())
        {
            self.select(game);
        }
        self.poll();
        let count = self.checked.iter().filter(|x| **x).count();
        let can_restore = self.config.as_ref().is_some_and(Config::can_restore);
        title(ui, "Game presets", "", |ui| {
            if ui
                .add_enabled_ui(count > 0, |ui| {
                    primary(ui, &format!("Review changes ({count})"))
                })
                .inner
                .clicked()
            {
                self.request(false);
            }
            if ui
                .add_enabled_ui(can_restore, |ui| regular(ui, "Restore"))
                .inner
                .on_hover_text(
                    "Go back one change. At the oldest version, this brings the change back.",
                )
                .on_disabled_hover_text("A backup must match the current file.")
                .clicked()
            {
                self.request(true);
            }
            if regular(ui, "Reload")
                .on_hover_text("Read the current game settings again")
                .clicked()
            {
                self.reload();
            }
        });
        let Some(_) = self.game else {
            status(
                ui,
                "The bundled game catalogue could not be read.",
                Tone::Error,
            );
            return;
        };
        ui.scope(|ui| {
            if let Some((text, tone)) = &self.message {
                status(ui, text, *tone);
            }
        });
        let width = (ui.available_width() * 0.246).clamp(192., 305.);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.;
            ui.allocate_ui_with_layout(
                vec2(width, ui.available_height()),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(width);
                    self.library(ui, installed);
                },
            );
            ui.allocate_ui_with_layout(ui.available_size(), Layout::top_down(Align::Min), |ui| {
                let game = self.game.unwrap();
                card(ui).inner_margin(15).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    self.source(ui, game);
                    self.options(ui, game);
                    self.table(ui);
                });
            });
        });
        self.start(ui.ctx());
    }

    fn library(&mut self, ui: &mut Ui, installed: &HashSet<&'static str>) {
        card(ui).inner_margin(12).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(heading("Open Game Settings", 15.));
            ui.label(note(format!(
                "{} games   ·   {} installed",
                catalog::games().len(),
                installed.len()
            )));
            ui.add_space(3.);
            search(ui, &mut self.search, "Find a game", ui.available_width());
            ui.checkbox(&mut self.installed_only, "Installed only");
            let supported = catalog::games().iter().filter(|g| game_settings::supports(&g.id)).count();
            ui.checkbox(&mut self.editing_only, format!("File editing ({supported})"))
                .on_hover_text("Show games with file editing support. Changes require a matching local settings file and recognised values.");
            let q = self.search.to_lowercase();
            let mut found = false;
            scroll(ui, "catalog-games", |ui| {
                let mut games: Vec<_> = catalog::games().iter().collect();
                games.sort_by_key(|g| !installed.contains(g.id.as_str()));
                for g in games {
                    let local = installed.contains(g.id.as_str());
                    if (self.installed_only && !local)
                        || (self.editing_only && !game_settings::supports(&g.id))
                        || (!q.is_empty()
                            && !g.title.to_lowercase().contains(&q)
                            && !g.executables.iter().any(|e| e.to_lowercase().contains(&q))
                            && !g.steam.is_some_and(|id| id.to_string() == q))
                    {
                        continue;
                    }
                    found = true;
                    let active = self.game.is_some_and(|game| game.id == g.id);
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 38.), Sense::click());
                    let c = palette(ui);
                    if active || response.hovered() {
                        ui.painter().rect_filled(
                            rect,
                            11,
                            if active { c.selected } else { c.hover },
                        );
                    }
                    if local {
                        ui.painter()
                            .circle_filled(rect.left_center() + vec2(10., 0.), 3., c.green);
                    }
                    let text = heading(&g.title, 13.5).color(if active { c.green } else { c.text });
                    let label =
                        Rect::from_min_max(rect.min + vec2(19., 0.), rect.max - vec2(6., 0.));
                    ui.new_child(
                        UiBuilder::new()
                            .max_rect(label)
                            .layout(Layout::left_to_right(Align::Center)),
                    )
                    .add(
                        Label::new(text)
                            .halign(Align::Min)
                            .truncate()
                            .selectable(false)
                            .sense(Sense::hover()),
                    );
                    response.widget_info(|| {
                        WidgetInfo::selected(WidgetType::SelectableLabel, true, active, &g.title)
                    });
                    let response = response
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(format!("{}\n{}", g.title, if game_settings::supports(&g.id) {
                            "Supports file editing"
                        } else {
                            "Manual setup"
                        }));
                    if response.clicked() && !active {
                        self.select(g);
                    }
                    if active && self.reset_scroll {
                        response.scroll_to_me(Some(Align::Center));
                    }
                }
                if !found {
                    ui.label(note("No matching games."));
                }
            });
        });
    }

    fn source(&mut self, ui: &mut Ui, g: &Game) {
        ui.horizontal(|ui| {
            let editable = game_settings::supports(&g.id);
            let title_width = (ui.available_width() - 132.).max(70.);
            ui.add_sized(
                [title_width, 28.],
                Label::new(heading(&g.title, 20.))
                    .halign(Align::Min)
                    .truncate(),
            )
            .on_hover_text(g.edition.as_ref().unwrap_or(&g.title));
            if let Some(config) = &self.config {
                if config.mappings.iter().any(Option::is_some) {
                    badge(ui, "File loaded", Tone::Success);
                } else {
                    badge(ui, "Manual setup", Tone::Warning);
                }
            } else if self.loading() {
                badge(ui, "Reading file", Tone::Info);
            } else if editable {
                badge(ui, "Check file", Tone::Warning);
            } else {
                badge(ui, "Guide only", Tone::Info);
            }
        });
        let old = self.choice.clone();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            if g.nvidia.is_some() {
                let active = matches!(old, Choice::Optimized(_));
                let button = ui.add_enabled_ui(self.plan.is_some(), |ui| segment(ui, "Optimise", active))
                    .inner
                    .on_disabled_hover_text("No suitable hardware reference or adjustable quality levels for this game. Use a recorded preset instead.")
                    .on_hover_text("Adjust quality for your hardware. Review changes before applying.");
                if button.clicked() && !active && let Some(plan) = &self.plan {
                    self.choice = Choice::Optimized(plan.suggested);
                }
            }
            if g.nvidia.is_some()
                && segment(ui, "NVIDIA", matches!(old, Choice::Nvidia(..)))
                    .on_hover_text("NVIDIA Recommended")
                    .clicked()
                && !matches!(old, Choice::Nvidia(..))
            {
                self.choice = reference(g, &self.gpu, &self.mode);
            }
            if !g.profiles.is_empty()
                && segment(ui, "Community", matches!(old, Choice::Community(_))).clicked()
                && !matches!(old, Choice::Community(_))
            {
                self.choice = Choice::Community(0);
            }
            if g.historical.is_some()
                && segment(ui, "Historical", matches!(old, Choice::History(_))).clicked()
                && !matches!(old, Choice::History(_))
            {
                self.choice = Choice::History(0);
            }
            if !g.vendor_tips.is_empty() && segment(ui, "Guide", old == Choice::Guide).clicked() {
                self.choice = Choice::Guide;
            }
        });
        let history = matches!(self.choice, Choice::History(_));
        match &mut self.choice {
            Choice::Optimized(index) => {
                let plan = self.plan.as_ref().unwrap();
                let gpu = &g.nvidia.as_ref().unwrap().results[plan.gpu].gpu;
                let matched = self.gpu == catalog::gpu_key(gpu) && self.mode == plan.mode;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.;
                    ui.label(note("Performance"));
                    ui.spacing_mut().slider_width = (ui.available_width() - 192.).clamp(88., 260.);
                    ui.add(Slider::new(index, 0..=plan.variants.len() - 1).show_value(false))
                        .on_hover_text("Changes detail levels only. Display mode, upscaling and ray tracing stay at the reference values.");
                    ui.label(note("Quality"));
                    if ui.add_enabled(*index != plan.suggested, Button::new("Use suggested")).clicked() {
                        *index = plan.suggested;
                    }
                });
                let v = &plan.variants[*index];
                let r = self.resources;
                let details = format!(
                    "{} · {} CPU threads · {} GiB RAM · {} GiB VRAM\nVectorPanel starts from a recorded GPU and resolution profile. With up to 8 CPU threads it lowers crowd and distance settings where possible. Below 16 GiB RAM or 8 GiB VRAM it lowers texture quality where possible. No benchmark was run.",
                    self.gpu.to_uppercase(),
                    r.threads,
                    r.ram,
                    r.vram
                );
                ui.horizontal_wrapped(|ui| {
                    badge(ui, v.label, Tone::Success);
                    ui.label(note(format!(
                        "Based on {gpu} · {} · {} adjusted",
                        plan.mode.replace('x', " × "),
                        v.changed
                    )))
                    .on_hover_text(&details);
                    if !matched {
                        badge(ui, "Approximate match", Tone::Warning);
                    }
                    ui.label(note("How it works")).on_hover_text(details);
                });
            }
            Choice::Nvidia(i, mode) => {
                let n = g.nvidia.as_ref().unwrap();
                ui.horizontal_wrapped(|ui| {
                    ComboBox::from_id_salt("gpu-reference")
                        .width(122.)
                        .selected_text(&n.results[*i].gpu)
                        .show_ui(ui, |ui| {
                            for (idx, r) in n.results.iter().enumerate() {
                                if ui.selectable_value(i, idx, &r.gpu).changed()
                                    && !r.modes.contains_key(mode.as_str())
                                {
                                    *mode = r.modes.first_key_value().unwrap().0.clone()
                                }
                            }
                        });
                    let r = &n.results[*i];
                    ComboBox::from_id_salt("mode-reference")
                        .width(130.)
                        .selected_text(mode.replace('x', " × "))
                        .show_ui(ui, |ui| {
                            for m in r.resolutions() {
                                ui.selectable_value(mode, m.to_string(), m.replace('x', " × "));
                            }
                        });
                    let exact = self.gpu == catalog::gpu_key(&r.gpu) && self.mode == *mode;
                    badge(
                        ui,
                        if exact {
                            "GPU + desktop match"
                        } else {
                            "Reference hardware"
                        },
                        if exact { Tone::Success } else { Tone::Warning },
                    );
                });
                ui.label(note(format!(
                    "NVIDIA Recommended  ·  {}  ·  {} GB  ·  {}",
                    n.cpu, n.ram_gb, n.observed
                )));
            }
            Choice::Community(i) | Choice::History(i) => {
                let profiles = if history {
                    &g.historical.as_ref().unwrap().profiles
                } else {
                    &g.profiles
                };
                if let Some(selected) = profiles.get(*i) {
                    ComboBox::from_id_salt("profile")
                        .selected_text(&selected.name)
                        .width(ui.available_width() - 14.)
                        .truncate()
                        .show_ui(ui, |ui| {
                            for (idx, p) in profiles.iter().enumerate() {
                                ui.selectable_value(i, idx, &p.name);
                            }
                        });
                }
            }
            _ => {}
        }
        if self.choice != old {
            if matches!(old, Choice::Optimized(_)) && matches!(self.choice, Choice::Optimized(_)) {
                self.adjust(g);
            } else {
                self.reload();
            }
        }
        let mut sources = vec![];
        let mut context = None;
        match self.choice {
            Choice::Community(i) => {
                let p = &g.profiles[i];
                let state = if p.status == "tested" {
                    "Tested"
                } else {
                    "Proposed · Untested"
                };
                context = Some(format!("{state}  ·  Base preset — {}. {}", p.base, p.notes));
                for s in &g.sources {
                    if p.sources.contains(&s.id) {
                        sources.push((s.author.as_str(), s.title.as_str(), s.url.as_str()));
                    }
                }
            }
            Choice::History(i) => {
                let p = &g.historical.as_ref().unwrap().profiles[i];
                context = Some(format!(
                    "Historical · Untested on current builds. {}",
                    p.notes
                ));
                if let Some(url) = p.source.as_deref() {
                    sources.push(("Source", &p.name, url));
                }
            }
            Choice::Guide => {
                context = Some("Individual tips from NVIDIA’s published graphics guide.".into());
                for s in &g.sources {
                    if self
                        .rows
                        .iter()
                        .any(|row| row.source.as_ref() == Some(&s.id))
                    {
                        sources.push((&s.author, &s.title, &s.url));
                    }
                }
            }
            _ => {}
        }
        if let Some(context) = context {
            ui.add(Label::new(note(&context)).truncate())
                .on_hover_text(&context);
            ui.horizontal_wrapped(|ui| {
                for (author, title, url) in sources {
                    if url.starts_with("https://") {
                        ui.hyperlink_to(author, url).on_hover_text(title);
                    }
                }
            });
        }
    }

    fn options(&mut self, ui: &mut Ui, g: &Game) {
        rule(ui);
        let before = self.compare.clone();
        let mut store = None;
        let available = self
            .checked
            .iter()
            .enumerate()
            .filter(|(i, _)| self.editable(*i))
            .count();
        if let Some(info) = &self.unavailable {
            ui.add(Label::new(note(info)).truncate())
                .on_hover_text(info);
        } else if self.loading() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(note("Reading game settings…"));
            });
        } else if let Some(cfg) = &self.config {
            ui.horizontal(|ui| {
                let all = self.checked.iter().filter(|v| **v).count() == available;
                if ui
                    .add_enabled(
                        available > 0,
                        Button::new(if all {
                            "Clear selection"
                        } else {
                            "Select changes"
                        }),
                    )
                    .clicked()
                {
                    self.skipped.clear();
                    if all {
                        self.skipped
                            .extend(self.rows.iter().map(|r| r.label.clone()));
                    }
                    self.checked = (0..self.rows.len())
                        .map(|i| !all && cfg.mappings[i].as_ref().is_some_and(|m| m.changed()))
                        .collect();
                }
                let mapped = cfg.mappings.iter().flatten().count();
                ui.label(note(format!(
                    "{} of {} mapped   ·   {available} changes",
                    mapped,
                    self.rows.len()
                )))
                .on_hover_text(cfg.path().display().to_string());
                right(ui, |ui| {
                    if cfg.backup_dir().is_dir()
                        && ui
                            .link("Backups")
                            .on_hover_text(cfg.backup_dir().display().to_string())
                            .clicked()
                    {
                        let _ = crate::explorer::open(cfg.backup_dir());
                    }
                });
            });
            if let Some(active) = cfg.store() {
                ui.horizontal(|ui| {
                    ui.label(note("Settings file"));
                    for (choice, name) in [(Store::Steam, "Steam"), (Store::Gog, "GOG")] {
                        if segment(ui, name, active == choice)
                            .on_hover_text("Each store's version has its own settings file. Choose the one you play.")
                            .clicked()
                            && active != choice
                        {
                            store = Some(choice);
                        }
                    }
                });
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(note("Compare with"));
            let default = if self.config.is_some() || self.loading() {
                "Current settings"
            } else {
                "No comparison"
            };
            ComboBox::from_id_salt("compare")
                .selected_text(if self.compare == Choice::Empty {
                    default.into()
                } else {
                    self.compare.name(g, self.plan.as_ref())
                })
                .width((ui.available_width() - 158.).clamp(135., 306.))
                .truncate()
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.compare, Choice::Empty, default);
                    let mut other = |c: Choice| {
                        if c != self.choice {
                            let name = c.name(g, self.plan.as_ref());
                            ui.selectable_value(&mut self.compare, c, name);
                        }
                    };
                    if let Some(plan) = &self.plan {
                        for i in 0..plan.variants.len() {
                            other(Choice::Optimized(i));
                        }
                    }
                    for i in 0..g.profiles.len() {
                        other(Choice::Community(i));
                    }
                    if let Some(h) = &g.historical {
                        for i in 0..h.profiles.len() {
                            other(Choice::History(i));
                        }
                    }
                    if !g.vendor_tips.is_empty() {
                        other(Choice::Guide);
                    }
                    if let Some(n) = &g.nvidia {
                        for (i, r) in n.results.iter().enumerate() {
                            for mode in r.resolutions() {
                                other(Choice::Nvidia(i, mode.into()));
                            }
                        }
                    }
                });
            if self.config.is_some() || self.compare != Choice::Empty {
                ui.checkbox(&mut self.differences, "Differences only")
                    .on_hover_text("Show different values for settings available on both sides.");
            }
        });
        if before != self.compare {
            self.other = self.compare.rows(g, self.plan.as_ref());
            self.reset_scroll = true;
            self.differences = false;
        }
        if store.is_some() {
            self.store = store;
            self.reload();
        }
    }

    fn table(&mut self, ui: &mut Ui) {
        let local = self.compare == Choice::Empty;
        let loading = self.loading();
        let c = palette(ui);
        let space = ui.available_width() - 24.;
        let key = space * 0.43;
        let value = space * 0.25;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            column(ui, key, "SETTING", c.dim, 24.);
            column(
                ui,
                value,
                if local {
                    if self.config.is_some() || loading {
                        "CURRENT"
                    } else {
                        "APPLY"
                    }
                } else {
                    "COMPARE"
                },
                c.dim,
                24.,
            );
            column(ui, value, "PRESET", c.dim, 24.);
        });
        rule(ui);
        let mut scroll = ScrollArea::vertical()
            .id_salt("settings-list")
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.reset_scroll) {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(4., 2.);
            let mut visible = 0;
            for (i, row) in self.rows.iter().enumerate() {
                let mapping = self
                    .config
                    .as_ref()
                    .and_then(|cfg| cfg.mappings[i].as_ref());
                let supported = mapping.is_some_and(|m| m.changed());
                let other = self
                    .other
                    .iter()
                    .find(|s| s.label.eq_ignore_ascii_case(&row.label));
                let changed = if local {
                    supported
                } else {
                    other
                        .is_some_and(|o| !o.unavailable && !row.unavailable && o.value != row.value)
                };
                if self.differences && !changed {
                    continue;
                }
                visible += 1;
                let current = if !local {
                    other.map_or("—", |s| {
                        if s.unavailable {
                            "Unavailable"
                        } else {
                            &s.value
                        }
                    })
                } else if let Some(m) = mapping {
                    &m.current
                } else if row.unavailable {
                    "—"
                } else if loading {
                    "…"
                } else {
                    "Manual"
                };
                let preset = if row.unavailable {
                    "Unavailable"
                } else if local && let Some(m) = mapping {
                    &m.target
                } else {
                    &row.value
                };
                let detail = if row.why.is_empty() {
                    row.label.clone()
                } else {
                    format!("{}\n{}", row.label, row.why)
                };
                ui.horizontal(|ui| {
                    let start = ui.cursor().left();
                    if supported {
                        if ui
                            .checkbox(&mut self.checked[i], "")
                            .on_hover_text("Include this game setting when applying the preset")
                            .changed()
                        {
                            if self.checked[i] {
                                self.skipped.remove(&row.label);
                            } else {
                                self.skipped.insert(row.label.clone());
                            }
                        }
                    } else if mapping.is_some() {
                        dot(ui, Tone::Success);
                    }
                    let offset = ui.cursor().left() - start;
                    column(ui, key - offset, &row.label, c.text, 34.).on_hover_text(detail);
                    column(ui, value, current, c.dim, 34.).on_hover_text(current);
                    column(
                        ui,
                        value,
                        preset,
                        if row.unavailable {
                            c.muted
                        } else if changed {
                            c.green
                        } else {
                            c.text
                        },
                        34.,
                    )
                    .on_hover_text(if row.unavailable {
                        row.why.as_str()
                    } else {
                        preset
                    });
                });
                rule(ui);
            }
            if visible == 0 {
                ui.label(note("No differences among comparable settings."));
            }
        });
    }

    pub fn confirm(&mut self, ctx: &Context) {
        let (Some(review), Some(config), Some(game)) = (&self.review, &self.config, self.game)
        else {
            return;
        };
        let mut cancel = false;
        let mut apply = false;
        let close = modal(ctx, "game-config-review", |ui| {
            ui.label(heading(
                if review.restoring {
                    "Restore game settings?"
                } else {
                    "Apply game settings?"
                },
                22.,
            ));
            ui.label(heading(&game.title, 16.));
            ui.label(note(config.path().display().to_string()));
            if review.restoring {
                ui.label("Restore the complete file from the matching backup. This also backs up the current file.");
            } else {
                ui.label(note(format!(
                    "{}   ·   Only the {} checked settings will change. Preset sliders and manual settings stay as they are.",
                    self.choice.name(game,self.plan.as_ref()),
                    review.changes.len()
                )));
                ScrollArea::vertical().max_height(230.).show(ui, |ui| {
                    for (key, from, to) in &review.changes {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(heading(key, 13.));
                            ui.label(note(format!("{from} → {to}")));
                        });
                    }
                });
            }
            ui.label(note("Close the game first. VectorPanel verifies a local backup before replacing the file. A later edit by the game may require manual recovery."));
            ui.horizontal(|ui| {
                cancel = regular(ui, "Cancel").clicked();
                right(ui, |ui| {
                    apply = primary(
                        ui,
                        if review.restoring {
                            "Restore backup"
                        } else {
                            "Back up and apply"
                        },
                    )
                    .clicked()
                });
            });
        });
        if apply && !cfg!(feature = "ui-smoke-test") {
            let result = config.commit(self.review.take().unwrap());
            self.reload();
            ctx.request_repaint();
            self.message = Some(match result {
                Ok(file) => (
                    format!(
                        "Game settings saved and verified. Backup in {}.",
                        file.parent().unwrap().display()
                    ),
                    Tone::Success,
                ),
                Err(e) => (format!("{e:#}"), Tone::Error),
            });
        } else if cancel || close {
            self.review = None;
        }
    }
}

#[cfg(feature = "ui-smoke-test")]
impl Panel {
    pub(super) fn smoke_name(&self) -> &'static str {
        if self.reviewing() {
            "PresetReview"
        } else if self.compare != Choice::Empty {
            "PresetComparison"
        } else {
            "Presets"
        }
    }

    pub(super) fn next_smoke_view(&mut self) -> bool {
        if self.review.take().is_some() {
            return false;
        }
        let Some(game) = self.game else { return false };
        if self.compare == Choice::Empty && !game.profiles.is_empty() {
            let nvidia = self.choice.clone();
            if nvidia == Choice::Empty {
                return false;
            }
            self.choice = Choice::Community(0);
            self.reload();
            self.compare = nvidia;
            self.other = self.compare.rows(game, self.plan.as_ref());
            return true;
        }
        if self.checked.contains(&true) {
            self.request(false);
        }
        self.reviewing()
    }
}

fn column(ui: &mut Ui, width: f32, text: &str, color: Color32, height: f32) -> Response {
    ui.add_sized(
        [width.max(15.), height],
        Label::new(
            RichText::new(text)
                .size(if height < 30. { 11.5 } else { 13.5 })
                .color(color),
        )
        .truncate()
        .halign(Align::Min),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_an_exact_gpu_and_screen_or_a_valid_reference() {
        let game = catalog::by_name("Cyberpunk 2077").unwrap();
        let gpu = catalog::gpu_key("NVIDIA GeForce RTX 4070");
        let selected = reference(game, &gpu, "3840x2160");
        assert_eq!(selected.name(game, None), "RTX 4070 · 3840 × 2160");
        let Choice::Nvidia(i, mode) = reference(game, &gpu, "123x456") else {
            panic!()
        };
        assert_eq!(
            catalog::gpu_key(&game.nvidia.as_ref().unwrap().results[i].gpu),
            gpu
        );
        assert_eq!(mode, "2560x1440");
        for game in catalog::games() {
            let choice = reference(game, "gtx 1660", "0x0");
            if let Choice::Nvidia(i, _) = &choice {
                let card = &game.nvidia.as_ref().unwrap().results[*i].gpu;
                assert!(matches!(card.as_str(), "RTX 3060" | "RTX 4070"), "{card}");
            }
            assert!(!choice.rows(game, None).is_empty());
            assert!(!choice.name(game, None).is_empty());
        }
    }

    #[test]
    fn optimizer_enables_only_real_variants_and_compares_against_the_reference() {
        let mut panel = Panel {
            gpu: "rtx 4090".into(),
            mode: "3840x2160".into(),
            ..Default::default()
        };
        let game = catalog::by_name("Alan Wake 2").unwrap();
        assert!(!game_settings::supports(&game.id));
        panel.select(game);
        assert!(matches!(panel.choice, Choice::Optimized(_)));
        let plan = panel.plan.as_ref().unwrap();
        let index = plan.variants.iter().position(|v| v.changed > 0).unwrap();
        panel.compare = Choice::Nvidia(plan.gpu, plan.mode.clone());
        panel.other = panel.compare.rows(game, Some(plan));
        panel.choice = Choice::Optimized(index);
        panel.adjust(game);
        assert!(
            panel
                .rows
                .iter()
                .zip(&panel.other)
                .any(|(a, b)| a.value != b.value)
        );
        assert!(panel.checked.iter().all(|x| !*x));
        assert!(panel.unavailable.as_deref().unwrap().contains("Guide only"));
        panel.gpu = "unknown".into();
        panel.select(game);
        assert!(panel.plan.is_none());
        assert!(matches!(panel.choice, Choice::Nvidia(..)));
    }

    #[test]
    fn a_settings_file_is_read_outside_the_ui_and_an_error_is_shown() {
        let mut panel = Panel::default();
        let game = catalog::by_name("Cyberpunk 2077").unwrap();
        panel.select(game);
        assert!(matches!(panel.load, Load::Wanted));
        assert!(panel.config.is_none() && panel.unavailable.is_none());
        assert!(!panel.rows.is_empty() && !panel.checked.contains(&true));
        let (tx, rx) = mpsc::channel();
        panel.load = Load::Running(rx);
        panel.poll();
        assert!(panel.loading());
        tx.send(Err(anyhow!("No file"))).unwrap();
        panel.poll();
        assert!(!panel.loading());
        assert_eq!(panel.unavailable.as_deref(), Some("No file"));
        // A thread that ended without an answer must not load forever.
        panel.reload();
        assert!(panel.unavailable.is_none());
        panel.load = Load::Running(mpsc::channel().1);
        panel.poll();
        assert!(!panel.loading() && panel.unavailable.is_some());
        // Switching to a guide drops a file that is still being read.
        panel.load = Load::Running(mpsc::channel().1);
        panel.select(catalog::by_name("Alan Wake 2").unwrap());
        assert!(!panel.loading());
    }

    #[test]
    fn switching_games_drops_the_comparison_and_selection() {
        let mut panel = Panel {
            compare: Choice::Nvidia(3, "3840x2160".into()),
            differences: true,
            checked: vec![true],
            ..Default::default()
        };
        let game = catalog::games()
            .iter()
            .find(|g| g.nvidia.is_none() && !game_settings::supports(&g.id))
            .unwrap();
        panel.select(game);
        assert_eq!(panel.choice, Choice::Community(0));
        assert_eq!(panel.compare, Choice::Empty);
        assert!(!panel.differences);
        assert!(!panel.checked.contains(&true));
        assert!(panel.config.is_none());
    }
}
