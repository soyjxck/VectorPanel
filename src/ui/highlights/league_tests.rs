use super::*;
use serde_json::{Value, json};

fn snapshot(clock: f64, events: Value) -> Game {
    let active = json!({"riotId":"Halo#EU1","riotIdGameName":"Halo","summonerName":"Halo"});
    let data = json!({
        "activePlayer": active,
        "allPlayers": [active, {"riotId":"Nova#EU2","riotIdGameName":"Nova"}],
        "events": {"Events":events},
        "gameData":{"gameTime":clock}
    });
    decode(data.to_string().as_bytes()).unwrap()
}

fn kill(id: u64, time: f64, killer: &str) -> Value {
    json!({"EventID":id, "EventTime":time, "EventName":"ChampionKill", "KillerName":killer})
}

#[test]
fn new_event_filters_require_the_active_player_and_explicit_choice() {
    let options = Options {
        deaths: true,
        objectives: true,
        ..Default::default()
    };
    let game = snapshot(
        18.,
        json!([
           {"EventID":1,"EventTime":14.,"EventName":"DragonKill","KillerName":"Nova"},
           {"EventID":2,"EventTime":15.,"EventName":"BaronKill","KillerName":"Halo#EU1"},
           {"EventID":3,"EventTime":16.,"EventName":"ChampionKill","KillerName":"Nova","VictimName":"Halo"},
           {"EventID":4,"EventTime":17.,"EventName":"TurretKilled","KillerName":"Minion"}
        ]),
    );
    let moments = |o| {
        game.events
            .events
            .iter()
            .filter_map(|e| game.classify(e, o))
            .collect::<Vec<_>>()
    };
    assert!(moments(Options::default()).is_empty());
    assert_eq!(moments(options), [Moment::Objective, Moment::Death]);
}

#[test]
fn first_poll_reconnect_and_clock_reset_are_baselines() {
    let options = Options::default();
    let mut tracker = Tracker::default();
    let before = snapshot(21., json!([kill(1, 20.5, "Halo#EU1")]));
    assert_eq!(tracker.advance(&before, options), None);
    let next = snapshot(22., json!([kill(2, 21.5, "Halo#EU1")]));
    assert_eq!(tracker.advance(&next, options), Some(Moment::Kill));
    assert_eq!(tracker.advance(&next, options), None);
    assert_eq!(tracker.advance(&before, options), None);
    assert_eq!(tracker.advance(&next, options), None);
    tracker = Tracker::default();
    assert_eq!(tracker.advance(&next, options), None);
    let stalled = snapshot(90., json!([kill(3, 89., "Halo")]));
    assert_eq!(tracker.advance(&stalled, options), None);
    let delayed = snapshot(91., json!([kill(4, 50., "Halo")]));
    assert_eq!(tracker.advance(&delayed, options), None);
}

#[test]
fn filters_use_local_player_only_and_prioritize_multikills() {
    let mut tracker = Tracker::default();
    let mut options = Options {
        kills: false,
        assists: true,
        ..Options::default()
    };
    tracker.advance(&snapshot(1., json!([])), options);
    let assist = snapshot(
        2.,
        json!([
            {"EventID":0, "EventTime":1.1, "EventName":"ChampionKill","KillerName":"Nova","Assisters":["Halo"]},
            kill(1, 1.2, "Halo"),
        ]),
    );
    assert_eq!(tracker.advance(&assist, options), Some(Moment::Assist));
    options.kills = true;
    let burst = snapshot(
        3.,
        json!([
            kill(2, 2.2, "Halo#EU1"),
            {"EventID":3,"EventTime":2.2,"EventName":"Multikill","KillerName":"Halo","KillStreak":3},
        ]),
    );
    assert_eq!(tracker.advance(&burst, options), Some(Moment::Multikill));
    let other = snapshot(
        4.,
        json!([
            kill(4, 3.2, "Halo#EU2"),
            {"EventID":5, "EventTime":3.4, "EventName":"DragonKill","KillerName":"Halo","Assisters":["Halo"]},
            {"EventID":6, "EventTime":3.6, "EventName":"Multikill","KillerName":"Nova","KillStreak":2},
        ]),
    );
    assert_eq!(tracker.advance(&other, options), None);
}

#[test]
fn bare_names_must_be_unique_and_truncated_history_cannot_repeat_ids() {
    let mut tracker = Tracker::default();
    let options = Options::default();
    let mut game = snapshot(10., json!([kill(4, 10., "Halo")]));
    game.all_players.push(Player {
        riot_id: "Halo#EU2".to_owned(),
        ..Player::default()
    });
    assert!(!game.is_me("Halo"));
    assert!(game.is_me("Halo#EU1"));
    tracker.advance(&game, options);
    tracker.advance(&snapshot(10., json!([])), options);
    let repeated = snapshot(11., json!([kill(4, 10., "Halo")]));
    assert_eq!(tracker.advance(&repeated, options), None);
}

#[test]
fn pinned_client_builds_without_contacting_a_game_and_rejects_invalid_data() {
    assert!(client().is_ok());
    assert!(decode(b"{}".as_slice()).is_err());
    assert!(decode(io::repeat(b' ')).is_err());
    let legacy = br#"{"activePlayer":{"summonerName":"Blue"},"allPlayers":[{"summonerName":"Blue"}],"gameData":{"gameTime":0},"events":{"Events":[]}}"#;
    assert!(decode(legacy.as_slice()).unwrap().is_me("Blue"));
}

#[test]
#[cfg(not(feature = "ui-smoke-test"))]
fn synthetic_event_reaches_replay_request_once_and_only_when_ready() {
    let mut state = super::super::State::default();
    state.options.enabled = true;
    let mut tracker = Tracker::default();
    tracker.advance(&snapshot(3., json!([])), state.options);
    let game = snapshot(4., json!([kill(1, 3.5, "Halo#EU1")]));
    let moment = tracker.advance(&game, state.options);
    let (tx, reports) = mpsc::channel();
    let (shutdown, _stop) = mpsc::channel();
    state.monitor = Some(Monitor {
        _stop: shutdown,
        reports,
    });
    let ctx = Context::default();
    tx.send((Instant::now(), Status::Watching, moment)).unwrap();
    assert_eq!(state.tick(&ctx, true, true, None), Ok(false));
    let pending = state.pending.as_mut().unwrap();
    assert_eq!(pending.moment, Moment::Kill);
    pending.due = Instant::now();
    assert_eq!(state.tick(&ctx, true, false, None), Ok(false));
    assert_eq!(state.tick(&ctx, true, true, None), Ok(true));
    assert_eq!(state.tick(&ctx, true, true, None), Ok(false));
    tx.send((Instant::now(), Status::Watching, moment)).unwrap();
    assert_eq!(state.tick(&ctx, false, false, None), Ok(false));
    assert!(state.monitor.is_none() && state.pending.is_none());
}
