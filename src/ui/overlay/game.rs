//! The game receives display data only. All commands, capture permissions,
//! and keyboard registrations stay in the ordinary VectorPanel process.
use super::{App, Command, Context, Duration, Instant, KeyAction, Mode, Notice, State, Tone};
use crate::{game_overlay as wire, overlay_key::game::Keys};
use wire::policy::Mode as RenderMode;

const ACTIONS: [Command; 6] = [
    Command::Shortcut(KeyAction::Screenshot),
    Command::Shortcut(KeyAction::Record),
    Command::Shortcut(KeyAction::Replay),
    Command::Shortcut(KeyAction::Save),
    Command::Mute,
    Command::Shortcut(KeyAction::Metrics),
];

#[derive(Default)]
pub(super) struct Session {
    bridge: wire::Bridge,
    mode: RenderMode,
    target: Option<u32>,
    keys: Keys,
    open: bool,
    connected_once: bool,
    last_status: Option<&'static str>,
    last_menu_tick: Option<Instant>,
    notice: Option<Notice>,
}

impl Session {
    pub(super) fn menu_open(&self) -> bool {
        self.open
    }

    pub(super) fn dismiss(&mut self) {
        self.keys.set_target(None);
        self.open = false;
        self.last_menu_tick = None;
    }

    fn select(&mut self, pid: Option<u32>) {
        if self.target == pid {
            return;
        }
        self.dismiss();
        self.notice = None;
        self.target = pid;
    }

    fn route(&mut self, mode: RenderMode, pid: Option<u32>) {
        self.mode = mode;
        // Remember the last supported game when Settings takes focus.
        if mode != RenderMode::Desktop {
            self.last_status = Some(if pid.is_some() {
                "Last supported game connected to its in-game renderer."
            } else if self.bridge.menu_failed() {
                "The renderer stopped drawing the menu. Refocus the game to retry."
            } else if mode == RenderMode::InGameOnly {
                "No renderer connected for the last game. In-game only keeps the desktop menu hidden."
            } else {
                "No renderer connected for the last game. Automatic selected the desktop overlay."
            });
        }
        self.select(pid);
    }

    fn current_notice(&self) -> Option<&'static str> {
        self.notice
            .filter(|notice| notice.visible(false))
            .map(|notice| notice.text)
    }
}

impl State {
    pub(in crate::ui) fn in_game(&self) -> bool {
        self.game.target.is_some()
    }

    pub(in crate::ui) fn game_status(&self) -> &'static str {
        if self.in_game() {
            "In-game renderer connected."
        } else {
            self.game
                .last_status
                .unwrap_or("Waiting for a game approved for in-game rendering.")
        }
    }

    pub(in crate::ui) fn desktop_allowed(&self) -> bool {
        self.game.mode != RenderMode::InGameOnly
    }

    /// The renderer paused, for example while the game loads a level. Hold back
    /// the desktop HUD and timer so they don't flash up over the game.
    pub(in crate::ui) fn game_interrupted(&self) -> bool {
        self.game.bridge.interrupted(Instant::now())
    }

    /// A status change. Dropped when capture notifications are off.
    pub(in crate::ui) fn game_notice(&mut self, message: &'static str) {
        if !self.quiet {
            self.notice(message, false);
        }
    }

    /// A failure or the answer to a key press. A game always shows it.
    pub(in crate::ui) fn game_alert(&mut self, message: &'static str) {
        self.notice(message, true);
    }

    fn notice(&mut self, text: &'static str, alert: bool) {
        let notice = Some(Notice {
            at: Instant::now(),
            text,
            alert,
        });
        if self.in_game() {
            self.game.notice = notice;
        } else if self.desktop_allowed() {
            self.desktop_notice = notice;
        }
    }

    pub(in crate::ui) fn poll_game(
        &mut self,
        ctx: &Context,
        options: &crate::preferences::Options,
    ) {
        self.quiet = !options.capture_notifications;
        if self.game.notice.is_some_and(|n| !n.visible(self.quiet)) {
            self.game.notice = None;
        }
        if cfg!(feature = "ui-smoke-test") {
            return;
        }
        let (mode, pid) = self
            .game
            .bridge
            .poll(options.game_overlay, &options.overlay_games);
        if pid.is_some() && self.game.target != pid {
            // Never leave a focusable desktop viewport in front of a game.
            self.close();
        }
        self.game.route(mode, pid);
        if !options.game_overlay {
            self.game.connected_once = false;
            self.game.last_status = None;
        } else {
            let interval = if self.game.open {
                33
            } else if pid.is_some() {
                200
            } else {
                500
            };
            ctx.request_repaint_after(Duration::from_millis(interval));
        }
    }

    pub(super) fn clear_game_frame(&mut self) {
        if self.in_game() {
            self.game.bridge.publish(&wire::Frame::default());
        }
    }
}

