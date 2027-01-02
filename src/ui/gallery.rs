//! Shared by the Capture page and the in-game overlay. Grid previews are requested on
//! demand and released when a page leaves the gallery.
mod edit;
mod hdr;
mod media;
mod player;
#[cfg(test)]
mod tests;
mod video;

use super::{picker::Picker, theme::*};
use crate::widgets::*;
use media::{Item, Library};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const PAGE_SIZE: usize = 120;

#[derive(Default, Clone, Copy, PartialEq)]
enum Filter {
    #[default]
    All,
    Videos,
    Screenshots,
    Favourites,
}
impl Filter {
    fn matches(self, item: &Item) -> bool {
        match self {
            Self::All => true,
            Self::Videos => item.video(),
            Self::Screenshots => !item.video(),
            Self::Favourites => item.favourite,
        }
    }
}

struct Tile {
    item: Item,
    texture: Option<TextureHandle>,
    failure: Option<String>,
    info: video::Info,
}

enum Finished {
    Scan(Library),
    Preview(usize, anyhow::Result<(ColorImage, video::Info)>),
}

/// Runs beside scans and previews, so the gallery stays usable.
struct Export {
    worker: JoinHandle<anyhow::Result<PathBuf>>,
    stop: Arc<AtomicBool>,
    clip: bool,
}

#[derive(Default)]
pub(super) struct State {
    source: Option<(PathBuf, Option<PathBuf>)>,
    dirty: bool,
    refresh_on_return: bool,
    pending_photo: Option<PathBuf>,
    video_previews: bool,
    tiles: Vec<Tile>,
    editor: edit::Editor,
    player: player::Player,
    format: video::Format,
    query: String,
    game: Option<String>,
    games: BTreeSet<String>,
    page: usize,
    truncated: bool,
    filter: Filter,
    selected: Option<usize>,
    start: f64,
    end: f64,
    job: Option<JoinHandle<anyhow::Result<Finished>>>,
    export: Option<Export>,
    import: Picker,
    message: Option<(String, Tone)>,
}

impl State {
    /// Explicit photo shortcut only. Keep the exact published path until the
    /// next fresh scan.
    pub(super) fn open_screenshot(&mut self, path: PathBuf) {
        self.pending_photo = Some(path);
        self.refresh();
    }

    // A shortcut, automatic highlight or export can finish while the user is
    // editing a file. Keep that selection and its pending edits intact.
    pub(super) fn capture_saved(&mut self) {
        if self.selected.is_some() {
            self.refresh_on_return = true;
        } else {
            self.refresh();
        }
    }

    fn refresh(&mut self) {
        self.refresh_on_return = false;
        self.dirty = true;
        self.selected = None;
        self.tiles.clear();
        self.player = Default::default();
        self.games.clear();
        self.editor = edit::Editor::default();
        self.truncated = false;
        self.message = None;
    }

    pub(super) fn exporting(&self) -> bool {
        self.export
            .as_ref()
            .is_some_and(|export| !export.worker.is_finished())
    }

    pub(super) fn pause(&mut self) {
        self.player.pause();
    }

    fn select(&mut self, id: usize) {
        if let Some(previous) = self.selected
            && previous != id
        {
            self.tiles[previous].texture = None;
        }
        self.selected = Some(id);
        self.editor = edit::Editor::default();
        self.player = Default::default();
        self.format = video::Format::Copy;
        self.start = 0.;
        self.end = self.tiles[id].info.length.unwrap_or_default();
        self.message = None;
    }

    fn spawn(&mut self, job: impl FnOnce() -> anyhow::Result<Finished> + Send + 'static) {
        match thread::Builder::new().name("gallery".into()).spawn(job) {
            Ok(worker) => self.job = Some(worker),
            Err(err) => {
                self.message = Some((err.to_string(), Tone::Error));
                self.pending_photo = None;
            }
        }
    }

    fn save(
        &mut self,
        clip: bool,
        work: impl FnOnce(&AtomicBool) -> anyhow::Result<PathBuf> + Send + 'static,
    ) {
        self.message = None;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        match thread::Builder::new()
            .name("gallery export".into())
            .spawn(move || work(&flag))
        {
            Ok(worker) => self.export = Some(Export { worker, stop, clip }),
            Err(err) => self.message = Some((err.to_string(), Tone::Error)),
        }
    }

