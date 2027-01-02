//! Window-only chooser. Enumerate on a user click, bind the chosen HWND once and
//! never resolve it again by title, foreground status, or process name.
use super::{
    Size,
    runtime::{Apartment, capture_supported, factory},
};
use anyhow::{Context, Result, ensure};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use windows::{
    Foundation::TypedEventHandler,
    Graphics::Capture::GraphicsCaptureItem,
    Win32::{
        Foundation::{HWND, LPARAM},
        Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop,
        UI::WindowsAndMessaging::*,
    },
    core::{BOOL, IInspectable},
};

const CHANGED: &str =
    "The selected window closed, changed, was minimised or became unavailable. Choose it again.";

#[derive(Clone, PartialEq, Eq)]
struct Identity {
    handle: isize,
    pid: u32,
    tid: u32,
    class: Vec<u16>,
}

impl Identity {
    fn hwnd(&self) -> HWND {
        HWND(self.handle as *mut _)
    }

    fn read(hwnd: HWND) -> Option<Self> {
        let mut pid = 0;
        let mut class = [0u16; 256];
        let mut cloaked = 0u32;
        let mut affinity = 0u32;
        // SAFETY: the OS validates the borrowed handle. Every output points to
        // the indicated type and every buffer has its length supplied by windows-rs.
        unsafe {
            if hwnd.is_invalid()
                || hwnd == GetShellWindow()
                || hwnd == GetDesktopWindow()
                || GetAncestor(hwnd, GA_ROOT) != hwnd
                || !IsWindowVisible(hwnd).as_bool()
                || IsIconic(hwnd).as_bool()
                || GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CHILD.0 != 0
            {
                return None;
            }
            let tid = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || tid == 0 {
                return None;
            }
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            let tool = style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0;
            let owned = GetWindow(hwnd, GW_OWNER).is_ok() && style & WS_EX_APPWINDOW.0 == 0;
            if (tool || owned) && !(cfg!(test) && pid == std::process::id()) {
                return None;
            }
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast(),
                size_of::<u32>() as u32,
            )
            .ok()?;
            if cloaked != 0
                || (GetWindowDisplayAffinity(hwnd, &mut affinity).is_ok() && affinity != 0)
            {
                return None;
            }
            let n = GetClassNameW(hwnd, &mut class);
            if n <= 0 {
                return None;
            }
            let class = class[..n as usize].to_vec();
            if matches!(
                String::from_utf16_lossy(&class).as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return None;
            }
            Some(Self {
                handle: hwnd.0 as isize,
                pid,
                tid,
                class,
            })
        }
    }
}

/// The UTF-16 title is retained only in this transient picker and the selected
/// target. It never becomes a filename, log entry, preference or media attribute.
#[derive(Clone)]
pub struct Choice {
    identity: Identity,
    title: Vec<u16>,
    // Only the opt-in game follower can select by verified executable.
    follow_path: Option<String>,
}

impl Choice {
    pub(crate) fn for_game(path: &str, pid: u32, handle: isize) -> Result<Self> {
        let hwnd = HWND(handle as *mut _);
        let identity = Identity::read(hwnd).context(CHANGED)?;
        ensure!(pid != std::process::id() && identity.pid == pid, CHANGED);
        ensure!(
            crate::running::track_image(pid).is_some_and(|(_, key)| key == path),
            CHANGED
        );
        Ok(Self {
            identity,
            title: title(hwnd).context(CHANGED)?,
            follow_path: Some(path.to_owned()),
        })
    }

    pub fn available() -> Result<Vec<Self>> {
        let mut handles = Vec::<HWND>::new();
        // SAFETY: enumeration is synchronous. The callback has exclusive access.
        unsafe { EnumWindows(Some(collect), LPARAM((&raw mut handles) as isize))? };
        Ok(handles
            .into_iter()
            .filter_map(|hwnd| {
                let identity = Identity::read(hwnd)?;
                if identity.pid == std::process::id() {
                    return None;
                }
                Some(Self {
                    identity,
                    title: title(hwnd)?,
                    follow_path: None,
                })
            })
            .collect())
    }

