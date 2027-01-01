use super::*;
use crate::ui::{replay_camera::State, theme::install};
use crate::widgets::{CentralPanel, Context, Frame, Pos2, RawInput, Rect, vec2};

struct Replay {
    process: Value,
    playback: Value,
    render: Value,
    writes: Vec<(Endpoint, Value)>,
    ignore: bool,
}

impl Default for Replay {
    fn default() -> Self {
        Self {
            process: json!({"processID": 1234}),
            playback: json!({"paused": false, "time": 50.5, "length": 1950.0, "speed": 1.0}),
            render: json!({
                "cameraMode": "directed",
                "cameraPosition": {"x": 12345.5, "y": 1250., "z": -459.},
                "cameraRotation": {"x": 90., "y": 0., "z": -30.},
                "fieldOfView": 59.98,
                "fogOfWar": true,
                "cameraMoveSpeed": 250.
            }),
            writes: vec![],
            ignore: false,
        }
    }
}

impl Replay {
    fn request(&mut self, endpoint: Endpoint, body: Option<Value>) -> Result<Value> {
        let state = match endpoint {
            Endpoint::Game => &mut self.process,
            Endpoint::Playback => &mut self.playback,
            Endpoint::Render => &mut self.render,
        };
        if let Some(body) = body {
            assert_ne!(endpoint, Endpoint::Game);
            if !self.ignore {
                for (key, value) in body.as_object().unwrap() {
                    state[key] = value.clone();
                }
            }
            self.writes.push((endpoint, body));
            Ok(Value::Null)
        } else {
            Ok(state.clone())
        }
    }

    fn send(&mut self, last: Option<&Snapshot>, command: Command) -> Result<Reply> {
        exchange(last, command, |path, body| self.request(path, body))
    }

    fn connect(&mut self) -> Snapshot {
        self.send(None, Command::Connect).unwrap().snapshot
    }
}

#[test]
fn connect_and_refresh_are_read_only_and_pause_sends_only_one_field() {
    let mut replay = Replay::default();
    let first = replay.connect();
    let next = replay
        .send(Some(&first), Command::Refresh)
        .unwrap()
        .snapshot;
    assert!(replay.writes.is_empty());
    let paused = replay.send(Some(&next), Command::Pause(true)).unwrap();
    assert!(paused.snapshot.playback.paused && paused.warning.is_none());
    let playing = replay
        .send(Some(&paused.snapshot), Command::Pause(false))
        .unwrap();
    assert!(!playing.snapshot.playback.paused && playing.warning.is_none());
    assert_eq!(
        replay.writes,
        [
            (Endpoint::Playback, json!({"paused": true})),
            (Endpoint::Playback, json!({"paused": false})),
        ]
    );
}

#[test]
fn a_mode_and_fov_change_preserve_motion_and_restore_only_the_camera() {
    let mut replay = Replay::default();
    let first = replay.connect();
    let mut draft = first.camera.clone();
    draft.camera_mode = "fps".into();
    draft.field_of_view = 72.;
    replay.render["cameraPosition"]["y"] = json!(777.);
    let applied = replay.send(Some(&first), Command::Apply(draft)).unwrap();
    assert!(applied.warning.is_none());
    assert_eq!(applied.snapshot.camera.camera_position.y, 777.);
    assert_eq!(
        replay.writes,
        [(
            Endpoint::Render,
            json!({"cameraMode":"fps", "fieldOfView": 72.0})
        )]
    );
    let original = first.camera.clone();
    let restored = replay
        .send(Some(&applied.snapshot), Command::Restore(original))
        .unwrap();
    assert!(restored.warning.is_none());
    assert_eq!(restored.snapshot.camera, first.camera);
    assert_eq!(replay.writes.len(), 2);
    assert_eq!(replay.writes[1].1.as_object().unwrap().len(), 4);
    assert_eq!(replay.writes[1].1.get("fogOfWar"), None);
    assert_eq!(replay.writes[1].1.get("cameraMoveSpeed"), None);
}

