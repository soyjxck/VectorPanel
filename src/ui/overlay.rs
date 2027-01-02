//! A native, topmost control panel. Only an explicit command can start a
//! capture. Opening the menu or enabling its own shortcut never starts one.
use super::{App, Page, capture::Tab, performance::Geometry, picker, theme::*};
use crate::widgets::*;
use crate::{
    capture::{Mode, Snapshot},
    overlay_key::Action as KeyAction,
    tray::Action,
};
use std::{
    path::PathBuf,
    thread::JoinHandle,
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
mod colour;
mod game;
mod menu;
mod visibility;

const TITLE: &str = "VectorPanel overlay";
const FINISH_DIALOG: &str = "Finish the open dialog in VectorPanel first";
/// Every row of the home view and the capture source below them.
const MENU_HEIGHT: f32 = 770.;

#[derive(Clone, Copy)]
struct Notice {
    at: Instant,
    text: &'static str,
    /// Failures and direct answers to a key press remain visible in quiet mode.
    alert: bool,
}

impl Notice {
    fn visible(self, quiet: bool) -> bool {
        (self.alert || !quiet) && self.at.elapsed() < Duration::from_secs(3)
    }
}

#[derive(Default)]
pub(super) struct State {
    game: game::Session,
    open: bool,
    first: bool,
    display: Option<Geometry>,
    focused_since: Option<Instant>,
    /// A file dialog opened from the menu has the focus.
    dialog: bool,
    retire_windows: bool,
    view: View,
    parent: View,
    colour: colour::State,
    message: Option<(Tone, String)>,
    /// Capture notifications are turned off.
    quiet: bool,
    desktop_notice: Option<Notice>,
    visibility: visibility::State,
    shot: Option<Shot>,
    /// The screenshot shows a whole display, with every window on it.
    shot_of_display: bool,
}

enum Shot {
    Hiding(Instant, PathBuf, Snapshot, AfterShot),
    Saving(JoinHandle<anyhow::Result<PathBuf>>, AfterShot),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AfterShot {
    Notify,
    Edit,
}

#[derive(PartialEq, Eq, Debug, Clone, Copy, Default)]
enum View {
    #[default]
    Home,
    Options,
    Game,
    Colour,
    Obs,
    Assistant,
    Panel(Tab),
}

#[derive(PartialEq, Eq, Debug, Clone, Copy)]
enum Command {
    Close,
    Back,
    View(View),
    Open(Tab),
    Performance,
    RtxFilters,
    Mute,
    Shortcut(KeyAction),
}

impl State {
    pub(super) fn busy(&self) -> bool {
        self.open
            || self.game.menu_open()
            || self.saving()
            || self.retire_windows
            || self.desktop_notice.is_some()
    }
    pub(super) fn saving(&self) -> bool {
        self.shot.is_some()
    }
    /// Keep VectorPanel's own windows off the display until it is captured.
    pub(super) fn clearing_display(&self) -> bool {
        self.saving() && self.shot_of_display
    }
    pub(super) fn colour_preview(&self) -> bool {
        self.colour.previewing()
    }
    pub(super) fn gallery_open(&self) -> bool {
        self.open && self.view == View::Panel(Tab::Gallery)
    }
    pub(super) fn camera_open(&self) -> bool {
        self.open && self.view == View::Panel(Tab::Camera)
    }
    pub(super) fn reads_statistics(&self) -> bool {
        self.open && matches!(self.view, View::Game | View::Assistant)
    }
    #[cfg(feature = "ui-smoke-test")]
    pub(super) fn smoke_name(&self) -> Option<String> {
        self.open.then(|| match self.view {
            View::Panel(tab) => format!("Menu{tab:?}"),
            view => format!("Menu{view:?}"),
        })
    }

    #[cfg(feature = "ui-smoke-test")]
    pub(super) fn next_smoke_view(&mut self) -> bool {
        self.view = match self.view {
            _ if !self.open => View::Home,
            View::Home => View::Options,
            View::Options => View::Game,
            View::Game => View::Colour,
            View::Colour => View::Obs,
            View::Obs => View::Assistant,
            View::Assistant => View::Panel(Tab::Video),
            View::Panel(mut tab) => {
                if !tab.next() {
                    self.close();
                    return false;
                }
                View::Panel(tab)
            }
        };
        self.open = true;
        true
    }
    pub(super) fn toggle(&mut self) {
        if self.open {
            self.close();
        } else if !self.saving() {
            self.open = true;
            self.first = true;
            self.message = None;
            self.focused_since = None;
            self.view = View::Home;
            self.parent = View::Home;
        }
    }
    pub(super) fn close(&mut self) {
        self.game.dismiss();
        self.colour = Default::default();
        self.open = false;
        self.first = false;
        self.display = None;
        self.focused_since = None;
        self.dialog = false;
    }

    /// Keeps the menu open behind its own file dialog. True once the dialog is
    /// gone and the menu needs the focus back.
    fn dialog_closed(&mut self, open: bool) -> bool {
        if !self.dialog {
            return false;
        }
        self.focused_since = None;
        self.dialog = open;
        !open
    }

    fn lost_focus(&mut self, focused: bool, now: Instant) -> bool {
        // A newly created GPUI viewport can briefly claim focus before Windows
        // has processed activation. Only dismiss after a stable focus interval.
        if focused {
            self.focused_since.get_or_insert(now);
            false
        } else {
            self.focused_since
                .take()
                .is_some_and(|start| now.duration_since(start) >= Duration::from_millis(180))
        }
    }

    fn back(&mut self) {
        self.colour = Default::default();
        if self.view == View::Home {
            self.close();
        } else {
            self.view = std::mem::take(&mut self.parent);
        }
    }

    fn navigate(&mut self, view: View) {
        self.parent = self.view;
        self.view = view;
    }

    fn request_shot(
        &mut self,
        options: &crate::capture::Options,
        then: AfterShot,
        windows_shown: bool,
    ) -> Result<(), String> {
        if self.saving() {
            return Err("A screenshot is already in progress.".to_owned());
        }
        // Pin the requested source before waiting for the menu to disappear.
        let source = options.snapshot().map_err(|e| format!("{e:#}"))?;
        self.shot_of_display = matches!(source, Snapshot::Display(_) | Snapshot::Hdr(..));
        let delay = if self.open || self.in_game() || (windows_shown && self.shot_of_display) {
            Duration::from_millis(300)
        } else {
            Duration::ZERO
        };
        self.shot = Some(Shot::Hiding(
            Instant::now() + delay,
            options.media_folder(),
            source,
            then,
        ));
        Ok(())
    }

    fn finish_shot(
        &mut self,
        result: Result<(PathBuf, AfterShot), String>,
        gallery: &mut super::gallery::State,
        blocked: bool,
    ) -> Option<String> {
        match result {
            Ok((path, AfterShot::Edit)) if !blocked => {
                gallery.open_screenshot(path);
                if !self.open {
                    self.toggle();
                }
                self.navigate(View::Panel(Tab::Gallery));
                None
            }
            Ok((path, _)) => {
                gallery.capture_saved();
                Some(format!("Screenshot saved to {}", path.display()))
            }
            Err(e) => Some(e),
        }
    }

    fn advance(&mut self, ctx: &Context) -> Option<Result<(PathBuf, AfterShot), String>> {
        match self.shot.as_ref()? {
            Shot::Hiding(after, folder, source, then) if Instant::now() >= *after => {
                let folder = folder.clone();
                let source = source.clone();
                match std::thread::Builder::new()
                    .name("save-screenshot".into())
                    .spawn(move || crate::screenshot::save(&folder, source))
                {
                    Ok(worker) => self.shot = Some(Shot::Saving(worker, *then)),
                    Err(e) => {
                        self.shot = None;
                        return Some(Err(format!("Screenshot failed. {e}")));
                    }
                }
            }
            Shot::Saving(worker, _) if worker.is_finished() => {
                let Some(Shot::Saving(worker, then)) = self.shot.take() else {
                    unreachable!()
                };
                return Some(match worker.join() {
                    Ok(Ok(path)) => Ok((path, then)),
                    Ok(Err(e)) => Err(format!("Screenshot failed. {e:#}")),
                    Err(_) => Err("Screenshot worker stopped unexpectedly.".to_string()),
                });
            }
            _ => {}
        }
        ctx.request_repaint_after(Duration::from_millis(50));
        None
    }
}

/// The window manager multiplies a position by the scale of the window it
/// moves. The main window can be on a display with another scale.
fn window_position(ctx: &Context, id: ViewportId, origin: Pos2, primary: Geometry) -> Pos2 {
    let scale = ctx
        .input(|i| {
            i.raw
                .viewports
                .get(&id)
                .and_then(|v| v.native_pixels_per_point)
        })
        .unwrap_or(primary.scale);
    origin / (scale * ctx.zoom_factor())
}

// This shell hint can misclassify games using fullscreen optimizations.
// Use it only to avoid activating a new desktop window over a game.
fn exclusive_fullscreen() -> bool {
    let mut state = 0;
    // SAFETY: the shell writes one notification state to a valid pointer.
    unsafe {
        SHQueryUserNotificationState(&mut state) >= 0 && state == QUNS_RUNNING_D3D_FULL_SCREEN
    }
}

// Behind an open dialog, a shortcut may keep or stop a capture, never start one.
fn allowed_behind_dialog(action: KeyAction, capture: Option<Mode>) -> bool {
    match action {
        KeyAction::Save | KeyAction::Mark => true,
        KeyAction::Record => capture.is_some_and(Mode::recording),
        KeyAction::Replay => capture.is_some_and(Mode::replaying),
        _ => false,
    }
}

impl App {
    pub(super) fn overlay_tick(&mut self, ctx: &Context) {
        self.overlay.retire_windows = false;
        if self
            .overlay
            .desktop_notice
            .is_some_and(|notice| !notice.visible(!self.driver.app.capture_notifications))
        {
            self.overlay.desktop_notice = None;
        }
        if cfg!(feature = "ui-smoke-test") {
            return;
        }
        let leaving = self.quitting
            || self.updates.restarting()
            || self.driver.task() == Some(super::Task::Launch);
        let blocked = leaving || self.modal_open();
        if let Some(result) = self.overlay.advance(ctx) {
            let saved = result.is_ok();
            let message = self.overlay.finish_shot(
                result,
                &mut self.gallery,
                blocked || self.overlay.in_game() || !self.overlay.desktop_allowed(),
            );
            if saved {
                self.overlay.game_notice("Screenshot saved to Gallery");
            } else {
                self.overlay
                    .game_alert("Screenshot failed. Check Capture in VectorPanel.");
            }
            if let Some(text) = &message
                && (!saved || self.driver.app.capture_notifications)
            {
                self.background
                    .notify("VectorPanel screenshot", text, Action::Capture);
            }
            let tone = if saved { Tone::Success } else { Tone::Error };
            self.overlay.message = message.map(|text| (tone, text));
            // Bring back the HUD and timer that were hidden for the capture.
            ctx.request_repaint();
        }
        if blocked {
            self.overlay.close();
        }
        if self.shortcuts.unconfirmed() && !leaving {
            let text =
                "Windows could not verify the shortcut. Run the game without administrator rights.";
            self.overlay.game_alert(text);
            self.background
                .notify("VectorPanel shortcut", text, Action::Open);
        }
        // Always drain the queue. Never start a delayed recording on dismissal
        // of a modal, driver change, or close confirmation.
        while let Some(action) = self.shortcuts.poll() {
            if leaving {
                continue;
            }
            if blocked && !allowed_behind_dialog(action, self.capture.mode()) {
                self.overlay.game_alert(FINISH_DIALOG);
                self.background
                    .notify("VectorPanel shortcut", FINISH_DIALOG, Action::Open);
            } else if !self.overlay.colour_preview() || action == KeyAction::Menu {
                if self.overlay.in_game() {
                    self.game_command(Command::Shortcut(action));
                } else {
                    self.run_overlay_command(ctx, Command::Shortcut(action));
                }
            }
        }
        if leaving {
            self.overlay.clear_game_frame();
            return;
        }
        // The menu is closed behind a dialog. The HUD, timer and notices stay.
        if self.overlay.in_game() {
            self.render_game_overlay(ctx);
            return;
        }
        // This also covers menu requests from the tray, filters and the
        // photo editor. Leave the independent capture shortcuts operational.
        if !self.overlay.desktop_allowed() {
            if self.overlay.open {
                self.overlay.close();
                self.background.notify(
                    "In-game overlay unavailable",
                    "No in-game renderer is connected. Choose Automatic in Settings to allow the desktop menu.",
                    Action::Settings,
                );
            }
            return;
        }
        if self.overlay.open && self.overlay.first && exclusive_fullscreen() {
            self.overlay.close();
            self.background.notify(
                "Desktop overlay unavailable",
                "Windows reports exclusive fullscreen. Use borderless mode for the desktop menu.",
                Action::Settings,
            );
            return;
        }
        let hide = self.driver.app.hide_overlay_in_captures;
        if !self.overlay.open {
            if let Some(notice) = self.overlay.desktop_notice
                && notice.visible(!self.driver.app.capture_notifications)
                && !self.overlay.saving()
            {
                let primary = self.performance.primary_display();
                self.overlay.show_notice(ctx, notice.text, primary, hide);
            }
            if self.driver.app.capture_indicator
                && self.capture_active()
                && !self.overlay.saving()
                && !self.overlay.game_interrupted()
            {
                let primary = self.performance.primary_display();
                self.capture_indicator(ctx, primary, hide);
            }
            return;
        }
        let first = std::mem::take(&mut self.overlay.first);
        let primary = self.performance.primary_display();
        // Capture the target before the menu itself can take foreground focus.
        let display = *self
            .overlay
            .display
            .get_or_insert_with(|| Geometry::foreground().unwrap_or(primary));
        let zoom = ctx.zoom_factor();
        let scale = display.scale * zoom;
        let size = display.pixels.size() / scale;
        let (top, bottom) = self.performance.overlay_menu_margins(display.pixels.min);
        let origin = (display.pixels.min + vec2(18., top) * scale).round();
        let menu_size = vec2(
            (size.x - 36.).clamp(320., 450.),
            (size.y - top - bottom).clamp(240., MENU_HEIGHT),
        );
        let id = ViewportId::from_hash_of("vp-game-menu");
        let builder = ViewportBuilder::default()
            .with_title(TITLE)
            .with_position(window_position(ctx, id, origin, primary))
            .with_inner_size(menu_size)
            .with_capture_excluded(hide)
            .with_taskbar(false)
            .with_always_on_top()
            .with_active(true);
        let mut command = None;
        ctx.show_viewport_immediate(id, builder, |ctx, _| {
            let dialogs = picker::open_dialogs();
            if self.overlay.dialog_closed(dialogs > 0) || first {
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
            // The viewport's scale can change when it moves across displays.
            let ppp = ctx.pixels_per_point();
            let (outer, inner) = ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect));
            if outer.is_some_and(|r| (r.min * ppp - origin).abs().max_elem() > 1.) {
                ctx.send_viewport_cmd(ViewportCommand::OuterPosition(origin / ppp));
            }
            if inner.is_some_and(|r| (r.size() - menu_size).abs().max_elem() * ppp > 1.) {
                ctx.send_viewport_cmd(ViewportCommand::InnerSize(menu_size));
            }
            let (esc, close, focused) = ctx.input(|i| {
                (
                    i.key_pressed(Key::Escape),
                    i.viewport().close_requested(),
                    i.focused,
                )
            });
            if close || self.overlay.lost_focus(focused, Instant::now()) {
                command = Some(Command::Close);
                return;
            }
            command = if esc {
                Some(Command::Back)
            } else {
                self.menu(ctx)
            };
            self.overlay.dialog |= picker::open_dialogs() > dialogs;
        });
        if let Some(command) = command {
            // A hidden main window needs another paint to retire a menu
            // already submitted this frame.
            self.overlay.retire_windows = true;
            self.run_overlay_command(ctx, command);
        }
    }

    fn run_overlay_command(&mut self, ctx: &Context, command: Command) {
        self.overlay.message = None;
        match command {
            Command::Close => self.overlay.close(),
            Command::Back => self.overlay.back(),
            Command::View(view) => self.overlay.navigate(view),
            Command::Open(tab) => {
                self.overlay.close();
                self.background.restore(ctx);
                self.capture_tab = tab;
                self.go(Page::Capture);
            }
            Command::Performance => {
                self.overlay.close();
                self.background.restore(ctx);
                self.go(Page::Performance);
            }
            Command::RtxFilters => {
                let opts = &self.capture.options;
                let path = if let Some(window) = opts.window.as_ref().filter(|_| opts.window_only) {
                    let Some(exe) = window.image().filter(|_| window.check().is_ok()) else {
                        self.overlay.message = Some((
                            Tone::Error,
                            "The selected game is no longer available.".into(),
                        ));
                        return;
                    };
                    Some(exe.to_owned())
                } else {
                    None
                };
                if self.editor.changes.is_empty() {
                    self.overlay.close();
                    self.background.restore(ctx);
                    self.go(Page::Settings);
                    self.editor.find(path, "RTX");
                }
            }
            Command::Mute => self.capture.toggle_mic(),
            Command::Shortcut(KeyAction::Menu) => self.overlay.toggle(),
            Command::Shortcut(KeyAction::Filters) => {
                if self.overlay.open && self.overlay.view == View::Panel(Tab::Filters) {
                    self.overlay.close();
                } else if !self.overlay.saving() {
                    if !self.overlay.open {
                        self.overlay.toggle();
                    }
                    self.overlay.navigate(View::Panel(Tab::Filters));
                    self.overlay.parent = View::Home;
                }
            }
            Command::Shortcut(action) => match self.capture_action(action) {
                Ok(()) => self.overlay.close(),
                Err(e) => {
                    if !self.overlay.open {
                        self.background
                            .notify("VectorPanel capture", &e, Action::Capture);
                    }
                    self.overlay.message = Some((Tone::Error, e));
                }
            },
        }
        ctx.request_repaint();
    }

    fn capture_action(&mut self, action: KeyAction) -> Result<(), String> {
        match action {
            KeyAction::Menu | KeyAction::Filters => unreachable!("handled before capture commands"),
            KeyAction::Mark => {
                if !self.capture.ready_to_save() {
                    return Err("Start instant replay before marking a highlight.".into());
                }
                self.highlights.mark_moment()?;
            }
            KeyAction::Metrics => self.performance.toggle_overlay(),
            KeyAction::Screenshot => self.screenshot(AfterShot::Notify)?,
            KeyAction::Photo => self.screenshot(AfterShot::Edit)?,
            KeyAction::Save => self.capture.save_replay()?,
            KeyAction::Record | KeyAction::Replay => {
                let requested = if action == KeyAction::Record {
                    Mode::Record
                } else {
                    Mode::Replay
                };
                self.capture.toggle(requested)?;
            }
        }
        Ok(())
    }

    fn screenshot(&mut self, then: AfterShot) -> Result<(), String> {
        let windows_shown = self.performance.overlay_active()
            || self.overlay.desktop_notice.is_some()
            || (self.driver.app.capture_indicator && self.capture_active());
        self.overlay
            .request_shot(&self.capture.options, then, windows_shown)
    }

    fn capture_indicator(&self, ctx: &Context, primary: Geometry, hide: bool) {
        let (Some(label), Some(time)) = (self.capture_label(), self.capture.elapsed()) else {
            return;
        };
        let mic = self.capture.mic_status();
        let pending = self.highlights.countdown();
        let label = pending.as_deref().unwrap_or(label);
        let id = ViewportId::from_hash_of("vp-timer");
        let scale = primary.scale * ctx.zoom_factor();
        let origin = (primary.pixels.center_top() + vec2(-172., 18.) * scale)
            .max(primary.pixels.min)
            .round();
        let builder = ViewportBuilder::default()
            .with_title("VectorPanel capture timer")
            .with_position(window_position(ctx, id, origin, primary))
            .with_capture_excluded(hide)
            .with_inner_size([344., 38.])
            .with_taskbar(false)
            .with_mouse_passthrough(true)
            .with_always_on_top()
            .with_active(false);
        ctx.show_viewport_immediate(id, builder, |ctx, _| {
            let c = colors(ctx.theme() == Theme::Dark);
            CentralPanel::default()
                .frame(Frame::new().fill(c.surface))
                .show(ctx, |ui| {
                    let p = ui.painter();
                    let left = ui.max_rect().left_center();
                    p.circle_filled(
                        left + vec2(15., 0.),
                        4.,
                        if self.capture.mode().is_some_and(Mode::recording) {
                            c.error
                        } else {
                            c.green
                        },
                    );
                    p.text(
                        left + vec2(29., 0.),
                        Align2::LEFT_CENTER,
                        format!("{label}  ·  {time}  ·  {mic}"),
                        bold(13.),
                        c.text,
                    );
                });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transient_activation_does_not_close_the_tray_menu() {
        let mut state = State::default();
        let now = Instant::now();
        assert!(!state.lost_focus(true, now));
        assert!(!state.lost_focus(false, now + Duration::from_millis(30)));
        assert!(!state.lost_focus(true, now + Duration::from_millis(50)));
        assert!(state.lost_focus(false, now + Duration::from_millis(500)));
    }
    #[test]
    fn the_menu_stays_open_behind_its_own_file_dialog() {
        let mut state = State::default();
        state.toggle();
        let now = Instant::now();
        let after = |ms| now + Duration::from_millis(ms);
        assert!(!state.dialog_closed(true));
        assert!(!state.lost_focus(true, now));
        state.dialog = true;
        // The dialog takes the focus a moment after the click.
        for (focused, at) in [(true, 300), (false, 600), (false, 9000)] {
            assert!(!state.dialog_closed(true));
            assert!(!state.lost_focus(focused, after(at)));
        }
        assert!(state.dialog_closed(false));
        assert!(!state.lost_focus(false, after(9100)));
        assert!(!state.dialog_closed(false));
        assert!(!state.lost_focus(true, after(9200)));
        assert!(state.lost_focus(false, after(9500)));
        state.dialog = true;
        state.close();
        assert!(!state.dialog);
    }

    #[test]
    fn a_shortcut_behind_a_dialog_can_save_or_stop_but_never_start() {
        use KeyAction::*;
        for mode in [
            None,
            Some(Mode::Record),
            Some(Mode::Replay),
            Some(Mode::Both),
        ] {
            assert!(allowed_behind_dialog(Save, mode) && allowed_behind_dialog(Mark, mode));
            for action in [Menu, Screenshot, Photo, Filters, Metrics] {
                assert!(!allowed_behind_dialog(action, mode));
            }
            for (action, feature) in [(Record, Mode::Record), (Replay, Mode::Replay)] {
                let stops = mode.is_some_and(|m| m.toggled(feature) != Some(Mode::Both));
                assert_eq!(allowed_behind_dialog(action, mode), stops);
            }
        }
    }

    #[test]
    fn menu_back_and_reopen_cannot_start_a_capture() {
        let mut state = State::default();
        state.toggle();
        assert!(state.open && state.first && !state.saving());
        state.navigate(View::Options);
        state.navigate(View::Panel(Tab::Audio));
        state.back();
        assert_eq!(state.view, View::Options);
        state.back();
        assert_eq!(state.view, View::Home);
        state.navigate(View::Panel(Tab::Gallery));
        assert!(state.gallery_open());
        state.back();
        assert!(state.open && !state.gallery_open());
        state.back();
        assert!(!state.busy());
        state.shot = Some(Shot::Hiding(
            Instant::now(),
            PathBuf::new(),
            Snapshot::Display(None),
            AfterShot::Notify,
        ));
        state.toggle();
        assert!(state.saving() && !state.open);
    }

    #[test]
    fn a_reopened_menu_does_not_show_an_old_message() {
        let mut state = State {
            message: Some((Tone::Error, "Choose a window.".into())),
            ..Default::default()
        };
        state.toggle();
        assert!(state.open && state.message.is_none());
    }

    #[test]
    fn display_screenshots_wait_for_visible_windows_to_disappear() {
        let options = crate::capture::Options {
            window_only: false,
            ..Default::default()
        };
        for (windows_shown, waits) in [(true, true), (false, false)] {
            let mut state = State::default();
            state
                .request_shot(&options, AfterShot::Notify, windows_shown)
                .unwrap();
            assert!(state.clearing_display());
            let Some(Shot::Hiding(at, ..)) = state.shot else {
                panic!("the screenshot did not wait")
            };
            assert_eq!(at > Instant::now() + Duration::from_millis(50), waits);
        }
    }

    #[test]
    fn a_notice_stays_on_a_primary_display_with_another_scale() {
        let ctx = Context::default();
        let id = ViewportId::from_hash_of("vectorpanel-capture-notice");
        let primary = Geometry {
            pixels: Rect::from_min_size(Pos2::ZERO, vec2(3840., 2160.)),
            scale: 1.5,
        };
        for native in [None, Some(1.5), Some(1.)] {
            let mut input = RawInput::default();
            if let Some(native) = native {
                input
                    .viewports
                    .entry(id)
                    .or_default()
                    .native_pixels_per_point = Some(native);
            }
            let output = ctx.run(input, |ctx| {
                State::default().show_notice(ctx, "test", primary, true)
            });
            let builder = &output.viewport_output[&id].builder;
            let origin = builder.position.unwrap() * native.unwrap_or(1.5);
            assert_eq!(origin.round(), pos2(1629., 1995.));
            assert!(builder.capture_excluded);
        }
    }

    #[test]
    fn a_photo_cannot_bypass_a_missing_source_or_interrupt_a_confirmation() {
        let mut state = State::default();
        let options = crate::capture::Options {
            window_only: true,
            ..Default::default()
        };
        assert!(state.request_shot(&options, AfterShot::Edit, true).is_err());
        assert!(!state.saving());
        let mut gallery = Default::default();
        for (mode, blocked) in [(AfterShot::Edit, true), (AfterShot::Notify, false)] {
            let message = state.finish_shot(
                Ok((PathBuf::from("photo.png"), mode)),
                &mut gallery,
                blocked,
            );
            assert!(message.unwrap().contains("photo.png"));
            assert!(!state.busy());
        }
    }

    #[test]
    #[ignore = "Takes one photo of the synthetic colour bars only"]
    fn photo_of_synthetic_window() -> anyhow::Result<()> {
        let dir = tempfile::tempdir_in(std::path::absolute("target")?)?;
        let (target, _pattern) = crate::capture::window::synthetic_test_target()?;
        let mut state = State::default();
        state.toggle();
        let options = crate::capture::Options {
            window_only: true,
            window: Some(target),
            folder: dir.path().to_owned(),
            ..Default::default()
        };
        state
            .request_shot(&options, AfterShot::Edit, false)
            .map_err(anyhow::Error::msg)?;
        assert!(
            state
                .request_shot(&options, AfterShot::Notify, false)
                .is_err()
        );
        state.close();
        let ctx = Context::default();
        let limit = Instant::now() + Duration::from_secs(12);
        let (file, then) = loop {
            if let Some(result) = state.advance(&ctx) {
                break result.map_err(anyhow::Error::msg)?;
            }
            assert!(state.saving() && !state.open && Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(then, AfterShot::Edit);
        assert!(file.is_file() && file.parent() == Some(dir.path()));
        assert!(!state.saving());
        assert!(
            state
                .finish_shot(Ok((file, then)), &mut Default::default(), false)
                .is_none()
        );
        assert!(state.gallery_open() && state.first);
        state.back();
        assert_eq!(state.view, View::Home);
        Ok(())
    }
}
