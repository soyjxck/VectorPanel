//! Write only local, known game configuration files. The catalog can supply
//! menu choices but never a path, an XML selector or a program to run.
mod bethesda;
mod cyberpunk;
#[cfg(test)]
mod expanded_tests;
mod fallout;
mod ini;
mod rockstar;
#[cfg(test)]
mod tests;
mod unreal;

use crate::{catalog::Setting, running, updater};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    ops::Range,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use windows::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{
        FOLDERID_Documents, FOLDERID_LocalAppData, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath,
    },
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
};

const MAX: u64 = 4 * 1024 * 1024;

#[derive(Debug)]
struct Edit {
    range: Range<usize>,
    replacement: String,
}

#[derive(Debug)]
pub struct Mapping {
    pub current: String,
    edits: Vec<Edit>,
}
impl Mapping {
    pub fn changed(&self) -> bool {
        !self.edits.is_empty()
    }
}

struct Target {
    path: PathBuf,
    processes: &'static [&'static str],
}

type Location = (windows::core::GUID, &'static str, &'static [&'static str]);

// Keep discovery independent of the filesystem. Only opening a specific game
// resolves a known folder and reads the one file allowed for that title.
pub fn supports(id: &str) -> bool {
    location(id).is_some()
}

fn location(id: &str) -> Option<Location> {
    Some(match id {
        "cyberpunk-2077" => (
            FOLDERID_LocalAppData,
            r"CD Projekt Red\Cyberpunk 2077\UserSettings.json",
            &["Cyberpunk2077.exe", "REDlauncher.exe"],
        ),
        "red-dead-redemption-2" => (
            FOLDERID_Documents,
            r"Rockstar Games\Red Dead Redemption 2\Settings\system.xml",
            &["RDR2.exe", "PlayRDR2.exe"],
        ),
        "grand-theft-auto-v-legacy" => (
            FOLDERID_Documents,
            r"Rockstar Games\GTA V\settings.xml",
            &["GTA5.exe", "GTAVLauncher.exe", "PlayGTAV.exe"],
        ),
        "fallout-4" => (
            FOLDERID_Documents,
            r"My Games\Fallout4\Fallout4Prefs.ini",
            &["Fallout4.exe", "Fallout4Launcher.exe"],
        ),
        "skyrim-special-edition" => (
            FOLDERID_Documents,
            r"My Games\Skyrim Special Edition\SkyrimPrefs.ini",
            &["SkyrimSE.exe", "SkyrimSELauncher.exe", "skse64_loader.exe"],
        ),
        "starfield" => (
            FOLDERID_Documents,
            r"My Games\Starfield\StarfieldPrefs.ini",
            &["Starfield.exe", "sfse_loader.exe"],
        ),
        _ => unreal::game(id)?.location,
    })
}

fn target(id: &str) -> Result<Option<Target>> {
    let Some((folder, relative, processes)) = location(id) else {
        return Ok(None);
    };
    // SAFETY: copy the shell-owned, NUL-terminated string before freeing it.
    let root = unsafe {
        let ptr = SHGetKnownFolderPath(&folder, KF_FLAG_DONT_VERIFY, None)?;
        let value = ptr.to_string();
        CoTaskMemFree(Some(ptr.0.cast()));
        PathBuf::from(value?)
    };
    ensure!(
        root.is_absolute() && !root.as_os_str().to_string_lossy().starts_with(r"\"),
        "Only local game files can be edited."
    );
    Ok(Some(Target {
        path: root.join(relative),
        processes,
    }))
}

fn plan(id: &str, text: &str, choices: &[(&str, &str)]) -> Result<Vec<Option<Mapping>>> {
    let mappings = match id {
        "cyberpunk-2077" => cyberpunk::plan(id, text, choices),
        "red-dead-redemption-2" | "grand-theft-auto-v-legacy" => rockstar::plan(id, text, choices),
        "fallout-4" => fallout::plan(id, text, choices),
        "skyrim-special-edition" | "starfield" => bethesda::plan(id, text, choices),
        _ => unreal::game(id)
            .context("This title is view only.")?
            .plan(text, choices),
    }?;
    ensure!(mappings.len() == choices.len(), "Incomplete mapping");
    Ok(mappings)
}

fn digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn load_file(path: &Path) -> Result<(File, String)> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "The settings file must be a regular local file."
    );
    let f = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .open(path)?;
    let mut text = String::new();
    (&f).take(MAX + 1).read_to_string(&mut text)?;
    ensure!(
        !text.is_empty() && text.len() as u64 <= MAX,
        "Unexpected game settings size"
    );
    Ok((f, text))
}

pub struct Config {
    id: String,
    target: Target,
    before: String,
    dir: PathBuf,
    pub mappings: Vec<Option<Mapping>>,
    restore: Option<PathBuf>,
}

pub struct Review {
    pub changes: Vec<(String, String, String)>,
    pub restoring: bool,
    replacement: String,
    expected: String,
}

impl Config {
    pub fn open(id: &str, settings: &[Setting]) -> Result<Option<Self>> {
        let Some(target) = target(id)? else {
            return Ok(None);
        };
        let dir = updater::data_dir()?.join("game-backups").join(id);
        Self::load(id, target, dir, settings).map(Some)
    }
    fn load(id: &str, target: Target, dir: PathBuf, settings: &[Setting]) -> Result<Self> {
        let (_, before) = load_file(&target.path).with_context(|| {
            format!(
                "Cannot read {}. Start the game once, then close it and reload.",
                target.path.display()
            )
        })?;
        let choices = settings
            .iter()
            .map(|s| (s.label.as_str(), s.value.as_str()))
            .collect::<Vec<_>>();
        let mut mappings = plan(id, &before, &choices)?;
        for (setting, slot) in settings.iter().zip(&mut mappings) {
            if setting.unavailable {
                *slot = None;
            }
        }
        let key = format!("-{}-", digest(&before));
        let restore = match fs::read_dir(&dir) {
            Ok(list) => list
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|v| v.to_str())
                        .is_some_and(|v| v.contains(&key) && v.ends_with(".bak"))
                })
                .max(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            id: id.to_owned(),
            target,
            dir,
            before,
            mappings,
            restore,
        })
    }
    pub fn path(&self) -> &Path {
        &self.target.path
    }
    pub fn backup_dir(&self) -> &Path {
        &self.dir
    }
    pub fn can_restore(&self) -> bool {
        self.restore.is_some()
    }

    pub fn review(&self, settings: &[Setting], selected: &[bool]) -> Result<Review> {
        ensure!(
            settings.len() == self.mappings.len() && selected.len() == settings.len(),
            "Settings selection changed."
        );
        let mut edits = vec![];
        let mut changes = vec![];
        for ((setting, slot), &want) in settings.iter().zip(&self.mappings).zip(selected) {
            if !want {
                continue;
            }
            let mapping = slot.as_ref().context("Unsupported setting")?;
            ensure!(
                mapping.changed() && !setting.unavailable,
                "Invalid selection"
            );
            changes.push((
                setting.label.clone(),
                mapping.current.clone(),
                setting.value.clone(),
            ));
            edits.extend(&mapping.edits);
        }
        ensure!(!edits.is_empty(), "Select a change first.");
        let replacement = apply_edits(&self.before, edits)?;
        let checked: Vec<_> = changes
            .iter()
            .map(|(key, _, to)| (key.as_str(), to.as_str()))
            .collect();
        let mapped = plan(&self.id, &replacement, &checked)?;
        for (item, (key, _, _)) in mapped.iter().zip(&changes) {
            ensure!(
                item.as_ref().is_some_and(|m| !m.changed()),
                "Could not verify {key} in the preview. No changes made."
            );
        }
        Ok(Review {
            changes,
            restoring: false,
            replacement,
            expected: digest(&self.before),
        })
    }
    pub fn restore_review(&self) -> Result<Review> {
        let backup = self
            .restore
            .as_ref()
            .context("No backup matches this file")?;
        let (_, replacement) = load_file(backup)?;
        let expected = digest(&self.before);
        ensure!(
            backup
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.ends_with(&format!("-{expected}-{}.bak", digest(&replacement)))),
            "Backup contents have changed."
        );
        plan(&self.id, &replacement, &[])?;
        Ok(Review {
            changes: vec![],
            restoring: true,
            replacement,
            expected,
        })
    }

    pub fn commit(&self, review: Review) -> Result<PathBuf> {
        ensure!(
            review.expected == digest(&self.before),
            "The preview is stale."
        );
        running::ensure_closed(self.target.processes)?;
        let path = self.path();
        let (lock, current) = load_file(path)?;
        ensure!(
            current == self.before,
            "Game settings changed since preview. Reload before applying."
        );
        ensure!(
            review.replacement != current && review.replacement.len() as u64 <= MAX,
            "Invalid replacement."
        );
        plan(&self.id, &review.replacement, &[])?;
        // Keep a byte-identical backup, including when undoing an earlier change.
        fs::create_dir_all(&self.dir)?;
        let name = format!(
            "{}-{}-{}.bak",
            chrono::Utc::now().format("%Y%m%dT%H%M%S%f"),
            digest(&review.replacement),
            review.expected
        );
        let backup = self.dir.join(name);
        let mut saved = tempfile::NamedTempFile::new_in(&self.dir)?;
        saved.write_all(current.as_bytes())?;
        saved.as_file().sync_all()?;
        drop(saved.persist_noclobber(&backup)?);
        ensure!(
            load_file(&backup)?.1 == current,
            "Backup verification failed."
        );
        let mut temp =
            tempfile::NamedTempFile::new_in(path.parent().context("Missing game directory")?)?;
        temp.write_all(review.replacement.as_bytes())?;
        temp.as_file().sync_all()?;
        running::ensure_closed(self.target.processes)?;
        ensure!(
            load_file(path)?.1 == current,
            "File changed while applying. Reload and review again."
        );
        // Windows requires closing the original handle before replacing it.
        drop(lock);
        drop(
            temp.persist(path)
                .context("Could not replace game settings")?,
        );
        ensure!(
            load_file(path)?.1 == review.replacement,
            "Could not verify the write. Backup saved at {}",
            backup.display()
        );
        Ok(backup)
    }
}

fn apply_edits(before: &str, mut edits: Vec<&Edit>) -> Result<String> {
    let mut after = before.to_owned();
    edits.sort_by_key(|edit| edit.range.start);
    let mut limit = before.len();
    for edit in edits.into_iter().rev() {
        ensure!(
            edit.range.end <= limit
                && !edit.range.is_empty()
                && before.get(edit.range.clone()).is_some(),
            "Two settings conflict or the file layout changed. Select fewer changes."
        );
        after.replace_range(edit.range.clone(), &edit.replacement);
        limit = edit.range.start;
    }
    Ok(after)
}
