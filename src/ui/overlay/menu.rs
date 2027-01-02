use super::*;

impl App {
    pub(super) fn menu(&mut self, ctx: &Context) -> Option<Command> {
        let c = context_palette(ctx);
        let frame = if ctx.style().visuals.liquid_glass {
            paint_backdrop(ctx, &self.backdrop);
            Frame::new().glass(Glass::Panel, ctx.theme() == Theme::Dark)
        } else {
            Frame::new()
                .fill(c.surface)
                .stroke(Stroke::new(1_f32, c.soft))
        };
        CentralPanel::default()
            .frame(frame.inner_margin(18))
            .show(ctx, |ui| self.menu_contents(ui))
            .inner
    }

    fn menu_contents(&mut self, ui: &mut Ui) -> Option<Command> {
        let mut action = None;
        let view = self.overlay.view;
        ui.spacing_mut().item_spacing.y = 7.;
        ui.horizontal(|ui| {
            if view == View::Home {
                let (rect, _) = ui.allocate_exact_size(vec2(36., 38.), Sense::hover());
                super::super::logo(ui.painter(), rect.center(), palette(ui).accent);
                ui.label(heading("VectorPanel", 22.));
                if ui.available_width() > 180. && self.shortcuts.registered() {
                    ui.label(note("Alt+Z"));
                }
            } else {
                if icon_button(ui, '\u{e72b}', "Back").clicked() {
                    action = Some(Command::Back);
                }
                ui.label(heading(
                    match view {
                        View::Panel(tab) => tab.name(),
                        View::Game => "Performance",
                        View::Colour => "Display colour",
                        View::Obs => "Broadcast",
                        View::Assistant => "Assistant",
                        _ => "Overlay settings",
                    },
                    20.,
                ));
            }
            right(ui, |ui| {
                if icon_button(ui, '\u{e711}', "Close overlay").clicked() {
                    action = Some(Command::Close);
                }
                if view == View::Home && icon_button(ui, '\u{e713}', "Overlay settings").clicked() {
                    action = Some(Command::View(View::Options));
                }
            });
        });
        rule(ui);
        ui.add_space(1.);
        if let Some((tone, text)) = &self.overlay.message {
            status(ui, text, *tone);
        }
        ui.push_id(format!("{view:?}"), |ui| {
            ui.set_width(ui.available_width());
            if view == View::Panel(Tab::Gallery) {
                self.show_gallery(ui);
                return;
            }
            scroll(ui, "menu-content", |ui| {
                let next = match view {
                    View::Home => self.home_controls(ui),
                    View::Options => self.overlay_options(ui),
                    View::Obs => {
                        self.obs.show(ui);
                        None
                    }
                    View::Assistant => {
                        self.assistant_panel(ui);
                        None
                    }
                    View::Colour => {
                        self.overlay.colour.show(ui);
                        None
                    }
                    View::Game => {
                        self.performance.game_controls(ui);
                        self.performance.overlay_controls(ui);
                        ui.collapsing("RustCap and RustBurner", |ui| self.companion_controls(ui));
                        regular(ui, "Open Performance")
                            .clicked()
                            .then_some(Command::Performance)
                    }
                    View::Panel(tab) => self.quick_settings(ui, tab),
                };
                action = action.or(next);
            });
        });
        action
    }