// No paths, application names, diagnostic output or window titles go to the
// native DLL. Capture always retains the source selected on the desktop.
fn source_label(options: &crate::capture::Options, pid: u32) -> &'static str {
    if options.window_only {
        match &options.window {
            None => "Choose a window in Capture",
            Some(window) if window.pid() == pid => "Selected game window",
            Some(_) => "Another selected window",
        }
    } else if options.display.is_some() {
        "Entire selected display"
    } else {
        "Entire primary display"
    }
}

struct Menu<'a> {
    source: &'a str,
    capture: Option<Mode>,
    ready: bool,
    microphone: &'a str,
    configured: bool,
    hud: bool,
    /// The keys only work once the game has drawn the menu.
    waiting: bool,
}

impl Menu<'_> {
    fn row(&self, action: Command) -> (&str, &str) {
        let video = if self.configured {
            self.source
        } else {
            "Choose FFmpeg in Capture"
        };
        match action {
            Command::Shortcut(KeyAction::Screenshot) => ("Screenshot", self.source),
            Command::Shortcut(KeyAction::Record) => match self.capture {
                Some(Mode::Record) => ("Stop recording", "Finish and save video"),
                Some(Mode::Replay) => ("Start recording", "Keep instant replay on"),
                Some(Mode::Both) => ("Stop recording", "Keep instant replay on"),
                None => ("Start recording", video),
            },
            Command::Shortcut(KeyAction::Replay) => match self.capture {
                Some(Mode::Replay) => ("Stop instant replay", "Discard unsaved buffer"),
                Some(Mode::Record) => ("Start instant replay", "Keep recording"),
                Some(Mode::Both) => ("Stop instant replay", "Keep recording"),
                None => ("Start instant replay", video),
            },
            Command::Shortcut(KeyAction::Save) => (
                "Save replay",
                if self.ready {
                    "Save buffered video"
                } else if self.capture.is_some_and(Mode::replaying) {
                    "Waiting for replay"
                } else {
                    "Start instant replay first"
                },
            ),
            Command::Mute => ("Microphone", self.microphone),
            Command::Shortcut(KeyAction::Metrics) => {
                ("Performance HUD", if self.hud { "On" } else { "Off" })
            }
            _ => unreachable!("only fixed menu actions"),
        }
    }

    fn write(&self, frame: &mut wire::Frame, available: impl Fn(usize) -> bool) {
        frame.flags |= wire::MENU;
        wire::put(&mut frame.menu_hint, "Alt+Z");
        for (i, (slot, action)) in frame.rows.iter_mut().zip(ACTIONS).enumerate() {
            let (label, detail) = self.row(action);
            wire::put(&mut slot.label, label);
            if available(i) {
                wire::put(&mut slot.key, &format!("Alt+{}", i + 1));
                wire::put(&mut slot.detail, detail);
            } else if self.waiting {
                wire::put(&mut slot.detail, detail);
            } else {
                wire::put(&mut slot.detail, "Shortcut unavailable");
            }
        }
    }
}

