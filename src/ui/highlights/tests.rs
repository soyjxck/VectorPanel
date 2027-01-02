use super::*;

#[test]
fn manual_marker_requires_replay_and_uses_shared_delay() {
    let mut state = State::default();
    assert!(state.mark_moment().is_err());
    assert!(state.pending.is_none());
    state.ready = true;
    state.options.delay = 6;
    let start = Instant::now();
    state.mark_moment().unwrap();
    let pending = state.pending.as_ref().unwrap();
    assert_eq!(pending.moment, Moment::Manual);
    assert!(pending.due >= start + Duration::from_secs(6));
    assert_eq!(
        state.take_request(start + Duration::from_secs(5)),
        Ok(false)
    );
    assert_eq!(state.take_request(start + Duration::from_secs(7)), Ok(true));
}

#[test]
fn legacy_league_settings_leave_valve_integrations_unpaired_and_off() {
    let options: Options =
        serde_json::from_str(r#"{"enabled":true,"kills":true,"delay":2}"#).unwrap();
    assert!(options.watching());
    assert_eq!(options.delay, 2);
    assert!(options.cs2 == gsi::Filters::default());
    assert!(options.dota == gsi::Filters::default());
    let settings: Settings =
        serde_json::from_str(r#"{"enabled":true,"kills":true,"delay":2}"#).unwrap();
    assert!(settings.options == options);
    assert!(settings.game_log == logs::Profile::default());
    let saved = serde_json::to_value(settings).unwrap();
    assert_eq!(saved["delay"], 2);
    assert_eq!(saved["game_log"]["enabled"], false);
}

#[test]
fn automatic_saves_are_opt_in_and_need_a_filter() {
    let mut options = Options::default();
    assert!(!options.watching());
    options.enabled = true;
    assert!(options.watching());
    options.kills = false;
    options.multikills = false;
    assert!(!options.watching());
    assert!(serde_json::from_str::<Options>(r#"{"enabled":"yes"}"#).is_err());
}

#[test]
fn merge_events_wait_for_replay_then_request_exactly_once() {
    let mut state = State::default();
    let at = Instant::now();
    state.mark(at, Moment::Kill);
    state.mark(at + Duration::from_secs(2), Moment::Multikill);
    assert_eq!(state.pending.as_ref().unwrap().moment, Moment::Multikill);
    state.ready = true;
    assert_eq!(state.take_request(at + Duration::from_secs(5)), Ok(false));
    state.ready = false;
    assert_eq!(state.take_request(at + Duration::from_secs(6)), Ok(false));
    state.ready = true;
    assert_eq!(state.take_request(at + Duration::from_secs(7)), Ok(true));
    assert_eq!(state.take_request(at + Duration::from_secs(7)), Ok(false));
}

#[test]
fn long_bursts_are_bounded_and_stale_or_stopped_markers_expire() {
    let mut state = State {
        ready: true,
        ..State::default()
    };
    let at = Instant::now();
    for second in 0..9 {
        state.mark(at + Duration::from_secs(second), Moment::Assist);
    }
    assert_eq!(state.take_request(at + Duration::from_secs(9)), Ok(true));
    state.mark(at, Moment::Manual);
    assert!(state.take_request(at + Duration::from_secs(20)).is_err());
    assert!(state.pending.is_none());
    state.mark(at, Moment::Manual);
    assert_eq!(
        state.tick(&Context::default(), false, true, None),
        Ok(false)
    );
    assert!(state.pending.is_none());
    assert!(!state.ready);
}

#[test]
fn a_highlight_waits_for_a_long_save_while_it_is_still_in_the_replay() {
    let at = Instant::now();
    let after = |seconds| at + Duration::from_secs(seconds);
    let mut state = State {
        busy: Some(Duration::from_secs(60)),
        ..State::default()
    };
    state.mark(at, Moment::CsKill);
    for second in 0..30 {
        assert_eq!(state.take_request(after(second)), Ok(false));
    }
    // A second event during the wait keeps its own delay.
    state.mark(after(30), Moment::CsMulti);
    state.busy = None;
    state.ready = true;
    assert_eq!(state.take_request(after(31)), Ok(false));
    assert_eq!(state.take_request(after(34)), Ok(true));
    state.ready = false;
    state.busy = Some(Duration::from_secs(30));
    state.mark(at, Moment::CsKill);
    assert_eq!(state.take_request(after(20)), Ok(false));
    let dropped = state.take_request(after(29)).unwrap_err();
    assert!(dropped.starts_with("CS2 kill"));
    assert!(state.pending.is_none());
}

#[test]
fn a_damaged_file_is_reported_and_one_odd_value_does_not_reset_the_rest() {
    let dir = tempfile::tempdir_in(std::path::absolute("target").unwrap()).unwrap();
    let path = dir.path().join(FILE);
    assert!(Settings::read(&path).unwrap().options == Options::default());
    std::fs::write(&path, r#"{"enabled":true,"delay":3}"#).unwrap();
    let settings = Settings::read(&path).unwrap();
    assert!(settings.options.enabled);
    assert_eq!(settings.options.delay, 4);
    std::fs::write(&path, "{").unwrap();
    assert!(Settings::read(&path).is_err());
}

#[test]
fn compact_panel_draws_idle_and_pending_without_starting_a_reader() {
    use crate::widgets::{CentralPanel, Pos2, RawInput, Rect, vec2};
    let ctx = Context::default();
    install(&ctx);
    let mut state = State::default();
    for pending in [false, true] {
        if pending {
            state.options.enabled = true;
            state.mark(Instant::now(), Moment::Manual);
        }
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(430., 800.))),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                let width = ui.available_width();
                state.show(ui);
                assert!(ui.min_rect().width() <= width + 1.);
            });
        });
        assert!(state.monitor.is_none());
        assert_eq!(state.pending.is_some(), pending);
    }
}
