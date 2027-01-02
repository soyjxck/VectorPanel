use super::*;

use serde_json::{Value, json};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const ID: &str = "76561198000000001";
const NOW: u64 = 1_800_000_000;

fn active() -> Filters {
    Filters {
        enabled: true,
        token_hash: Some(Sha256::digest(TOKEN).into()),
        ..Filters::default()
    }
}

#[test]
fn setup_and_error_banners_fit_narrow_overlay_without_opening_a_listener() {
    use crate::widgets::{CentralPanel, Frame, Pos2, RawInput, Rect, vec2};
    let ctx = Context::default();
    install(&ctx);
    for game in [Game::Cs2, Game::Dota] {
        let mut state = Integration::new(game);
        let mut filters = Filters {
            enabled: true,
            ..Default::default()
        };
        assert!(!filters.watching(game));
        for width in [284., 390., 900.] {
            for status in [Status::Waiting, Status::InUse] {
                state.status = status;
                let input = RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 800.))),
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                        state.show(ui, &mut filters);
                        assert!(
                            ui.min_rect().width() <= width + 1.,
                            "{width} / {:?}",
                            ui.min_rect()
                        );
                    });
                });
            }
        }
        assert!(state.monitor.is_none());
    }
}

fn cs(kills: u32) -> Value {
    json!({
        "auth": {"token": TOKEN},
        "provider": {"appid": 730, "steamid": ID, "timestamp": NOW},
        "map": {"name": "de_test", "phase": "live", "round": 4},
        "round": {"phase": "live"},
        "player": {
            "steamid": ID, "activity": "playing", "team": "CT",
            "state": {"health": 92, "round_kills": kills, "round_killhs": 0},
            "match_stats": {"kills": 11 + kills, "assists": 1}
        },
        "previously": {"player": {"state":{"round_kills": 0}}}
    })
}

fn dota(kills: u32) -> Value {
    json!({
        "auth": {"token": TOKEN},
        "provider": {"appid": 570, "timestamp": NOW},
        "map": {"name":"start", "matchid":"7822110033", "game_time": 400,
            "game_state": "DOTA_GAMERULES_STATE_GAME_IN_PROGRESS", "paused": false, "customgamename":""},
        "player": {"steamid": ID, "activity":"playing", "team_name":"radiant",
            "kills": kills, "assists": 3}
    })
}

fn feed(
    tracker: &mut events::Tracker,
    game: Game,
    filters: Filters,
    value: Value,
) -> (Status, Option<Moment>) {
    tracker.receive(
        game,
        filters,
        value.to_string().as_bytes(),
        Instant::now(),
        NOW,
    )
}

#[test]
fn cs2_baselines_then_filters_new_local_kills_headshots_assists_and_multikills() {
    let mut tracker = events::Tracker::default();
    let mut options = active();
    let mut update = |options, data| feed(&mut tracker, Game::Cs2, options, data).1;
    assert_eq!(update(options, cs(1)), None);
    assert_eq!(update(options, cs(2)), Some(Moment::CsKill));
    assert_eq!(update(options, cs(2)), None);
    assert_eq!(update(options, cs(1)), None);
    assert_eq!(update(options, cs(2)), None);
    options.kills = false;
    options.headshots = true;
    assert_eq!(update(options, cs(3)), None);
    let mut headshot = cs(4);
    headshot["player"]["state"]["round_killhs"] = json!(1);
    assert_eq!(update(options, headshot.clone()), Some(Moment::CsHeadshot));
    assert_eq!(update(options, headshot), None);
    options.multikills = true;
    assert_eq!(update(options, cs(5)), Some(Moment::CsMulti));
    options.assists = true;
    let mut assist = cs(5);
    assist["player"]["match_stats"]["assists"] = json!(2);
    assert_eq!(update(options, assist), Some(Moment::CsAssist));
    let mut round = cs(1);
    round["map"]["round"] = json!(5);
    assert_eq!(update(options, round.clone()), None);
    round["player"]["state"]["round_kills"] = json!(2);
    assert_eq!(update(options, round), Some(Moment::CsMulti));
}

