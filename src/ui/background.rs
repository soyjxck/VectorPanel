//! The native icon only requests navigation or exit. The app thread owns
//! downloads, display changes and every decision to hide, show or quit.
use super::{App, Page, Task};
use crate::tray::{Action, Tray};
use crate::widgets::{Context, ViewportCommand};

#[derive(Default)]
pub(super) struct Background {
    tray: Option<Tray>,
    icon: bool,
    pub error: Option<String>,
    start_hidden: bool,
    pub(super) hidden: bool,
    minimized: bool,
    pub exit_requested: bool,
    last_driver: Option<String>,
    last_app: Option<String>,
}

impl Background {
    pub fn new(cc: &crate::native::CreationContext<'_>, start_hidden: bool) -> Self {
        let mut state = Self::default();
        if !cfg!(feature = "ui-smoke-test") {
            match Tray::new(cc) {
                Ok(tray) => {
                    state.icon = tray.visible();
                    if !state.icon {
                        state.error = Some("Windows could not add the tray icon. VectorPanel keeps trying. Until then, closing the window exits it.".into());
                    }
                    state.tray = Some(tray);
                    state.start_hidden = start_hidden;
                }
                Err(e) => state.error = Some(format!("System tray unavailable. {e:#}")),
            }
        }
        state
    }

    fn has_icon(&self) -> bool {
        self.tray.as_ref().is_some_and(Tray::visible)
    }

    pub fn available(&self) -> bool {
        self.has_icon() || cfg!(feature = "ui-smoke-test")
    }

    pub fn notify(&mut self, title: &str, body: &str, target: Action) {
        if let Some(tray) = self.tray.as_ref().filter(|t| t.visible()) {
            self.error = tray
                .notify(title, body, target)
                .err()
                .map(|e| format!("{e:#}"));
        }
    }

    pub(super) fn restore(&mut self, ctx: &Context) {
        self.start_hidden = false;
        self.hidden = false;
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
    }
}

fn first_seen(last: &mut Option<String>, available: Option<&str>) -> bool {
    let Some(version) = available else {
        return false;
    };
    if last.as_deref() == Some(version) {
        return false;
    }
    *last = Some(version.to_owned());
    true
}

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Hide,
    Quit,
    Confirm,
    Stay,
}

fn disposition(close: bool, exit: bool, hide: bool, confirm: bool) -> Decision {
    if exit || (close && !hide) {
        if confirm {
            Decision::Confirm
        } else {
            Decision::Quit
        }
    } else if hide {
        Decision::Hide
    } else {
        Decision::Stay
    }
}

impl App {
    pub(super) fn schedule_background_checks(&self, ctx: &Context) {
        if let Some(tray) = &self.background.tray {
            crate::tray::metrics::publish(|| self.performance.assistant_stats());
            crate::tray::publish_capture(
                self.capture.mode(),
                self.capture.ready_to_save(),
                self.performance.overlay_active(),
                self.capture.mic_enabled(),
                self.modal_open(),
            );
            tray.set_activity(
                self.capture_label()
                    .or_else(|| self.filters.active().then_some("Game filter preview")),
            );
            let busy = self.driver.task().is_some()
                || self.updates.busy()
                || self.quitting
                || self.capture_active()
                || self.filters.active()
                || self.gallery.exporting()
                || self.performance.tuning_busy()
                || self.driver.app.game_overlay
                || self.capture.following()
                || self.programs.track_recent()
                || self.follows_statistics(ctx)
                || self.performance.overlay_active();
            let automatic = self.driver.automatic || self.driver.automatic_app;
            // GPUI's immediate viewport shares its event processing with the
            // root. Keep it responsive when the root is in the tray.
            tray.schedule(self.background.hidden, busy, automatic, self.overlay.busy());
        }
    }

    pub(super) fn modal_open(&self) -> bool {
        self.capture_review.is_some()
            || self.programs.confirming_launch()
            || self.dsr.previewing()
            || self.layout_pending()
            || self.performance.confirming()
            || self.video.confirming()
            || self.dsr.scaling_pending()
            || self.displays.preview.is_some()
            || self.displays.color.previewing()
            || self.displays.desktop.previewing()
            || self.presets.reviewing()
            || self.preferences.downloads.confirming()
            || self.editor.review
            || self.install
            || self.updates.confirm
            || self.want_close
            || self.quitting
    }

    pub(super) fn navigate_from_tray(&mut self, action: Action) {
        if self.modal_open() {
            return;
        }
        match action {
            Action::Settings => self.go(Page::Preferences),
            Action::Updates => self.go(Page::Updates),
            Action::Drivers => self.go(Page::Drivers),
            Action::Capture => self.go(Page::Capture),
            Action::ReviewRecord
            | Action::ReviewReplay
            | Action::ReviewSave
            | Action::ReviewStop => {
                // This tab has the window choice and shows why a start failed.
                self.capture_tab = super::capture::Tab::Video;
                self.go(Page::Capture);
                self.capture_review = Some(action);
            }
            Action::Filters => {
                self.capture_tab = super::capture::Tab::Filters;
                self.go(Page::Capture);
            }
            Action::Overlay => self.overlay.toggle(),
            Action::Exit => self.background.exit_requested = true,
            Action::Open | Action::Unavailable => {}
        }
    }

