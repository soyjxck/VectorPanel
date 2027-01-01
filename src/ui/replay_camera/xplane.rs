//! Manual X-Plane 12 cockpit framing via the simulator's localhost web API.
//! Only the seven camera datarefs below can be written. All camera changes
//! require an explicit button press and a readback from the same flight.
use super::{Tone, Ui, bookmarks, flat, heading, note, primary, regular, rule, status};
use crate::widgets;
use anyhow::{Context as _, Result, bail, ensure};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::{
    io::Read,
    net::{Ipv4Addr, TcpStream},
    thread,
    time::Duration,
};
use tungstenite::Message;

#[cfg(test)]
mod tests;

const KEYS: [&str; 9] = [
    "sim/graphics/view/pilots_head_x",
    "sim/graphics/view/pilots_head_y",
    "sim/graphics/view/pilots_head_z",
    "sim/graphics/view/pilots_head_psi",
    "sim/graphics/view/pilots_head_the",
    "sim/graphics/view/pilots_head_phi",
    "sim/graphics/view/field_of_view_deg",
    "sim/graphics/view/view_is_external",
    "sim/aircraft/view/acf_ICAO",
];
type Pose = [f64; 7];
enum Request {
    Read,
    Apply(Pose),
    Restore(Pose),
}
const LABELS: [&str; 7] = ["X", "Y", "Z", "Yaw", "Pitch", "Roll", "Field of view"];
fn bounds(index: usize) -> std::ops::RangeInclusive<f64> {
    match index {
        0..=2 => -1000.0..=1000.0,
        3..=5 => -360.0..=360.0,
        _ => 1.0..=179.0,
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Flight {
    refs: [u64; KEYS.len()],
    aircraft: String,
}
#[derive(Clone)]
struct View {
    flight: Flight,
    camera: Pose,
}
struct Server {
    client: Client,
    port: u16,
}
impl Server {
    fn new(port: u16) -> Result<Self> {
        Ok(Self {
            client: Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_millis(1400))
                .build()?,
            port,
        })
    }
    fn read(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let response = self
            .client
            .get(format!(
                "http://127.0.0.1:{}/api/v1/datarefs{path}",
                self.port
            ))
            .query(query)
            .send()
            .context("Start X-Plane 12 with the local Web API on port 8086.")?
            .error_for_status()
            .context("Load a flight in X-Plane before connecting.")?;
        let mut doc: Value = serde_json::from_reader(response.take(64 * 1024))?;
        ensure!(
            doc["data"] != Value::Null,
            "The simulator returned no data."
        );
        Ok(doc["data"].take())
    }
    fn value(&self, id: u64) -> Result<Value> {
        self.read(&format!("/{id}/value"), &[])
    }
    fn snapshot(&self) -> Result<View> {
        let filter = KEYS.map(|key| ("filter[name]", key));
        let data = self.read("", &filter)?;
        let refs = resolve(&data)?;
        ensure!(
            self.value(refs[7])?.as_i64() == Some(0),
            "Select the cockpit view in X-Plane first."
        );
        let aircraft = self
            .value(refs[8])?
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 512)
            .context("Cannot identify the current aircraft.")?
            .to_owned();
        let mut camera = [0.0; 7];
        for (i, v) in camera.iter_mut().enumerate() {
            *v = self
                .value(refs[i])?
                .as_f64()
                .filter(|v| bounds(i).contains(v))
                .context("Unsupported camera value.")?;
        }
        Ok(View {
            flight: Flight { refs, aircraft },
            camera,
        })
    }
    fn write(&self, edits: Vec<Value>) -> Result<()> {
        let timeout = Duration::from_secs(2);
        let stream = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, self.port).into(), timeout)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        let (mut ws, _) =
            tungstenite::client(format!("ws://127.0.0.1:{}/api/v1", self.port), stream)
                .map_err(|_| anyhow::anyhow!("Cannot open X-Plane camera controls."))?;
        let body = json!({"req_id":1,"type":"dataref_set_values","params":{"datarefs":edits}});
        ws.send(Message::Text(body.to_string().into()))?;
        for _ in 0..6 {
            match ws.read()? {
                Message::Text(text) if text.len() <= 65536 => {
                    let ack: Value = serde_json::from_str(&text)?;
                    if ack["type"] == "result" && ack["req_id"] == 1 {
                        ensure!(
                            ack["success"] == true,
                            "X-Plane rejected a change. Refresh the view before retrying."
                        );
                        let _ = ws.close(None);
                        return Ok(());
                    }
                }
                Message::Ping(_) | Message::Pong(_) => {}
                _ => break,
            }
        }
        bail!("No camera confirmation. Refresh to check the current view.")
    }
    fn run(&self, previous: Option<&View>, request: Request) -> Result<View> {
        let current = self.snapshot()?;
        let Some(before) = previous else {
            ensure!(matches!(request, Request::Read), "Connect first.");
            return Ok(current);
        };
        ensure!(
            current.flight == before.flight,
            "Aircraft or simulator changed. Disconnect and reconnect."
        );
        // A draft edits individual fields relative to the last confirmed
        // view. Restore also resets axes moved by the pilot since that read.
        let (before, target) = match request {
            Request::Read => return Ok(current),
            Request::Apply(pose) => (before, pose),
            Request::Restore(pose) => (&current, pose),
        };
        let edits = changes(before, &current, target)?;
        if edits.is_empty() {
            return Ok(current);
        }
        self.write(edits)?;
        thread::sleep(Duration::from_millis(110));
        let actual = self.snapshot()?;
        ensure!(
            actual.flight == before.flight
                && target
                    .iter()
                    .enumerate()
                    .all(|(i, x)| *x == before.camera[i] || near(i, *x, actual.camera[i])),
            "The view changed or a camera setting was rejected. Refresh before retrying."
        );
        Ok(actual)
    }
}