#[test]
fn cs2_rejects_spectators_dead_players_warmups_and_unknown_identity() {
    for (field, value) in [
        ("/player/steamid", json!("76561198000000002")),
        ("/provider/steamid", Value::Null),
        ("/player/team", json!("SPECTATOR")),
        ("/player/state/health", json!(0)),
        ("/player/activity", json!("menu")),
        ("/map/phase", json!("warmup")),
        ("/round/phase", json!("freezetime")),
        ("/player/match_stats", Value::Null),
    ] {
        let mut event = cs(1);
        *event.pointer_mut(field).unwrap() = value;
        let mut tracker = events::Tracker::default();
        let mut update = |data| feed(&mut tracker, Game::Cs2, active(), data);
        assert_eq!(update(cs(0)), (Status::Watching, None));
        assert_eq!(update(event), (Status::Inactive, None), "{field}");
        assert_eq!(update(cs(2)), (Status::Watching, None));
    }
    let mut tracker = events::Tracker::default();
    let mut observer = cs(1);
    observer["player"]["spectarget"] = json!(ID);
    assert_eq!(
        feed(&mut tracker, Game::Cs2, active(), observer).0,
        Status::Inactive
    );
    let mut roster = cs(1);
    roster["allplayers"] = json!({});
    assert_eq!(
        feed(&mut tracker, Game::Cs2, active(), roster).0,
        Status::Inactive
    );
}

#[test]
fn authentication_time_and_reconnect_guards_fail_closed() {
    let mut tracker = events::Tracker::default();
    let mut update = |data| feed(&mut tracker, Game::Cs2, active(), data);
    assert_eq!(update(cs(0)), (Status::Watching, None));
    let mut bad = cs(5);
    bad["auth"]["token"] = json!("00000000000000000000000000000000");
    assert_eq!(update(bad), (Status::Rejected, None));
    assert_eq!(update(cs(1)), (Status::Watching, Some(Moment::CsKill)));
    assert_eq!(update(dota(5)), (Status::Invalid, None));
    let mut stale = cs(3);
    stale["provider"]["timestamp"] = json!(NOW - 10);
    assert_eq!(update(stale), (Status::Invalid, None));
    assert_eq!(update(cs(4)), (Status::Watching, None));
    let mut old = cs(5);
    old["provider"]["timestamp"] = json!(NOW - 1);
    assert_eq!(update(old), (Status::Watching, None));
    let at = Instant::now() + Duration::from_secs(7);
    assert_eq!(
        tracker.receive(Game::Cs2, active(), cs(5).to_string().as_bytes(), at, NOW),
        (Status::Watching, None)
    );
    assert_eq!(
        tracker.receive(Game::Cs2, active(), b"{broken", at, NOW),
        (Status::Invalid, None)
    );
}

#[test]
fn dota_only_tracks_flat_local_player_in_running_numbered_matches() {
    let mut tracker = events::Tracker::default();
    let filters = Filters {
        assists: true,
        ..active()
    };
    let mut update = |data| feed(&mut tracker, Game::Dota, filters, data);
    assert_eq!(update(dota(4)), (Status::Watching, None));
    assert_eq!(update(dota(5)).1, Some(Moment::DotaKill));
    let mut assist = dota(5);
    assist["player"]["assists"] = json!(4);
    assert_eq!(update(assist.clone()).1, Some(Moment::DotaAssist));
    assert_eq!(update(assist).1, None);
    let mut other = dota(10);
    other["map"]["matchid"] = json!("7822110034");
    assert_eq!(update(other), (Status::Watching, None));
    let mut observer = dota(11);
    observer["player"]["team2"] = json!({"player0": {"kills": 42}});
    assert_eq!(update(observer), (Status::Inactive, None));
    for (field, value) in [
        ("/map/matchid", json!("0")),
        ("/map/paused", json!(true)),
        ("/map/game_state", json!("DOTA_GAMERULES_STATE_POST_GAME")),
        ("/player/activity", json!("watching")),
        ("/player/team_name", json!("spectator")),
    ] {
        let mut event = dota(15);
        *event.pointer_mut(field).unwrap() = value;
        assert_eq!(update(event), (Status::Inactive, None), "{field}");
    }
}