    pub fn label(&self) -> String {
        let title = String::from_utf16_lossy(&self.title);
        let text: String = title
            .chars()
            .filter(|c| {
                !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            .collect();
        format!("{}  ·  PID {}", text.trim(), self.identity.pid)
    }

    /// Pin a single OS capture item. No frame pool or capture session exists yet.
    pub fn select(self) -> Result<Target> {
        self.recheck()?;
        // Keep the owning WinRT apartment on a single thread. A job, the UI,
        // and an audio worker may each drop a Target on different threads.
        // Only the agile capture item crosses apartments. No device, frame
        // pool or capture session is created while the picker is idle.
        let (send, recv) = mpsc::sync_channel(1);
        let (keep_alive, released) = mpsc::channel();
        std::thread::Builder::new()
            .name("window-selection".into())
            .spawn(move || {
                let (apartment, binding) = match self.bind() {
                    Ok(bound) => bound,
                    Err(e) => {
                        let _ = send.send(Err(e));
                        return;
                    }
                };
                if send.send(Ok(Arc::clone(&binding))).is_ok() {
                    let _ = released.recv();
                }
                drop(binding);
                drop(apartment);
            })?;
        let binding = recv
            .recv_timeout(std::time::Duration::from_secs(5))
            .context("Windows could not pin the selected window.")??;
        binding.choice.recheck()?;
        Ok(Target {
            image: binding.choice.follow_path.clone().or_else(|| {
                crate::running::track_image(binding.choice.identity.pid).map(|(_, path)| path)
            }),
            binding,
            _keep_alive: keep_alive,
        })
    }

    fn bind(self) -> Result<(Apartment, Arc<Binding>)> {
        let apartment = Apartment::worker().context("Cannot initialise the window picker.")?;
        ensure!(
            capture_supported()?,
            "Windows Graphics Capture is unavailable on this system."
        );
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // SAFETY: the visible top-level handle came from this exact selection.
        // CreateForWindow returns an agile item tied to this window's lifetime.
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(self.identity.hwnd()) }
            .context("Windows could not select this window.")?;
        let closed = Arc::new(AtomicBool::new(false));
        let signal = closed.clone();
        let cookie = item.Closed(
            &TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
                signal.store(true, Ordering::Release);
                Ok(())
            }),
        )?;
        let binding = Arc::new(Binding {
            choice: self,
            item,
            closed,
            cookie,
        });
        binding.validate()?;
        Ok((apartment, binding))
    }

    fn recheck(&self) -> Result<()> {
        let hwnd = self.identity.hwnd();
        ensure!(
            self.matches(
                Identity::read(hwnd).as_ref(),
                || title(hwnd),
                || crate::running::track_image(self.identity.pid).map(|(_, path)| path),
            ),
            CHANGED
        );
        Ok(())
    }

    fn matches(
        &self,
        current: Option<&Identity>,
        read_title: impl FnOnce() -> Option<Vec<u16>>,
        read_image: impl FnOnce() -> Option<String>,
    ) -> bool {
        // Games can update their caption every frame. For followed games, the
        // normalized executable path must match instead.
        current == Some(&self.identity)
            && match &self.follow_path {
                Some(expected) => read_image().as_ref() == Some(expected),
                None => read_title().is_some_and(|title| stable(&title).eq(stable(&self.title))),
            }
    }

    /// Only the harness can construct a choice without enumerating windows.
    #[cfg(test)]
    pub(crate) fn test_filter_layer(hwnd: HWND) -> Result<Self> {
        let identity = Identity::read(hwnd).context("Test layer is unavailable.")?;
        ensure!(
            identity.pid == std::process::id()
                && String::from_utf16_lossy(&identity.class).starts_with("VectorPanelFilterLayer"),
            "Expected the test's own filter layer."
        );
        Ok(Self {
            identity,
            title: title(hwnd).context("Missing test title.")?,
            follow_path: None,
        })
    }

    #[cfg(test)]
    pub(super) fn test_pattern(hwnd: HWND, expected_pid: u32) -> Result<Self> {
        let mut pid = 0;
        // SAFETY: query ownership before inspecting any window metadata.
        let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        ensure!(
            tid != 0 && pid != 0 && pid == expected_pid,
            "Wrong test process."
        );
        let identity = Identity::read(hwnd).context("Test window is unavailable.")?;
        ensure!(
            identity.pid == expected_pid
                && identity.tid == tid
                && identity
                    .class
                    .iter()
                    .copied()
                    .eq("VectorPanelWgcSyntheticWindow".encode_utf16()),
            "Only the synthetic pattern is allowed."
        );
        Ok(Self {
            identity,
            title: title(hwnd).context("Test window has no title.")?,
            follow_path: None,
        })
    }
}

