use super::{App, theme::*};
use crate::video::{Change, HdrDisplay, Snapshot};
use crate::widgets::*;
use std::{
    sync::{Arc, OnceLock},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

type ReadTask = Arc<OnceLock<Result<Snapshot, String>>>;

#[derive(Default)]
pub(super) struct Panel {
    snapshot: Option<Snapshot>,
    reading: Option<ReadTask>,
    next: Option<Instant>,
    pending: Option<Change>,
    applying: Option<JoinHandle<Result<Snapshot, String>>>,
    message: Option<(String, Tone)>,
}

impl App {
    pub(super) fn video_page(&mut self, ui: &mut Ui) {
        // The page stays selected while the window is in the tray or minimised.
        let visible =
            !self.background.hidden && !ui.ctx().input(|i| i.viewport().minimized.unwrap_or(false));
        self.video.show(ui, visible);
    }
}

fn quality(level: u32) -> &'static str {
    match level {
        0 => "Off",
        1 => "Quality 1",
        2 => "Quality 2",
        3 => "Quality 3",
        4 => "Quality 4",
        5 => "Auto",
        _ => "Unavailable",
    }
}

fn activity(ui: &mut Ui, state: Option<u32>, show_level: bool) {
    match state {
        None => badge(ui, "Activity unknown", Tone::Muted),
        Some(0) => badge(ui, "Inactive", Tone::Muted),
        Some(level) if show_level => badge(ui, &format!("Active · Quality {level}"), Tone::Success),
        Some(_) => badge(ui, "Active", Tone::Success),
    }
}

impl Panel {
    pub(super) fn confirming(&self) -> bool {
        self.pending.is_some()
    }

    fn due(&self) -> bool {
        self.next
            .is_none_or(|due| self.snapshot.is_some() && Instant::now() >= due)
    }

    /// Driver calls can take a while, so a confirmed change also runs on a
    /// thread. `pending` stays set until it ends.
    fn apply(
        &mut self,
        ctx: &Context,
        run: impl FnOnce() -> Result<Snapshot, String> + Send + 'static,
    ) {
        let ctx = ctx.clone();
        match thread::Builder::new()
            .name("video-apply".into())
            .spawn(move || {
                let result = run();
                ctx.request_repaint();
                result
            }) {
            Ok(task) => self.applying = Some(task),
            Err(e) => self.applied(Err(format!("Could not apply the video setting. {e}"))),
        }
    }

