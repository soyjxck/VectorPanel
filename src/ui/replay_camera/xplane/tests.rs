use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
};

fn refs() -> Value {
    Value::Array(KEYS.iter().enumerate().rev().map(|(i,n)| {
        json!({"id":200+i,"name":n,"value_type": match i {7=>"int",8=>"data",_=>"float"}})
    }).collect())
}

fn view() -> View {
    View {
        flight: Flight {
            refs: resolve(&refs()).unwrap(),
            aircraft: "QTE=".into(),
        },
        camera: [0., 0., 0., 0., 0., 0., 80.],
    }
}

#[test]
fn stale_or_malformed_controls_are_rejected() {
    let mut bad = refs();
    bad[0]["id"] = json!(200);
    assert!(resolve(&bad).is_err());
    let mut bad = refs();
    bad[0]["name"] = json!("sim/unrelated/path");
    assert!(resolve(&bad).is_err());
    let old = view();
    let mut next = old.camera;
    next[1] = 3.;
    let mut now = old.clone();
    now.flight.aircraft = "QTI=".to_owned();
    assert!(changes(&old, &now, next).is_err());
    now = old.clone();
    now.camera[1] = -5.;
    assert!(changes(&old, &now, next).is_err());
    next[1] = f64::NAN;
    assert!(changes(&old, &old, next).is_err());
    next[1] = 1.;
    next[6] = 180.;
    assert!(changes(&old, &old, next).is_err());
    assert!(near(3, 359.99, 0.01));
    assert!(!near(0, 359.99, 0.01));
}

fn respond(listener: &TcpListener, pose: &Pose) -> Result<()> {
    for id in [
        None,
        Some(7),
        Some(8),
        Some(0),
        Some(1),
        Some(2),
        Some(3),
        Some(4),
        Some(5),
        Some(6),
    ] {
        let (mut conn, _) = listener.accept()?;
        conn.set_read_timeout(Some(Duration::from_secs(3)))?;
        let mut reader = BufReader::new(&conn);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if let Some(index) = id {
            assert!(line.starts_with(&format!("GET /api/v1/datarefs/{}/value ", 200 + index)));
        } else {
            assert!(line.starts_with("GET /api/v1/datarefs?"));
            assert_eq!(line.matches("filter%5Bname%5D=").count(), 9);
        }
        for header in reader.lines() {
            if header?.is_empty() {
                break;
            }
        }
        let data = match id {
            None => refs(),
            Some(7) => json!(0),
            Some(8) => json!("QTE="),
            Some(i) => json!(pose[i]),
        };
        let body = json!({"data":data}).to_string();
        write!(
            conn,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\nContent-Type: application/json\r\n\r\n{}",
            body.len(),
            body
        )?;
    }
    Ok(())
}

#[test]
fn cockpit_reads_then_batches_only_changed_fields_and_verifies() -> Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let api = Server::new(listener.local_addr()?.port())?;
    let mut right = view().camera;
    right[0] = 0.4;
    right[3] = 25.;
    let worker = thread::spawn(move || -> Result<()> {
        respond(&listener, &view().camera)?;
        let mut manual = right;
        manual[1] = 2.;
        for (before, expected, after) in [
            (
                view().camera,
                json!([{"id":200,"value":0.4},{"id":203,"value":25.0}]),
                right,
            ),
            (
                manual,
                json!([{"id":200,"value":0.0},{"id":201,"value":0.0},{"id":203,"value":0.0}]),
                view().camera,
            ),
        ] {
            respond(&listener, &before)?;
            let (conn, _) = listener.accept()?;
            conn.set_read_timeout(Some(Duration::from_secs(3)))?;
            let mut socket =
                tungstenite::accept(conn).map_err(|_| anyhow::anyhow!("test handshake"))?;
            let request: Value = serde_json::from_str(socket.read()?.to_text()?)?;
            assert_eq!(request["type"], "dataref_set_values");
            assert_eq!(request["params"]["datarefs"], expected);
            socket.send(Message::Text(
                json!({"type":"result","req_id":1,"success":true})
                    .to_string()
                    .into(),
            ))?;
            respond(&listener, &after)?;
        }
        Ok(())
    });
    let first = api.run(None, Request::Read)?;
    assert_eq!(first.camera, view().camera);
    let moved = api.run(Some(&first), Request::Apply(right))?;
    assert_eq!(moved.camera, right);
    let restored = api.run(Some(&moved), Request::Restore(first.camera))?;
    assert_eq!(restored.camera, first.camera);
    worker.join().unwrap()
}

#[test]
fn all_camera_controls_fit_compact_overlay() {
    use crate::ui::{
        replay_camera::{Game, State},
        theme::install,
    };
    use crate::widgets::*;
    let ctx = Context::default();
    install(&ctx);
    for game in [Game::XPlane, Game::Skyrim, Game::Fallout3, Game::NewVegas] {
        let mut state = State {
            game,
            ..State::default()
        };
        for active in [false, true] {
            if active {
                state.flight.session = Some(Session {
                    initial: view().camera,
                    current: view(),
                    draft: view().camera,
                    shots: Default::default(),
                });
                state.console = Default::default();
            }
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(280., 1000.))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                    state.show(ui);
                    assert!(
                        ui.min_rect().width() <= 281.,
                        "{} at {}px",
                        game.title(),
                        ui.min_rect().width()
                    );
                });
            });
        }
    }
}
