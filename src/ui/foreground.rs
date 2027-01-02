//! Resolve only the foreground game's full image path. Each consumer asks for
//! it separately, and statistics only while something shows or records them.
//! No process scan or capture permission follows from Alt+Z alone.
use super::App;
use crate::widgets::Context;
use crate::{library, running};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongW, GetWindowThreadProcessId,
        IsIconic, IsWindowVisible, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    },
};

struct Current {
    path: PathBuf,
    pid: u32,
    window: isize,
    /// In the library or linked by the user. Statistics also cover a game whose
    /// library entry is only its launcher, but that never moves a capture.
    listed: bool,
}

impl Current {
    fn find(games: &HashSet<String>, window: HWND, pid: u32, key: String) -> Option<Self> {
        let listed = games.contains(&key);
        (listed || library::in_library(&key)).then(|| Self {
            path: key.into(),
            pid,
            window: window as isize,
            listed,
        })
    }

    fn running(&self) -> bool {
        running::track_image(self.pid).is_some_and(|(_, key)| self.path == Path::new(&key))
    }
}

#[derive(Default)]
pub(super) struct Game {
    current: Option<Current>,
    next: Option<Instant>,
    last: isize,
}

fn open(window: HWND) -> bool {
    // SAFETY: Win32 handles stale HWNDs.
    unsafe { IsWindowVisible(window) != 0 && IsIconic(window) == 0 }
}

fn process(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: Win32 handles stale HWNDs and writes one DWORD.
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    pid
}

unsafe extern "system" fn collect(window: HWND, data: LPARAM) -> i32 {
    // An overlay drawn over a game can't be clicked or activated.
    let overlay = WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
    // SAFETY: Win32 handles stale HWNDs. EnumWindows is synchronous and data is
    // the live list below.
    unsafe {
        if open(window) && GetWindowLongW(window, GWL_EXSTYLE) as u32 & overlay == 0 {
            (*(data as *mut Vec<HWND>)).push(window);
        }
    }
    1
}

/// The frontmost open game. Needed when VectorPanel itself is in front and
/// hasn't followed anything until now.
fn behind(games: &HashSet<String>) -> Option<Current> {
    let mut windows = Vec::<HWND>::new();
    // SAFETY: the list is alive for every synchronous callback.
    unsafe { EnumWindows(Some(collect), (&raw mut windows) as LPARAM) };
    let mut seen = HashSet::from([0, std::process::id()]);
    windows.into_iter().find_map(|window| {
        let pid = process(window);
        if !seen.insert(pid) {
            return None;
        }
        let (_, key) = running::track_image(pid)?;
        Current::find(games, window, pid, key)
    })
}

impl App {
    pub(super) fn follows_statistics(&self, ctx: &Context) -> bool {
        self.performance.follows_games(self.reads_statistics(ctx))
    }

    fn known_games(&mut self, ctx: &Context) -> HashSet<String> {
        let mut known: HashSet<_> = self.capture.follow_paths().into_iter().collect();
        known.extend(self.performance.linked_games().cloned());
        known.extend(
            self.driver
                .app
                .overlay_games
                .entries()
                .iter()
                .filter_map(|e| running::key(e.path.to_str()?)),
        );
        known.extend(
            self.programs
                .overlay_programs(ctx)
                .iter()
                .filter(|p| p.game || p.source == "Added manually")
                .filter_map(|p| running::key(&p.exe)),
        );
        known
    }

    pub(super) fn follow_foreground(&mut self, ctx: &Context) {
        if cfg!(any(test, feature = "ui-smoke-test")) {
            return;
        }
        if !self.capture.following()
            && !self.follows_statistics(ctx)
            && !self.programs.track_recent()
        {
            if self.foreground.current.take().is_some() {
                self.performance.foreground(None, false);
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
        let report = self.performance.reporting();
        if self.foreground.last != window as isize || self.foreground.next.is_none_or(|t| now >= t)
        {
            self.foreground.last = window as isize;
            self.foreground.next = Some(now + Duration::from_millis(500));
            let pid = process(window);
            if pid != std::process::id() {
                self.foreground.current = None;
                if pid != 0
                    && open(window)
                    && let Some((_, key)) = running::track_image(pid)
                {
                    let games = self.known_games(ctx);
                    self.programs.observed_game(&key);
                    self.foreground.current = Current::find(&games, window, pid, key);
                }
            } else if !self
                .foreground
                .current
                .as_ref()
                .is_some_and(Current::running)
            {
                // A report stays with its game, even one that is minimised now.
                self.foreground.current = if report.is_none() && self.follows_statistics(ctx) {
                    behind(&self.known_games(ctx))
                } else {
                    None
                };
            } else if self
                .foreground
                .current
                .as_ref()
                .is_some_and(|game| !game.listed)
                && self.follows_statistics(ctx)
            {
                // Continue polling the asynchronous library scan while the app
                // stays in front. A folder match alone cannot start a report.
                let games = self.known_games(ctx);
                if let Some(game) = &mut self.foreground.current {
                    game.listed = game.path.to_str().is_some_and(|path| games.contains(path));
                }
            }
        }
        let game = self.foreground.current.as_ref();
        // Only another library game ends a report, not a tool in a game folder.
        self.performance.foreground(
            game.filter(|game| report.is_none_or(|pid| game.listed || game.pid == pid))
                .map(|game| (game.pid, game.path.as_path())),
            game.is_some_and(|game| game.listed),
        );
        self.capture.follow_game(
            ctx,
            game.filter(|game| game.listed && game.window == window as isize)
                .map(|game| (game.path.as_path(), game.pid, game.window)),
            !blocked,
        );
    }
}