    fn poll_apply(&mut self, ctx: &Context) {
        if let Some(task) = self.applying.take_if(|task| task.is_finished()) {
            self.applied(task.join().unwrap_or_else(|_| {
                Err("The video change ended unexpectedly. Check its current value.".into())
            }));
            ctx.request_repaint();
        } else if self.applying.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn applied(&mut self, result: Result<Snapshot, String>) {
        self.message = Some(match result {
            Ok(after) => {
                self.snapshot = Some(after);
                ("NVIDIA confirmed the video setting.".into(), Tone::Success)
            }
            Err(e) => (e, Tone::Error),
        });
        self.pending = None;
        self.next = None;
    }

    // Read off the UI thread only while the page is visible. No timer can
    // apply a change, and driver handles never enter GPUI's data store.
    fn refresh(&mut self, ui: &Ui, visible: bool) {
        if let Some(reading) = &self.reading {
            if let Some(result) = reading.get() {
                match result {
                    Ok(state) => self.snapshot = Some(state.clone()),
                    Err(reason) => {
                        self.snapshot = None;
                        self.message = Some((reason.clone(), Tone::Warning));
                    }
                }
                self.next = Some(Instant::now() + Duration::from_secs(2));
                self.reading = None;
            }
        } else if visible && self.due() {
            let result = Arc::new(OnceLock::new());
            self.reading = Some(result.clone());
            let ctx = ui.ctx().clone();
            if let Err(e) = thread::Builder::new()
                .name("video-status".into())
                .spawn(move || {
                    let _ = result.set(Snapshot::read().map_err(|e| format!("{e:#}")));
                    ctx.request_repaint();
                })
            {
                self.reading = None;
                self.snapshot = None;
                self.next = Some(Instant::now());
                self.message = Some((format!("Could not check RTX Video. {e}"), Tone::Error));
            }
        }
        if visible
            && self.reading.is_none()
            && self.snapshot.is_some()
            && let Some(due) = self.next
        {
            ui.ctx()
                .request_repaint_after(due.saturating_duration_since(Instant::now()));
        }
    }

    fn show(&mut self, ui: &mut Ui, visible: bool) {
        self.poll_apply(ui.ctx());
        title(
            ui,
            "RTX Video",
            "Global settings for compatible browsers and video players.",
            |ui| {
                if ui
                    .add_enabled_ui(self.reading.is_none() && self.pending.is_none(), |ui| {
                        regular(ui, "Refresh")
                    })
                    .inner
                    .clicked()
                {
                    self.message = None;
                    self.next = None;
                }
                if let Some(state) = &self.snapshot {
                    ui.label(note(state.gpu()));
                }
            },
        );
        if self.pending.is_none() {
            self.refresh(ui, visible);
        } else if self
            .reading
            .as_ref()
            .is_some_and(|read| read.get().is_some())
        {
            // Keep the exact snapshot the user reviewed. Apply rechecks it
            // against the driver. Never replace it with a racing poll.
            self.reading = None;
        }
        scroll(ui, "rtx-video-settings", |ui| {
            if let Some(state) = &self.snapshot {
                card(ui).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(heading("RTX Video Super Resolution", 17.));
                        right(ui, |ui| activity(ui, state.vsr_activity, true));
                    });
                    ui.label(note("Sharpens video and reduces compression artefacts. Higher quality uses more GPU power."));
                    ui.add_space(8.);
                    rule(ui);
                    ui.add_space(6.);
                    if let Some(q) = state.quality {
                        ui.horizontal(|ui| {
                            ui.label(heading("Upscaling quality", 15.));
                            right(ui, |ui| {
                                ComboBox::from_id_salt("video-quality")
                                    .width(180.)
                                    .selected_text(quality(q.value))
                                    .show_ui(ui, |ui| {
                                        for level in [0, 5, 1, 2, 3, 4] {
                                            if level > q.max || level == 0 && !state.can_disable_vsr {
                                                continue;
                                            }
                                            if ui.selectable_label(q.value == level, quality(level)).clicked() && level != q.value {
                                                self.pending = Some(Change::Quality(level));
                                            }
                                        }
                                    });
                            });
                        });
                        if !state.can_disable_vsr {
                            ui.label(note("Use NVIDIA Control Panel to switch Super Resolution off on this driver."));
                        }
                    } else {
                        ui.label(note("This driver did not report a usable quality range."));
                    }
                });
                ui.add_space(8.);
                card(ui).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(heading("RTX Video HDR", 17.));
                        right(ui, |ui| activity(ui, state.hdr_activity, false));
                    });
                    ui.label(note("Converts standard dynamic range video to HDR on an HDR10 display."));
                    ui.add_space(8.);
                    rule(ui);
                    ui.add_space(6.);
                    ui.horizontal(|ui| {
                        ui.label(heading("Video HDR", 15.));
                        right(ui, |ui| {
                            if let Some(mut on) = state.hdr {
                                let label = if on { "On" } else { "Off" };
                                ui.add_enabled_ui(on || state.display == HdrDisplay::Ready, |ui| {
                                    if toggle(ui, &mut on, label).changed() {
                                        self.pending = Some(Change::Hdr(on));
                                    }
                                });
                            } else {
                                ui.label(note("Unavailable on this driver"));
                            }
                        });
                    });
                    ui.label(note(match state.display {
                        HdrDisplay::Ready => "Windows HDR is on.",
                        HdrDisplay::Off => "Turn on HDR in Windows display settings, then refresh.",
                        HdrDisplay::Missing => "Connect an HDR10 display to the RTX GPU to enable this feature.",
                        HdrDisplay::Unknown => "Cannot verify Windows HDR on an RTX display. Enabling Video HDR is unavailable.",
                    }));
                });
                ui.add_space(8.);
                ui.label(note("Activity shows what NVIDIA is processing now. An enabled feature can be inactive during playback."));
            } else if self.reading.is_some() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(note("Checking NVIDIA video settings…"));
                });
            }
            if let Some((message, tone)) = &self.message {
                status(ui, message, *tone);
            }
        });
        if let (Some(change), Some(before)) = (self.pending, self.snapshot.clone()) {
            let busy = self.applying.is_some();
            let mut apply = false;
            let mut cancel = false;
            let closed = modal(ui.ctx(), "apply-video", |ui| {
                ui.label(heading("Apply video setting?", 22.));
                ui.label(match change {
                    Change::Quality(level) => format!("Super Resolution  ·  {}", quality(level)),
                    Change::Hdr(true) => "RTX Video HDR  ·  On".into(),
                    Change::Hdr(false) => "RTX Video HDR  ·  Off".into(),
                });
                ui.label(note("This changes playback across supported apps using a private NVIDIA driver interface."));
                ui.add_space(10.);
                ui.horizontal(|ui| {
                    right(ui, |ui| {
                        apply = ui
                            .add_enabled_ui(self.reading.is_none() && !busy, |ui| {
                                primary(ui, if busy { "Applying…" } else { "Apply" })
                            })
                            .inner
                            .clicked();
                        cancel = ui
                            .add_enabled_ui(!busy, |ui| regular(ui, "Cancel"))
                            .inner
                            .clicked();
                    })
                });
            });
            if busy {
                return;
            }
            if apply && !closed && !cancel {
                self.apply(ui.ctx(), move || {
                    before.apply(change).map_err(|e| format!("{e:#}"))
                });
                ui.ctx().request_repaint();
            } else if cancel || closed {
                self.pending = None;
                self.next = None;
                ui.ctx().request_repaint();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_stays_pending_until_its_thread_ends() {
        let ctx = Context::default();
        let mut panel = Panel {
            pending: Some(Change::Hdr(true)),
            next: Some(Instant::now()),
            ..Default::default()
        };
        let (release, wait) = std::sync::mpsc::channel::<()>();
        panel.apply(&ctx, move || {
            let _ = wait.recv();
            Err("Rejected".into())
        });
        panel.poll_apply(&ctx);
        assert!(panel.confirming() && panel.message.is_none());
        release.send(()).unwrap();
        while panel.applying.is_some() {
            thread::sleep(Duration::from_millis(1));
            panel.poll_apply(&ctx);
        }
        assert!(!panel.confirming() && panel.due());
        assert_eq!(panel.message.unwrap().0, "Rejected");
    }

    #[test]
    fn nothing_is_read_while_the_window_is_hidden() {
        let ctx = Context::default();
        let mut panel = Panel::default();
        ctx.run(RawInput::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| panel.refresh(ui, false));
        });
        assert!(panel.due() && panel.reading.is_none());
    }
}
