//! Read access and each protected write are separate, explicit requests.
//! The editor holds only a snapshot. It never retains an elevated handle.
mod reload;
mod restart;

use super::theme::*;
use crate::widgets::*;
use crate::{
    display::Lease,
    scaling::{self, Backup, DlFactors, Factor, State},
    supersampling::Output,
};
use anyhow::{Context as _, Result};
use std::{thread, time::Duration};

const RESTART_BLOCKED: &str = "vectorpanel.gpu-restart-blocked";

pub(super) fn set_restart_blocked(ctx: &Context, blocked: bool) {
    ctx.data_mut(|data| data.insert_temp(Id::new(RESTART_BLOCKED), blocked));
}

fn restart_blocked(ctx: &Context) -> bool {
    ctx.data(|data| data.get_temp::<bool>(Id::new(RESTART_BLOCKED))) != Some(false)
}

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
    Check,
    Restart,
}

#[derive(Debug)]
enum Reply {
    Snapshot(State),
    Saved(
        reload::Target,
        State,
        reload::Report,
        Option<Box<restart::Offer>>,
    ),
    Checked(reload::Target, reload::Report),
    NotRestarted(restart::Refused),
}

#[derive(Default)]
enum Activity {
    #[default]
    Idle,
    Review {
        consent: bool,
        refresh: bool,
    },
    ReviewRestart {
        consent: bool,
    },
    Pending {
        operation: Operation,
        task: thread::JoinHandle<Result<Reply>>,
    },
}

impl Activity {
    fn begin_review(&mut self) {
        if matches!(self, Self::Idle) {
            *self = Self::Review {
                consent: false,
                refresh: false,
            };
        }
    }
}

#[derive(Default)]
pub struct Panel {
    access: Access,
    target: Option<reload::Target>,
    report: Option<reload::Report>,
    restart: Option<Box<restart::Offer>>,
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
        self.target = Some(reload::Target::new(out));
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

    /// The monitor this panel describes, if it was opened.
    pub fn monitor(&self) -> Option<&str> {
        self.target.as_ref().map(reload::Target::monitor)
    }

    /// Keep the snapshot, edits and restart offer across a new display list while
    /// they describe the same monitor and driver. Every request checks them again.
    /// A monitor that is switched off keeps them for its return.
    pub fn follow(&mut self, outputs: &[Output]) {
        if self.reviewing() {
            return;
        }
        let Some(target) = &mut self.target else {
            *self = Self::default();
            return;
        };
        let Some(out) = outputs.iter().find(|out| out.key == target.monitor()) else {
            return;
        };
        let Some(current) = self.current.as_ref().filter(|state| {
            out.edid.as_deref() == Some(state.edid()) && scaling::same_driver(state)
        }) else {
            *self = Self::default();
            return;
        };
        target.follow(out);
        self.notice = None;
        // Without a prompt or edits at stake, pick up changes made elsewhere.
        if matches!(self.access, Access::Readable) && self.draft.as_ref() == Some(current) {
            match scaling::read(current.edid()) {
                Ok(state) if &state == current => {}
                Ok(state) => {
                    self.report = None;
                    self.set_snapshot(state);
                }
                Err(_) => *self = Self::default(),
            }
        }
    }