    fn poll_export(&mut self) {
        let Some(export) = self.export.take_if(|e| e.worker.is_finished()) else {
            return;
        };
        let result = export
            .worker
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Gallery worker stopped.")));
        self.message = Some(match result {
            Ok(path) => {
                self.capture_saved();
                (format!("Saved {}", path.display()), Tone::Success)
            }
            Err(_) if export.stop.load(Ordering::Relaxed) => {
                ("Export cancelled.".into(), Tone::Warning)
            }
            Err(err) => (format!("{err:#}"), Tone::Error),
        });
    }

    fn poll(&mut self, ctx: &Context, folder: &Path) {
        self.poll_export();
        if let Some(job) = self.job.take_if(|j| j.is_finished()) {
            let result = job
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Gallery worker stopped.")));
            if !self.dirty {
                match result {
                    Err(err) => {
                        self.pending_photo = None;
                        self.message = Some((format!("{err:#}"), Tone::Error));
                    }
                    Ok(Finished::Scan(lib)) => {
                        self.truncated = lib.truncated;
                        self.games = lib.items.iter().filter_map(|i| i.game.clone()).collect();
                        if self.game.as_ref().is_some_and(|g| !self.games.contains(g)) {
                            self.game = None;
                        }
                        self.tiles = lib
                            .items
                            .into_iter()
                            .map(|item| Tile {
                                item,
                                texture: None,
                                failure: None,
                                info: Default::default(),
                            })
                            .collect();
                        if let Some(path) = self.pending_photo.take() {
                            if let Some(i) = self
                                .tiles
                                .iter()
                                .position(|t| !t.item.video() && t.item.path == path)
                            {
                                let previous = self.message.take();
                                self.filter = Filter::Screenshots;
                                self.query.clear();
                                self.game = None;
                                self.select(i);
                                self.message = previous;
                            } else {
                                self.message = Some((
                                    "The new screenshot is unavailable in this folder.".into(),
                                    Tone::Warning,
                                ));
                            }
                        }
                    }
                    Ok(Finished::Preview(i, result)) => match result {
                        Ok((img, info)) => {
                            if self.selected == Some(i) && !self.tiles[i].item.video() {
                                self.editor.source = Some(img.clone());
                            }
                            self.tiles[i].texture = Some(ctx.load_texture(
                                "capture-preview",
                                img,
                                TextureOptions::LINEAR,
                            ));
                            // A reopened clip can be trimmed before its
                            // picture has loaded again.
                            let known = self.tiles[i].info.length.is_some();
                            self.tiles[i].info = info;
                            if self.selected == Some(i) && !known {
                                self.end = info.length.unwrap_or_default();
                            }
                        }
                        Err(err) => self.tiles[i].failure = Some(format!("{err:#}")),
                    },
                }
            }
        }
        if self.dirty && self.job.is_none() {
            self.dirty = false;
            let folder = folder.to_path_buf();
            let requested = self.pending_photo.clone();
            self.spawn(move || media::scan_for(&folder, requested.as_deref()).map(Finished::Scan));
        }
    }

