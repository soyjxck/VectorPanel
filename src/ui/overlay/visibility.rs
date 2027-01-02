use super::*;
use windows_sys::Win32::{
    Foundation::HWND, System::Threading::GetCurrentThreadId, UI::WindowsAndMessaging::*,
};

#[derive(Default)]
pub(super) struct State {
    applied: bool,
    failed: bool,
    next: Option<Instant>,
}

impl super::State {
    pub(in crate::ui) fn capture_preferences(
        &self,
        ui: &mut Ui,
        options: &mut crate::preferences::Options,
    ) -> bool {
        let notices = toggle(
            ui,
            &mut options.capture_notifications,
            "Show capture notifications",
        )
        .changed();
        let hidden = toggle(
            ui,
            &mut options.hide_overlay_in_captures,
            "Hide overlay from screen captures",
        )
        .changed();
        if self.visibility.failed {
            status(
                ui,
                "Windows couldn’t update overlay visibility. Check a short test capture.",
                Tone::Warning,
            );
        } else if options.hide_overlay_in_captures {
            ui.label(note("Applies to the desktop menu, HUD, timer and notices on supported capture paths. Some recorders may still include them. Windows notifications aren’t hidden."));
        }
        hidden || notices
    }

    pub(super) fn show_notice(
        &self,
        ctx: &Context,
        message: &'static str,
        primary: Geometry,
        hide: bool,
    ) {
        let id = ViewportId::from_hash_of("vectorpanel-capture-notice");
        let scale = primary.scale * ctx.zoom_factor();
        let origin = (primary.pixels.center_bottom() + vec2(-194., -110.) * scale)
            .max(primary.pixels.min)
            .round();
        let builder = ViewportBuilder::default()
            .with_title("VectorPanel capture notice")
            .with_position(window_position(ctx, id, origin, primary))
            .with_capture_excluded(hide)
            .with_inner_size([388., 54.])
            .with_taskbar(false)
            .with_mouse_passthrough(true)
            .with_always_on_top()
            .with_active(false);
        ctx.show_viewport_immediate(id, builder, |ctx, _| {
            let c = colors(ctx.theme() == Theme::Dark);
            CentralPanel::default()
                .frame(
                    Frame::NONE
                        .fill(c.surface)
                        .inner_margin(Margin::symmetric(16, 6)),
                )
                .show(ctx, |ui| {
                    let rect = ui.max_rect();
                    ui.painter().vline(
                        rect.left() - 13.,
                        rect.y_range(),
                        Stroke::new(4_f32, c.green),
                    );
                    ui.centered_and_justified(|ui| ui.label(heading(message, 15.)));
                });
        });
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    pub(in crate::ui) fn sync_capture_visibility(&mut self, hide: bool) {
        let state = &mut self.visibility;
        if !hide && !state.applied && !state.failed {
            return;
        }
        if state.failed && hide == state.applied && state.next.is_some_and(|at| at > Instant::now())
        {
            return;
        }
        state.applied = hide;
        state.failed = false;
        // SAFETY: synchronous enumeration only of our own UI thread's windows.
        unsafe {
            if EnumThreadWindows(
                GetCurrentThreadId(),
                Some(set_affinity),
                (state as *mut State) as isize,
            ) == 0
            {
                state.failed = true;
            }
        }
        state.next = Some(Instant::now() + Duration::from_secs(1));
    }
}

unsafe extern "system" fn set_affinity(hwnd: HWND, context: isize) -> i32 {
    // SAFETY: Win32 enumerates this thread's top-level windows. The caller
    // keeps State and the fixed title buffer alive for the entire callback.
    unsafe {
        let mut buffer = [0u16; 64];
        let n = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
        if n <= 0 {
            return 1;
        }
        let name = &buffer[..n as usize];
        if ![
            TITLE,
            "VectorPanel performance overlay",
            "VectorPanel capture notice",
            "VectorPanel capture timer",
        ]
        .iter()
        .any(|s| name.iter().copied().eq(s.encode_utf16()))
        {
            return 1;
        }
        let state = &mut *(context as *mut State);
        let desired = if state.applied {
            WDA_EXCLUDEFROMCAPTURE
        } else {
            WDA_NONE
        };
        let mut current = 0;
        if (GetWindowDisplayAffinity(hwnd, &mut current) == 0 || current != desired)
            && SetWindowDisplayAffinity(hwnd, desired) == 0
        {
            state.failed = true;
        }
    }
    1
}