#[test]
fn numeric_and_quoted_dota_match_ids_refer_to_the_same_match() {
    let mut tracker = events::Tracker::default();
    let mut update = |data| feed(&mut tracker, Game::Dota, active(), data);
    assert_eq!(update(dota(2)), (Status::Watching, None));
    let mut event = dota(3);
    event["map"]["matchid"] = json!(7_822_110_033u64);
    assert_eq!(
        update(event.clone()),
        (Status::Watching, Some(Moment::DotaKill))
    );
    event["map"]["matchid"] = json!(0);
    assert_eq!(update(event), (Status::Inactive, None));
}

#[test]
fn pairing_creates_separate_never_overwritten_local_config_with_fresh_secret() {
    let target = std::path::absolute("target").unwrap();
    let dir = tempfile::tempdir_in(target).unwrap();
    let mut keys = vec![];
    for game in [Game::Cs2, Game::Dota] {
        let folder = dir.path().join(game.folder());
        fs::create_dir_all(&folder).unwrap();
        assert!(game.create(dir.path()).is_err());
        let key = game.create(&folder).unwrap();
        assert!(!keys.contains(&key));
        keys.push(key);
        let path = game.destination(&folder);
        let content = fs::read_to_string(&path).unwrap();
        assert!(content.contains(&format!("http://127.0.0.1:{}/vectorpanel", game.port())));
        assert!(!content.contains("allplayers") && !content.contains("weapons"));
        let secret = content
            .split_once("\"token\" \"")
            .unwrap()
            .1
            .split('"')
            .next()
            .unwrap();
        assert_eq!(secret.len(), 32);
        assert_eq!(&key[..], &Sha256::digest(secret)[..]);
        assert!(game.create(&folder).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
}

#[test]
#[cfg(not(feature = "ui-smoke-test"))]
fn local_post_to_replay_scheduler_including_bad_token_and_duplicate() {
    use std::{
        io::Read,
        net::{Ipv4Addr, TcpListener, TcpStream},
        time::{SystemTime, UNIX_EPOCH},
    };
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = socket.local_addr().unwrap();
    assert!(addr.ip().is_loopback());
    let mut state = super::super::State::default();
    state.options.cs2 = active();
    state.cs2.monitor = Some(http::Monitor::fixture(socket, Game::Cs2, active()));
    let ctx = Context::default();
    let post = |mut data: Value| {
        data["provider"]["timestamp"] = json!(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
        );
        let body = data.to_string();
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        write!(stream, "POST /vectorpanel HTTP/1.1\r\nHost: {addr}\r\nContent-Length: {}\r\nContent-Type: application/json\r\n\r\n{}", body.len(), body).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    };
    let mut invalid = cs(1);
    invalid["auth"] = Value::Null;
    assert!(post(invalid).starts_with("HTTP/1.1 403"));
    for count in [0, 1, 1] {
        assert!(post(cs(count)).starts_with("HTTP/1.1 200"));
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    while state.pending.is_none() {
        assert_eq!(state.tick(&ctx, true, true, None), Ok(false));
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    let pending = state.pending.as_mut().unwrap();
    assert_eq!(pending.moment, Moment::CsKill);
    pending.due = Instant::now();
    assert_eq!(state.tick(&ctx, true, true, None), Ok(true));
    assert_eq!(state.tick(&ctx, true, true, None), Ok(false));
    assert_eq!(state.tick(&ctx, false, false, None), Ok(false));
    assert!(state.cs2.monitor.is_none() && state.pending.is_none());
}
