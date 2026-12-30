//! Read access and each protected write are separate, explicit requests.
//! The editor holds only a snapshot. It never retains an elevated handle.
use super::theme::*;
use crate::{
    display::Lease,
    scaling::{self, Backup, DlFactors, Factor, State},
    supersampling::Output,
};
use anyhow::{Context as _, Result};
use eframe::egui::*;
use std::{thread, time::Duration};

#[derive(Default)]
enum Access {
    #[default]
    Unchecked,
    NeedsAdmin,
    Readable,
    Unavailable,
}

#[derive(Clone, Copy)]
enum Operation {
    Read,
    Apply,
}

#[derive(Default)]
enum Activity {
    #[default]
    Idle,
    Review {
        consent: bool,
    },
    Pending {
        operation: Operation,
        task: thread::JoinHandle<Result<State>>,
    },
}

impl Activity {
    fn begin_review(&mut self) {
        if matches!(self, Self::Idle) {
            *self = Self::Review { consent: false };
        }
    }
}

#[derive(Default)]
pub struct Panel {
    access: Access,
    current: Option<State>,
    draft: Option<State>,
    backups: Vec<Backup>,
    activity: Activity,
    notice: Option<(String, Tone)>,
    #[cfg(feature = "ui-smoke-test")]
    demo: bool,
}

fn factors(list: &[Factor]) -> String {
    if list.is_empty() {
        return "Off".into();
    }
    list.iter()
        .map(|f| {
            format!(
                "{:.2}× {}",
                f.multiplier,
                if f.dl { "DLDSR" } else { "DSR" }
            )
        })
        .collect::<Vec<_>>()
        .join("   ·   ")
}
fn summary(s: &State) -> String {
    format!(
        "{}   ·   {}% smoothness",
        factors(&s.factors()),
        s.smoothness()
    )
}
impl Panel {
    fn load(&mut self, out: &Output) {
        let result = out
            .edid
            .as_deref()
            .context("This monitor could not be matched to a unique NVIDIA scaling configuration.")
            .and_then(scaling::read);
        match result {
            Ok(state) => {
                self.access = Access::Readable;
                self.set_snapshot(state);
            }
            Err(error) if access_denied(&error) => self.access = Access::NeedsAdmin,
            Err(error) => {
                self.access = Access::Unavailable;
                self.notice = Some((format!("{error:#}"), Tone::Warning));
            }
        }
    }

    fn set_snapshot(&mut self, state: State) {
        self.backups = scaling::backups(&state).unwrap_or_else(|e| {
            self.notice = Some((
                format!("Could not list local backups. {e:#}"),
                Tone::Warning,
            ));
            vec![]
        });
        self.current = Some(state.clone());
        self.draft = Some(state);
    }

