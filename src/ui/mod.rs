mod app_settings;
mod assistant;
mod audio_options;
pub(crate) mod automation;
mod background;
mod capture;
mod color;
mod companions;
mod desktop;
mod displays;
mod downloads;
pub(crate) mod draft;
mod drivers;
mod dsr;
mod editor;
mod encoder_check;
mod factors;
mod filters;
mod foreground;
mod gallery;
mod hdr_options;
mod highlights;
mod history;
mod icons;
mod job;
mod layout;
mod links;
mod obs;
mod overlay;
mod pending;
mod performance;
mod picker;
mod presets;
mod programs;
mod replay_camera;
mod shortcuts;
#[cfg(feature = "ui-smoke-test")]
mod smoke;
mod theme;
mod updates;
mod video;
mod video_options;
use crate::updater::{Task, Updater};
use crate::widgets::*;
use std::time::Duration;
use theme::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Drivers,
    Settings,
    Programs,
    Presets,
    Displays,
    Backups,
    Updates,
    Preferences,
    Layout,
    Video,
    Performance,
    Capture,
}

fn logo(p: &Painter, center: Pos2, accent: Color32) {
    for (dir, ink) in [(-1., Color32::from_rgb(79, 128, 0)), (1., accent)] {
        let face = [(-5., 12.), (5., 12.), (17., -12.), (7., -12.)]
            .map(|(x, y)| center + vec2(dir * x, y));
        p.add(Shape::convex_polygon(face.to_vec(), ink, Stroke::NONE));
    }
}

pub struct App {
    page: Page,
    driver: Updater,
    updates: updates::Updates,
    background: background::Background,
    preferences: app_settings::Settings,
    capture: capture::State,
    capture_review: Option<crate::tray::Action>,
    capture_tab: capture::Tab,
    gallery: gallery::State,
    foreground: foreground::Game,
    filters: filters::State,
    replay_camera: replay_camera::State,
    highlights: highlights::State,
    shortcuts: shortcuts::State,
    layout: layout::State,
    performance: performance::State,
    video: video::Panel,
    overlay: overlay::State,
    obs: obs::Panel,
    assistant: assistant::Panel,
    companions: companions::Panel,
    editor: editor::Editor,
    programs: programs::Programs,
    presets: presets::Panel,
    displays: displays::Displays,
    dsr: dsr::Panel,
    history: history::History,
    install: bool,
    want_close: bool,
    quitting: bool,
    backdrop: TextureHandle,
    #[cfg(feature = "ui-smoke-test")]
    smoke: smoke::Smoke,
}