    fn request(&mut self, i: usize, ffmpeg: Option<&Path>) {
        let tile = &self.tiles[i];
        let needs_pixels =
            self.selected == Some(i) && !tile.item.video() && self.editor.source.is_none();
        if self.job.is_some()
            || self.dirty
            || (tile.texture.is_some() && !needs_pixels)
            || tile.failure.is_some()
        {
            return;
        }
        let item = tile.item.clone();
        if item.video() {
            if (self.video_previews || self.selected == Some(i))
                && let Some(path) = ffmpeg
            {
                let path = path.to_path_buf();
                self.spawn(move || Ok(Finished::Preview(i, video::preview(&path, &item))));
            }
        } else {
            self.spawn(move || {
                Ok(Finished::Preview(
                    i,
                    item.preview().map(|(img, hdr)| {
                        (
                            img,
                            video::Info {
                                hdr,
                                ..Default::default()
                            },
                        )
                    }),
                ))
            });
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, folder: &Path, ffmpeg: Option<&Path>) {
        if cfg!(feature = "ui-smoke-test") {
            ui.label(note("Gallery access is disabled during layout tests."));
            return;
        }
        if self
            .source
            .as_ref()
            .is_none_or(|(dir, exe)| dir != folder || exe.as_deref() != ffmpeg)
        {
            self.refresh();
            self.video_previews = false;
            self.game = None;
            self.query.clear();
            self.page = 0;
            self.source = Some((folder.to_path_buf(), ffmpeg.map(Path::to_path_buf)));
        }
        self.poll(ui.ctx(), folder);
        // A file chosen during an export waits until that export is done.
        if self.export.is_none()
            && let Some(source) = self.import.take()
        {
            self.query.clear();
            self.game = None;
            self.page = 0;
            self.filter = Filter::All;
            let root = folder.to_path_buf();
            self.save(false, move |_| media::import_rustcap(&root, &source));
        }
        if self.selected.is_none() {
            let narrow = ui.available_width() < 350.;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                for (filter, label) in [
                    (Filter::All, "All"),
                    (Filter::Videos, "Videos"),
                    (
                        Filter::Screenshots,
                        if narrow { "Photos" } else { "Screenshots" },
                    ),
                    (Filter::Favourites, "Favourites"),
                ] {
                    if segment(ui, label, self.filter == filter).clicked() {
                        self.filter = filter;
                        self.page = 0;
                    }
                }
                if regular(ui, "Refresh").clicked() {
                    self.refresh();
                }
                if ui
                    .add_enabled(
                        self.export.is_none() && !self.import.busy(),
                        Button::new(heading("Import RustCap media…", 13.5)).min_size(vec2(40., 35.)),
                    )
                    .on_hover_text("Copy a RustCap screenshot or MP4 into Games\\RustCap and keep the original.")
                    .clicked()
                {
                    self.import.open(ui.ctx(), || {
                        rfd::FileDialog::new()
                            .set_title("Copy a RustCap capture to the Gallery")
                            .add_filter("RustCap captures", &["png", "mp4"])
                            .pick_file()
                    });
                }
            });
            ui.horizontal_wrapped(|ui| {
                let width = ui.available_width();
                if !self.games.is_empty() {
                    let old = self.game.clone();
                    ComboBox::from_id_salt("gallery-game")
                        .width((width * 0.4).clamp(110., 220.))
                        .truncate()
                        .selected_text(self.game.as_deref().unwrap_or("All games"))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.game, None, "All games");
                            for game in &self.games {
                                ui.selectable_value(&mut self.game, Some(game.clone()), game);
                            }
                        });
                    if old != self.game {
                        self.page = 0;
                    }
                }
                if ui
                    .add(
                        TextEdit::singleline(&mut self.query)
                            .hint_text("Search game, date or file")
                            .char_limit(100)
                            .desired_width((ui.available_width() - 70.).clamp(96., 350.)),
                    )
                    .changed()
                {
                    self.page = 0;
                }
                if !self.query.is_empty() && flat(ui, "Clear").clicked() {
                    self.query.clear();
                    self.page = 0;
                }
            });
        }
        let ids = self.matches();
        if let Some(i) = self.selected {
            self.navigation(ui, &ids, i);
        }
        if let Some(export) = &self.export {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label("Saving a new file…");
                let waiting = !export.stop.load(Ordering::Relaxed);
                if export.clip
                    && ui
                        .add_enabled_ui(waiting, |ui| regular(ui, "Cancel").clicked())
                        .inner
                {
                    export.stop.store(true, Ordering::Relaxed);
                }
            });
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        }
        if let Some((message, tone)) = &self.message {
            status(ui, message, *tone);
        }
        if self.dirty {
            ui.ctx().request_repaint_after(Duration::from_millis(60));
            return;
        }
        ui.add_space(4.);
        if let Some(i) = self.selected {
            // Each photo opens at its preview, even if the previous editor
            // was scrolled down to the adjustment sliders.
            ui.push_id(Id::new(&self.tiles[i].item.path), |ui| {
                scroll(ui, "gallery-detail", |ui| self.detail(ui, i, ffmpeg));
            });
        } else {
            let pages = ids.len().div_ceil(PAGE_SIZE).max(1);
            self.page = self.page.min(pages - 1);
            if pages > 1 {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(self.page > 0, Button::new("Previous"))
                        .clicked()
                    {
                        self.page -= 1;
                    }
                    ui.label(note(format!("Page {} / {pages}", self.page + 1)));
                    if ui
                        .add_enabled(self.page + 1 < pages, Button::new("Next"))
                        .clicked()
                    {
                        self.page += 1;
                    }
                });
            }
            let start = self.page * PAGE_SIZE;
            let ids = &ids[start..(start + PAGE_SIZE).min(ids.len())];
            for (i, tile) in self.tiles.iter_mut().enumerate() {
                if tile.texture.is_some() && ids.binary_search(&i).is_err() {
                    tile.texture = None;
                }
            }
            scroll(ui, "gallery-grid", |ui| {
                if self.tiles.is_empty() && self.job.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Finding captures…");
                    });
                    return;
                }
                if ids.is_empty() {
                    card(ui).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(heading("No matching captures", 17.));
                        ui.label(note(
                            "Search covers VectorPanel captures in this folder and its game folders.",
                        ));
                        ui.label(note(folder.display().to_string()));
                    });
                    return;
                }
                if self.truncated {
                    ui.label(note(
                        "Some folders were unavailable, or older captures beyond the newest 4,096 are not listed.",
                    ));
                }
                if ids.iter().any(|&i| self.tiles[i].item.video()) {
                    self.video_button(ui, ffmpeg);
                }
                let gap = 10.;
                let w = ui.available_width();
                let cols = (((w + gap) / 190.).floor() as usize).clamp(1, 6);
                let width = ((w + gap) / cols as f32 - gap).floor();
                for row in ids.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for &i in row {
                            let tile = &self.tiles[i];
                            let response = tile.card(ui, width);
                            if ui.is_rect_visible(response.rect) {
                                self.request(i, ffmpeg);
                            }
                            if response.clicked() {
                                self.select(i);
                            }
                        }
                    });
                    ui.add_space(2.);
                }
            });
        }
        if self.job.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        }
    }

    fn matches(&self) -> Vec<usize> {
        let query = self.query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        self.tiles
            .iter()
            .enumerate()
            .filter_map(|(i, tile)| {
                // Unstarring an open favourite should keep its editor on screen.
                let item = &tile.item;
                (self.selected == Some(i)
                    || (self.filter.matches(item)
                        && self
                            .game
                            .as_ref()
                            .is_none_or(|g| Some(g) == item.game.as_ref())
                        && terms.iter().all(|s| item.search.contains(s))))
                .then_some(i)
            })
            .collect()
    }

    fn video_button(&mut self, ui: &mut Ui, ffmpeg: Option<&Path>) {
        if self.video_previews {
            return;
        }
        if let Some(path) = ffmpeg {
            if regular(ui, "Load video previews")
                .on_hover_text(format!(
                    "Use {} to show a picture and the length of each video. You can open a video without this.",
                    path.display()
                ))
                .clicked()
            {
                self.video_previews = true;
            }
        } else {
            ffmpeg_note(ui);
        }
    }

    fn navigation(&mut self, ui: &mut Ui, ids: &[usize], i: usize) {
        let at = ids.iter().position(|&id| id == i).unwrap_or(0);
        self.page = at / PAGE_SIZE;
        let narrow = ui.available_width() < 350.;
        ui.horizontal_wrapped(|ui| {
            if regular(ui, if narrow { "Back" } else { "Back to gallery" }).clicked() {
                self.player = Default::default();
                self.selected = None;
                if self.refresh_on_return {
                    self.refresh();
                    return;
                }
            }
            ui.label(note(format!("{} / {}", at + 1, ids.len())));
            ui.add_enabled_ui(at > 0, |ui| {
                if regular(ui, if narrow { "Prev" } else { "Previous" }).clicked() {
                    self.select(ids[at - 1]);
                }
            });
            ui.add_enabled_ui(at + 1 < ids.len(), |ui| {
                if regular(ui, "Next").clicked() {
                    self.select(ids[at + 1]);
                }
            });
            if self.selected == Some(i) {
                let item = &mut self.tiles[i].item;
                if regular(
                    ui,
                    if item.favourite {
                        "Unfavourite"
                    } else {
                        "Favourite"
                    },
                )
                .clicked()
                {
                    match item.toggle_favourite() {
                        Ok(()) => self.message = None,
                        Err(e) => self.message = Some((format!("{e:#}"), Tone::Error)),
                    }
                }
            }
        });
    }

    fn detail(&mut self, ui: &mut Ui, i: usize, ffmpeg: Option<&Path>) {
        if self.tiles[i].item.video() && ffmpeg.is_none() {
            ffmpeg_note(ui);
        }
        self.request(i, ffmpeg);
        let tile = &self.tiles[i];
        let item = &tile.item;
        let width = ui.available_width();
        let (rect, _) =
            ui.allocate_exact_size(vec2(width, (width * 9. / 16.).min(290.)), Sense::hover());
        if item.video() {
            let frame = self
                .player
                .poll(ui.ctx(), tile.info.length.unwrap_or_default());
            tile.preview(ui, rect, frame, None);
            if let Some(ffmpeg) = ffmpeg {
                self.player
                    .controls(ui, ffmpeg, item, tile.info, &mut self.start, &mut self.end);
            }
        } else {
            let crop = self.editor.preview_crop();
            tile.preview(ui, rect, self.editor.preview(ui.ctx()), crop);
        }
        ui.label(heading(
            format!(
                "{}  ·  {}",
                item.kind,
                item.date.format("%d %b %Y   %H:%M:%S")
            ),
            16.,
        ));
        ui.label(note(item.path.display().to_string()));
        if let Some(err) = &tile.failure {
            status(ui, err, Tone::Warning);
        }
        ui.horizontal_wrapped(|ui| {
            let explorer = if width < 350. {
                "Explorer"
            } else {
                "Show in Explorer"
            };
            for (label, reveal) in [("Open", false), (explorer, true)] {
                if regular(ui, label).clicked()
                    && let Err(err) = item.launch(reveal)
                {
                    self.message = Some((format!("{err:#}"), Tone::Error));
                }
            }
            if regular(ui, "Copy path").clicked() {
                ui.ctx().copy_text(item.path.display().to_string());
                self.message = Some(("Path copied".to_string(), Tone::Success));
            }
        });
        if !item.video() {
            if tile.info.hdr {
                ui.label(note(
                    "HDR original · Preview and edited PNG copies use SDR colour.",
                ));
            }
            if let Some(settings) = self.editor.controls(ui, self.export.is_none()) {
                let item = item.clone();
                self.save(false, move |_| settings.save(&item));
            }
            return;
        }
        let info = tile.info;
        let (Some(ffmpeg), Some(length)) = (ffmpeg, info.length) else {
            if tile.texture.is_some() {
                ui.label(note("This video has no readable duration for trimming."));
            }
            return;
        };
        use video::Format;
        rule(ui);
        ui.label(heading("Export a copy", 16.));
        if !self.format.valid(item, info) {
            self.format = video::Format::Precise;
        }
        let mut export = false;
        ComboBox::from_id_salt("clip-output")
            .width(186.)
            .selected_text(self.format.label())
            .show_ui(ui, |ui| {
                for format in [Format::Copy, Format::Precise, Format::Mp4, Format::Gif] {
                    if format.valid(item, info) {
                        ui.selectable_value(&mut self.format, format, format.label());
                    }
                }
            });
        ui.label(note(if info.hdr {
            "HDR video uses MKV quick copy to preserve its colour and audio tracks."
        } else {
            self.format.note()
        }));
        ui.spacing_mut().slider_width = (ui.available_width() - 160.).clamp(80., 420.);
        for (name, value) in [("Start", &mut self.start), ("End", &mut self.end)] {
            ui.horizontal(|ui| {
                let label = ui.add_sized([45., 28.], Label::new(heading(name, 14.)));
                let moved = ui
                    .add(
                        Slider::new(value, 0.0..=length)
                            .step_by(0.001)
                            .fixed_decimals(3)
                            .suffix(" s"),
                    )
                    .labelled_by(label.id)
                    .changed();
                if moved {
                    self.player.seek(*value);
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            let long = self.format == Format::Gif && self.end - self.start > 30.;
            let ready = self.end > self.start && !long && self.export.is_none();
            ui.add_enabled_ui(ready, |ui| {
                export = primary(ui, "Export clip").clicked();
            });
            if long {
                ui.label(note("Select up to 30 seconds."));
            } else if self.end > self.start {
                ui.label(note(format!("{:.2} s selected", self.end - self.start)));
            } else {
                ui.label(note("Set End after Start."));
            }
        });
        if export {
            let ffmpeg = ffmpeg.to_path_buf();
            let item = item.clone();
            let (start, end) = (self.start, self.end);
            let format = self.format;
            self.player.pause();
            self.save(true, move |stop| {
                video::export(&ffmpeg, &item, start, end, info, format, stop)
            });
        }
    }
}

fn ffmpeg_note(ui: &mut Ui) {
    ui.label(note("Choose FFmpeg in Capture to play and export videos."));
}

impl Tile {
    fn preview(
        &self,
        ui: &Ui,
        rect: Rect,
        adjusted: Option<&TextureHandle>,
        crop: Option<(Rect, Vec2)>,
    ) {
        let p = ui.painter();
        p.rect_filled(rect, 6, palette(ui).well);
        if let Some(image) = adjusted.or(self.texture.as_ref()) {
            let (uv, size) = crop.unwrap_or_else(|| {
                (
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    image.size_vec2(),
                )
            });
            let scaled = size * (rect.width() / size.x).min(rect.height() / size.y);
            p.image(
                image.id(),
                Rect::from_center_size(rect.center(), scaled),
                uv,
                Color32::WHITE,
            );
        } else {
            let label = if self.failure.is_some() {
                "Preview unavailable"
            } else if self.item.video() {
                "Video"
            } else {
                "Screenshot"
            };
            p.text(
                rect.center(),
                Align2::CENTER_CENTER,
                label,
                bold(13.),
                palette(ui).muted,
            );
        }
    }

    fn card(&self, ui: &mut Ui, width: f32) -> Response {
        let (rect, response) =
            ui.allocate_exact_size(vec2(width, width * 9. / 16. + 57.), Sense::click());
        let item = &self.item;
        let label = format!("{} • {}", item.path.display(), item.date);
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), &label));
        if ui.is_rect_visible(rect) {
            let p = ui.painter();
            let c = palette(ui);
            let hot = response.hovered() || response.has_focus();
            p.rect_filled(rect, 10, if hot { c.hover } else { c.tile });
            let image = Rect::from_min_size(
                rect.min + vec2(4., 4.),
                vec2(width - 8., width * 9. / 16. - 4.),
            );
            self.preview(ui, image, None, None);
            if item.favourite {
                let center = image.right_top() + vec2(-19., 19.);
                p.circle_filled(center, 12., Color32::from_black_alpha(200));
                p.text(
                    center,
                    Align2::CENTER_CENTER,
                    "\u{e735}",
                    symbols(14.),
                    c.green,
                );
            }
            if item.video() && self.texture.is_some() {
                let center = image.left_top() + vec2(19., 19.);
                p.circle_filled(center, 12., Color32::from_black_alpha(185));
                p.add(Shape::convex_polygon(
                    vec![
                        center + vec2(-3., -5.),
                        center + vec2(5., 0.),
                        center + vec2(-3., 5.),
                    ],
                    Color32::WHITE,
                    Stroke::NONE,
                ));
            }
            let left = rect.left_bottom() + vec2(11., -37.);
            p.text(left, Align2::LEFT_CENTER, item.kind, bold(14.), c.text);
            let size = match self.info.length {
                Some(sec) => format!("{}:{:02}", sec as u64 / 60, sec as u64 % 60),
                None => format!("{:.1} MB", item.bytes as f64 / 1e6),
            };
            let bounds = p.text(
                pos2(rect.right() - 10., left.y),
                Align2::RIGHT_CENTER,
                size,
                FontId::proportional(12.),
                c.dim,
            );
            if let Some(game) = &item.game {
                let x = left.x
                    + if item.kind == "Screenshot" {
                        86.
                    } else if item.kind == "Recording" {
                        80.
                    } else {
                        58.
                    };
                if x + 26. < bounds.left() {
                    let limit = Rect::from_min_max(
                        pos2(x, left.y - 10.),
                        pos2(bounds.left() - 6., left.y + 10.),
                    );
                    p.with_clip_rect(limit).text(
                        pos2(x, left.y),
                        Align2::LEFT_CENTER,
                        game,
                        bold(12.),
                        c.green,
                    );
                }
            }
            p.text(
                left + vec2(0., 19.),
                Align2::LEFT_CENTER,
                item.date.format("%d %b %Y  •  %H:%M:%S"),
                FontId::proportional(12.5),
                c.muted,
            );
            if hot {
                p.rect_stroke(rect, 10, Stroke::new(1.5_f32, ACCENT), StrokeKind::Inside);
            }
        }
        response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(label)
    }
}
