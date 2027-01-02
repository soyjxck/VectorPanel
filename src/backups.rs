//! Immutable JSON snapshots of the individual settings VectorPanel can edit.
//! A restore returns a proposed batch for review. It never writes to the driver.

use crate::profiles::{self, Change, Snapshot};
use anyhow::{Context, Result, ensure};
use chrono::Local;
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path};

const FORMAT: u32 = 1;
const MAX_BYTES: u64 = 64 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backup {
    format: u32,
    pub stamp: String,
    pub driver: String,
    pub snapshot: Snapshot,
    pub automatic: bool,
}

impl Backup {
    fn validate(&self) -> Result<()> {
        ensure!(self.format == FORMAT, "Unsupported backup format");
        for field in [&self.stamp, &self.driver, &self.snapshot.profile] {
            ensure!(
                !field.trim().is_empty()
                    && field.len() < 8192
                    && !field.chars().any(char::is_control),
                "Invalid backup metadata"
            );
        }
        ensure!(
            !(self.snapshot.named && self.snapshot.exe.is_some()),
            "Ambiguous profile target"
        );
        if let Some(exe) = &self.snapshot.exe {
            profiles::program_name(exe)?;
            ensure!(
                exe.encode_utf16().count() < 2048,
                "Executable path is too long"
            );
        }
        let settings = &self.snapshot.settings;
        ensure!(
            !settings.is_empty() && settings.len() <= profiles::SPECS.len(),
            "Invalid backup setting count"
        );
        for (index, setting) in settings.iter().enumerate() {
            ensure!(
                profiles::spec(setting.id).is_some(),
                "Unknown setting in backup"
            );
            ensure!(
                !settings[..index].iter().any(|s| s.id == setting.id),
                "Duplicate setting in backup"
            );
        }
        Ok(())
    }
}

pub fn save(dir: &Path, driver: &str, snapshot: &Snapshot, automatic: bool) -> Result<()> {
    let now = Local::now();
    let backup = Backup {
        format: FORMAT,
        stamp: now.format("%d %b %Y, %H:%M:%S").to_string(),
        driver: driver.to_owned(),
        snapshot: snapshot.clone(),
        automatic,
    };
    backup.validate()?;
    fs::create_dir_all(dir).context("Could not create the backup directory")?;

    // Write beside the destination so publishing never crosses filesystems.
    // UTC keeps filename order stable across daylight saving time transitions.
    let prefix = format!("profile-{}-", now.to_utc().format("%Y%m%dT%H%M%S%9f"));
    let mut temp = tempfile::Builder::new()
        .prefix(&prefix)
        .suffix(".tmp")
        .tempfile_in(dir)?;
    serde_json::to_writer_pretty(&mut temp, &backup)?;
    temp.as_file().sync_all()?;
    let destination = temp.path().with_extension("json");
    temp.persist_noclobber(destination)
        .context("Could not publish the backup file")?;
    Ok(())
}

fn load(path: &Path) -> Result<Backup> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_BYTES, "Backup file is too large");
    let backup: Backup = serde_json::from_slice(&bytes)?;
    backup.validate()?;
    Ok(backup)
}

/// Newest first. An incomplete or damaged file cannot hide the other backups.
pub fn list(dir: &Path) -> Result<(Vec<Backup>, usize)> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((vec![], 0)),
        Err(error) => return Err(error.into()),
    };
    let mut files = Vec::new();
    let mut skipped = 0;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            if entry.file_type().is_ok_and(|kind| kind.is_file()) {
                files.push(path);
            } else {
                skipped += 1;
            }
        }
    }
    files.sort_unstable_by(|a, b| b.cmp(a));
    let mut backups = vec![];
    for path in files {
        match load(&path) {
            Ok(backup) => backups.push(backup),
            Err(_) => skipped += 1,
        }
    }
    Ok((backups, skipped))
}

/// Also returns the saved overrides that this driver or GPU doesn't offer.
fn plan(saved: &Snapshot, current: &Snapshot) -> Result<(Vec<Change>, Vec<&'static str>)> {
    ensure!(
        saved.named == current.named
            && saved.profile == current.profile
            && saved.exe == current.exe,
        "The driver now maps this program to a different profile. Restore cancelled."
    );
    // Historical inherited values must remain inherited, even if the global
    // profile or NVIDIA's built-in defaults have since changed. Custom values
    // can be archived, but the editor only writes known, reversible values.
    let (known, missing): (Vec<_>, Vec<_>) = saved
        .settings
        .iter()
        .partition(|s| current.settings.iter().any(|c| c.id == s.id));
    let changes: Vec<_> = known
        .into_iter()
        .map(|s| Change {
            id: s.id,
            value: s.overridden.then_some(s.value),
        })
        .collect();
    let skipped = missing
        .into_iter()
        .filter(|s| s.overridden)
        .filter_map(|s| Some(profiles::spec(s.id)?.name))
        .collect();
    Ok((profiles::validate(current, &changes)?, skipped))
}

pub struct Restore {
    pub snapshot: Snapshot,
    pub changes: Vec<Change>,
    /// Saved overrides that this driver or GPU doesn't offer.
    pub skipped: Vec<&'static str>,
}

