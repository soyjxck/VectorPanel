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
    assert!(!state.take_request(start + Duration::from_secs(5)));
    assert!(state.take_request(start + Duration::from_secs(7)));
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
    assert!(!state.take_request(at + Duration::from_secs(5)));
    state.ready = false;
    assert!(!state.take_request(at + Duration::from_secs(6)));
    state.ready = true;
    assert!(state.take_request(at + Duration::from_secs(7)));
    assert!(!state.take_request(at + Duration::from_secs(7)));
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
    assert!(state.take_request(at + Duration::from_secs(9)));
    state.mark(at, Moment::Manual);
    assert!(!state.take_request(at + Duration::from_secs(20)));
    assert!(state.pending.is_none());
    state.mark(at, Moment::Manual);
    assert!(!state.tick(&Context::default(), false, true));
    assert!(state.pending.is_none());
    assert!(!state.ready);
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
