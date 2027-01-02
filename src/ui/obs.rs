//! A short-lived obs-websocket 5 session on localhost. No cached credentials on disk.
use super::theme::*;
use crate::widgets::*;
use anyhow::{Context as _, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    net::{Ipv4Addr, TcpStream},
    thread,
    time::Duration,
};
use tungstenite::{Message, WebSocket};

#[derive(Default)]
struct Snapshot {
    current: String,
    scenes: Vec<String>,
    live: bool,
    recording: bool,
    pending: bool,
    declined: Option<String>,
}

#[derive(Clone)]
enum Request {
    Refresh,
    Scene(String),
    Record(bool),
    Stream(bool),
}
impl Request {
    fn command(&self) -> Option<(&'static str, Value)> {
        let name = match self {
            Self::Refresh => return None,
            Self::Scene(scene) => {
                return Some(("SetCurrentProgramScene", json!({"sceneName":scene})));
            }
            Self::Record(true) => "StartRecord",
            Self::Record(false) => "StopRecord",
            Self::Stream(true) => "StartStream",
            Self::Stream(false) => "StopStream",
        };
        Some((name, json!({})))
    }
}
fn message(socket: &mut WebSocket<TcpStream>, op: u64) -> Result<Value> {
    for _ in 0..12 {
        match socket.read()? {
            Message::Text(data) => {
                ensure!(data.len() <= 1024 * 1024, "OBS response too large.");
                let value: Value = serde_json::from_str(&data)?;
                if value["op"] == op {
                    return Ok(value["d"].clone());
                }
            }
            Message::Close(_) => bail!("OBS ended the session. Check the password and port."),
            _ => {}
        }
    }
    bail!("Unexpected response from OBS.")
}
/// The inner error is OBS declining the request. The session stays usable.
fn exchange(
    socket: &mut WebSocket<TcpStream>,
    name: &str,
    data: Value,
) -> Result<Result<Value, String>> {
    let payload = json!({"op":6,"d":{"requestType":name,"requestId":name,"requestData":data}});
    socket.send(Message::Text(payload.to_string().into()))?;
    let d = message(socket, 7)?;
    ensure!(
        d["requestId"] == name && d["requestType"] == name,
        "Mismatched OBS reply."
    );
    Ok(if d["requestStatus"]["result"] == true {
        Ok(d["responseData"].clone())
    } else {
        Err(format!(
            "OBS declined {name}. {}",
            d["requestStatus"]["comment"]
                .as_str()
                .unwrap_or("Check OBS.")
        ))
    })
}
fn request(socket: &mut WebSocket<TcpStream>, name: &str, data: Value) -> Result<Value> {
    exchange(socket, name, data)?.map_err(anyhow::Error::msg)
}
fn transact(port: u16, password: String, action: Request) -> Result<Snapshot> {
    let timeout = Duration::from_secs(3);
    let stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), timeout)
        .context("Start OBS and enable its WebSocket server.")?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let (mut socket, _) = tungstenite::client(format!("ws://127.0.0.1:{port}/"), stream)
        .map_err(|_| anyhow::anyhow!("Could not open the OBS WebSocket connection."))?;
    let hello = message(&mut socket, 0)?;
    let mut id = json!({"rpcVersion":1,"eventSubscriptions":0});
    if let Some(auth) = hello.get("authentication") {
        let salt = auth["salt"].as_str().context("Missing OBS salt.")?;
        let challenge = auth["challenge"]
            .as_str()
            .context("Missing OBS challenge.")?;
        let digest = |a: &str, b: &str| {
            STANDARD.encode(Sha256::new().chain_update(a).chain_update(b).finalize())
        };
        id["authentication"] = json!(digest(&digest(&password, salt), challenge));
    }
    socket.send(Message::Text(json!({"op":1,"d":id}).to_string().into()))?;
    message(&mut socket, 2)?;
    #[cfg(test)]
    if matches!(action, Request::Stream(true)) {
        let expected = std::env::var("VP_OBS_TEST_LOCAL_RTMP")?;
        let service = request(&mut socket, "GetStreamServiceSettings", json!({}))?;
        ensure!(
            expected.starts_with("rtmp://127.0.0.1:")
                && service["streamServiceType"] == "rtmp_custom"
                && service["streamServiceSettings"]["server"] == expected,
            "An isolated loopback RTMP sink is required."
        );
    }
    let declined = match action.command() {
        Some((name, data)) => exchange(&mut socket, name, data)?.err(),
        None => None,
    };
    // Nothing will change after a declined command. Only read the state.
    let action = if declined.is_some() {
        Request::Refresh
    } else {
        action
    };
    // OBS acknowledges an output request before its encoder or uplink is
    // ready. Only retry status reads. Sending a command twice can interrupt
    // an output the user just started from the OBS window.
    let mut scenes = request(&mut socket, "GetSceneList", json!({}))?;
    let mut stream = request(&mut socket, "GetStreamStatus", json!({}))?;
    let mut recording = request(&mut socket, "GetRecordStatus", json!({}))?;
    for _ in 0..16 {
        let (reply, call) = match &action {
            Request::Scene(name) if scenes["currentProgramSceneName"].as_str() != Some(name) => {
                (&mut scenes, "GetSceneList")
            }
            Request::Record(on) if recording["outputActive"].as_bool() != Some(*on) => {
                (&mut recording, "GetRecordStatus")
            }
            Request::Stream(on) if stream["outputActive"].as_bool() != Some(*on) => {
                (&mut stream, "GetStreamStatus")
            }
            _ => break,
        };
        thread::sleep(Duration::from_millis(175));
        *reply = request(&mut socket, call, json!({}))?;
    }
    let _ = socket.close(None);
    Ok(Snapshot {
        declined,
        pending: match &action {
            Request::Scene(name) => scenes["currentProgramSceneName"].as_str() != Some(name),
            Request::Record(on) => recording["outputActive"].as_bool() != Some(*on),
            Request::Stream(on) => stream["outputActive"].as_bool() != Some(*on),
            Request::Refresh => false,
        },
        current: scenes["currentProgramSceneName"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        scenes: scenes["scenes"]
            .as_array()
            .context("Missing scene list.")?
            .iter()
            .filter_map(|s| s["sceneName"].as_str().map(str::to_owned))
            .collect(),
        live: stream["outputActive"]
            .as_bool()
            .context("Unknown stream state.")?,
        recording: recording["outputActive"]
            .as_bool()
            .context("Unknown recording state.")?,
    })
}
pub(super) struct Panel {
    port: u16,
    password: String,
    job: Option<thread::JoinHandle<Result<Snapshot>>>,
    last: Option<Snapshot>,
    error: Option<String>,
    confirm: Option<bool>,
}
impl Default for Panel {
    fn default() -> Self {
        Self {
            port: 4455,
            password: String::new(),
            last: None,
            job: None,
            error: None,
            confirm: None,
        }
    }
}
impl Panel {
    pub(super) fn show(&mut self, ui: &mut Ui) {
        ui.label(heading("OBS Studio", 17.));
        if let Some(job) = self.job.take_if(|j| j.is_finished()) {
            match job
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("OBS worker stopped.")))
            {
                Ok(mut state) => {
                    self.error = state.declined.take();
                    self.last = Some(state);
                }
                Err(e) => {
                    self.error = Some(format!("{e:#}"));
                    self.last = None;
                }
            }
        }
        if self.job.is_some() {
            ui.spinner();
            ui.ctx().request_repaint_after(Duration::from_millis(90));
            return;
        }
        let mut action = None;
        if let Some(last) = &self.last {
            let live = last.live;
            ui.horizontal_wrapped(|ui| {
                badge(
                    ui,
                    if live { "Live" } else { "Offline" },
                    if live { Tone::Success } else { Tone::Warning },
                );
                if regular(ui, "Refresh").clicked() {
                    action = Some(Request::Refresh);
                }
                if flat(ui, "Disconnect").clicked() {
                    self.password.clear();
                    self.last = None;
                    self.error = None;
                    self.confirm = None;
                }
            });
            let Some(last) = &self.last else { return };
            if last.pending {
                status(
                    ui,
                    "OBS accepted the request but hasn't confirmed the change. Check OBS, then refresh.",
                    Tone::Warning,
                );
            } else {
                ui.label(note("Program scene"));
                ComboBox::from_id_salt("obs-scene")
                    .width(ui.available_width().min(370.))
                    .truncate()
                    .selected_text(&last.current)
                    .show_ui(ui, |ui| {
                        for scene in &last.scenes {
                            if ui.selectable_label(*scene == last.current, scene).clicked() {
                                action = Some(Request::Scene(scene.clone()));
                            }
                        }
                    });
                if let Some(start) = self.confirm {
                    ui.label(note(if start {
                        "Go live using the stream destination configured in OBS?"
                    } else {
                        "End the live stream in OBS?"
                    }));
                    ui.horizontal_wrapped(|ui| {
                        if primary(ui, if start { "Go live" } else { "End stream" }).clicked() {
                            action = Some(Request::Stream(start));
                        }
                        if flat(ui, "Cancel").clicked() {
                            self.confirm = None;
                        }
                    });
                } else {
                    ui.horizontal_wrapped(|ui| {
                        if regular(
                            ui,
                            if last.recording {
                                "Stop OBS recording"
                            } else {
                                "Record in OBS"
                            },
                        )
                        .clicked()
                        {
                            action = Some(Request::Record(!last.recording));
                        }
                        if regular(
                            ui,
                            if last.live {
                                "Stop streaming"
                            } else {
                                "Start streaming"
                            },
                        )
                        .clicked()
                        {
                            self.confirm = Some(!last.live);
                        }
                    });
                }
            }
        } else {
            ui.label(note("Enable Tools → WebSocket Server Settings in OBS. The password stays in memory for this session."));
            ui.horizontal_wrapped(|ui| {
                ui.label("Local port");
                ui.add(DragValue::new(&mut self.port).range(1..=65535));
            });
            ui.add(
                TextEdit::singleline(&mut self.password)
                    .password(true)
                    .hint_text("OBS password")
                    .desired_width(ui.available_width().min(360.)),
            );
            if regular(ui, "Connect to OBS").clicked() {
                action = Some(Request::Refresh);
            }
        }
        if let Some(e) = &self.error {
            status(ui, e, Tone::Error);
        }
        if let Some(cmd) = action {
            self.error = None;
            self.confirm = None;
            let (port, password) = (self.port, self.password.clone());
            self.job = Some(thread::spawn(move || transact(port, password, cmd)));
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "only for a purpose-built portable OBS test instance with empty scenes and loopback RTMP"]
    fn portable_obs_service() -> Result<()> {
        let port = std::env::var("VP_OBS_TEST_PORT")?.parse::<u16>()?;
        let token = std::env::var("VP_OBS_TEST_AUTH")?;
        let id = std::env::var("VP_OBS_TEST_COLLECTION")?;
        ensure!(port > 1024 && token.len() >= 32 && id.starts_with("VP-Test-") && id.len() > 14);
        let run = |action| transact(port, token.clone(), action);
        let initial = run(Request::Refresh)?;
        ensure!(
            !initial.live
                && !initial.recording
                && initial.scenes.len() == 2
                && initial.current == id
        );
        let second = format!("{id}-B");
        ensure!(initial.scenes.contains(&second));
        let changed = run(Request::Scene(second.clone()))?;
        assert_eq!(changed.current, second);
        if std::env::var_os("VP_OBS_TEST_LOCAL_RTMP").is_some() {
            let started = run(Request::Stream(true))?;
            thread::sleep(Duration::from_millis(1400));
            let live = run(Request::Refresh)?;
            let stopped = run(Request::Stream(false))?;
            ensure!(
                started.live && live.live && !stopped.live,
                "OBS did not confirm the loopback stream."
            );
        }
        let started = run(Request::Record(true))?;
        thread::sleep(Duration::from_millis(1600));
        let stopped = run(Request::Record(false))?;
        assert!(started.recording && !stopped.recording);
        assert_eq!(run(Request::Scene(id.clone()))?.current, id);
        Ok(())
    }

    #[test]
    fn localhost_scene_change_and_status() -> Result<()> {
        let status = scene_change(true)?;
        assert!(status.declined.is_none() && !status.pending);
        Ok(())
    }

    #[test]
    fn a_declined_command_still_returns_the_current_state() -> Result<()> {
        let status = scene_change(false)?;
        assert!(status.declined.is_some_and(|e| e.contains("No such scene")));
        assert!(!status.pending);
        Ok(())
    }

    fn scene_change(accepted: bool) -> Result<Snapshot> {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = listener.local_addr()?.port();
        let mock = thread::spawn(move || -> Result<()> {
            let (stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            let mut socket =
                tungstenite::accept(stream).map_err(|_| anyhow::anyhow!("mock handshake"))?;
            socket.send(Message::Text(
                json!({"op":0,"d":{"rpcVersion":1}}).to_string().into(),
            ))?;
            assert_eq!(message(&mut socket, 1)?["rpcVersion"], 1);
            socket.send(Message::Text(json!({"op":2,"d":{}}).to_string().into()))?;
            for cmd in [
                "SetCurrentProgramScene",
                "GetSceneList",
                "GetStreamStatus",
                "GetRecordStatus",
            ] {
                let req = message(&mut socket, 6)?;
                assert_eq!(req["requestType"], cmd);
                if cmd == "SetCurrentProgramScene" {
                    assert_eq!(req["requestData"]["sceneName"], "Game");
                }
                let reply = json!({"op":7,"d":{"requestType":cmd,"requestId":cmd,"requestStatus":{"result":accepted || cmd != "SetCurrentProgramScene","comment":"No such scene"},"responseData":{"scenes":[{"sceneName":"Game"}],"currentProgramSceneName":if accepted {"Game"} else {"Menu"},"outputActive":cmd=="GetRecordStatus"}}});
                socket.send(Message::Text(reply.to_string().into()))?;
            }
            Ok(())
        });
        let status = transact(port, String::new(), Request::Scene("Game".into()))?;
        assert_eq!(status.current, if accepted { "Game" } else { "Menu" });
        assert!(!status.live && status.recording);
        mock.join().unwrap()?;
        Ok(status)
    }
}