impl App {
    pub fn new(
        cc: &crate::native::CreationContext<'_>,
        action: crate::tray::Action,
        at_login: bool,
    ) -> Self {
        let ctx = &cc.context;
        let driver = Updater::new();
        if !cfg!(feature = "ui-smoke-test") {
            driver.remove_leftovers();
        }
        let backdrop = theme::set_appearance(
            ctx,
            driver.light_mode && !cfg!(feature = "ui-smoke-test"),
            driver.app.liquid_glass,
        );
        let mut programs = programs::Programs::default();
        programs.set_sources(&driver.app.sources);
        let mut app = Self {
            page: Page::Drivers,
            background: background::Background::new(cc, at_login && driver.app.start_in_tray),
            preferences: Default::default(),
            capture: Default::default(),
            capture_review: None,
            capture_tab: Default::default(),
            gallery: Default::default(),
            foreground: Default::default(),
            filters: Default::default(),
            replay_camera: Default::default(),
            highlights: Default::default(),
            shortcuts: shortcuts::State::new(cc, driver.app.alt_z),
            layout: Default::default(),
            performance: performance::State::load(),
            video: Default::default(),
            overlay: Default::default(),
            obs: Default::default(),
            assistant: Default::default(),
            companions: Default::default(),
            driver,
            updates: updates::Updates::default(),
            editor: Default::default(),
            programs,
            presets: Default::default(),
            displays: Default::default(),
            dsr: dsr::Panel::new(ctx),
            history: Default::default(),
            install: false,
            want_close: false,
            quitting: false,
            backdrop,
            #[cfg(feature = "ui-smoke-test")]
            smoke: Default::default(),
        };
        if !cfg!(feature = "ui-smoke-test") {
            app.navigate_from_tray(action);
        }
        app
    }
    fn go(&mut self, page: Page) {
        if self.page == page || self.dsr.scaling_pending() || self.layout_pending() {
            return;
        }
        if page == Page::Presets {
            let game = if self.page == Page::Settings {
                self.editor.current.as_ref().and_then(|s| {
                    if let Some(exe) = &s.exe {
                        self.programs.installed_game(exe)
                    } else if s.named {
                        crate::catalog::by_name(&s.profile)
                    } else {
                        None
                    }
                })
            } else {
                self.programs.preset.take()
            };
            self.presets.open(game, &self.driver);
        }
        self.page = page;
        self.programs.cancel_open();
        self.dsr.invalidate();
        match page {
            Page::Settings if self.editor.changes.is_empty() => self.editor.reload(),
            Page::Programs => self.programs.start(),
            Page::Displays => self.displays.refresh(),
            Page::Layout => self.layout.refresh(),
            Page::Backups => self.history.refresh(),
            Page::Preferences => self.preferences.refresh(),
            _ => {}
        }
    }

