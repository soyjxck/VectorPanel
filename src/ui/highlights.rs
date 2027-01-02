//! Highlights only request a save from an existing replay session.
use super::theme::*;
use crate::widgets::{Context, Ui};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};

mod gsi;
mod league;
mod logs;
#[cfg(test)]
mod tests;

const FILE: &str = "highlights.json";
const DELAYS: [u8; 4] = [2, 4, 6, 8];

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
struct Options {
    enabled: bool,
    kills: bool,
    assists: bool,
    multikills: bool,
    objectives: bool,
    deaths: bool,
    delay: u8,
    cs2: gsi::Filters,
    dota: gsi::Filters,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            enabled: false,
            kills: true,
            assists: false,
            multikills: true,
            objectives: false,
            deaths: false,
            delay: 4,
            cs2: Default::default(),
            dota: Default::default(),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Settings {
    #[serde(flatten)]
    options: Options,
    #[serde(default)]
    game_log: logs::Profile,
    #[serde(default)]
    warcraft: logs::FeedSettings,
    #[serde(default)]
    elite: logs::FeedSettings,
}

impl Settings {
    fn load() -> anyhow::Result<Self> {
        if cfg!(any(test, feature = "ui-smoke-test")) {
            return Ok(Self::default());
        }
        Self::read(&crate::updater::data_dir()?.join(FILE))
    }

    fn read(path: &Path) -> anyhow::Result<Self> {
        let mut settings: Self = crate::settings::load(path)?.unwrap_or_default();
        if !DELAYS.contains(&settings.options.delay) {
            settings.options.delay = Options::default().delay;
        }
        Ok(settings)
    }

    fn persist(&self) -> anyhow::Result<()> {
        crate::settings::save(&crate::updater::data_dir()?.join(FILE), self)
    }
}

impl Options {
    fn watching(self) -> bool {
        self.enabled
            && (self.kills || self.assists || self.multikills || self.objectives || self.deaths)
    }
}

// A kill and a multikill often arrive together. Keep one request and show the
// most significant event while waiting for the action to finish.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Moment {
    LogMatch,
    Advancement,
    Death,
    EliteBounty,
    ElitePromotion,
    ElitePvp,
    EliteDeath,
    WowWipe,
    WowBoss,
    WowKeystone,
    Objective,
    Assist,
    CsAssist,
    DotaAssist,
    Kill,
    CsKill,
    DotaKill,
    MinecraftKill,
    CsHeadshot,
    Multikill,
    CsMulti,
    Manual,
}

impl Moment {
    fn label(self) -> &'static str {
        match self {
            Self::LogMatch => "Game log match",
            Self::Advancement => "Minecraft advancement",
            Self::Death => "Champion death",
            Self::Objective => "League objective secured",
            Self::EliteBounty => "Elite Dangerous bounty",
            Self::ElitePvp => "Elite Dangerous PvP kill",
            Self::ElitePromotion => "Elite Dangerous promotion",
            Self::EliteDeath => "Elite Dangerous death",
            Self::WowBoss => "Warcraft boss defeated",
            Self::WowWipe => "Warcraft wipe",
            Self::WowKeystone => "Warcraft keystone completed",
            Self::MinecraftKill => "Minecraft kill",
            Self::Assist => "Assist",
            Self::CsAssist => "CS2 assist",
            Self::DotaAssist => "Dota 2 assist",
            Self::Kill => "Champion kill",
            Self::CsKill => "CS2 kill",
            Self::DotaKill => "Dota 2 hero kill",
            Self::CsHeadshot => "CS2 headshot",
            Self::Multikill => "Multikill",
            Self::CsMulti => "CS2 multikill",
            Self::Manual => "Manual highlight",
        }
    }
}

struct Pending {
    moment: Moment,
    last: Instant,
    due: Instant,
    limit: Instant,
}

pub(super) struct State {
    options: Options,
    monitor: Option<league::Monitor>,
    status: league::Status,
    cs2: gsi::Integration,
    dota: gsi::Integration,
    log: logs::Watcher,
    warcraft: logs::Watcher,
    elite: logs::Watcher,
    ready: bool,
    busy: Option<Duration>,
    pending: Option<Pending>,
    error: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        let (settings, error) = match Settings::load() {
            Ok(settings) => (settings, None),
            Err(error) => (
                Settings::default(),
                Some(format!(
                    "Highlight settings are back to their defaults. Changing one keeps the old file as {FILE}.bad. {error:#}"
                )),
            ),
        };
        Self {
            options: settings.options,
            log: logs::Watcher::new(settings.game_log),
            warcraft: logs::Watcher::feed(logs::Feed::Warcraft, settings.warcraft),
            elite: logs::Watcher::feed(logs::Feed::Elite, settings.elite),
            monitor: None,
            status: league::Status::Waiting,
            cs2: gsi::Integration::new(gsi::Game::Cs2),
            dota: gsi::Integration::new(gsi::Game::Dota),
            ready: false,
            busy: None,
            pending: None,
            error,
        }
    }
}

