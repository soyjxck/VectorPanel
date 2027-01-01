//! https://developer.riotgames.com/docs/lol#game-client-api_live-client-data-api
//! One snapshot provides the active player, roster (to disambiguate bare names),
//! event history and game clock from the same match.
use super::{Moment, Options};
use crate::widgets::Context;
use reqwest::blocking::Client;
use serde::Deserialize;
use std::{
    io::{self, Read},
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};

#[cfg(test)]
#[path = "league_tests.rs"]
mod tests;

const URL: &str = "https://127.0.0.1:2999/liveclientdata/allgamedata";
const MAX_BODY: u64 = 1024 * 1024;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Player {
    riot_id: String,
    riot_id_game_name: String,
    summoner_name: String,
}

impl Player {
    fn id(&self) -> &str {
        if self.riot_id.is_empty() {
            &self.summoner_name
        } else {
            &self.riot_id
        }
    }

    fn matches(&self, name: &str) -> bool {
        if name.is_empty() {
            return false;
        }
        if name.contains('#') {
            return name == self.id();
        }
        let base = self.id().split('#').next().unwrap_or_default();
        name == base || name == self.riot_id_game_name || name == self.summoner_name
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Event {
    #[serde(rename = "EventID")]
    event_id: u64,
    event_name: String,
    event_time: f64,
    killer_name: Option<String>,
    victim_name: Option<String>,
    assisters: Option<Vec<String>>,
    kill_streak: Option<u32>,
}

#[derive(Deserialize)]
struct History {
    #[serde(rename = "Events")]
    events: Vec<Event>,
}

#[derive(Deserialize)]
struct Clock {
    #[serde(rename = "gameTime")]
    game_time: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Game {
    active_player: Player,
    all_players: Vec<Player>,
    game_data: Clock,
    events: History,
}

impl Game {
    fn is_me(&self, name: &str) -> bool {
        self.active_player.matches(name)
            && self.all_players.iter().filter(|p| p.matches(name)).count() == 1
    }

    fn classify(&self, event: &Event, options: Options) -> Option<Moment> {
        let killer = || event.killer_name.as_deref().is_some_and(|n| self.is_me(n));
        match event.event_name.as_str() {
            "Multikill"
                if options.multikills
                    && event.kill_streak.is_some_and(|count| count >= 2)
                    && killer() =>
            {
                Some(Moment::Multikill)
            }
            "ChampionKill" if options.kills && killer() => Some(Moment::Kill),
            "ChampionKill"
                if options.deaths
                    && event.victim_name.as_deref().is_some_and(|n| self.is_me(n)) =>
            {
                Some(Moment::Death)
            }
            "DragonKill" | "BaronKill" | "HeraldKill" | "TurretKilled" | "InhibKilled"
                if options.objectives && killer() =>
            {
                Some(Moment::Objective)
            }
            "ChampionKill"
                if options.assists
                    && event
                        .assisters
                        .as_ref()
                        .is_some_and(|names| names.iter().any(|n| self.is_me(n))) =>
            {
                Some(Moment::Assist)
            }
            _ => None,
        }
    }
}

struct Cursor {
    player: String,
    clock: f64,
    last_id: Option<u64>,
}

#[derive(Default)]
struct Tracker(Option<Cursor>);

impl Tracker {
    fn advance(&mut self, game: &Game, options: Options) -> Option<Moment> {
        let player = game.active_player.id();
        let clock = game.game_data.game_time;
        let events = &game.events.events;
        // Baseline the whole history, even events that the current filters ignore.
        let mut cursor = Cursor {
            player: player.to_owned(),
            clock,
            last_id: events.iter().map(|e| e.event_id).max(),
        };
        let previous = self.0.take().filter(|p| p.player == player);
        if let Some(p) = &previous {
            // A short history or clock correction cannot revive seen IDs. A lost
            // connection (including between matches) resets the whole tracker.
            cursor.last_id = cursor.last_id.max(p.last_id);
        }
        self.0 = Some(cursor);
        let previous = previous.filter(|p| (0.0..=3.0).contains(&(clock - p.clock)))?;
        events
            .iter()
            .filter(|e| {
                Some(e.event_id) > previous.last_id
                    && (previous.clock..=clock).contains(&e.event_time)
            })
            .filter_map(|e| game.classify(e, options))
            .max()
    }
}

#[derive(Default, Clone, Copy, Debug)]
pub(super) enum Status {
    #[default]
    Waiting,
    Watching,
    Unavailable,
    Failed,
}

fn client() -> reqwest::Result<Client> {
    // Riot's published game CA, scoped to this client only. Never install a system root.
    // https://static.developer.riotgames.com/docs/lol/riotgames.pem
    let root = reqwest::Certificate::from_pem(include_bytes!("riotgames.pem"))?;
    Client::builder()
        .tls_built_in_root_certs(false)
        .add_root_certificate(root)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .https_only(true)
        .timeout(Duration::from_millis(1200))
        .build()
}

fn decode(reader: impl Read) -> Result<Game, Status> {
    let mut body = Vec::new();
    reader
        .take(MAX_BODY + 1)
        .read_to_end(&mut body)
        .map_err(|_| Status::Unavailable)?;
    if body.len() as u64 > MAX_BODY {
        return Err(Status::Unavailable);
    }
    let game: Game = serde_json::from_slice(&body).map_err(|_| Status::Unavailable)?;
    if !game.is_me(game.active_player.id()) {
        return Err(Status::Unavailable);
    }
    Ok(game)
}

fn read_game(client: &Client) -> Result<Game, Status> {
    let response = client.get(URL).send().map_err(|_| Status::Waiting)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(Status::Unavailable);
    }
    decode(response)
}

pub(super) struct Monitor {
    // Dropping the monitor disconnects both channels, including during the idle wait.
    _stop: Sender<()>,
    pub(super) reports: Receiver<(Instant, Status, Option<Moment>)>,
}

impl Monitor {
    pub(super) fn start(ctx: Context, options: Options) -> io::Result<Self> {
        let (shutdown, stop) = mpsc::channel();
        let (tx, reports) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("league-highlights".into())
            .spawn(move || {
                let Ok(client) = client() else { return };
                let mut tracker = Tracker::default();
                while matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                    let (status, moment, wait) = match read_game(&client) {
                        Ok(game) => (Status::Watching, tracker.advance(&game, options), 1),
                        Err(reason) => {
                            tracker = Tracker::default();
                            (reason, None, 3)
                        }
                    };
                    if tx.send((Instant::now(), status, moment)).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                    if !matches!(
                        stop.recv_timeout(Duration::from_secs(wait)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    ) {
                        break;
                    }
                }
            })?;
        Ok(Self {
            _stop: shutdown,
            reports,
        })
    }
}
