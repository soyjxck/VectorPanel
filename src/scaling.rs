//! Desktop process owns snapshots and local backups. Optional access requests
//! run once, with no registry write implementation linked into the UI.
mod access;
mod broker;
mod change;
mod format;
mod registry;
mod trust;
use crate::{hardware, supersampling, updater};
pub use access::handle_command;
use anyhow::{Context, Result, ensure};
use chrono::Local;
use format::Raw;
pub use format::{CLASSIC, DlFactors, Factor, State};
use registry::compatible;
#[cfg(test)]
use registry::{ROOT, path};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};
const VERSION: u32 = 1;
const LIMIT: u64 = 16 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Backup {
    pub stamp: String,
    pub automatic: bool,
    pub state: State,
    /// Whether apply() would accept it over the snapshot it was listed for.
    pub restorable: bool,
}

// Captures contain only the NVIDIA scaling fields. No arbitrary registry
// paths or value names are accepted, even from a manually edited file.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    stamp: String,
    automatic: bool,
    driver: String,
    edid: String,
    raw: Raw,
}

fn dir() -> Result<PathBuf> {
    Ok(updater::data_dir()?.join("scaling"))
}

pub fn read(edid: &str) -> Result<State> {
    registry::read(edid, &hardware::driver_version()?)
}

/// Explicitly requested by the user. No grant or elevated handle is cached.
pub fn read_once(edid: &str) -> Result<State> {
    registry::path(edid)?;
    let state = access::request_read(edid)?;
    ensure!(
        state.edid() == edid,
        "A different monitor responded to the read request"
    );
    verify_target(&state, None)?;
    Ok(state)
}

fn save(dir: &Path, state: &State, automatic: bool) -> Result<()> {
    let time = Local::now();
    let record = File {
        version: VERSION,
        stamp: time.to_rfc3339(),
        automatic,
        driver: state.driver.clone(),
        edid: state.edid().into(),
        raw: state.raw.clone(),
    };
    fs::create_dir_all(dir).context("Cannot create the scaling backup directory")?;
    // The random suffix permits simultaneous captures within the same tick.
    let mut temp = tempfile::Builder::new()
        .prefix(&format!(
            "scaling-{}-",
            time.to_utc().format("%Y%m%dT%H%M%S%9f")
        ))
        .tempfile_in(dir)?;
    serde_json::to_writer_pretty(&mut temp, &record)?;
    temp.as_file().sync_all()?;
    let to = temp.path().with_extension("json");
    temp.persist_noclobber(&to)
        .context("Unable to publish a new scaling backup")?;
    let saved = load(&to, state)?;
    ensure!(&saved.state == state, "Could not verify the scaling backup");
    Ok(())
}

fn load(path: &Path, current: &State) -> Result<Backup> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "Scaling backup is too large");
    let f: File = serde_json::from_slice(&bytes)?;
    ensure!(f.version == VERSION, "Unknown scaling backup version");
    let stamp = chrono::DateTime::parse_from_rfc3339(&f.stamp)?
        .format("%d %b %Y, %H:%M:%S")
        .to_string();
    let state = State::parse(&f.edid, &f.driver, f.raw)?;
    compatible(current, &state)?;
    Ok(Backup {
        stamp,
        automatic: f.automatic,
        restorable: change::Change::new(current, &state).is_ok(),
        state,
    })
}

fn list(dir: &Path, current: &State) -> Result<Vec<Backup>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let mut paths = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("scaling-") && name.ends_with(".json") && entry.file_type()?.is_file() {
            paths.push(entry.path());
        }
    }
    paths.sort_unstable_by(|a, b| b.cmp(a));
    Ok(paths
        .iter()
        .filter_map(|path| load(path, current).ok())
        .collect())
}

pub fn backups(current: &State) -> Result<Vec<Backup>> {
    list(&dir()?, current)
}

/// A snapshot describes the driver it was read from.
pub fn same_driver(state: &State) -> bool {
    hardware::driver_version().is_ok_and(|version| version == state.driver)
}

/// Match the adapter owning this output, not another GPU in the PC.
pub fn offers_dl(out: &supersampling::Output, current: &State) -> bool {
    dl_candidate(&out.screen.adapter, &current.driver)
}

fn dl_candidate(adapter: &str, driver: &str) -> bool {
    let Some((major, minor)) = driver.split_once('.') else {
        return false;
    };
    if minor.len() != 2 || !minor.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let (Ok(major), Ok(minor)) = (major.parse::<u32>(), minor.parse::<u32>()) else {
        return false;
    };
    adapter
        .to_ascii_uppercase()
        .starts_with("NVIDIA GEFORCE RTX ")
        && (major, minor) >= (511, 23)
}

fn verify_target(current: &State, desired: Option<&State>) -> Result<String> {
    ensure!(
        hardware::driver_version()? == current.driver,
        "NVIDIA driver changed. Refresh first."
    );
    let outputs = supersampling::detect()?;
    let mut matches = outputs
        .iter()
        .filter(|o| o.edid.as_deref() == Some(current.edid()));
    let output = matches
        .next()
        .context("Monitor was disconnected or changed. Refresh first.")?;
    ensure!(
        matches.next().is_none(),
        "Multiple displays match this scaling configuration"
    );
    if let Some(next) = desired
        && next
            .factors()
            .iter()
            .any(|f| f.dl && !current.factors().contains(f))
    {
        ensure!(
            offers_dl(output, current),
            "DLDSR needs a display driven by a GeForce RTX GPU and a compatible driver."
        );
    }
    let mode = output.screen.current;
    ensure!(
        desired.is_none() || (mode.width, mode.height) == output.native,
        "Switch to the monitor's native resolution before writing DSR settings"
    );
    Ok(format!(
        "{}  ·  {} × {}",
        output.screen.device_name(),
        output.native.0,
        output.native.1
    ))
}

pub fn capture(current: &State) -> Result<()> {
    // Save the snapshot that was displayed. Refreshing a protected snapshot
    // would need another UAC request, which must always be explicit.
    verify_target(current, None)?;
    save(&dir()?, current, false)
}

pub fn apply(current: &State, desired: &State) -> Result<()> {
    let change = change::Change::new(current, desired)?;
    verify_target(current, Some(desired))?;
    // Fail before saving a backup for a request that can't be made.
    trust::check(&std::env::current_exe()?)?;
    // The user process writes its own backup. No privileged process opens
    // a user-provided file. The helper checks these same bytes again.
    save(&dir()?, current, true).context("Backup failed. No scaling changes were made.")?;
    access::request_write(change)
}

#[cfg(feature = "ui-smoke-test")]
pub fn demo_state() -> State {
    let data: Vec<u8> = [0x1dbu32, 32, 0, 0, 0, 10, 28, 0x122]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let row: Vec<u8> = [0x2dbu32, 28, 0, 0, 0, 0, 0xf9]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    State::parse(
        "TST1234_01_07E8_22",
        "600.00",
        Raw {
            data,
            multipliers: Some(row.repeat(10)),
        },
    )
    .unwrap()
    .with_smoothness(33)
    .unwrap()
    .with_dl_factors(DlFactors {
        x178: true,
        x225: false,
    })
    .unwrap()
}

#[cfg(all(test, target_os = "windows", target_arch = "x86_64"))]
mod readback;
#[cfg(test)]
mod tests;