    pub(super) fn poll_background(&mut self, ctx: &Context) {
        let icon = self.background.has_icon();
        if icon && !self.background.icon {
            self.background.error = None;
        }
        self.background.icon = icon;
        while let Some(action) = self.background.tray.as_ref().and_then(Tray::poll) {
            if action == Action::Unavailable && !self.background.has_icon() {
                self.background.error = Some("Windows could not restore the tray icon. VectorPanel keeps trying. Until then, closing the window exits it.".into());
            }
            if !matches!(action, Action::Exit | Action::Overlay) || self.modal_open() {
                self.overlay.close();
                self.background.restore(ctx);
            }
            self.navigate_from_tray(action);
        }
        let driver_download = self.driver.task() == Some(Task::Download);
        let app_download = self.updates.downloading();
        self.driver.poll();
        self.updates.poll();

        let options = &self.driver.app;
        let bg = &mut self.background;
        let app = self.updates.available_version();
        if first_seen(&mut bg.last_app, app) && options.notify_app {
            bg.notify(
                "VectorPanel update available",
                &format!("Version {} is ready to download.", app.unwrap()),
                Action::Updates,
            );
        }
        let driver = self
            .driver
            .release
            .as_ref()
            .filter(|_| self.driver.update_available());
        if first_seen(&mut bg.last_driver, driver.map(|r| r.version.as_str()))
            && options.notify_driver
        {
            bg.notify(
                "NVIDIA driver update available",
                &format!("Driver {} is ready to download.", driver.unwrap().version),
                Action::Drivers,
            );
        }
        if options.notify_downloads {
            if driver_download && self.driver.task().is_none() {
                if self.driver.error.is_some() {
                    bg.notify(
                        "Driver download failed",
                        "Open Drivers to see the error and retry.",
                        Action::Drivers,
                    );
                } else if self.driver.package.is_some()
                    && self.driver.message.as_deref() != Some("Download cancelled")
                {
                    bg.notify(
                        "NVIDIA driver downloaded",
                        "Signature verified. Open Drivers to start the installer.",
                        Action::Drivers,
                    );
                }
            }
            if app_download && !self.updates.downloading() {
                if self.updates.prepared() {
                    bg.notify(
                        "VectorPanel update downloaded",
                        "Open Updates to install and restart.",
                        Action::Updates,
                    );
                } else if !self.quitting {
                    bg.notify(
                        "VectorPanel update failed",
                        "Open Updates to see the error and retry.",
                        Action::Updates,
                    );
                }
            }
        }
    }

    pub(super) fn handle_window_requests(&mut self, ctx: &Context, downloading: bool) {
        let (close, minimized) = ctx.input(|i| {
            let view = i.viewport();
            (view.close_requested(), view.minimized.unwrap_or(false))
        });
        let modal = self.modal_open();
        let capture_active = self.capture_active();
        let bg = &mut self.background;
        let just_minimized = minimized && !bg.minimized;
        bg.minimized = minimized;
        let exit = std::mem::take(&mut bg.exit_requested);
        let start_hidden = std::mem::take(&mut bg.start_hidden);
        let hide = bg.has_icon()
            && (start_hidden
                || (close && self.driver.app.close_to_tray)
                || (just_minimized && self.driver.app.minimize_to_tray));
        // Keep timed display previews and confirmation prompts reachable.
        if modal && (close || exit || (hide && just_minimized)) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            bg.restore(ctx);
            return;
        }
        match disposition(
            close,
            exit,
            hide,
            !self.editor.changes.is_empty()
                || self.editor.saving()
                || downloading
                || capture_active
                || self.gallery.exporting()
                || self.overlay.saving(),
        ) {
            Decision::Hide => {
                if close {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                }
                if !bg.hidden {
                    bg.hidden = true;
                    ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                }
            }
            Decision::Quit => {
                if !close {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
            Decision::Confirm => {
                if close {
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                }
                bg.restore(ctx);
                self.want_close = true;
            }
            Decision::Stay => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_to_tray_preserves_work_and_explicit_exit_respects_pending_work() {
        assert_eq!(disposition(true, false, true, true), Decision::Hide);
        assert_eq!(disposition(false, false, true, false), Decision::Hide);
        assert_eq!(disposition(false, true, true, true), Decision::Confirm);
        assert_eq!(disposition(false, true, true, false), Decision::Quit);
        assert_eq!(disposition(true, false, false, true), Decision::Confirm);
        assert_eq!(disposition(true, false, false, false), Decision::Quit);
        assert_eq!(disposition(false, false, false, false), Decision::Stay);
    }

    #[test]
    fn rechecks_do_not_repeat_notifications() {
        let mut last = None;
        assert!(!first_seen(&mut last, None));
        assert!(first_seen(&mut last, Some("1.0.0")));
        assert!(!first_seen(&mut last, None));
        assert!(!first_seen(&mut last, Some("1.0.0")));
        assert!(first_seen(&mut last, Some("1.0.1")));
    }
}