impl State {
    /// Shared by the Highlights card and the optional global shortcut.
    pub(super) fn mark_moment(&mut self) -> Result<(), String> {
        if !self.ready {
            return Err("Wait for instant replay to be ready before marking a moment.".into());
        }
        self.mark(Instant::now(), Moment::Manual);
        Ok(())
    }

    pub(super) fn countdown(&self) -> Option<String> {
        let pending = self.pending.as_ref()?;
        let left = pending
            .due
            .saturating_duration_since(Instant::now())
            .as_secs_f32()
            .ceil();
        Some(if left > 0. {
            format!("Save in {left} s")
        } else {
            "Queued".into()
        })
    }

    fn reset(&mut self) {
        self.monitor = None;
        self.cs2.stop();
        self.dota.stop();
        self.log.stop();
        self.warcraft.stop();
        self.elite.stop();
        self.status = league::Status::Waiting;
        self.pending = None;
    }

    fn mark(&mut self, now: Instant, moment: Moment) {
        // Keep even the first event in the shortest (15 s) replay window.
        let pending = self.pending.get_or_insert(Pending {
            moment,
            last: now,
            due: now,
            limit: now + Duration::from_secs(9),
        });
        pending.moment = pending.moment.max(moment);
        pending.last = pending.last.max(now);
        pending.due = pending
            .due
            .max(now + Duration::from_secs(self.options.delay.into()))
            .min(pending.limit);
    }

    /// True when a save is due. The error names a highlight that was dropped.
    fn take_request(&mut self, now: Instant) -> Result<bool, String> {
        const GRACE: Duration = Duration::from_secs(2);
        let Some(pending) = &mut self.pending else {
            return Ok(false);
        };
        // Wait for a running save while the moment is still in the replay, but
        // never save a stale clip on resume.
        let stale = match self.busy {
            Some(length) => now + GRACE > pending.last + length,
            None => now > pending.due + GRACE,
        };
        if stale {
            let label = pending.moment.label();
            self.pending = None;
            return Err(format!(
                "{label} wasn't saved. Instant replay wasn't ready in time."
            ));
        }
        if now < pending.due {
            return Ok(false);
        }
        if self.busy.is_some() {
            // An event during this wait still gets its full delay.
            pending.due = now;
            pending.limit = now + Duration::from_secs(self.options.delay.into());
        } else if self.ready {
            self.pending = None;
            return Ok(true);
        }
        Ok(false)
    }