    #[cfg(feature = "ui-smoke-test")]
    pub fn smoke_name(&self) -> &'static str {
        if self.reviewing() {
            "ScalingReview"
        } else if self.demo {
            "ScalingReady"
        } else {
            "Factors"
        }
    }

    #[cfg(feature = "ui-smoke-test")]
    pub fn next_smoke_panel(&mut self) -> bool {
        // The first frame is the real permission state. The other two exercise
        // the editor and its confirmation screen with synthetic data only.
        if self.reviewing() {
            self.activity = Activity::Idle;
            return false;
        }
        let sample = scaling::demo_state();
        if self.demo {
            self.draft = Some(
                sample
                    .with_dl_factors(DlFactors {
                        x178: true,
                        x225: true,
                    })
                    .unwrap(),
            );
            self.activity.begin_review();
        } else {
            *self = Self {
                demo: true,
                access: Access::NeedsAdmin,
                current: Some(sample.clone()),
                draft: Some(sample),
                notice: Some(("Sample settings for the UI test.".into(), Tone::Success)),
                ..Default::default()
            };
        }
        true
    }

    pub fn reviewing(&self) -> bool {
        !matches!(self.activity, Activity::Idle)
    }

    pub fn pending(&self) -> bool {
        matches!(self.activity, Activity::Pending { .. })
    }

    fn start(
        &mut self,
        ctx: &Context,
        operation: Operation,
        run: impl FnOnce() -> Result<State> + Send + 'static,
    ) {
        if self.reviewing() || cfg!(feature = "ui-smoke-test") {
            return;
        }
        self.notice = None;
        match thread::Builder::new()
            .name("scaling-request".into())
            .spawn(run)
        {
            Ok(task) => self.activity = Activity::Pending { operation, task },
            Err(e) => {
                self.notice = Some((format!("Could not start the request. {e}"), Tone::Error))
            }
        }
        ctx.request_repaint();
    }

    fn show_access(&mut self, ui: &mut Ui, out: &Output) {
        card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if matches!(self.access, Access::NeedsAdmin)
                && let Some(id) = &out.edid
            {
                ui.horizontal(|ui| {
                    ui.label(heading("Protected driver settings", 17.));
                    badge(ui, "Optional", Tone::Info);
                });
                ui.label(note(
                    "Approve the Windows administrator prompt to read DSR factors and \
                     smoothness once. You can save a local backup of this snapshot. \
                     Changing settings requires separate approval.",
                ));
                ui.add_space(6.);
                ui.horizontal(|ui| {
                    if primary(ui, "Read as administrator").clicked() {
                        let id = id.clone();
                        self.start(ui.ctx(), Operation::Read, move || scaling::read_once(&id));
                    }
                    if flat(ui, "Retry standard access").clicked() {
                        *self = Self::default();
                    }
                });
                ui.add_space(6.);
                rule(ui);
                ui.label(note(
                    "Existing resolutions, presets and game rules work without administrator access.",
                ));
            } else if matches!(self.access, Access::Readable) {
                ui.label(heading("Snapshot cleared", 17.));
                if regular(ui, "Read settings").clicked() {
                    *self = Self::default();
                }
            } else {
                ui.label(heading("Factor controls unavailable", 17.));
                ui.label(note(
                    "You can still use existing resolutions, save presets and switch \
                     automatically when games start.",
                ));
                if regular(ui, "Try again").clicked() {
                    *self = Self::default();
                }
            }
            ui.label(note(
                "On compatible GeForce RTX displays, you can select 1.78× and 2.25× \
                 after reading an existing DLDSR or empty scaling table.",
            ));
        });
    }

    pub fn show(&mut self, ui: &mut Ui, out: &Output) {
        if matches!(self.access, Access::Unchecked) {
            self.load(out);
        }
        if let Some((msg, c)) = &self.notice {
            status(ui, msg, *c);
        }
        let (Some(current), Some(draft)) = (&self.current, &self.draft) else {
            self.show_access(ui, out);
            return;
        };
        let mut next = draft.clone();
        let mut capture = false;
        let mut clear = false;
        let mut stage = None;
        card(ui).inner_margin(16).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(heading("NVIDIA scaling", 17.));
                badge(ui, "Experimental", Tone::Warning);
                right(ui, |ui| {
                    capture = regular(ui, "Back up driver settings").clicked();
                    clear = flat(ui, "Clear snapshot")
                        .on_hover_text("Forget the snapshot and edits. Keep saved backups.")
                        .clicked();
                });
            });
            ui.label(heading(format!("Snapshot   ·   {}", summary(current)), 14.).color(palette(ui).dim));
            ui.label(note(
                "These settings affect the whole display. VectorPanel backs up your \
                    current configuration before each write.",
            ));
            if draft.legacy() {
                let enabled = draft.factors();
                let mut values = vec![];
                let mut changed = false;
                ui.horizontal_wrapped(|ui| {
                    for &v in scaling::CLASSIC {
                        let mut on = enabled.iter().any(|f| f.multiplier == v);
                        changed |= toggle(ui, &mut on, &format!("{v:.2}×")).changed();
                        if on {
                            values.push(v);
                        }
                    }
                });
                if changed {
                    stage = Some(draft.with_classic(&values));
                }
            } else if !scaling::offers_dl(out, current) {
                ui.label(note("Direct DLDSR controls require a GeForce RTX display connection and driver 511.23 or later."));
            } else if let Some(mut dl) = draft.dl_factors() && current.dl_factors().is_some() {
                if dl_controls(ui, out, &mut dl) {
                    stage = Some(draft.with_dl_factors(dl));
                }
            } else {
                ui.label(note(
                    "This table contains classic DSR factors or an unfamiliar layout. \
                     To switch factors, restore a matching backup below.",
                ));
            }
            let mut smooth = draft.smoothness();
            if slider(ui, "Smoothness", &mut smooth, 0..=100, "%") {
                stage = Some(draft.with_smoothness(smooth));
            }
            if let Some(result) = stage.take() {
                match result {
                    Ok(value) => next = value,
                    Err(e) => self.notice = Some((format!("{e:#}"), Tone::Error)),
                }
            }
            if &next != current {
                ui.label(heading(format!("Proposed   ·   {}", summary(&next)), 14.));
                ui.horizontal(|ui| {
                    if flat(ui, "Discard").clicked() {
                        next = current.clone();
                    }
                    right(ui, |ui| {
                        if primary(ui, "Review changes").clicked() {
                            self.activity.begin_review();
                        }
                    });
                });
            }
        });
        ui.add_space(8.);
        ui.label(heading("Matching driver backups", 16.));
        if self.backups.is_empty() {
            ui.label(note("No captures for this monitor and driver yet."));
        }
        for (i, b) in self.backups.iter().enumerate() {
            ui.push_id(i, |ui| {
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width() - 130., 45.),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.label(heading(
                                format!(
                                    "{}   ·   {}",
                                    b.stamp,
                                    if b.automatic { "Automatic" } else { "Manual" }
                                ),
                                14.,
                            ));
                            ui.label(note(summary(&b.state)));
                        },
                    );
                    right(ui, |ui| {
                        if ui
                            .add_enabled_ui(&b.state != current, |ui| regular(ui, "Review restore"))
                            .inner
                            .clicked()
                        {
                            next = b.state.clone();
                            self.activity.begin_review();
                        }
                    });
                });
                rule(ui);
            });
        }
        if clear {
            self.current = None;
            self.draft = None;
            self.backups.clear();
            self.notice = None;
            self.activity = Activity::Idle;
            return;
        }
        self.draft = Some(next);
        if capture && !cfg!(feature = "ui-smoke-test") {
            match scaling::capture(current).and_then(|_| scaling::backups(current)) {
                Ok(list) => {
                    self.backups = list;
                    self.notice = Some(("Snapshot backed up and verified.".into(), Tone::Success));
                }
                Err(e) => self.notice = Some((format!("{e:#}"), Tone::Error)),
            }
        }
    }
    pub fn confirm(&mut self, ctx: &Context) {
        match std::mem::take(&mut self.activity) {
            Activity::Idle => {}
            Activity::Review { consent } => self.review(ctx, consent),
            Activity::Pending { operation, task } if task.is_finished() => {
                let result = task.join().unwrap_or_else(|_| {
                    Err(anyhow::anyhow!(
                        "The request ended unexpectedly. Refresh to check the settings."
                    ))
                });
                match result {
                    Ok(state) => {
                        let message = match operation {
                            Operation::Read => {
                                "Snapshot loaded. Each change needs separate approval."
                            }
                            Operation::Apply => {
                                "Settings saved and verified. Refresh modes. If unchanged, power the display off and on, then refresh again."
                            }
                        };
                        self.notice = Some((message.into(), Tone::Success));
                        self.set_snapshot(state);
                    }
                    Err(e) => self.notice = Some((format!("{e:#}"), Tone::Error)),
                }
                ctx.request_repaint();
            }
            pending @ Activity::Pending { operation, .. } => {
                self.activity = pending;
                ctx.request_repaint_after(Duration::from_millis(100));
                // Dismissal in egui cannot cancel an outstanding Windows request.
                modal(ctx, "scaling-request", |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(heading(
                            match operation {
                                Operation::Read => "Reading driver settings…",
                                Operation::Apply => "Applying driver settings…",
                            },
                            20.,
                        ));
                    });
                    ui.label(note(match operation {
                        Operation::Read => "Approve or cancel the administrator prompt in Windows.",
                        Operation::Apply => {
                            "Check for the Windows permission prompt and the final \
                             confirmation from VectorPanel. You can cancel either prompt."
                        }
                    }));
                });
            }
        }
    }

    fn review(&mut self, ctx: &Context, mut consent: bool) {
        let (Some(before), Some(after)) = (&self.current, &self.draft) else {
            return;
        };
        let mut apply = false;
        let mut cancel = false;
        let dismissed = modal(ctx, "review-scaling", |ui| {
            ui.label(heading("Change NVIDIA scaling?", 22.));
            ui.label(note(format!("Current    {}", summary(before))));
            ui.label(heading(format!("Proposed    {}", summary(after)), 15.));
            status(
                ui,
                "Experimental. Return to native resolution first. VectorPanel will \
                 back up the current settings before writing. You may need to power \
                 the display off and on or restart Windows.",
                Tone::Warning,
            );
            ui.label(note(
                "After the Windows administrator prompt, the helper will ask for final \
                 confirmation. A temporary Windows service runs as SYSTEM for this DSR \
                 change only. You must approve each change separately.",
            ));
            ui.add_space(4.);
            ui.scope(|ui| {
                let border = palette(ui).dim;
                let widgets = &mut ui.visuals_mut().widgets;
                for state in [
                    &mut widgets.inactive,
                    &mut widgets.hovered,
                    &mut widgets.active,
                ] {
                    state.corner_radius = 4.into();
                    state.bg_stroke = Stroke::new(1_f32, border);
                }
                ui.checkbox(&mut consent, "Allow one SYSTEM operation for this change");
            });
            ui.add_space(4.);
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    apply = ui
                        .add_enabled_ui(consent, |ui| primary(ui, "Back up and apply"))
                        .inner
                        .clicked();
                    cancel = regular(ui, "Cancel").clicked();
                })
            });
        });
        if dismissed || cancel {
            return;
        }
        if apply && consent {
            let before = before.clone();
            let after = after.clone();
            self.start(ctx, Operation::Apply, move || {
                let _lease = Lease::acquire()?;
                scaling::apply(&before, &after)?;
                Ok(after)
            });
        } else {
            self.activity = Activity::Review { consent };
        }
    }
}