    fn set_snapshot(&mut self, state: State) {
        self.restart = None;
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
        run: impl FnOnce() -> Result<Reply> + Send + 'static,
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
                        self.start(ui.ctx(), Operation::Read, move || {
                            scaling::read_once(&id).map(Reply::Snapshot)
                        });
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
        if self.monitor().is_some_and(|key| key != out.key) && !self.reviewing() {
            *self = Self::default();
        }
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
        if let Some(report) = &self.report {
            status(
                ui,
                &report.message,
                if report.warning {
                    Tone::Warning
                } else {
                    Tone::Info
                },
            );
        }
        if self.restart.is_some() && current == draft {
            ui.horizontal_wrapped(|ui| {
                let blocked = restart_blocked(ui.ctx());
                if ui
                    .add_enabled_ui(!blocked, |ui| regular(ui, "Review GPU restart…"))
                    .inner
                    .clicked()
                    && matches!(self.activity, Activity::Idle)
                {
                    self.activity = Activity::ReviewRestart { consent: false };
                }
                ui.label(note(if blocked {
                    "Finish active tasks and save or discard edits first."
                } else {
                    "Optional. This interrupts all applications using the GPU."
                }));
            });
        }
        let mut check = false;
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
            ui.horizontal_wrapped(|ui| {
                ui.label(heading(format!("Snapshot   ·   {}", summary(current)), 14.).color(palette(ui).dim));
                check = flat(ui, "Check Windows modes")
                    .on_hover_text("Compare this snapshot with a fresh list of Windows resolutions. No settings change.")
                    .clicked();
            });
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
            } else if current.dl_only() && current.dl_factors().is_none() {
                ui.label(note(
                    "This table has an unfamiliar DLDSR layout. Change its factors in \
                     NVIDIA Control Panel.",
                ));
            } else {
                ui.label(note(
                    "This table contains classic DSR factors. To switch factors, \
                     restore a matching backup below.",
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
                        let button = ui
                            .add_enabled_ui(b.restorable, |ui| regular(ui, "Review restore"))
                            .inner
                            .on_disabled_hover_text(if &b.state == current {
                                "These settings are already in the snapshot."
                            } else {
                                "VectorPanel can't switch between these two table layouts."
                            });
                        if button.clicked() {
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
            self.report = None;
            self.restart = None;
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
        if check && let Some(target) = self.target.clone() {
            let state = current.clone();
            self.start(ui.ctx(), Operation::Check, move || {
                let target = target.renew(state.edid()).unwrap_or(target);
                let report = target.check(&state);
                Ok(Reply::Checked(target, report))
            });
        }
    }
    /// Return the re-enumerated monitor for the parent resolution picker.
    pub fn confirm(&mut self, ctx: &Context) -> Option<Output> {
        match std::mem::take(&mut self.activity) {
            Activity::Idle => {}
            Activity::Review { consent, refresh } => self.review(ctx, consent, refresh),
            Activity::ReviewRestart { consent } => self.review_restart(ctx, consent),
            Activity::Pending { task, .. } if task.is_finished() => {
                let result = task.join().unwrap_or_else(|_| {
                    Err(anyhow::anyhow!(
                        "The request ended unexpectedly. Refresh to check the settings."
                    ))
                });
                ctx.request_repaint();
                match result {
                    Ok(Reply::Snapshot(state)) => {
                        self.notice = Some((
                            "Snapshot loaded. Each change needs separate approval.".into(),
                            Tone::Success,
                        ));
                        self.set_snapshot(state);
                    }
                    Ok(Reply::Saved(target, state, report, offer)) => {
                        self.notice = Some((
                            "Scaling settings saved and read back.".into(),
                            Tone::Success,
                        ));
                        let earlier = self.restart.take().filter(|o| o.applies(&state));
                        self.set_snapshot(state);
                        self.target = Some(target);
                        self.restart = offer.or(earlier);
                        return self.record_check(report);
                    }
                    Ok(Reply::Checked(target, report)) => {
                        self.target = Some(target);
                        return self.record_check(report);
                    }
                    Ok(Reply::NotRestarted(refused)) => {
                        self.restart = refused.offer;
                        self.notice = Some((format!("{:#}", refused.error), Tone::Error));
                    }
                    Err(e) => self.notice = Some((format!("{e:#}"), Tone::Error)),
                }
            }
            pending @ Activity::Pending { operation, .. } => {
                self.activity = pending;
                ctx.request_repaint_after(Duration::from_millis(100));
                // Dismissal in GPUI cannot cancel an outstanding Windows request.
                modal(ctx, "scaling-request", |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(heading(
                            match operation {
                                Operation::Read => "Reading driver settings…",
                                Operation::Apply => "Applying driver settings…",
                                Operation::Check => "Checking Windows modes…",
                                Operation::Restart => "Checking the GPU restart request…",
                            },
                            20.,
                        ));
                    });
                    ui.label(note(match operation {
                        Operation::Read => "Approve or cancel the administrator prompt in Windows.",
                        Operation::Apply => {
                            "Check for the Windows permission prompt and the final \
                             confirmation from VectorPanel. You can cancel either prompt. \
                             After saving, VectorPanel checks the Windows mode list."
                        }
                        Operation::Check => "Reading the available resolutions for this display.",
                        Operation::Restart => "Check Windows for permission prompts. After the GPU restart, VectorPanel checks the monitor’s available modes.",
                    }));
                });
            }
        }
        None
    }

    fn record_check(&mut self, mut report: reload::Report) -> Option<Output> {
        // A failed read says nothing about the mismatch.
        self.restart = self
            .restart
            .take()
            .filter(|offer| report.output.is_none() || offer.pending(&report));
        let output = report.output.take();
        self.report = Some(report);
        output.map(|out| *out)
    }

