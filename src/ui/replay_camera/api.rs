//! Riot Replay API, scoped to one explicitly connected replay process.
//! https://developer.riotgames.com/docs/lol#game-client-api_replay-api
use anyhow::{Result, ensure};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io::Read,
    num::NonZeroU32,
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct Vector {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vector {
    fn within(self, limit: f32) -> bool {
        [self.x, self.y, self.z].iter().all(|v| v.abs() <= limit)
    }

    fn near(self, other: Self) -> bool {
        (self.x - other.x).abs() < 0.1
            && (self.y - other.y).abs() < 0.1
            && (self.z - other.z).abs() < 0.1
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Camera {
    pub camera_mode: String,
    pub camera_position: Vector,
    pub camera_rotation: Vector,
    pub field_of_view: f32,
}

impl Camera {
    fn valid(&self) -> bool {
        (1..=48).contains(&self.camera_mode.len())
            && self
                .camera_mode
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b" _-.".contains(&c))
            && self.camera_position.within(1_000_000.)
            && self.camera_rotation.within(360.)
            && self.field_of_view > 0.
            && self.field_of_view < 180.
    }

    // A running replay may have moved between refreshes. Only submit edited
    // properties, except for an explicit restore of the original camera.
    fn changes(&self, before: Option<&Self>) -> Value {
        let mut fields = json!({});
        if before.is_none_or(|c| c.camera_mode != self.camera_mode) {
            fields["cameraMode"] = json!(self.camera_mode);
        }
        if before.is_none_or(|c| c.camera_position != self.camera_position) {
            fields["cameraPosition"] = json!(self.camera_position);
        }
        if before.is_none_or(|c| c.camera_rotation != self.camera_rotation) {
            fields["cameraRotation"] = json!(self.camera_rotation);
        }
        if before.is_none_or(|c| c.field_of_view != self.field_of_view) {
            fields["fieldOfView"] = json!(self.field_of_view);
        }
        fields
    }

    fn accepted(&self, requested: &Self, fields: &Value) -> bool {
        (fields.get("cameraMode").is_none()
            || self
                .camera_mode
                .eq_ignore_ascii_case(&requested.camera_mode))
            && (fields.get("cameraPosition").is_none()
                || self.camera_position.near(requested.camera_position))
            && (fields.get("cameraRotation").is_none()
                || self.camera_rotation.near(requested.camera_rotation))
            && (fields.get("fieldOfView").is_none()
                || (self.field_of_view - requested.field_of_view).abs() < 0.05)
    }
}

#[derive(Deserialize)]
struct Game {
    #[serde(rename = "processID")]
    process: NonZeroU32,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Playback {
    pub paused: bool,
    pub time: f32,
    pub length: f32,
}

#[derive(Clone, Debug)]
pub(super) struct Snapshot {
    process: NonZeroU32,
    pub playback: Playback,
    pub camera: Camera,
}

pub(super) enum Command {
    Connect,
    Refresh,
    Pause(bool),
    Apply(Camera),
    Restore(Camera),
}

pub(super) struct Reply {
    pub snapshot: Snapshot,
    pub warning: Option<&'static str>,
    pub confirmation: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Endpoint {
    Game,
    Playback,
    Render,
}

fn decode(reader: impl Read) -> Result<Value> {
    const LIMIT: u64 = 64 * 1024;
    let mut data = Vec::new();
    reader.take(LIMIT + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= LIMIT, "Replay response too large");
    Ok(serde_json::from_slice(&data)?)
}

pub(super) fn run(previous: Option<Snapshot>, command: Command) -> Result<Reply> {
    ensure!(!cfg!(any(test, feature = "ui-smoke-test")), "Offline test");
    const TIMEOUT: Duration = Duration::from_millis(1200);
    let deadline = Instant::now() + Duration::from_secs(5);
    let root = reqwest::Certificate::from_pem(include_bytes!("../highlights/riotgames.pem"))?;
    let client = Client::builder()
        .tls_built_in_root_certs(false)
        .add_root_certificate(root)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .https_only(true)
        .timeout(TIMEOUT)
        .build()?;
    exchange(previous.as_ref(), command, |endpoint, body| {
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .min(TIMEOUT);
        ensure!(!timeout.is_zero(), "Replay request timed out");
        let url = match endpoint {
            Endpoint::Game => "https://127.0.0.1:2999/replay/game",
            Endpoint::Playback => "https://127.0.0.1:2999/replay/playback",
            Endpoint::Render => "https://127.0.0.1:2999/replay/render",
        };
        if let Some(body) = body {
            let response = client.post(url).timeout(timeout).json(&body).send()?;
            ensure!(response.status().is_success(), "Replay rejected change");
            // A POST may have no body. Always verify via a fresh GET.
            Ok(Value::Null)
        } else {
            let response = client.get(url).timeout(timeout).send()?;
            ensure!(response.status().is_success(), "Replay unavailable");
            decode(response)
        }
    })
}

fn exchange(
    previous: Option<&Snapshot>,
    command: Command,
    mut request: impl FnMut(Endpoint, Option<Value>) -> Result<Value>,
) -> Result<Reply> {
    ensure!(
        previous.is_some() || matches!(command, Command::Connect),
        "Connect first"
    );
    let process = serde_json::from_value::<Game>(request(Endpoint::Game, None)?)?.process;
    if let Some(last) = previous {
        ensure!(last.process == process, "Replay changed");
    }
    let playback = |response| -> Result<Playback> {
        let state: Playback = serde_json::from_value(response)?;
        ensure!(
            state.time.is_finite() && state.length.is_finite() && state.length > 0.,
            "Replay not ready"
        );
        Ok(state)
    };
    let mut state = playback(request(Endpoint::Playback, None)?)?;
    let write = match &command {
        Command::Connect | Command::Refresh => None,
        Command::Pause(paused) => Some((Endpoint::Playback, json!({ "paused": paused }))),
        Command::Apply(camera) | Command::Restore(camera) => {
            ensure!(camera.valid(), "Invalid camera");
            let before = previous.filter(|_| matches!(command, Command::Apply(_)));
            let fields = camera.changes(before.map(|last| &last.camera));
            ensure!(fields != json!({}), "No camera changes");
            Some((Endpoint::Render, fields))
        }
    };
    let verify = |response| -> Result<()> {
        let current: Game = serde_json::from_value(response)?;
        ensure!(current.process == process, "Replay changed");
        Ok(())
    };
    if let Some((endpoint, fields)) = &write {
        // Loading a different replay can restart the client during a read.
        verify(request(Endpoint::Game, None)?)?;
        request(*endpoint, Some(fields.clone()))?;
        state = playback(request(Endpoint::Playback, None)?)?;
    }
    let camera: Camera = serde_json::from_value(request(Endpoint::Render, None)?)?;
    ensure!(camera.valid(), "Unsupported camera");
    verify(request(Endpoint::Game, None)?)?;
    let warning = match (&command, write) {
        (Command::Pause(paused), _) if *paused != state.paused => {
            Some("Playback changed in the game. Refresh to check again.")
        }
        (Command::Apply(view) | Command::Restore(view), Some((_, fields)))
            if !camera.accepted(view, &fields) =>
        {
            Some(
                "The replay returned a different camera. Select the camera in-game, then refresh. Pause for precise adjustments.",
            )
        }
        _ => None,
    };
    Ok(Reply {
        snapshot: Snapshot {
            process,
            playback: state,
            camera,
        },
        warning,
        confirmation: match command {
            Command::Connect => "Connected to this replay.",
            Command::Refresh => "Replay refreshed.",
            Command::Pause(true) => "Playback paused.",
            Command::Pause(false) => "Playback resumed.",
            Command::Apply(_) => "Camera updated.",
            Command::Restore(_) => "Starting camera restored.",
        },
    })
}