    fn home_controls(&self, ui: &mut Ui) -> Option<Command> {
        // Leave room for the capture source and privacy notice on shorter
        // desktops. Smaller viewports can still scroll to every control.
        if compact(ui) {
            ui.spacing_mut().item_spacing.y = 4.;
        }
        let mode = self.capture.mode();
        let recording = mode.is_some_and(Mode::recording);
        let replay = mode.is_some_and(Mode::replaying);
        let opts = &self.capture.options;
        let ready = self.capture.configured();
        let needs_window = opts.window_only && opts.window.is_none();
        let mic = self.capture.mic_enabled();
        let live = mic && mode.is_some() && !self.capture.mic_muted();
        let hud = self.performance.overlay_active();
        let elapsed = self.capture.elapsed();
        let timer = elapsed.as_deref().unwrap_or_default();
        let mut command = None;
        let mut shortcut = |ui: &mut Ui, key, icon, title: &str, detail: &str, enabled, active| {
            let keys = self.shortcuts.hint(key);
            if row_with_keys(ui, icon, title, detail, keys.as_deref(), enabled, active) {
                command = Some(
                    if needs_window
                        && matches!(
                            key,
                            KeyAction::Record
                                | KeyAction::Replay
                                | KeyAction::Screenshot
                                | KeyAction::Photo
                        )
                    {
                        Command::View(View::Panel(Tab::Video))
                    } else if !ready && matches!(key, KeyAction::Record | KeyAction::Replay) {
                        Command::Open(Tab::Video)
                    } else {
                        Command::Shortcut(key)
                    },
                );
            }
        };

        let columns = if ui.available_width() >= 330. { 2 } else { 1 };
        ui.columns(columns, |tiles| {
            shortcut(
                &mut tiles[0],
                KeyAction::Screenshot,
                '\u{e722}',
                "Screenshot",
                if needs_window {
                    "Choose window"
                } else {
                    "Save PNG"
                },
                true,
                false,
            );
            shortcut(
                &mut tiles[columns - 1],
                KeyAction::Photo,
                '\u{e70f}',
                "Photo mode",
                if needs_window {
                    "Choose window"
                } else {
                    "Save & edit"
                },
                true,
                false,
            );
        });
        shortcut(
            ui,
            KeyAction::Record,
            '\u{e7c8}',
            if recording {
                "Stop recording"
            } else {
                "Record"
            },
            if recording {
                timer
            } else if needs_window {
                "Choose window"
            } else if !ready {
                "Set up"
            } else {
                "Start"
            },
            self.capture.can_toggle(),
            recording,
        );
        shortcut(
            ui,
            KeyAction::Replay,
            '\u{e81c}',
            if replay {
                "Turn off replay"
            } else {
                "Instant replay"
            },
            if replay {
                timer
            } else if needs_window {
                "Choose window"
            } else if !ready {
                "Set up"
            } else {
                "Off"
            },
            self.capture.can_toggle(),
            replay,
        );
        shortcut(
            ui,
            KeyAction::Save,
            '\u{e74e}',
            "Save replay",
            if self.capture.ready_to_save() {
                "Save clip"
            } else if replay {
                "Waiting for replay"
            } else {
                "Start instant replay first"
            },
            self.capture.ready_to_save(),
            false,
        );
        ui.add_space(2.);
        shortcut(
            ui,
            KeyAction::Metrics,
            '\u{e9d9}',
            "Statistics",
            if hud { "On" } else { "Off" },
            true,
            hud,
        );
        if row(
            ui,
            '\u{e720}',
            "Microphone",
            if !mic {
                "Off"
            } else if mode.is_none() {
                "Enabled"
            } else if live {
                "Mute"
            } else {
                "Unmute"
            },
            true,
            live,
        ) {
            command = Some(if mic && mode.is_some() {
                Command::Mute
            } else {
                Command::View(View::Panel(Tab::Audio))
            });
        }
        ui.columns(columns, |tiles| {
            let keys = self.shortcuts.hint(KeyAction::Filters);
            if row_with_keys(
                &mut tiles[0],
                '\u{e790}',
                "Game filters",
                if opts.window_filter.is_some() {
                    "Applied to media"
                } else if self.filters.active() {
                    "Preview on"
                } else {
                    "Adjust"
                },
                keys.as_deref(),
                true,
                self.filters.active() || opts.window_filter.is_some(),
            ) {
                command = Some(Command::View(View::Panel(Tab::Filters)));
            }
            let pending = self.highlights.countdown();
            if row(
                &mut tiles[columns - 1],
                '\u{e735}',
                "Highlights",
                pending.as_deref().unwrap_or("Events  ›"),
                true,
                pending.is_some(),
            ) {
                command = Some(Command::View(View::Panel(Tab::Highlights)));
            }
        });
        if row(ui, '\u{eb9f}', "Gallery", "Browse  ›", true, false) {
            command = Some(Command::View(View::Panel(Tab::Gallery)));
        }
        if row(ui, '\u{e714}', "Broadcast", "OBS Studio  ›", true, false) {
            command = Some(Command::View(View::Obs));
        }
        if row(ui, '\u{e8bd}', "Assistant", "Ask locally  ›", true, false) {
            command = Some(Command::View(View::Assistant));
        }

        ui.add_space(3.);
        rule(ui);
        let c = palette(ui);
        ui.horizontal_wrapped(|ui| {
            if let Some(label) = self.capture_label() {
                badge(ui, label, Tone::Success);
            }
            ui.label(
                heading(
                    format!(
                        "{}   ·   {} FPS   ·   {}",
                        opts.codec_label(),
                        opts.fps,
                        if opts.window_only && opts.game_audio {
                            "Game audio on"
                        } else if opts.window_only {
                            "Game audio off"
                        } else if opts.system_audio {
                            "System audio on"
                        } else {
                            "System audio off"
                        }
                    ),
                    14.,
                )
                .color(c.dim),
            );
        });
        let label = format!(
            "{}   ·   {}",
            self.capture.mic_status(),
            opts.source_label()
        );
        if ui
            .add(Button::new(note(&label)).frame(false).truncate())
            .on_hover_text(format!("Choose capture source\n{label}"))
            .clicked()
        {
            command = Some(Command::View(View::Panel(Tab::Video)));
        }
        let default = if needs_window && self.capture.following() {
            "Switch to your game once so VectorPanel can select it."
        } else if needs_window {
            "Select a window above before capturing."
        } else if opts.window_only {
            "Only the chosen window is visible in captures."
        } else if ready {
            "Desktop notifications can appear in your captures."
        } else {
            "Choose FFmpeg in Capture to record video."
        };
        let text = self.capture.status().unwrap_or(default);
        ui.add(Label::new(note(text)).truncate())
            .on_hover_text(text);
        command
    }