    /// `busy` is the replay length while a save or a mode change is running.
    pub(super) fn tick(
        &mut self,
        ctx: &Context,
        replay: bool,
        ready: bool,
        busy: Option<Duration>,
    ) -> Result<bool, String> {
        self.ready = replay && ready && !cfg!(feature = "ui-smoke-test");
        self.busy = busy;
        if !replay || cfg!(feature = "ui-smoke-test") {
            self.reset();
            return Ok(false);
        }
        if self.ready
            && self.options.watching()
            && self.monitor.is_none()
            && !matches!(self.status, league::Status::Failed)
            && !cfg!(test)
        {
            match league::Monitor::start(ctx.clone(), self.options) {
                Ok(monitor) => self.monitor = Some(monitor),
                Err(_) => self.status = league::Status::Failed,
            }
        }
        if let Some(monitor) = &self.monitor {
            match monitor.reports.try_recv() {
                Ok((at, status, moment)) => {
                    self.status = status;
                    if let Some(moment) = moment
                        && at.elapsed() <= Duration::from_secs(2)
                    {
                        self.mark(at, moment);
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.status = league::Status::Failed;
                    self.monitor = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        for (at, moment) in [
            self.cs2.tick(ctx, self.options.cs2, self.ready),
            self.dota.tick(ctx, self.options.dota, self.ready),
            self.log.tick(ctx, self.ready),
            self.warcraft.tick(ctx, self.ready),
            self.elite.tick(ctx, self.ready),
        ]
        .into_iter()
        .flatten()
        {
            self.mark(at, moment);
        }
        if self.pending.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        self.take_request(Instant::now())
    }

    fn activity(&self) -> (&'static str, Tone) {
        if !self.options.enabled {
            return ("Off", Tone::Muted);
        }
        if !self.options.watching() {
            return ("Select events", Tone::Warning);
        }
        match self.status {
            league::Status::Failed => ("Reader stopped · toggle to retry", Tone::Error),
            _ if self.monitor.is_none() => ("Waiting for instant replay", Tone::Info),
            league::Status::Waiting => ("Waiting for a match", Tone::Info),
            league::Status::Watching => ("Watching match", Tone::Success),
            league::Status::Unavailable => ("Player data unavailable", Tone::Warning),
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        let previous = self.options;
        self.save_controls(ui);
        // Always present, so a message doesn't change the text fields' ids.
        ui.scope(|ui| {
            if let Some(error) = &self.error {
                status(ui, error, Tone::Error);
            }
        });
        self.cs2.show(ui, &mut self.options.cs2);
        self.dota.show(ui, &mut self.options.dota);
        let log_changed = self.log.show(ui);
        let wow_changed = self.warcraft.show_feed(ui);
        let elite_changed = self.elite.show_feed(ui);
        card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 7.;
            ui.horizontal_wrapped(|ui| {
                ui.label(heading("League of Legends", 18.));
                let (label, tone) = self.activity();
                badge(ui, label, tone);
            });
            let label = if ui.available_width() < 265. {"Auto-save highlights"} else {"Save highlights automatically"};
            toggle(ui, &mut self.options.enabled, label);
            ui.label(note(
                "Start instant replay separately. While it runs, VectorPanel checks Riot’s local \
                 Live Client Data API for new events in your match.",
            ));
            ui.add_enabled_ui(self.options.enabled, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut self.options.kills, "Champion kills");
                    ui.checkbox(&mut self.options.assists, "Assists");
                    ui.checkbox(&mut self.options.multikills, "Multikills");
                    ui.checkbox(&mut self.options.objectives, "Objectives secured");
                    ui.checkbox(&mut self.options.deaths, "Your deaths");
                });
                ui.label(note("Objectives count your finishing blows on turrets, inhibitors, dragons, Herald and Baron."));
            });
            ui.label(note(
                "Only your live League events count. Match history and ambiguous names are skipped. \
                 Player data stays in memory on this PC.",
            ));
        });
        if previous != self.options || log_changed || wow_changed || elite_changed {
            self.reset();
            if !cfg!(any(test, feature = "ui-smoke-test")) {
                self.error = Settings {
                    options: self.options,
                    game_log: self.log.profile.clone(),
                    warcraft: self.warcraft.feed_settings(),
                    elite: self.elite.feed_settings(),
                }
                .persist()
                .err()
                .map(|e| format!("Could not save highlight settings. {e:#}"));
            }
            ui.ctx().request_repaint();
        }
        ui.label(note(
            "VectorPanel isn't endorsed by Riot Games and doesn't reflect the views or opinions \
             of Riot Games or anyone officially involved in producing or managing Riot Games \
             properties. Riot Games and all associated properties are trademarks or registered \
             trademarks of Riot Games, Inc.",
        ));
    }

    fn save_controls(&mut self, ui: &mut Ui) {
        card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 7.;
            ui.horizontal_wrapped(|ui| {
                ui.label(heading("Save after", 16.));
                for seconds in DELAYS {
                    if segment(ui, &format!("{seconds} s"), self.options.delay == seconds).clicked() {
                        self.options.delay = seconds;
                    }
                }
            });
            ui.label(note(
                "Start instant replay separately. Nearby events share one clip. Highlights use your replay length, audio and folder. \
                Everything visible in the selected source can appear in the clip.",
            ));
            if let Some(pending) = &self.pending {
                let left = pending.due.saturating_duration_since(Instant::now()).as_secs_f32().ceil();
                let action = if left > 0. {
                    format!("Saving in {left} s")
                } else {
                    "Waiting for replay".into()
                };
                let label = format!("{} · {action}", pending.moment.label());
                ui.horizontal_wrapped(|ui| {
                    badge(ui, &label, Tone::Warning);
                    if regular(ui, "Cancel").clicked() {
                        self.pending = None;
                    }
                });
                ui.label(note("Changing highlight settings or stopping replay cancels this save."));
            } else {
                ui.horizontal_wrapped(|ui| {
                    let mark = ui.add_enabled_ui(self.ready, |ui| regular(ui, "Mark moment"));
                    if mark.inner.clicked() && let Err(error) = self.mark_moment() {
                        self.error = Some(error);
                    }
                    ui.label(note("Mark a moment in any game while instant replay is ready."));
                });
            }
        });
    }
}
