//! Read-only desktop geometry for the passive HUD. Cache the display list
//! across the Performance page, the overlay menu and the HUD viewport.
use super::*;
use windows::{
    Win32::{
        Foundation::{LPARAM, RECT},
        Graphics::Gdi::*,
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::{
                EDD_GET_DEVICE_INTERFACE_NAME, GetForegroundWindow, GetSystemMetrics, SM_CXSCREEN,
                SM_CYSCREEN,
            },
        },
    },
    core::{BOOL, PCWSTR},
};

#[derive(Clone, Copy)]
pub(in crate::ui) struct Geometry {
    pub pixels: Rect,
    pub scale: f32,
}

impl Geometry {
    pub(in crate::ui) fn foreground() -> Option<Self> {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: these calls read the foreground HWND and write only to info.
        let handle = unsafe {
            let handle = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
            if !GetMonitorInfoW(handle, &mut info).as_bool() {
                return None;
            }
            handle
        };
        Self::from_monitor(handle, info.rcMonitor)
    }

    fn from_monitor(handle: HMONITOR, rect: RECT) -> Option<Self> {
        let pixels = Rect::from_min_max(
            pos2(rect.left as f32, rect.top as f32),
            pos2(rect.right as f32, rect.bottom as f32),
        );
        if !pixels.is_positive() {
            return None;
        }
        let (mut x, mut y) = (0, 0);
        // SAFETY: the DPI query writes only to the two local output values.
        let dpi = unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
        Some(Self {
            pixels,
            scale: if dpi.is_ok() && x > 0 {
                x as f32 / 96.
            } else {
                1.
            },
        })
    }
}

struct Screen {
    key: String,
    label: String,
    geometry: Geometry,
}

#[derive(Default)]
pub(super) struct Screens {
    attached: Vec<Screen>,
    next: Option<Instant>,
}

impl Screens {
    pub(super) fn refresh(&mut self) {
        if cfg!(test)
            || cfg!(feature = "ui-smoke-test")
            || self.next.is_some_and(|t| Instant::now() < t)
        {
            return;
        }
        let mut attached = Vec::<Screen>::new();
        // SAFETY: the callback runs synchronously and has sole access to the
        // local vector. No DC is supplied or read.
        unsafe {
            let _ = EnumDisplayMonitors(
                None,
                None,
                Some(collect),
                LPARAM((&raw mut attached) as isize),
            );
        }
        attached.sort_by(|a, b| a.label.cmp(&b.label));
        self.attached = attached;
        self.next = Some(Instant::now() + Duration::from_secs(2));
    }

    fn find(&self, key: &str) -> Option<&Screen> {
        self.attached.iter().find(|s| s.key == key)
    }

    /// The primary display counts as the game's own, also when the game is on
    /// another one. Any other display must be the one with the game.
    pub(super) fn covers_game(
        &self,
        choice: Option<&str>,
        game: impl FnOnce() -> Option<Rect>,
    ) -> bool {
        choice.and_then(|key| self.find(key)).is_none_or(|screen| {
            let pixels = screen.geometry.pixels;
            pixels.min == Pos2::ZERO || game() == Some(pixels)
        })
    }

    pub(super) fn geometry(&self, choice: Option<&str>) -> Geometry {
        if let Some(screen) = choice.and_then(|key| self.find(key)).or_else(|| {
            self.attached
                .iter()
                .find(|s| s.geometry.pixels.min == Pos2::ZERO)
        }) {
            return screen.geometry;
        }
        let size = if cfg!(test) || cfg!(feature = "ui-smoke-test") {
            vec2(1920., 1080.)
        } else {
            // SAFETY: primary pixel dimensions during transient topology changes.
            unsafe {
                vec2(
                    GetSystemMetrics(SM_CXSCREEN) as f32,
                    GetSystemMetrics(SM_CYSCREEN) as f32,
                )
            }
        };
        Geometry {
            pixels: Rect::from_min_size(Pos2::ZERO, size),
            scale: 1.,
        }
    }

    pub(super) fn picker(&self, ui: &mut Ui, choice: &mut Option<String>) {
        let selected = match choice.as_deref() {
            None => "Primary display",
            Some(key) => self
                .find(key)
                .map_or("Disconnected · using primary", |s| s.label.as_str()),
        };
        ui.horizontal(|ui| {
            ui.label("HUD display");
            ComboBox::from_id_salt("performance-display")
                .width(ui.available_width().min(235.))
                .truncate()
                .selected_text(selected)
                .show_ui(ui, |ui| {
                    ui.selectable_value(choice, None, "Primary display");
                    for screen in &self.attached {
                        if screen.geometry.pixels.min != Pos2::ZERO
                            || choice.as_ref() == Some(&screen.key)
                        {
                            ui.selectable_value(choice, Some(screen.key.clone()), &screen.label);
                        }
                    }
                });
        });
        if choice
            .as_deref()
            .is_some_and(|key| self.find(key).is_none())
        {
            ui.label(note(
                "Using the primary display until the selected display reconnects.",
            ));
        }
    }
}

fn text(value: &[u16]) -> String {
    String::from_utf16_lossy(value.split(|&c| c == 0).next().unwrap_or_default())
}