    fn navigation(&mut self, ctx: &Context, gap: i8) {
        let width = 106.;
        SidePanel::left("nav")
            .exact_width(width + f32::from(gap))
            .frame(Frame::NONE.inner_margin(Margin {
                left: gap,
                right: 0,
                top: gap,
                bottom: gap,
            }))
            .show(ctx, |ui| {
                let c = palette(ui);
                let rail = ui.max_rect();
                let p = ui.painter();
                let glass = ui.visuals().liquid_glass;
                if glass {
                    // The rail fills the side panel. Only its shadow extends into the gutter.
                    ctx.painter()
                        .glass(rail, 24, Glass::Rail, ui.visuals().dark_mode);
                } else {
                    p.rect_filled(rail, 24, c.surface);
                }
                let dark = ui.visuals().dark_mode;
                let highlight_row = |p: &Painter, rect, selected| {
                    if glass && selected {
                        p.glass(rect, 17, Glass::Selected, dark);
                    } else {
                        p.rect_filled(rect, 17, if selected { c.selected } else { c.hover });
                    }
                };
                // Draw the two faces of the folded V directly at display DPI.
                let center = rail.center_top() + vec2(0., 32.);
                logo(p, center, c.accent);
                let bottom = rail.center_bottom();
                let update_rect = Rect::from_center_size(bottom - vec2(0., 39.), vec2(92., 62.));
                let update = ui.interact(update_rect, ui.id().with("updates"), Sense::click());
                let selected = self.page == Page::Updates;
                update.widget_info(|| {
                    WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, "Updates")
                });
                let highlight = selected || update.hovered() || update.has_focus();
                if highlight {
                    highlight_row(p, update_rect, selected);
                }
                if self.updates.available() || self.driver.update_available() {
                    p.circle_filled(update_rect.right_top() + vec2(-9., 10.), 4., c.green);
                }
                p.text(
                    bottom - vec2(0., 49.),
                    Align2::CENTER_CENTER,
                    "Updates",
                    bold(14.),
                    if selected { c.green } else { c.text },
                );
                p.text(
                    bottom - vec2(0., 28.),
                    Align2::CENTER_CENTER,
                    concat!("v", env!("CARGO_PKG_VERSION")),
                    bold(12.5),
                    c.muted,
                );
                if update.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.go(Page::Updates);
                }
                let pages = [
                    (Page::Drivers, "Drivers", '\u{e896}'),
                    (Page::Settings, "3D settings", '\u{e9e9}'),
                    (Page::Programs, "Games & apps", '\u{e7fc}'),
                    (Page::Presets, "Game presets", '\u{e8fd}'),
                    (Page::Displays, "Displays", '\u{e7f4}'),
                    (Page::Layout, "Layout", '\u{e8a9}'),
                    (Page::Video, "RTX Video", '\u{e714}'),
                    (Page::Performance, "Performance", '\u{e9d9}'),
                    (Page::Capture, "Capture", '\u{e7c8}'),
                    (Page::Backups, "Backups", '\u{e81c}'),
                    (Page::Preferences, "Settings", '\u{e713}'),
                ];
                let step = ((rail.height() - 130.) / pages.len() as f32).min(68.);
                let compact = step < 48.;
                ui.spacing_mut().item_spacing.y = 2.;
                ui.add_space(56.);
                for (page, title, glyph) in pages {
                    let selected = self.page == page;
                    let (bounds, response) = ui
                        .allocate_exact_size(vec2(ui.available_width(), step - 2.), Sense::click());
                    let rect = bounds.shrink2(vec2(7., 0.));
                    response.widget_info(|| {
                        WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, title)
                    });
                    let hot = response.hovered() || response.has_focus();
                    let p = ui.painter();
                    if selected || hot {
                        highlight_row(p, rect, selected);
                        if selected && (!glass || !ui.visuals().dark_mode) {
                            let mark = Rect::from_center_size(
                                rect.left_center() + vec2(1., 0.),
                                vec2(3., 26.),
                            );
                            p.rect_filled(mark, 2, c.accent);
                        }
                    }
                    let ink = if selected {
                        c.green
                    } else if hot {
                        c.text
                    } else {
                        c.dim
                    };
                    p.text(
                        rect.center() - vec2(0., if compact { 8. } else { 10. }),
                        Align2::CENTER_CENTER,
                        glyph,
                        symbols(if compact { 15. } else { 18. }),
                        ink,
                    );
                    p.text(
                        rect.center() + vec2(0., if compact { 9. } else { 11. }),
                        Align2::CENTER_CENTER,
                        title,
                        bold(if compact { 11.5 } else { 12. }),
                        ink,
                    );
                    if page == Page::Displays
                        && (self.dsr.manager.active.is_some() || self.dsr.manager.error.is_some())
                        || page == Page::Settings && !self.editor.changes.is_empty()
                        || page == Page::Drivers && self.driver.task() == Some(Task::Download)
                        || page == Page::Capture && self.capture_active()
                    {
                        let ink = if page == Page::Capture {
                            Color32::from_rgb(246, 75, 65)
                        } else {
                            c.amber
                        };
                        p.circle_filled(rect.center() + vec2(18., -12.), 3., ink);
                    }
                    if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        self.go(page);
                    }
                }
            });
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.set_height(34.);
            let narrow_capture = self.capture_active() && ui.available_width() < 910.;
            ui.label(heading("VectorPanel", 19.));
            ui.add_space(8.);
            if let Some(active) = self.capture_label()
                && ui
                    .button(heading(active, 13.).color(palette(ui).amber))
                    .on_hover_text("Open capture controls")
                    .clicked()
            {
                self.go(Page::Capture);
            }
            let c = palette(ui);
            let u = &mut self.driver;
            if let Some(gpu) = u.gpus.get(u.selected) {
                // Adapter choice only affects the NVIDIA package lookup.
                // Profiles are driver-wide and display pages have their own selector.
                let mut choice = u.selected;
                if u.gpus.len() > 1 && self.page == Page::Drivers {
                    ui.add_enabled_ui(u.task().is_none(), |ui| {
                        ComboBox::from_id_salt("driver-adapter")
                            .refractive()
                            .selected_text(heading(gpu.short_name(), 14.))
                            .width(if narrow_capture { 180. } else { 265. })
                            .truncate()
                            .show_ui(ui, |ui| {
                                for (idx, gpu) in u.gpus.iter().enumerate() {
                                    ui.selectable_value(&mut choice, idx, &gpu.name);
                                }
                            })
                            .response
                            .on_hover_text("Choose the GPU for driver updates");
                    });
                } else {
                    let chip_frame = if ui.visuals().liquid_glass {
                        Frame::new().glass(Glass::Control, ui.visuals().dark_mode)
                    } else {
                        Frame::new().fill(c.tile)
                    };
                    let label = chip_frame
                        .corner_radius(18)
                        .inner_margin(Margin::symmetric(14, 0))
                        .show(ui, |ui| {
                            ui.set_max_width((ui.available_width() - 385.).clamp(145., 328.));
                            ui.set_height(34.);
                            let (chip, _) = ui.allocate_exact_size(vec2(17., 17.), Sense::hover());
                            let p = ui.painter();
                            let center = chip.center();
                            let line = Stroke::new(1.4_f32, c.green);
                            for d in [vec2(1., 0.), vec2(0., 1.), vec2(-1., 0.), vec2(0., -1.)] {
                                for pin in [-3., 0., 3.] {
                                    let a = center + d * 6. + d.rot90() * pin;
                                    p.line_segment([a, a + d * 2.5], line);
                                }
                            }
                            p.rect_stroke(chip.shrink(2.5), 3, line, StrokeKind::Middle);
                            p.rect_stroke(chip.shrink(6.), 1, line, StrokeKind::Middle);
                            ui.add(Label::new(heading(gpu.short_name(), 14.)).truncate());
                        });
                    label.response.on_hover_text(&gpu.name);
                }
                if choice != u.selected {
                    u.select_gpu(choice);
                }
                if !narrow_capture {
                    ui.add_space(4.);
                    let (bar, _) = ui.allocate_exact_size(vec2(1., 16.), Sense::hover());
                    ui.painter().rect_filled(bar, 0, c.soft);
                    ui.add_space(4.);
                }
            }
            if !narrow_capture {
                if let Some(version) = &u.version {
                    dot(ui, Tone::Success);
                    ui.label(note(format!("Driver  {version}")).size(13.5).color(c.dim));
                } else {
                    dot(ui, Tone::Warning);
                    ui.label(note("Driver unavailable"));
                }
            }
            if self.page != Page::Preferences
                && let Some(light) = right(ui, theme::appearance)
            {
                self.backdrop = theme::set_mode(ui.ctx(), light);
                if !cfg!(feature = "ui-smoke-test") {
                    u.light_mode = light;
                    u.save_preferences();
                }
            }
        });
        ui.add_space(if compact(ui) { 3. } else { 12. });
    }

    fn close_guard(&mut self, ctx: &Context) {
        if self.dsr.scaling_pending() {
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
            return;
        }
        let downloading = self.driver.task() == Some(Task::Download) || self.updates.downloading();
        let capture = self.capture.mode();
        let media = self.gallery.exporting() || self.overlay.saving();
        if self.quitting {
            // Dropping a capture waits for its files, so let it finish first.
            self.capture.stop();
            if !downloading && !media && capture.is_none() && !self.editor.saving() {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
            let title = match capture {
                Some(mode) if mode.recording() => "Saving recording",
                Some(_) => "Stopping capture",
                None if media => "Saving your media",
                None if self.editor.saving() => "Saving driver settings",
                None => return,
            };
            ctx.request_repaint_after(Duration::from_millis(200));
            modal(ctx, "saving-on-close", |ui| {
                ui.label(heading(title, 22.));
                ui.label("VectorPanel closes when this is done. A long recording can take a few minutes.");
            });
            return;
        }
        self.handle_window_requests(ctx, downloading);
        if !self.want_close {
            return;
        }
        let closed = modal(ctx, "discard-on-close", |ui| {
            ui.label(heading("Close VectorPanel?", 22.));
            if downloading {
                ui.label("Closing cancels the download.");
            }
            if capture.is_some_and(crate::capture::Mode::recording) {
                ui.label("The recording stops and is saved before VectorPanel closes.");
            }
            if capture.is_some_and(crate::capture::Mode::replaying) {
                ui.label("Closing stops instant replay and discards any unsaved replay.");
            }
            if media {
                ui.label("VectorPanel will finish saving your media before closing.");
            }
            if self.editor.saving() {
                ui.label("VectorPanel will finish saving your driver settings before closing.");
            } else if !self.editor.changes.is_empty() {
                ui.label("Pending profile edits will be discarded.");
            }
            ui.add_space(6.);
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    if primary(ui, "Close").clicked() {
                        self.driver.cancel();
                        self.updates.discard();
                        self.want_close = false;
                        self.quitting = true;
                        ctx.request_repaint();
                    }
                    if flat(ui, "Go back").clicked() {
                        self.want_close = false;
                    }
                })
            });
        });
        if closed {
            self.want_close = false;
        }
    }
}

