mod app_settings;
mod background;
mod color;
mod desktop;
mod displays;
mod downloads;
mod draft;
mod drivers;
mod dsr;
mod editor;
mod factors;
mod history;
mod icons;
mod links;
mod presets;
mod programs;
#[cfg(feature = "ui-smoke-test")]
mod smoke;
mod theme;
mod updates;
use crate::updater::{Task, Updater};
use eframe::egui::*;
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
}

pub struct App {
    page: Page,
    driver: Updater,
    updates: updates::Updates,
    background: background::Background,
    preferences: app_settings::Settings,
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
        cc: &eframe::CreationContext<'_>,
        action: crate::tray::Action,
        at_login: bool,
    ) -> Self {
        let ctx = &cc.egui_ctx;
        theme::install(ctx);
        let driver = Updater::new();
        let backdrop = theme::set_mode(ctx, driver.light_mode && !cfg!(feature = "ui-smoke-test"));
        let mut programs = programs::Programs::default();
        programs.set_sources(&driver.app.sources);
        let mut app = Self {
            page: Page::Drivers,
            background: background::Background::new(cc, at_login && driver.app.start_in_tray),
            preferences: Default::default(),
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
        if self.page == page || self.dsr.scaling_pending() {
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
        self.dsr.invalidate();
        match page {
            Page::Settings if self.editor.changes.is_empty() => self.editor.reload(),
            Page::Programs => self.programs.start(),
            Page::Displays => self.displays.refresh(),
            Page::Backups => self.history.refresh(),
            Page::Preferences => self.preferences.refresh(),
            _ => {}
        }
    }

    fn navigation(&mut self, ctx: &Context, gap: i8) {
        let compact = ctx.content_rect().height() < 690.;
        let width = 106.;
        SidePanel::left("nav")
            .resizable(false)
            .show_separator_line(false)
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
                p.rect_filled(rail, 24, c.surface);
                // Draw the two faces of the folded V directly at display DPI.
                let center = rail.center_top() + vec2(0., 32.);
                for (dir, ink) in [(-1., Color32::from_rgb(79, 128, 0)), (1., ACCENT)] {
                    let face = [(-5., 12.), (5., 12.), (17., -12.), (7., -12.)]
                        .map(|(x, y)| center + vec2(dir * x, y));
                    p.add(Shape::convex_polygon(face.to_vec(), ink, Stroke::NONE));
                }
                let bottom = rail.center_bottom();
                let update_rect = Rect::from_center_size(bottom - vec2(0., 39.), vec2(92., 62.));
                let update = ui.interact(update_rect, ui.id().with("updates"), Sense::click());
                let selected = self.page == Page::Updates;
                update.widget_info(|| {
                    WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, "Updates")
                });
                let highlight = selected || update.hovered() || update.has_focus();
                if highlight {
                    p.rect_filled(update_rect, 17, if selected { c.selected } else { c.hover });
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
                ui.spacing_mut().item_spacing.y = 2.;
                ui.add_space(65.);
                for (page, title, glyph) in [
                    (Page::Drivers, "Drivers", '\u{e896}'),
                    (Page::Settings, "3D settings", '\u{e9e9}'),
                    (Page::Programs, "Games & apps", '\u{e7fc}'),
                    (Page::Presets, "Game presets", '\u{e9d9}'),
                    (Page::Displays, "Displays", '\u{e7f4}'),
                    (Page::Backups, "Backups", '\u{e81c}'),
                    (Page::Preferences, "Settings", '\u{e713}'),
                ] {
                    let selected = self.page == page;
                    let (bounds, response) = ui.allocate_exact_size(
                        vec2(ui.available_width(), if compact { 60. } else { 66. }),
                        Sense::click(),
                    );
                    let rect = bounds.shrink2(vec2(7., 0.));
                    response.widget_info(|| {
                        WidgetInfo::selected(WidgetType::SelectableLabel, true, selected, title)
                    });
                    let hot = response.hovered() || response.has_focus();
                    let p = ui.painter();
                    if selected || hot {
                        p.rect_filled(rect, 17, if selected { c.selected } else { c.hover });
                        if selected {
                            let mark = Rect::from_center_size(
                                rect.left_center() + vec2(1., 0.),
                                vec2(3., 26.),
                            );
                            p.rect_filled(mark, 2, ACCENT);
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
                        rect.center() - vec2(0., 10.),
                        Align2::CENTER_CENTER,
                        glyph,
                        symbols(20.),
                        ink,
                    );
                    p.text(
                        rect.center() + vec2(0., 14.),
                        Align2::CENTER_CENTER,
                        title,
                        bold(12.),
                        ink,
                    );
                    if page == Page::Displays
                        && (self.dsr.manager.active.is_some() || self.dsr.manager.error.is_some())
                        || page == Page::Settings && !self.editor.changes.is_empty()
                        || page == Page::Drivers && self.driver.task() == Some(Task::Download)
                    {
                        p.circle_filled(rect.center() + vec2(18., -19.), 3., c.amber);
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
            ui.label(heading("VectorPanel", 19.));
            ui.add_space(8.);
            let c = palette(ui);
            let u = &mut self.driver;
            if let Some(gpu) = u.gpus.get(u.selected) {
                // Adapter choice only affects the NVIDIA package lookup.
                // Profiles are driver-wide and display pages have their own selector.
                let mut choice = u.selected;
                if u.gpus.len() > 1 && self.page == Page::Drivers {
                    ui.add_enabled_ui(u.task().is_none(), |ui| {
                        ComboBox::from_id_salt("driver-adapter")
                            .selected_text(heading(gpu.short_name(), 14.))
                            .width(265.)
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
                    let label = Frame::new()
                        .fill(c.tile)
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
                    u.selected = choice;
                    u.check();
                }
                ui.add_space(4.);
                let (bar, _) = ui.allocate_exact_size(vec2(1., 16.), Sense::hover());
                ui.painter().rect_filled(bar, 0, c.soft);
                ui.add_space(4.);
            }
            if let Some(version) = &u.version {
                dot(ui, Tone::Success);
                ui.label(note(format!("Driver  {version}")).size(13.5).color(c.dim));
            } else {
                dot(ui, Tone::Warning);
                ui.label(note("Driver unavailable"));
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
        if self.quitting {
            if !downloading {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            }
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
            if !self.editor.changes.is_empty() {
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

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if self.dsr.poll()
            && self.page == Page::Displays
            && self.displays.preview.is_none()
            && !self.displays.desktop.previewing()
            && !self.displays.color.previewing()
        {
            self.displays.refresh();
        }
        self.poll_background(ctx);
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
        ctx.layer_painter(LayerId::background()).image(
            self.backdrop.id(),
            ctx.content_rect(),
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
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
        if self.dsr.previewing() {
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
            if std::mem::take(&mut self.editor.saved) {
                self.programs.refresh_profiles();
            }
        } else if self.install {
            drivers::confirm(ctx, &mut self.driver, &mut self.install);
        } else if self.updates.confirm && !self.want_close && !self.quitting {
            self.updates.confirm_restart(ctx, self.update_blocker());
        }
        if self.updates.restarting() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        self.close_guard(ctx);
        self.schedule_background_checks();
        #[cfg(feature = "ui-smoke-test")]
        self.capture(ctx);
    }
}