unsafe extern "system" fn collect(handle: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let mut panel = DISPLAY_DEVICEW {
        cb: size_of::<DISPLAY_DEVICEW>() as u32,
        ..Default::default()
    };
    // SAFETY: all output slots and cb sizes describe live local storage.
    // The system supplies a NUL-terminated GDI source name.
    unsafe {
        if !GetMonitorInfoW(handle, (&raw mut info).cast()).as_bool() {
            return BOOL(1);
        }
        let _ = EnumDisplayDevicesW(
            PCWSTR(info.szDevice.as_ptr()),
            0,
            &mut panel,
            EDD_GET_DEVICE_INTERFACE_NAME,
        );
    }
    let Some(geometry) = Geometry::from_monitor(handle, info.monitorInfo.rcMonitor) else {
        return BOOL(1);
    };
    let pixels = geometry.pixels;
    let source = text(&info.szDevice);
    let number = source.trim_start_matches(r"\\.\DISPLAY");
    let label = format!(
        "Display {number} · {} × {}",
        pixels.width(),
        pixels.height()
    );
    // Follow a physical output across Windows display-number changes. Virtual
    // monitors may expose only a GDI name.
    let key = text(&panel.DeviceID);
    let screen = Screen {
        key: if key.is_empty() { source } else { key },
        label,
        geometry,
    };
    // SAFETY: refresh supplied this vector for this enumeration only.
    unsafe { (&mut *(data.0 as *mut Vec<Screen>)).push(screen) };
    BOOL(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(key: &str, origin: Pos2, scale: f32) -> Screen {
        Screen {
            key: key.into(),
            label: format!("Display {key} · 2560 × 1440"),
            geometry: Geometry {
                pixels: Rect::from_min_size(origin, vec2(2560., 1440.)),
                scale,
            },
        }
    }

    #[test]
    fn the_hud_moves_into_a_game_on_the_same_display() {
        let screens = Screens {
            attached: vec![
                screen("1", Pos2::ZERO, 1.),
                screen("2", pos2(2560., 0.), 1.),
            ],
            next: None,
        };
        let [first, second] = [0, 1].map(|i| Some(screens.attached[i].geometry.pixels));
        for choice in [None, Some("1"), Some("missing")] {
            assert!(screens.covers_game(choice, || second));
        }
        assert!(screens.covers_game(Some("2"), || second));
        assert!(!screens.covers_game(Some("2"), || first));
        assert!(!screens.covers_game(Some("2"), || None));
    }

    #[test]
    fn a_hud_switched_on_from_a_game_starts_on_its_own_display() {
        let mut state = State::default();
        // No real monitor has this place and size, so the game is never on it.
        state.screens.attached = vec![screen("2", pos2(99_999., 0.), 1.)];
        state.hud.display = Some("2".into());
        for (desktop, in_game_hud) in [(true, false), (false, true)] {
            state.overlay = false;
            state.place_hud(desktop, true);
            state.toggle_overlay();
            let mut frame = crate::game_overlay::Frame::default();
            state.write_game_stats(42, &mut frame);
            assert_eq!(frame.flags & crate::game_overlay::HUD != 0, in_game_hud);
        }
    }

    #[test]
    fn mixed_dpi_moves_use_the_hud_scale_and_restore_after_reconnect() {
        let ctx = Context::default();
        let id = ViewportId::from_hash_of("vectorpanel-performance-overlay");
        let origin = |state: &mut State, native: f32| {
            let mut input = RawInput::default();
            input
                .viewports
                .entry(id)
                .or_default()
                .native_pixels_per_point = Some(native);
            let output = ctx.run(input, |ctx| state.viewport(ctx, false));
            let view = &output.viewport_output[&id].builder;
            assert_eq!(view.mouse_passthrough, Some(true));
            assert_eq!(view.active, Some(false));
            (view.position.unwrap() * native).round()
        };
        let mut state = State {
            overlay: true,
            boards: vec![Sample {
                gpu_percent: Some(30),
                ..Default::default()
            }],
            last: Some(Instant::now()),
            ..Default::default()
        };
        state.screens.attached = vec![
            screen("1", Pos2::ZERO, 1.25),
            screen("2", pos2(-2560., -360.), 1.5),
        ];
        assert_eq!(origin(&mut state, 1.25), pos2(23., 23.));
        assert!(state.overlay_menu_margins(Pos2::ZERO).0 > 18.);
        state.hud.display = Some("2".into());
        for current in [1.25, 1.5, 2.] {
            assert_eq!(origin(&mut state, current), pos2(-2533., -333.));
        }
        assert_eq!(state.overlay_menu_margins(Pos2::ZERO), (18., 18.));
        assert!(state.overlay_menu_margins(pos2(-2560., -360.)).0 > 18.);
        let mut detached = state.screens.attached.pop().unwrap();
        assert_eq!(origin(&mut state, 1.5), pos2(23., 23.));
        assert!(state.overlay_menu_margins(Pos2::ZERO).0 > 18.);
        assert_eq!(state.hud.display.as_deref(), Some("2"));
        detached.label = "Display 3".into();
        state.screens.attached.push(detached);
        assert_eq!(origin(&mut state, 1.25), pos2(-2533., -333.));
        assert_eq!(state.overlay_menu_margins(Pos2::ZERO), (18., 18.));
    }
}
