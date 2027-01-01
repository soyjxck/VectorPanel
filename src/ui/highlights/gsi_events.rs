//! Compare fresh, authenticated full snapshots. Never replay the "previously"
//! or "added" trees supplied by GSI, including when connecting mid-match.
use super::{Filters, Game, Moment, Status};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

pub(super) const GAP: Duration = Duration::from_secs(4);

#[derive(PartialEq, Eq)]
struct Identity {
    player: u64,
    team: String,
    map: String,
    round: u32,
}

struct Snapshot {
    session: Identity,
    timestamp: u64,
    clock: u64,
    kills: u32,
    assists: u32,
    headshots: u32,
}

fn counter(object: &Value, key: &str) -> Option<u32> {
    u32::try_from(object.get(key)?.as_u64()?).ok()
}

impl Snapshot {
    fn parse(game: Game, body: &Value, timestamp: u64) -> Option<Self> {
        let player = body.get("player")?;
        let map = body.get("map")?;
        let id = player.get("steamid")?.as_str()?;
        let steam = id.parse::<u64>().ok()?;
        // Public Steam universe, individual account, desktop instance.
        if !(76_561_197_960_265_729..=76_561_202_255_233_023).contains(&steam)
            || player["activity"] != "playing"
            || body.get("allplayers").is_some()
            || player.get("spectarget").is_some()
        {
            return None;
        }
        let owner = body["provider"].get("steamid");
        if owner.is_some_and(|owner| owner != id) {
            return None;
        }
        match game {
            Game::Cs2 => {
                let team = player["team"].as_str()?;
                let state = player.get("state")?;
                let name = map["name"].as_str()?;
                if owner.is_none()
                    || name.is_empty()
                    || map["phase"] != "live"
                    || !matches!(body["round"]["phase"].as_str(), Some("live" | "over"))
                    || !matches!(team, "CT" | "T")
                    || counter(state, "health")? == 0
                {
                    return None;
                }
                Some(Self {
                    session: Identity {
                        player: steam,
                        team: team.into(),
                        map: name.into(),
                        round: counter(map, "round")?,
                    },
                    timestamp,
                    clock: timestamp,
                    kills: counter(state, "round_kills")?,
                    assists: counter(&player["match_stats"], "assists")?,
                    headshots: counter(state, "round_killhs")?,
                })
            }
            Game::Dota => {
                // Dota sends a flat player only for the local participant.
                // Observer payloads are keyed by team2/team3 and playerN.
                let team = player["team_name"].as_str()?;
                // Integrations expose both decimal text and integer match IDs.
                // Compare the same canonical integer across representations.
                let match_id = match &map["matchid"] {
                    Value::String(s) => s.parse::<u64>().ok()?,
                    n => n.as_u64()?,
                };
                if match_id == 0
                    || !matches!(team, "radiant" | "dire")
                    || player.as_object()?.keys().any(|key| {
                        key.strip_prefix("team")
                            .is_some_and(|suffix| suffix.parse::<u32>().is_ok())
                    })
                    || map["game_state"] != "DOTA_GAMERULES_STATE_GAME_IN_PROGRESS"
                    || map["paused"] != false
                    || map.get("customgamename").is_some_and(|name| name != "")
                {
                    return None;
                }
                Some(Self {
                    session: Identity {
                        player: steam,
                        team: team.into(),
                        map: match_id.to_string(),
                        round: 0,
                    },
                    timestamp,
                    clock: map["game_time"].as_u64()?,
                    kills: counter(player, "kills")?,
                    assists: counter(player, "assists")?,
                    headshots: 0,
                })
            }
        }
    }

    fn advance(&mut self, next: Self, game: Game, filters: Filters) -> Option<Moment> {
        if next.timestamp < self.timestamp || next.clock < self.clock {
            return None;
        }
        // Use high water marks so a corrected or repeated snapshot cannot
        // re-trigger a kill. Count only new changes, even with filters off.
        let kill = next.kills > self.kills;
        let assist = next.assists > self.assists;
        let headshot = next.headshots > self.headshots;
        let gap = next.timestamp - self.timestamp > GAP.as_secs()
            || next.clock - self.clock > GAP.as_secs();
        self.timestamp = next.timestamp;
        self.clock = next.clock;
        self.kills = self.kills.max(next.kills);
        self.assists = self.assists.max(next.assists);
        self.headshots = self.headshots.max(next.headshots);
        if gap {
            return None;
        }
        match game {
            Game::Cs2 if kill && filters.multikills && next.kills >= 2 => Some(Moment::CsMulti),
            Game::Cs2 if kill && headshot && filters.headshots => Some(Moment::CsHeadshot),
            Game::Cs2 if kill && filters.kills => Some(Moment::CsKill),
            Game::Cs2 if assist && filters.assists => Some(Moment::CsAssist),
            Game::Dota if kill && filters.kills => Some(Moment::DotaKill),
            Game::Dota if assist && filters.assists => Some(Moment::DotaAssist),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Tracker {
    last: Option<(Instant, Snapshot)>,
}

impl Tracker {
    pub(super) fn receive(
        &mut self,
        game: Game,
        filters: Filters,
        body: &[u8],
        at: Instant,
        now: u64,
    ) -> (Status, Option<Moment>) {
        let Ok(data) = serde_json::from_slice::<Value>(body) else {
            return (Status::Invalid, None);
        };
        let authenticated = data["auth"]["token"]
            .as_str()
            .filter(|token| token.len() == 32)
            .is_some_and(|token| Some(Sha256::digest(token).into()) == filters.token_hash);
        if !authenticated {
            return (Status::Rejected, None);
        }
        let app = match game {
            Game::Cs2 => 730,
            Game::Dota => 570,
        };
        let provider = &data["provider"];
        let timestamp = provider["timestamp"].as_u64().unwrap_or_default();
        if provider["appid"] != app || timestamp == 0 || now.abs_diff(timestamp) > 3 {
            self.last = None;
            return (Status::Invalid, None);
        }
        let Some(next) = Snapshot::parse(game, &data, timestamp) else {
            self.last = None;
            return (Status::Inactive, None);
        };
        if let Some((seen, previous)) = &mut self.last
            && at.saturating_duration_since(*seen) <= GAP
            && previous.session == next.session
        {
            *seen = at;
            return (Status::Watching, previous.advance(next, game, filters));
        }
        self.last = Some((at, next));
        (Status::Watching, None)
    }
}