fn resolve(data: &Value) -> Result<[u64; KEYS.len()]> {
    let refs = data
        .as_array()
        .filter(|refs| refs.len() == KEYS.len())
        .context("The camera controls are unavailable. Load a flight first.")?;
    let mut ids = [0; KEYS.len()];
    for (i, name) in KEYS.iter().enumerate() {
        let item = refs
            .iter()
            .find(|row| row["name"] == *name)
            .context("Missing camera field.")?;
        let ty = match i {
            7 => "int",
            8 => "data",
            _ => "float",
        };
        ensure!(item["value_type"] == ty, "Unexpected camera field type.");
        let id = item["id"].as_u64().context("Missing camera identifier.")?;
        ensure!(!ids[..i].contains(&id), "Duplicate camera identifier.");
        ids[i] = id;
    }
    Ok(ids)
}
fn near(i: usize, a: f64, b: f64) -> bool {
    let d = (a - b).abs();
    if i < 3 {
        d < 0.005
    } else if i < 6 {
        ((a - b + 180.).rem_euclid(360.) - 180.).abs() < 0.1
    } else {
        d < 0.1
    }
}
fn changes(before: &View, current: &View, target: Pose) -> Result<Vec<Value>> {
    ensure!(before.flight == current.flight, "The flight changed.");
    let mut edits = Vec::new();
    for (i, value) in target.into_iter().enumerate() {
        ensure!(bounds(i).contains(&value), "Camera value out of range.");
        if before.camera[i] == value || near(i, current.camera[i], value) {
            continue;
        }
        ensure!(
            near(i, before.camera[i], current.camera[i]),
            "The camera moved. Refresh, then retry."
        );
        edits.push(json!({"id":current.flight.refs[i],"value":value}));
    }
    Ok(edits)
}

struct Session {
    initial: Pose,
    current: View,
    draft: Pose,
    shots: [Option<Pose>; 3],
}
#[derive(Default)]
pub(super) struct Panel {
    session: Option<Session>,
    worker: Option<thread::JoinHandle<Result<View>>>,
    message: Option<(String, Tone)>,
}

impl Panel {
    pub(super) fn busy(&self) -> bool {
        self.worker.is_some()
    }
    fn start(&mut self, target: Request) {
        let before = self.session.as_ref().map(|s| s.current.clone());
        self.message = None;
        self.worker = Some(thread::spawn(move || {
            Server::new(8086)?.run(before.as_ref(), target)
        }));
    }
    pub(super) fn show(&mut self, ui: &mut Ui) {
        if let Some(job) = self.worker.take_if(|j| j.is_finished()) {
            match job
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Camera worker stopped.")))
            {
                Ok(view) => {
                    let pose = view.camera;
                    if let Some(s) = self.session.as_mut() {
                        s.current = view;
                        s.draft = pose;
                    } else {
                        self.session = Some(Session {
                            initial: pose,
                            draft: pose,
                            current: view,
                            shots: Default::default(),
                        });
                    }
                    self.message = Some(("Cockpit view verified.".into(), Tone::Success));
                }
                Err(err) => self.message = Some((format!("{err:#}"), Tone::Error)),
            }
        }
        ui.label(heading("Cockpit camera", 18.));
        ui.label(note("Load a flight in X-Plane 12.1.1 or later and select the 3D cockpit. Pause head tracking before adjusting the view."));
        if self.busy() {
            ui.spinner();
            ui.ctx().request_repaint_after(Duration::from_millis(60));
            return;
        }
        if let Some((s, t)) = &self.message {
            status(ui, s, *t);
        }
        let Some(session) = &mut self.session else {
            ui.label(note(
                "Connect reads camera data from X-Plane on this PC using its local Web API.",
            ));
            if primary(ui, "Connect to X-Plane").clicked() {
                self.start(Request::Read);
            }
            return;
        };
        rule(ui);
        ui.label(note(
            "Position is relative to the aircraft in metres. Angles are in degrees.",
        ));
        for (i, value) in session.draft.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.add_sized([100., 24.], widgets::Label::new(LABELS[i]));
                ui.add(
                    widgets::DragValue::new(value)
                        .speed(if i < 3 { 0.01 } else { 0.2 })
                        .range(bounds(i))
                        .max_decimals(if i < 3 { 3 } else { 2 })
                        .suffix(if i < 3 { " m" } else { "°" }),
                );
            });
        }
        bookmarks(ui, &mut session.draft, &mut session.shots);
        let dirty = session.draft != session.current.camera;
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled_ui(dirty, |ui| primary(ui, "Apply camera"))
                .inner
                .clicked()
            {
                action = Some(Request::Apply(session.draft));
            }
            if regular(ui, "Refresh")
                .on_hover_text("Read the current camera and discard edits.")
                .clicked()
            {
                action = Some(Request::Read);
            }
            if regular(ui, "Restore camera").clicked() {
                action = Some(Request::Restore(session.initial));
            }
        });
        ui.label(note("Restore before disconnecting to return to the first view. Field of view may persist in the simulator."));
        if flat(ui, "Disconnect").clicked() {
            *self = Self::default();
        } else if let Some(target) = action {
            self.start(target);
        }
    }
}