    fn overlay_options(&mut self, ui: &mut Ui) -> Option<Command> {
        let mut action = None;
        for (tab, icon, hint) in [
            (Tab::Video, '\u{e7c8}', "Video & replay"),
            (Tab::Audio, '\u{e767}', "Sources & gain"),
            (Tab::Shortcuts, '\u{e765}', "Customise"),
        ] {
            if row(ui, icon, tab.name(), hint, true, false) {
                action = Some(Command::View(View::Panel(tab)));
            }
        }
        if row(ui, '\u{e9d9}', "Performance", "Monitor a game", true, false) {
            action = Some(Command::View(View::Game));
        }
        if row(
            ui,
            '\u{e714}',
            "Game cameras",
            "Photo controls  ›",
            true,
            false,
        ) {
            action = Some(Command::View(View::Panel(Tab::Camera)));
        }
        if row(
            ui,
            '\u{e790}',
            "Display colour",
            "Vibrance & hue",
            true,
            false,
        ) {
            action = Some(Command::View(View::Colour));
        }
        ui.add_space(3.);
        if toggle(
            ui,
            &mut self.driver.app.capture_indicator,
            "Show recording and replay timer",
        )
        .changed()
        {
            self.driver.save_preferences();
        }
        if self.overlay.capture_preferences(ui, &mut self.driver.app) {
            self.driver.save_preferences();
        }
        if regular(ui, "All capture settings").clicked() {
            action = Some(Command::Open(Tab::Video));
        }
        action
    }

    fn quick_settings(&mut self, ui: &mut Ui, tab: Tab) -> Option<Command> {
        let mut action = None;
        if tab == Tab::Camera {
            self.replay_camera.show(ui);
            return None;
        }
        if tab == Tab::Filters {
            if self.editor.changes.is_empty() {
                let game = self
                    .capture
                    .options
                    .window
                    .as_ref()
                    .filter(|_| self.capture.options.window_only);
                let label = if game.is_some() {
                    "Game RTX filters in 3D settings"
                } else {
                    "Global RTX filters in 3D settings"
                };
                if regular(ui, label).clicked() {
                    return Some(Command::RtxFilters);
                }
                ui.label(note(
                    "RTX HDR and Dynamic Vibrance use supported NVIDIA driver profiles.",
                ));
            } else {
                ui.label(note(
                    "Review pending 3D changes before opening NVIDIA RTX filters.",
                ));
            }
            self.show_filters(ui);
            return None;
        }
        if tab == Tab::Highlights {
            self.highlights.show(ui);
            return None;
        }
        if tab == Tab::Shortcuts {
            self.shortcuts.show(ui);
            return None;
        }
        if self.capture_active() {
            ui.label(note("Stop capture before changing sources or quality."));
        }
        let changed = ui
            .add_enabled_ui(!self.capture_active(), |ui| match tab {
                Tab::Video => {
                    let mut changed =
                        super::super::video_options::source(ui, &mut self.capture.options);
                    rule(ui);
                    changed |= super::super::video_options::show(ui, &mut self.capture.options);
                    changed
                }
                Tab::Audio => super::super::audio_options::show(ui, &mut self.capture.options),
                _ => false,
            })
            .inner;
        if changed {
            self.capture.persist(ui.ctx());
        }
        if let Some(message) = self.capture.status() {
            ui.label(note(message));
        }
        if regular(ui, "Open in VectorPanel").clicked() {
            action = Some(Command::Open(tab));
        }
        action
    }
}

