//! Resolve only the foreground game's full image path. Each consumer opts in
//! separately. No process scan or capture permission follows from Alt+Z alone.
use super::App;
use crate::running;
use crate::widgets::Context;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
};

#[derive(Default)]
pub(super) struct Game {
    current: Option<(PathBuf, u32, isize)>,
    next: Option<Instant>,
    last: isize,
}

impl App {
    pub(super) fn follow_foreground(&mut self, ctx: &Context) {
        if cfg!(any(test, feature = "ui-smoke-test")) {
            return;
        }
        if !self.capture.following()
            && !self.performance.follows_games()
            && !self.programs.track_recent()
        {
            if self.foreground.current.take().is_some() {
                self.performance.foreground(None);
            }
            self.foreground.next = None;
            return;
        }
        let blocked = self.modal_open()
            || self.updates.restarting()
            || self.driver.task() == Some(super::Task::Launch);
        // SAFETY: borrowed handle only; the capture worker separately pins
        // and rechecks the window identity before opening a WGC item.
        let window = unsafe { GetForegroundWindow() };
        let now = Instant::now();
        ctx.request_repaint_after(Duration::from_millis(500));
        let state = &mut self.foreground;
        if state.last != window as isize || state.next.is_none_or(|t| now >= t) {
            state.last = window as isize;
            state.next = Some(now + Duration::from_millis(500));
            let mut pid = 0;
            // SAFETY: Win32 handles stale HWNDs and writes one DWORD.
            unsafe {
                GetWindowThreadProcessId(window, &mut pid);
            }
            if pid != std::process::id() {
                state.current = None;
                if pid != 0
                    && unsafe { IsWindowVisible(window) != 0 && IsIconic(window) == 0 }
                    && let Some((_, key)) = running::track_image(pid)
                {
                    if self.programs.track_recent() {
                        self.programs.overlay_programs(ctx);
                        self.programs.observed_game(&key);
                    }
                    let known =
                        self.capture.follow_paths().contains(&key)
                            || self.performance.matches_game(&key)
                            || self.driver.app.overlay_games.entries().iter().any(|e| {
                                e.path.to_str().and_then(running::key).as_ref() == Some(&key)
                            })
                            || self.programs.overlay_programs(ctx).iter().any(|p| {
                                (p.game || p.source == "Added manually")
                                    && running::key(&p.exe).as_ref() == Some(&key)
                            });
                    if known {
                        state.current = Some((key.into(), pid, window as isize));
                    }
                }
            } else if let Some((path, pid, _)) = &state.current
                && running::track_image(*pid)
                    .is_none_or(|(_, key)| path != std::path::Path::new(&key))
            {
                state.current = None;
            }
        }
        let game = state.current.as_ref();
        self.performance
            .foreground(game.map(|(path, pid, _)| (*pid, path.as_path())));
        self.capture.follow_game(
            ctx,
            game.filter(|(_, _, hwnd)| *hwnd == window as isize)
                .map(|(path, pid, hwnd)| (path.as_path(), *pid, *hwnd)),
            !blocked,
        );
    }
}
