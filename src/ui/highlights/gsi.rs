//! Valve Game State Integration. Each game has a separate local endpoint and
//! token. Configuration is written only via the explicit Create file action.
use super::Moment;
use crate::ui::{picker::Picker, theme::*};
use crate::widgets::{Context, Ui};
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

#[path = "gsi_events.rs"]
mod events;
#[path = "gsi_http.rs"]
mod http;
#[cfg(test)]
#[path = "gsi_tests.rs"]
mod tests;

const FILENAME: &str = "gamestate_integration_vectorpanel.cfg";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Game {
    Cs2,
    Dota,
}

impl Game {
    fn name(self) -> &'static str {
        match self {
            Self::Cs2 => "Counter-Strike 2",
            Self::Dota => "Dota 2",
        }
    }

    fn port(self) -> u16 {
        match self {
            Self::Cs2 => 39173,
            Self::Dota => 39174,
        }
    }

    fn folder(self) -> &'static str {
        match self {
            Self::Cs2 => r"game\csgo\cfg",
            Self::Dota => r"game\dota\cfg",
        }
    }

    fn destination(self, cfg: &Path) -> PathBuf {
        match self {
            Self::Cs2 => cfg.join(FILENAME),
            Self::Dota => cfg.join("gamestate_integration").join(FILENAME),
        }
    }

    fn config(self, token: &str) -> String {
        let fields = match self {
            Self::Cs2 => &["round", "player_id", "player_state", "player_match_stats"][..],
            Self::Dota => &["player"][..],
        };
        let mut text = format!(
            r#""VectorPanel"
{{
    "uri" "http://127.0.0.1:{}/vectorpanel"
    "timeout" "2.0"
    "buffer" "0.1"
    "throttle" "0.1"
    "heartbeat" "1.0"
    "auth"
    {{
        "token" "{token}"
    }}
    "data"
    {{
"#,
            self.port()
        );
        for field in ["provider", "map"].iter().chain(fields) {
            text.push_str(&format!("        \"{field}\" \"1\"\n"));
        }
        text.push_str("    }\n}\n");
        text
    }

    fn create(self, cfg: &Path) -> Result<[u8; 32]> {
        validate_folder(cfg)?;
        ensure!(
            cfg.to_string_lossy()
                .replace('/', "\\")
                .to_ascii_lowercase()
                .ends_with(&format!("\\{}", self.folder())),
            "Choose the game's {} folder.",
            self.folder()
        );
        let target = self.destination(cfg);
        let dir = target.parent().context("Missing integration folder.")?;
        if self == Self::Dota && !dir.try_exists()? {
            fs::create_dir(dir)?;
        }
        validate_folder(dir)?;
        let mut key = [0u8; 16];
        getrandom::fill(&mut key)
            .map_err(|_| anyhow::anyhow!("Could not generate a pairing token."))?;
        let token = format!("{:032x}", u128::from_le_bytes(key));
        let mut file = tempfile::Builder::new()
            .prefix(".vectorpanel-")
            .tempfile_in(dir)?;
        file.write_all(self.config(&token).as_bytes())?;
        file.as_file().sync_all()?;
        file.persist_noclobber(&target)
            .context("Could not create the config. VectorPanel never replaces an existing file.")?;
        Ok(Sha256::digest(token).into())
    }
}

fn validate_folder(folder: &Path) -> Result<()> {
    crate::capture::check_folder(folder)?;
    for path in folder.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let meta = fs::symlink_metadata(path)?;
        ensure!(
            meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Choose a local game folder without links or junctions."
        );
    }
    Ok(())
}

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub(super) struct Filters {
    enabled: bool,
    kills: bool,
    assists: bool,
    headshots: bool,
    multikills: bool,
    // Only the game config needs the actual secret.
    token_hash: Option<[u8; 32]>,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            enabled: false,
            kills: true,
            assists: false,
            headshots: false,
            multikills: false,
            token_hash: None,
        }
    }
}