fn icon_button(ui: &mut Ui, icon: char, label: &str) -> Response {
    let response = ui.add(
        Button::new(RichText::new(icon).font(symbols(17.)))
            .min_size(vec2(36., 36.))
            .frame(false),
    );
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
    response.on_hover_text(label)
}

/// The home view doesn't fit with full-height rows.
fn compact(ui: &Ui) -> bool {
    ui.clip_rect().height() < 670.
}

/// The state with its shortcut when both fit, otherwise only the state.
/// `None` when neither fits.
fn row_detail(detail: &str, keys: Option<&str>, fits: impl Fn(&str) -> bool) -> Option<String> {
    keys.map(|keys| format!("{detail} · {keys}"))
        .filter(|both| fits(both))
        .or_else(|| fits(detail).then(|| detail.to_owned()))
}

fn row(ui: &mut Ui, icon: char, title: &str, hint: &str, enabled: bool, active: bool) -> bool {
    row_with_keys(ui, icon, title, hint, None, enabled, active)
}

fn row_with_keys(
    ui: &mut Ui,
    icon: char,
    title: &str,
    detail: &str,
    keys: Option<&str>,
    enabled: bool,
    active: bool,
) -> bool {
    let c = palette(ui);
    let stacked = ui.available_width() < 250.;
    let height = if !stacked && compact(ui) { 39. } else { 48. };
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width(), height),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, title));
    let hot = enabled && (response.hovered() || response.has_focus());
    let p = ui.painter();
    if ui.visuals().liquid_glass && enabled && !active && !hot {
        p.glass(rect, 12, Glass::Button, ui.visuals().dark_mode);
    } else {
        let fill = if hot {
            c.hover
        } else if active {
            c.selected
        } else if enabled {
            c.tile
        } else {
            c.well
        };
        p.rect_filled(rect, 12, fill);
    }
    let left = rect.left_center();
    let ink = if !enabled {
        c.muted
    } else if active {
        c.green
    } else {
        c.text
    };
    p.text(
        left + vec2(27., 0.),
        Align2::CENTER_CENTER,
        icon,
        symbols(20.),
        if enabled { c.green } else { c.muted },
    );
    let title_rect = p.text(
        left + vec2(
            if stacked { 48. } else { 54. },
            if stacked { -9. } else { 0. },
        ),
        Align2::LEFT_CENTER,
        title,
        bold(16.),
        ink,
    );
    let shown = row_detail(detail, keys, |text| {
        let width = p.layout_no_wrap(text.into(), bold(13.), c.dim).size().x;
        if stacked {
            width + 55. < rect.width()
        } else {
            title_rect.right() + 24. + width < rect.right()
        }
    });
    if let Some(text) = &shown {
        let (pos, align, ink) = if stacked {
            (left + vec2(48., 10.), Align2::LEFT_CENTER, c.dim)
        } else {
            (
                rect.right_center() - vec2(16., 0.),
                Align2::RIGHT_CENTER,
                if active {
                    c.green
                } else if enabled {
                    c.dim
                } else {
                    c.muted
                },
            )
        };
        p.text(pos, align, text, bold(13.), ink);
    }
    let response = match (shown, keys) {
        (None, None) => response.on_hover_text(detail),
        (None, Some(keys)) => response.on_hover_text(format!("{detail} · {keys}")),
        (Some(text), Some(keys)) if text == detail => response.on_hover_text(keys),
        _ => response,
    };
    enabled && response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

#[cfg(feature = "ui-smoke-test")]
impl App {
    pub(in crate::ui) fn smoke_overlay(&mut self, ui: &mut Ui) {
        let size = vec2(450., ui.available_height().min(MENU_HEIGHT));
        ui.allocate_ui(size, |ui| {
            card(ui).corner_radius(0).inner_margin(18).show(ui, |ui| {
                ui.set_width(size.x - 36.);
                ui.set_height(size.y - 36.);
                ui.disable();
                ui.set_opacity(1.);
                self.menu_contents(ui);
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcut_never_replaces_the_state_of_a_row() {
        let detail = |keys, room| row_detail("00:12:31", keys, |text| text.chars().count() <= room);
        assert_eq!(
            detail(Some("Alt+F9"), 20).as_deref(),
            Some("00:12:31 · Alt+F9")
        );
        assert_eq!(detail(Some("Alt+F9"), 10).as_deref(), Some("00:12:31"));
        assert_eq!(detail(None, 20).as_deref(), Some("00:12:31"));
        assert_eq!(detail(Some("Alt+F9"), 5), None);
    }
}