pub fn restore(backup: &Backup) -> Result<Restore> {
    backup.validate()?;
    let snapshot = profiles::reload(&backup.snapshot)?;
    let (changes, skipped) = plan(&backup.snapshot, &snapshot)?;
    Ok(Restore {
        snapshot,
        changes,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::{SPECS, Setting};

    fn snapshot() -> Snapshot {
        Snapshot {
            named: false,
            exe: None,
            profile: "Global".to_owned(),
            settings: vec![
                Setting {
                    id: SPECS[0].id,
                    value: 120,
                    overridden: true,
                    implicit: false,
                },
                Setting {
                    id: SPECS[1].id,
                    value: SPECS[1].choices[0].0,
                    overridden: false,
                    implicit: false,
                },
            ],
        }
    }

    #[test]
    fn round_trip_keeps_both_versions_and_skips_corrupt_files() -> Result<()> {
        let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let dir = root.path().join("backups");
        assert!(list(&dir)?.0.is_empty());
        let before = snapshot();
        save(&dir, "621.40", &before, false)?;
        std::thread::sleep(std::time::Duration::from_millis(20));
        save(&dir, "621.47", &before, true)?;
        fs::write(dir.join("bad.json"), "not JSON")?;
        fs::write(dir.join("leftover.tmp"), "incomplete")?;
        fs::write(dir.join("large.json"), vec![0; MAX_BYTES as usize + 1])?;
        let (backups, skipped) = list(&dir)?;
        assert_eq!(skipped, 2);
        assert_eq!(backups.len(), 2);
        assert!(backups[0].automatic);
        assert_eq!(backups[0].driver, "621.47");
        assert!(!backups[1].automatic);
        assert_eq!(backups[1].snapshot, before);
        assert!(dir.join("bad.json").exists());
        Ok(())
    }

    #[test]
    fn old_backups_and_named_profiles_stay_distinct() -> Result<()> {
        let before = snapshot();
        let mut data = serde_json::to_value(&before)?;
        data.as_object_mut().unwrap().remove("named");
        for v in data["settings"].as_array_mut().unwrap() {
            v.as_object_mut().unwrap().remove("implicit");
        }
        let old: Snapshot = serde_json::from_value(data)?;
        assert_eq!(old, before);
        let mut named = before.clone();
        named.named = true;
        assert!(plan(&old, &named).is_err());
        assert!(plan(&named, &old).is_err());
        let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        save(root.path(), "test", &named, true)?;
        assert_eq!(list(root.path())?.0[0].snapshot, named);
        Ok(())
    }

    #[test]
    fn restore_changes_only_saved_overrides() -> Result<()> {
        let saved = snapshot();
        let mut current = saved.clone();
        current.settings[0].overridden = false;
        current.settings[1].overridden = true;
        current.settings.push(Setting {
            id: SPECS[2].id,
            value: SPECS[2].choices[0].0,
            overridden: true,
            implicit: false,
        });
        let (changes, skipped) = plan(&saved, &current)?;
        assert!(skipped.is_empty());
        assert_eq!(
            changes,
            vec![
                Change {
                    id: SPECS[0].id,
                    value: Some(120)
                },
                Change {
                    id: SPECS[1].id,
                    value: None
                },
            ]
        );
        let mut inherited = saved.clone();
        inherited.settings[1].value = SPECS[1].choices[1].0;
        assert!(plan(&saved, &inherited)?.0.is_empty());
        Ok(())
    }

    #[test]
    fn restore_skips_settings_this_driver_lacks_and_names_lost_overrides() -> Result<()> {
        let mut saved = snapshot();
        let mut current = saved.clone();
        current.settings[0].overridden = false;
        // The second setting was never overridden, so nothing is lost.
        current.settings.truncate(1);
        let (changes, skipped) = plan(&saved, &current)?;
        assert_eq!(changes.len(), 1);
        assert!(skipped.is_empty());
        saved.settings[1].overridden = true;
        let (changes, skipped) = plan(&saved, &current)?;
        assert_eq!(changes.len(), 1);
        assert_eq!(skipped, [SPECS[1].name]);
        Ok(())
    }

    #[test]
    fn restore_refuses_mismatched_profiles_duplicates_and_unknown_values() {
        let current = snapshot();
        let mut changed = current.clone();
        changed.exe = Some("test.exe".into());
        assert!(plan(&changed, &current).is_err());
        changed.exe = None;
        changed.profile = "Other".into();
        assert!(plan(&changed, &current).is_err());
        changed = current.clone();
        changed.settings.push(changed.settings[0].clone());
        assert!(plan(&changed, &current).is_err());
        changed = current.clone();
        changed.settings[0].value = u32::MAX;
        assert!(plan(&changed, &current).is_err());
        // A read-only custom override should never prevent an unrelated edit.
        assert!(plan(&changed, &changed).unwrap().0.is_empty());
        assert!(plan(&current, &changed).is_err());
    }

    #[test]
    #[ignore = "Requires an installed NVIDIA graphics driver"]
    fn live_read_only_backup_preview() -> Result<()> {
        let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let global = profiles::read(None)?;
        save(root.path(), "test", &global, false)?;
        let (backups, skipped) = list(root.path())?;
        assert_eq!(skipped, 0);
        let plan = restore(&backups[0])?;
        assert_eq!(plan.snapshot, global);
        assert!(plan.changes.is_empty() && plan.skipped.is_empty());
        Ok(())
    }
}