impl Filters {
    fn watching(self, game: Game) -> bool {
        self.enabled
            && self.token_hash.is_some()
            && (self.kills
                || self.assists
                || (game == Game::Cs2 && (self.headshots || self.multikills)))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Status {
    #[default]
    Waiting,
    Inactive,
    Watching,
    Invalid,
    Rejected,
    InUse,
    Failed,
}

pub(super) struct Integration {
    game: Game,
    monitor: Option<http::Monitor>,
    status: Status,
    cfg: Option<PathBuf>,
    picker: Picker,
    setup: Option<Result<(), String>>,
}

impl Integration {
    pub(super) fn new(game: Game) -> Self {
        Self {
            game,
            monitor: None,
            status: Status::Waiting,
            cfg: None,
            picker: Default::default(),
            setup: None,
        }
    }

    pub(super) fn stop(&mut self) {
        self.monitor = None;
        self.status = Status::Waiting;
    }

    pub(super) fn tick(
        &mut self,
        ctx: &Context,
        filters: Filters,
        ready: bool,
    ) -> Option<(Instant, Moment)> {
        if !filters.watching(self.game) {
            self.stop();
            return None;
        }
        if ready
            && self.monitor.is_none()
            && self.status == Status::Waiting
            && !cfg!(any(test, feature = "ui-smoke-test"))
        {
            match http::Monitor::start(ctx.clone(), self.game, filters) {
                Ok(monitor) => self.monitor = Some(monitor),
                Err(_) => self.status = Status::Failed,
            }
        }
        let monitor = self.monitor.as_ref()?;
        let mut result = None;
        for _ in 0..8 {
            match monitor.reports.try_recv() {
                Ok((at, status, moment)) => {
                    self.status = status;
                    if let Some(moment) = moment
                        && at.elapsed() <= Duration::from_secs(2)
                    {
                        result = Some((at, moment.max(result.map_or(moment, |(_, prev)| prev))));
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.status != Status::InUse {
                        self.status = Status::Failed;
                    }
                    self.monitor = None;
                    break;
                }
            }
        }
        result
    }

    fn activity(&self, filters: Filters) -> (&'static str, Tone) {
        if !filters.enabled {
            return ("Off", Tone::Muted);
        }
        if filters.token_hash.is_none() {
            return ("Setup required", Tone::Warning);
        }
        if !filters.watching(self.game) {
            return ("Select events", Tone::Warning);
        }
        match self.status {
            Status::Failed => ("Reader stopped", Tone::Error),
            Status::InUse => ("Port unavailable", Tone::Error),
            _ if self.monitor.is_none() => ("Waiting for instant replay", Tone::Info),
            Status::Waiting => ("Waiting for game", Tone::Info),
            Status::Inactive => ("Waiting for live play", Tone::Info),
            Status::Watching => ("Watching match", Tone::Success),
            Status::Invalid => ("Invalid or stale data", Tone::Warning),
            Status::Rejected => ("Check pairing token", Tone::Warning),
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, filters: &mut Filters) {
        let game = self.game;
        card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 7.;
            ui.horizontal_wrapped(|ui| {
                ui.label(heading(game.name(), 18.));
                let (label, tone) = self.activity(*filters);
                badge(ui, label, tone);
            });
            let label = if ui.available_width() < 265. { "Auto-save highlights" } else { "Save highlights automatically" };
            toggle(ui, &mut filters.enabled, label);
            if filters.enabled {
                ui.horizontal_wrapped(|ui| {
                    let kills = if game == Game::Cs2 { "Kills" } else { "Hero kills" };
                    ui.checkbox(&mut filters.kills, kills);
                    ui.checkbox(&mut filters.assists, "Assists");
                    if game == Game::Cs2 {
                        ui.checkbox(&mut filters.headshots, "Headshot kills");
                        ui.checkbox(&mut filters.multikills, "2+ kills in a round");
                    }
                });
                ui.label(note(match game {
                    Game::Cs2 => "Only your live rounds count. Clear Kills to save just headshots or multikills.",
                    Game::Dota => "Only your active numbered matches count. Add -gamestateintegration to Dota 2’s Steam launch options.",
                }));
                if matches!(self.status, Status::Failed | Status::InUse) {
                    ui.label(note(format!("Could not listen on 127.0.0.1:{}. Close any conflicting app and retry.", game.port())));
                    if regular(ui, "Retry").clicked() {
                        self.stop();
                        ui.ctx().request_repaint();
                    }
                }
            }
            if filters.enabled || filters.token_hash.is_some() {
                ui.label(note("VectorPanel listens only during instant replay. To stop the game sending local updates, remove its VectorPanel config and restart the game."));
                crate::widgets::CollapsingHeader::new("Game State Integration")
                    .id_salt(game.port())
                    .default_open(filters.token_hash.is_none())
                    .show(ui, |ui| self.setup_controls(ui, filters));
            }
        });
    }

    fn setup_controls(&mut self, ui: &mut Ui, filters: &mut Filters) {
        let game = self.game;
        ui.label(note(format!("In Steam, browse local files and choose {}. The new file sends match and player data to 127.0.0.1:{}. Restart the game after setup.", game.folder(), game.port())));
        ui.label(note(format!(
            "Keep {FILENAME} private. To pair again, move the old file out of this folder first."
        )));
        if let Some(cfg) = self.picker.take() {
            self.cfg = Some(cfg);
            self.setup = None;
        }
        let enabled = !cfg!(any(test, feature = "ui-smoke-test")) && !self.picker.busy();
        ui.add_enabled_ui(enabled, |ui| {
            if regular(ui, "Choose cfg folder…").clicked() {
                self.picker.open(ui.ctx(), move || {
                    rfd::FileDialog::new()
                        .set_title(format!("Choose {}", game.folder()))
                        .pick_folder()
                });
            }
            if let Some(cfg) = &self.cfg {
                ui.label(note(game.destination(cfg).display().to_string()));
                if !matches!(self.setup, Some(Ok(()))) && regular(ui, "Create file").clicked() {
                    self.setup = Some(
                        game.create(cfg)
                            .map(|key| filters.token_hash = Some(key))
                            .map_err(|err| format!("{err:#}")),
                    );
                }
            }
        });
        match &self.setup {
            Some(Ok(())) => status(ui, "Config created. Restart the game.", Tone::Success),
            Some(Err(err)) => status(ui, err, Tone::Error),
            None => {}
        }
    }
}