impl App {
    pub(super) fn game_command(&mut self, command: Command) {
        match command {
            Command::Shortcut(KeyAction::Menu) => {
                if self.overlay.game.open {
                    self.overlay.game.dismiss();
                } else if !self.overlay.saving() {
                    self.overlay.game.open = true;
                    self.overlay.game.notice = None;
                }
            }
            Command::Shortcut(KeyAction::Filters) => {
                self.overlay.game_alert("Open Game filters on the desktop.");
            }
            Command::Mute => {
                let status = if !self.capture.mic_enabled() {
                    "Enable a microphone in Capture first."
                } else if !self.capture_active() {
                    "Start a capture first."
                } else {
                    self.capture.toggle_mic();
                    if self.capture.mic_muted() {
                        "Microphone muted"
                    } else {
                        "Microphone unmuted"
                    }
                };
                self.overlay.game_alert(status);
            }
            Command::Shortcut(action) => {
                // A desktop editor would take focus from exclusive fullscreen.
                let action = if action == KeyAction::Photo {
                    KeyAction::Screenshot
                } else {
                    action
                };
                if let Err(error) = self.capture_action(action) {
                    let message = match action {
                        KeyAction::Mark | KeyAction::Save => "Wait until instant replay is ready.",
                        KeyAction::Record | KeyAction::Replay if self.capture_active() => {
                            "Wait for the current capture change to finish."
                        }
                        KeyAction::Record | KeyAction::Replay if !self.capture.configured() => {
                            "Choose FFmpeg on the Capture page first."
                        }
                        _ => "Capture unavailable. Check the source in VectorPanel.",
                    };
                    self.overlay.game_alert(message);
                    self.background.notify(
                        "VectorPanel capture",
                        &error,
                        crate::tray::Action::Capture,
                    );
                    self.overlay.message = Some((Tone::Error, error));
                    return;
                }
                self.overlay.game.dismiss();
                let message = match action {
                    KeyAction::Screenshot => return,
                    KeyAction::Metrics if self.performance.overlay_active() => "Performance HUD on",
                    KeyAction::Metrics => "Performance HUD off",
                    KeyAction::Save => "Saving replay",
                    KeyAction::Mark => "Highlight marked",
                    _ => self.capture_label().unwrap_or("Capture updated"),
                };
                self.overlay.game_alert(message);
            }
            _ => unreachable!("desktop command cannot be sent by the game"),
        }
    }