// The factor is an area ratio. The dimensions below are estimates until
// the restarted driver actually advertises a corresponding Windows mode.
fn dl_controls(ui: &mut Ui, out: &Output, dl: &mut DlFactors) -> bool {
    ui.add_space(6.);
    rule(ui);
    ui.add_space(5.);
    ui.horizontal(|ui| {
        ui.label(heading("DLDSR factors", 15.));
        right(ui, |ui| {
            ui.label(note("Windows display modes"));
        });
    });
    let mut changed = false;
    let factors = [
        ("1.78×", &mut dl.x178, 4u64, 3u64),
        ("2.25×", &mut dl.x225, 3, 2),
    ];
    ui.columns(2, |columns| {
        for (column, (text, selection, n, d)) in columns.iter_mut().zip(factors) {
            let scaled = |side: u32| (u64::from(side) * n + d / 2) / d;
            let (width, height) = (scaled(out.native.0), scaled(out.native.1));
            let listed = out.modes.iter().find(|m| {
                u64::from(m.width).abs_diff(width) <= 2 && u64::from(m.height).abs_diff(height) <= 2
            });
            Frame::new()
                .fill(palette(column).tile)
                .corner_radius(18)
                .inner_margin(Margin::symmetric(13, 8))
                .show(column, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        changed |= toggle(ui, selection, text).changed();
                        let size = listed
                            .map_or_else(|| format!("≈ {width} × {height}"), |m| m.resolution());
                        ui.label(note(size).color(palette(ui).dim));
                        right(ui, |ui| {
                            if listed.is_some() {
                                badge(ui, "Listed", Tone::Success);
                            } else {
                                ui.label(note("Not listed"));
                            }
                        });
                    });
                });
        }
    });
    ui.add_space(4.);
    rule(ui);
    ui.add_space(4.);
    changed
}