/// A caption without its numbers, so a live FPS counter doesn't block selection.
fn stable(title: &[u16]) -> impl Iterator<Item = &u16> {
    title
        .iter()
        .filter(|c| !matches!(u8::try_from(**c), Ok(b'0'..=b'9' | b'.' | b',')))
}

unsafe extern "system" fn collect(hwnd: HWND, parameter: LPARAM) -> BOOL {
    // SAFETY: only Choice::available registers this callback, with a live Vec.
    unsafe { (&mut *(parameter.0 as *mut Vec<HWND>)).push(hwnd) };
    BOOL(1)
}

fn title(hwnd: HWND) -> Option<Vec<u16>> {
    let mut text = [0u16; 512];
    // SAFETY: the slice supplies the buffer size. Reject truncated titles.
    let n = unsafe { GetWindowTextW(hwnd, &mut text) };
    if n <= 0 || n as usize == text.len() - 1 {
        return None;
    }
    let title = text[..n as usize].to_vec();
    (!String::from_utf16_lossy(&title).trim().is_empty()).then_some(title)
}

#[derive(Clone)]
pub struct Target {
    image: Option<String>,
    // Drop this reference before notifying the apartment's owning thread.
    pub(super) binding: Arc<Binding>,
    _keep_alive: mpsc::Sender<()>,
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowTarget")
            .field("closed", &self.closed())
            .finish_non_exhaustive()
    }
}

impl Target {
    pub(crate) fn image(&self) -> Option<&str> {
        self.image.as_deref()
    }

    pub(crate) fn follow_path(&self) -> Option<&str> {
        self.binding.choice.follow_path.as_deref()
    }

    pub fn label(&self) -> String {
        self.binding.choice.label()
    }

    pub fn closed(&self) -> bool {
        self.binding.closed.load(Ordering::Acquire)
    }

    pub fn pid(&self) -> u32 {
        self.binding.choice.identity.pid
    }

    /// Borrow the pinned window handle. Check identity before use as Windows
    /// can recycle a handle after the original window closes.
    pub(crate) fn hwnd(&self) -> HWND {
        self.binding.choice.identity.hwnd()
    }

    pub fn check(&self) -> Result<()> {
        self.binding.check()
    }

    pub(crate) fn client_size(&self) -> Result<(u32, u32)> {
        self.before_start()?;
        use windows::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
        };
        let mut rect = windows::Win32::Foundation::RECT::default();
        // SAFETY: GetClientRect checks the live window. Measure the client
        // area in physical pixels even under a DPI-virtualized caller,
        // restoring the worker's DPI context before propagating any error.
        unsafe {
            let previous = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let result = GetClientRect(self.hwnd(), &mut rect);
            if !previous.0.is_null() {
                let _ = SetThreadDpiAwarenessContext(previous);
            }
            result?;
        }
        let size = Size::checked(rect.right - rect.left, rect.bottom - rect.top)?;
        Ok((size.width as u32, size.height as u32))
    }

    pub(crate) fn check_hdr(&self) -> Result<()> {
        crate::capture::video::check_window_hdr(self)
    }

    /// The caption may have changed since the window was pinned. Its identity
    /// and, when known, its executable may not.
    pub(crate) fn before_start(&self) -> Result<()> {
        self.check()?;
        ensure!(
            same_image(self.image(), || {
                crate::running::track_image(self.pid()).map(|(_, path)| path)
            }),
            CHANGED
        );
        Ok(())
    }
}