impl crate::native::View for App {
    fn window_failed(&mut self, id: ViewportId, message: &str) {
        if id == ViewportId::from_hash_of("vp-game-menu") {
            self.overlay.close();
        } else if id == ViewportId::from_hash_of("vectorpanel-performance-overlay")
            && self.performance.overlay_active()
        {
            self.performance.toggle_overlay();
        }
        self.background
            .notify("Overlay unavailable", message, crate::tray::Action::Capture);
    }

    fn update(&mut self, ctx: &Context) {
        self.displays.poll(ctx);
        let display_changed = self.dsr.poll();
        if let Some(text) = self.dsr.manager.notice.take() {
            self.background.notify(
                "Desktop resolution not restored",
                &text,
                crate::tray::Action::Open,
            );
        }
        if display_changed
            && self.page == Page::Displays
            && self.displays.preview.is_none()
            && !self.displays.desktop.previewing()
            && !self.displays.color.previewing()
        {
            self.displays.refresh();
        }
        self.poll_background(ctx);
        self.capture_tick(ctx);
        self.follow_foreground(ctx);
        self.filters.tick(
            ctx,
            &self.capture.options,
            self.quitting || self.updates.restarting() || self.driver.task() == Some(Task::Launch),
        );
        self.finish_companion_dialog();
        self.replay_camera.finish_dialog();
        let due = self.highlights.tick(
            ctx,
            self.capture.replaying(),
            self.capture.ready_to_save(),
            self.capture.replay_busy(),
        );
        if let Err(error) = due.and_then(|due| {
            if due {
                self.capture.save_replay()
            } else {
                Ok(())
            }
        }) {
            self.background.notify(
                "Highlight unavailable",
                &error,
                crate::tray::Action::Capture,
            );
        }
        self.overlay.poll_game(ctx, &self.driver.app);
        self.performance_tick(ctx);
        factors::set_restart_blocked(
            ctx,
            self.capture_active()
                || self.gallery.exporting()
                || self.overlay.saving()
                || self.overlay.colour_preview()
                || self.performance.tuning_busy()
                || self.install
                || self.driver.task().is_some()
                || self.updates.busy()
                || self.updates.confirm
                || self.quitting
                || self.want_close
                || self.dsr.manager.active.is_some()
                || !self.editor.changes.is_empty(),
        );
        if !self.quitting
            && !self.want_close
            && !self.install
            && !self.dsr.scaling_pending()
            && !self.updates.restarting()
            && !self.updates.confirm
        {
            self.driver.check_if_due();
            self.updates.check_if_due(self.driver.automatic_app);
        }
        if self.driver.automatic || self.driver.automatic_app {
            ctx.request_repaint_after(Duration::from_secs(60));
        }
        if self.updates.busy() {
            ctx.request_repaint_after(Duration::from_millis(125));
        }
        if self.driver.task().is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        theme::paint_backdrop(ctx, &self.backdrop);
        let gap = if ctx.content_rect().height() < 690. {
            10
        } else {
            14
        };
        self.navigation(ctx, gap);
        let version = self.driver.version.clone();
        let driver = version.as_deref().unwrap_or("Unknown");
        CentralPanel::default()
            .frame(Frame::NONE.inner_margin(gap))
            .show(ctx, |ui| {
                if self.dsr.scaling_pending() {
                    ui.disable();
                }
                self.header(ui);
                match self.page {
                    Page::Drivers => drivers::show(ui, &mut self.driver, &mut self.install),
                    Page::Settings => {
                        if self
                            .editor
                            .show(ui, driver, &mut self.programs, &mut self.dsr)
                        {
                            self.go(Page::Programs);
                        }
                    }
                    Page::Programs => {
                        if let Some((name, snap)) = self.programs.show(
                            ui,
                            self.editor.changes.is_empty(),
                            self.editor.current.as_ref(),
                        ) {
                            self.editor.open(name, snap);
                            self.page = Page::Settings;
                        }
                        if self.programs.preset.is_some() {
                            self.go(Page::Presets);
                        }
                    }
                    Page::Presets => self.presets.show(ui, self.programs.installed(ctx)),
                    Page::Preferences => self.show_app_settings(ui),
                    Page::Layout => self.layout_page(ui),
                    Page::Video => self.video_page(ui),
                    Page::Performance => self.performance_page(ui),
                    #[cfg(feature = "ui-smoke-test")]
                    Page::Capture if self.overlay.smoke_name().is_some() => self.smoke_overlay(ui),
                    Page::Capture => self.capture_page(ui),
                    Page::Displays => self.displays.show(ui, &mut self.dsr),
                    Page::Backups => {
                        if self.history.show(ui, &mut self.editor) {
                            self.page = Page::Settings;
                        }
                    }
                    Page::Updates => {
                        let blocked = self.update_blocker();
                        if self.updates.show(ui, &mut self.driver, blocked) {
                            self.go(Page::Drivers);
                        }
                    }
                }
            });
        self.layout_tick(ctx);
        if let Some(action) = self.capture_review {
            self.review_capture(ctx, action);
        } else if self.dsr.previewing() {
            self.dsr.confirm(ctx);
            if !self.dsr.previewing() && self.page == Page::Displays {
                self.displays.refresh();
            }
        } else if self.displays.preview.is_some() {
            self.displays.confirm(ctx);
        } else if self.displays.color.previewing() {
            self.displays.color.confirm(ctx);
        } else if self.displays.desktop.previewing() {
            self.displays.desktop.confirm(ctx);
        } else if self.presets.reviewing() {
            self.presets.confirm(ctx);
        } else if self.preferences.downloads.confirming() {
            self.preferences.downloads.confirm(ctx, &mut self.driver);
        } else if self.editor.review {
            self.editor.confirm(ctx, driver);
        } else if self.install {
            if self.capture_active()
                || self.performance.tuning_busy()
                || self.dsr.manager.active.is_some()
            {
                self.install = false;
                self.driver.message=Some("Stop capture, finish GPU tuning and end active game display rules before launching the driver installer.".into());
            } else {
                drivers::confirm(ctx, &mut self.driver, &mut self.install);
            }
        } else if self.updates.confirm && !self.want_close && !self.quitting {
            self.updates.confirm_restart(ctx, self.update_blocker());
        }
        if self.updates.restarting() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        self.overlay_tick(ctx);
        if !self.overlay.gallery_open()
            && (self.background.hidden
                || self.page != Page::Capture
                || self.capture_tab != capture::Tab::Gallery)
        {
            self.gallery.pause();
        }
        self.overlay
            .sync_capture_visibility(self.driver.app.hide_overlay_in_captures);
        if self.editor.poll(ctx) {
            self.programs.refresh_profiles();
        }
        self.close_guard(ctx);
        self.schedule_background_checks(ctx);
        #[cfg(feature = "ui-smoke-test")]
        self.capture(ctx);
    }
}