    fn review(&mut self, ctx: &Context, mut consent: bool, mut refresh: bool) {
        let (Some(before), Some(after)) = (&self.current, &self.draft) else {
            return;
        };
        let change_modes = reload::sizes_changed(&before.factors(), &after.factors());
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
                if change_modes {
                    ui.checkbox(&mut refresh, "Try a live refresh if Windows modes differ");
                }
            });
            if change_modes {
                ui.label(note(
                    "This optional step reapplies the current Windows display configuration \
                     once. All displays may briefly go black. NVIDIA may keep the old modes.",
                ));
            } else {
                ui.label(note(
                    "Windows resolutions cannot confirm live smoothness or the DSR type.",
                ));
            }
            ui.add_space(4.);
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    apply = ui
                        .add_enabled_ui(consent, |ui| primary(ui, "Back up and apply"))
                        .inner
                        .clicked();
                    cancel = regular(ui, "Cancel").clicked();
                    if !consent {
                        ui.add(Label::new(note("Tick the approval above to continue.")).wrap());
                    }
                })
            });
        });
        if dismissed || cancel {
            return;
        }
        if apply
            && consent
            && let Some(target) = self.target.clone()
        {
            let before = before.clone();
            let after = after.clone();
            self.start(ctx, Operation::Apply, move || {
                let _lease = Lease::acquire()?;
                let mut target = target
                    .renew(before.edid())
                    .context("No settings were written. Refresh and try again.")?;
                let route = if change_modes && refresh {
                    restart::Offer::capture(&target, &before, &after)
                } else {
                    None
                };
                scaling::apply(&before, &after)?;
                target.saved(&before, &after);
                // A failure to publish modes cannot undo a verified write.
                let report = target.after_save(&after, change_modes && refresh);
                let offer =
                    route.filter(|offer| report.refresh_attempted && offer.pending(&report));
                Ok(Reply::Saved(target, after, report, offer))
            });
        } else {
            self.activity = Activity::Review { consent, refresh };
        }
    }

    fn review_restart(&mut self, ctx: &Context, mut consent: bool) {
        let (Some(offer), Some(current), Some(target)) =
            (&self.restart, &self.current, &self.target)
        else {
            return;
        };
        if Some(current) != self.draft.as_ref() {
            return;
        }
        let blocked = restart_blocked(ctx);
        let mut approve = false;
        let mut cancel = false;
        let dismissed = modal(ctx, "review-gpu-restart", |ui| {
            ui.label(heading("Restart this graphics adapter?", 21.));
            ui.label(heading(&offer.adapter, 15.));
            ui.label(note(format!(
                "{}   ·   {}",
                offer.display,
                summary(current)
            )));
            ui.label(note(offer.instance()).size(11.));
            status(
                ui,
                "Save your work and close games and GPU applications. All displays on this GPU may go black. Applications, including VectorPanel, may close or lose unsaved work.",
                Tone::Warning,
            );
            ui.label(note("VectorPanel checks the saved settings again, then asks Windows PnPUtil to restart this device once. Protected reads may need a separate administrator prompt. Windows may still require a manual reboot."));
            ui.label(note("If VectorPanel closes, reopen it and check Windows modes. A GPU restart may not load the new factors."));
            if blocked {
                status(
                    ui,
                    "Finish active tasks before restarting the GPU.",
                    Tone::Warning,
                );
            }
            ui.checkbox(&mut consent, "I saved my work and approve one GPU restart");
            ui.horizontal(|ui| {
                right(ui, |ui| {
                    approve = ui
                        .add_enabled_ui(consent && !blocked, |ui| primary(ui, "Restart GPU"))
                        .inner
                        .clicked();
                    cancel = regular(ui, "Cancel").clicked();
                });
            });
        });
        if dismissed || cancel {
            return;
        }
        if approve
            && consent
            && !blocked
            && let Some(offer) = self.restart.take()
        {
            let target = target.clone();
            let state = current.clone();
            let guard = ctx.clone();
            self.start(ctx, Operation::Restart, move || {
                let target = target.renew(state.edid()).unwrap_or(target);
                Ok(match offer.run(&guard, &target, &state) {
                    Ok(report) => Reply::Checked(target, report),
                    Err(refused) => Reply::NotRestarted(refused),
                })
            });
        } else {
            self.activity = Activity::ReviewRestart { consent };
        }
    }
}

// The factor is an area ratio. The dimensions below are estimates until
// the driver actually advertises a corresponding Windows mode.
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
    let factors = [("1.78×", &mut dl.x178, 1.78), ("2.25×", &mut dl.x225, 2.25)];
    ui.columns(2, |columns| {
        for (column, (text, selection, factor)) in columns.iter_mut().zip(factors) {
            let (width, height) = reload::dimensions(out.native, factor);
            let listed = reload::listed(&out.modes, (width, height));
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

    #[test]
    fn approvals_are_separate_and_off_by_default() {
        let mut activity = Activity::Idle;
        activity.begin_review();
        assert!(matches!(
            activity,
            Activity::Review {
                consent: false,
                refresh: false
            }
        ));
    }

    #[cfg(feature = "ui-smoke-test")]
    #[test]
    fn each_review_begins_without_consent() {
        let mut panel = Panel::default();
        assert!(panel.next_smoke_panel());
        assert!(panel.next_smoke_panel());
        assert!(matches!(
            panel.activity,
            Activity::Review {
                consent: false,
                refresh: false
            }
        ));
        panel.activity = Activity::Review {
            consent: true,
            refresh: true,
        };
        assert!(!panel.next_smoke_panel());
        assert!(panel.next_smoke_panel());
        assert!(matches!(
            panel.activity,
            Activity::Review {
                consent: false,
                refresh: false
            }
        ));
    }
}