fn same_image(pinned: Option<&str>, current: impl FnOnce() -> Option<String>) -> bool {
    pinned.is_none_or(|path| current().as_deref() == Some(path))
}

pub(super) struct Binding {
    choice: Choice,
    pub item: GraphicsCaptureItem,
    closed: Arc<AtomicBool>,
    cookie: i64,
}

impl Binding {
    fn check(&self) -> Result<()> {
        let identity = &self.choice.identity;
        ensure!(
            !self.closed.load(Ordering::Acquire)
                && Identity::read(identity.hwnd()).as_ref() == Some(identity),
            CHANGED
        );
        Ok(())
    }
    pub(super) fn validate(&self) -> Result<Size> {
        self.check()?;
        let size = self.item.Size().context(CHANGED)?;
        Size::checked(size.Width, size.Height)
    }
}

impl Drop for Binding {
    fn drop(&mut self) {
        let _ = self.item.RemoveClosed(self.cookie);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAME: &str = r"f:\games\example\play.exe";

    fn choice(follow_path: Option<&str>) -> Choice {
        Choice {
            identity: Identity {
                handle: 12,
                pid: 34,
                tid: 56,
                class: "Game".encode_utf16().collect(),
            },
            title: "Example · 120 FPS".encode_utf16().collect(),
            follow_path: follow_path.map(str::to_owned),
        }
    }

    #[test]
    fn followed_game_accepts_caption_changes_only_for_the_verified_image() {
        let game = choice(Some(GAME));
        let current = Some(&game.identity);
        let changed = || Some("Example · 119 FPS".encode_utf16().collect());
        assert!(game.matches(current, changed, || Some(GAME.into())));
        assert!(game.matches(current, || None, || Some(GAME.into())));
        let original = || Some(game.title.clone());
        assert!(!game.matches(current, original, || Some(r"f:\other\play.exe".into())));
        assert!(!game.matches(current, original, || None));
    }

    #[test]
    fn manual_choice_still_requires_the_original_caption() {
        let manual = choice(None);
        let current = Some(&manual.identity);
        let same_game = || Some(GAME.into());
        assert!(manual.matches(current, || Some(manual.title.clone()), same_game));
        assert!(!manual.matches(current, || Some(vec![1]), same_game));
        assert!(!manual.matches(current, || None, same_game));
        // Only the numbers in a caption may differ while choosing.
        let counter = || Some("Example · 59.9 FPS".encode_utf16().collect());
        assert!(manual.matches(current, counter, same_game));
        let other = || Some("Another · 120 FPS".encode_utf16().collect());
        assert!(!manual.matches(current, other, same_game));
    }

    #[test]
    fn a_pinned_window_keeps_its_executable_when_known() {
        assert!(same_image(None, || panic!("no executable to compare")));
        assert!(same_image(Some(GAME), || Some(GAME.into())));
        assert!(!same_image(Some(GAME), || Some(
            r"f:\other\play.exe".into()
        )));
        assert!(!same_image(Some(GAME), || None));
    }

    #[test]
    fn both_choices_reject_changed_or_missing_window_identity() {
        for selected in [choice(None), choice(Some(GAME))] {
            let id = &selected.identity;
            let title = || Some(selected.title.clone());
            let image = || Some(GAME.into());
            assert!(!selected.matches(None, title, image));
            for changed in [
                Identity {
                    handle: 1,
                    ..id.clone()
                },
                Identity {
                    pid: 1,
                    ..id.clone()
                },
                Identity {
                    tid: 1,
                    ..id.clone()
                },
                Identity {
                    class: vec![1],
                    ..id.clone()
                },
            ] {
                assert!(!selected.matches(Some(&changed), title, image));
            }
        }
    }
}