    pub(super) fn render_game_overlay(&mut self, ctx: &Context) {
        let Some(pid) = self.overlay.game.target else {
            return;
        };
        if self.overlay.open {
            // The tray can request an overlay while the game is focused.
            let was_open = self.overlay.game.open;
            self.overlay.close();
            self.overlay.game.open = !was_open && self.shortcuts.registered();
            self.overlay.game.notice = None;
        }
        if !self.driver.app.game_overlay || self.overlay.saving() {
            self.overlay.game.dismiss();
            self.overlay.clear_game_frame();
            return;
        }
        if self.overlay.game.open {
            let expired = self
                .overlay
                .game
                .last_menu_tick
                .is_some_and(|at| at.elapsed() > Duration::from_millis(800));
            if expired || !self.shortcuts.registered() {
                self.overlay.game.dismiss();
            } else if self.overlay.game.bridge.menu_ready() {
                self.overlay.game.keys.set_target(Some(pid));
                if let Some(index) = self.overlay.game.keys.poll() {
                    self.game_command(ACTIONS[index]);
                }
            }
        }
        let mut frame = wire::Frame::default();
        if !self.overlay.game.connected_once
            && self.shortcuts.registered()
            && !self.overlay.game.open
        {
            self.overlay.game_alert("VectorPanel ready   |   Alt+Z");
        }
        if !self.overlay.saving() {
            self.performance.write_game_stats(pid, &mut frame);
            if self.driver.app.capture_indicator
                && let (Some(label), Some(elapsed)) = (self.capture_label(), self.capture.elapsed())
            {
                let pending = self.highlights.countdown();
                let label = pending.as_deref().unwrap_or(label);
                frame.flags |= wire::INDICATOR;
                if self.capture.mode().is_some_and(Mode::recording) {
                    frame.flags |= wire::RECORDING;
                }
                wire::put(
                    &mut frame.indicator,
                    &format!("{label}   {elapsed}   {}", self.capture.mic_status()),
                );
            }
            if let Some(text) = self.overlay.game.current_notice() {
                frame.flags |= wire::TOAST;
                wire::put(&mut frame.toast, text);
            }
            if self.overlay.game.open {
                Menu {
                    source: source_label(&self.capture.options, pid),
                    capture: self.capture.mode(),
                    ready: self.capture.ready_to_save(),
                    microphone: &self.capture.mic_status(),
                    configured: self.capture.configured(),
                    hud: self.performance.overlay_active(),
                    waiting: !self.overlay.game.bridge.menu_ready(),
                }
                .write(&mut frame, |i| self.overlay.game.keys.available(i));
            }
        }
        let game = &mut self.overlay.game;
        if game.bridge.publish(&frame) {
            game.connected_once = true;
        } else if game.open {
            game.keys.set_target(None);
        }
        if game.open {
            game.last_menu_tick = Some(Instant::now());
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnect_changes_routing_without_opening_a_desktop_window() {
        let mut state = State::default();
        for mode in [RenderMode::Automatic, RenderMode::InGameOnly] {
            state.game.route(mode, Some(41));
            state.game.open = true;
            assert!(state.in_game());
            state.game.route(mode, None);
            assert!(!state.in_game());
            assert!(!state.open && !state.game.open);
            assert_eq!(state.desktop_allowed(), mode == RenderMode::Automatic);
            let previous = state.game_status();
            state.game.route(RenderMode::Desktop, None);
            assert!(state.desktop_allowed());
            assert_eq!(state.game_status(), previous);
        }
    }

    #[test]
    fn focus_changes_revoke_the_menu_and_previous_game_messages() {
        let mut game = Session::default();
        game.select(Some(10));
        game.open = true;
        game.notice = Some(Notice {
            at: Instant::now(),
            text: "test",
            alert: false,
        });
        game.select(Some(10));
        assert!(game.open && game.current_notice().is_some());
        game.select(Some(20));
        assert!(!game.open && game.current_notice().is_none());
        game.open = true;
        game.select(None);
        assert!(!game.open);
    }

    #[test]
    fn capture_and_hotkey_state_are_reflected_in_the_wire_menu() {
        let mut frame = wire::Frame::default();
        let mut menu = Menu {
            source: "Entire primary display",
            capture: Some(Mode::Replay),
            ready: true,
            microphone: "Mic muted",
            configured: true,
            hud: true,
            waiting: false,
        };
        menu.write(&mut frame, |i| i != 1);
        assert_eq!(frame.flags, wire::MENU);
        assert!(frame.rows[0].key.starts_with(b"Alt+1\0"));
        assert!(frame.rows[1].key.iter().all(|&c| c == 0));
        assert!(frame.rows[1].detail.starts_with(b"Shortcut unavailable\0"));
        assert!(frame.rows[2].label.starts_with(b"Stop instant replay\0"));
        assert!(frame.rows[3].detail.starts_with(b"Save buffered video\0"));
        assert!(frame.rows[4].detail.starts_with(b"Mic muted\0"));
        assert!(frame.rows[5].key.starts_with(b"Alt+6\0"));
        assert!(frame.rows[5].detail.starts_with(b"On\0"));
        menu.waiting = true;
        let mut frame = wire::Frame::default();
        menu.write(&mut frame, |_| false);
        assert!(frame.rows[5].key.iter().all(|&c| c == 0));
        assert!(frame.rows[5].detail.starts_with(b"On\0"));
    }

    #[test]
    fn turning_off_notifications_keeps_failures_in_the_game() {
        let mut state = State::default();
        state.game.target = Some(41);
        state.game_notice("Recording started");
        assert_eq!(state.game.current_notice(), Some("Recording started"));
        assert!(!state.game.notice.unwrap().visible(true));
        state.game.notice = None;
        state.quiet = true;
        state.game_notice("Recording started");
        assert!(state.game.current_notice().is_none());
        state.game_alert("Screenshot failed");
        state.game_notice("Saving replay");
        assert_eq!(state.game.current_notice(), Some("Screenshot failed"));
        assert!(state.game.notice.unwrap().visible(true));
    }

    #[test]
    fn desktop_shortcut_errors_stay_visible_when_notifications_are_off() {
        let mut state = State {
            quiet: true,
            ..Default::default()
        };
        state.game_notice("Recording started");
        assert!(state.desktop_notice.is_none());
        state.game_alert("Capture unavailable");
        assert!(state.desktop_notice.unwrap().visible(true));
    }

    #[test]
    fn no_game_menu_data_can_reveal_a_desktop_path() {
        let mut options = crate::capture::Options::default();
        assert_eq!(source_label(&options, 2), "Entire primary display");
        options.window_only = true;
        assert_eq!(source_label(&options, 2), "Choose a window in Capture");
    }
}