fn access_denied(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<windows::core::Error>()
        .is_some_and(|cause| {
            cause.code()
                == windows::core::HRESULT::from_win32(
                    windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED,
                )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_permission_denials_offer_admin_access() {
        let failure = |code| {
            let hr = windows::core::HRESULT::from_win32(code);
            anyhow::Error::from(windows::core::Error::from_hresult(hr)).context("Loading DSR")
        };
        use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND};
        assert!(access_denied(&failure(ERROR_ACCESS_DENIED)));
        assert!(!access_denied(&failure(ERROR_FILE_NOT_FOUND)));
        assert!(!access_denied(&anyhow::anyhow!("Unknown format")));
    }

    #[test]
    fn a_pending_read_cannot_be_replaced_with_an_apply_request() {
        let mut panel = Panel {
            activity: Activity::Pending {
                operation: Operation::Read,
                task: thread::spawn(|| anyhow::bail!("Cancelled test read")),
            },
            ..Default::default()
        };
        assert!(panel.pending() && panel.reviewing());
        panel.activity.begin_review();
        panel.start(&Context::default(), Operation::Apply, || {
            panic!("Started a second request")
        });
        let Activity::Pending {
            operation: Operation::Read,
            task,
        } = panel.activity
        else {
            panic!("The original operation was lost");
        };
        assert_eq!(
            task.join().unwrap().unwrap_err().to_string(),
            "Cancelled test read"
        );
    }

    #[cfg(feature = "ui-smoke-test")]
    #[test]
    fn each_review_begins_without_consent() {
        let mut panel = Panel::default();
        assert!(panel.next_smoke_panel());
        assert!(panel.next_smoke_panel());
        assert!(matches!(
            panel.activity,
            Activity::Review { consent: false }
        ));
        panel.activity = Activity::Review { consent: true };
        assert!(!panel.next_smoke_panel());
        assert!(panel.next_smoke_panel());
        assert!(matches!(
            panel.activity,
            Activity::Review { consent: false }
        ));
    }
}