#[test]
fn unsupported_camera_changes_show_readback_warning_without_retry() {
    let mut replay = Replay {
        ignore: true,
        ..Replay::default()
    };
    let first = replay.connect();
    let mut draft = first.camera.clone();
    draft.camera_mode = "fps".into();
    let response = replay.send(Some(&first), Command::Apply(draft)).unwrap();
    assert!(response.warning.is_some());
    assert_eq!(response.snapshot.camera, first.camera);
    assert_eq!(replay.writes.len(), 1);
}

#[test]
fn unbound_changed_and_unready_replays_cannot_be_written() {
    let mut replay = Replay::default();
    assert!(replay.send(None, Command::Pause(true)).is_err());
    let first = replay.connect();
    replay.process["processID"] = json!(1235);
    assert!(
        replay
            .send(Some(&first), Command::Restore(first.camera.clone()))
            .is_err()
    );
    replay.process["processID"] = json!(1234);
    replay.playback["length"] = json!(0.);
    assert!(replay.send(Some(&first), Command::Pause(true)).is_err());
    replay.playback = json!({"gameTime": 42.0});
    assert!(replay.send(Some(&first), Command::Pause(false)).is_err());
    assert!(replay.writes.is_empty());
}

#[test]
fn replay_replacement_during_preflight_cancels_the_write() {
    let mut replay = Replay::default();
    let first = replay.connect();
    let result = exchange(Some(&first), Command::Pause(true), |path, body| {
        let response = replay.request(path, body)?;
        if path == Endpoint::Playback {
            replay.process["processID"] = json!(4321);
        }
        Ok(response)
    });
    assert!(result.is_err());
    assert!(replay.writes.is_empty());
}

#[test]
fn pose_edit_moves_and_rotates_without_changing_mode_or_fov() {
    let mut replay = Replay::default();
    let first = replay.connect();
    let mut draft = first.camera.clone();
    draft.camera_position.x = -125.5;
    draft.camera_rotation.z = 25.;
    let reply = replay
        .send(Some(&first), Command::Apply(draft.clone()))
        .unwrap();
    assert_eq!(reply.snapshot.camera, draft);
    assert!(reply.warning.is_none());
    assert_eq!(
        replay.writes,
        [(
            Endpoint::Render,
            json!({
                "cameraPosition": draft.camera_position, "cameraRotation": draft.camera_rotation
            })
        )]
    );
}

#[test]
fn invalid_edits_and_oversized_or_partial_replies_are_rejected() {
    assert!(decode(vec![b' '; 65537].as_slice()).is_err());
    assert!(decode(b"{".as_slice()).is_err());
    let mut replay = Replay::default();
    let first = replay.connect();
    let mut draft = first.camera.clone();
    draft.camera_position.x = f32::INFINITY;
    assert!(replay.send(Some(&first), Command::Apply(draft)).is_err());
    replay.render["cameraRotation"] = json!({"x": 0., "z": 10.});
    assert!(replay.send(Some(&first), Command::Refresh).is_err());
    replay.render["cameraRotation"]["y"] = json!(30.);
    replay.render["fieldOfView"] = json!(180.);
    assert!(replay.send(None, Command::Connect).is_err());
    assert!(replay.writes.is_empty());
}

#[test]
fn compact_camera_keeps_the_initial_view_and_fits_the_overlay() {
    let ctx = Context::default();
    install(&ctx);
    let mut replay = Replay::default();
    let mut state = State::default();
    let original = replay.connect();
    for phase in 0..4 {
        match phase {
            1 => state.finish(Some(replay.send(None, Command::Connect).unwrap())),
            2 => {
                replay.render["cameraPosition"]["x"] = json!(-987654.5);
                state.finish(Some(
                    replay.send(Some(&original), Command::Refresh).unwrap(),
                ));
                state.session.as_mut().unwrap().draft.camera_rotation.y = 18.;
            }
            3 => state.finish(None),
            _ => {}
        }
        for width in [280., 330., 410.] {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1100.))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    state.show(ui);
                    let used = ui.min_rect().width();
                    assert!(
                        used <= width + 1.,
                        "phase {phase} uses {used}px of {width}px"
                    );
                });
            });
        }
        if let Some(session) = &state.session {
            assert_eq!(original.camera, session.initial);
            assert_eq!(session.last.camera != session.draft, phase >= 2);
        }
        assert!(state.worker.is_none());
    }
}
