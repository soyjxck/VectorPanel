//! Write only local, known game configuration files. The catalog can supply
//! menu choices but never a path, an XML selector or a program to run.
mod bethesda;
mod cyberpunk;
mod elden;
#[cfg(test)]
mod expanded_tests;
mod fallout;
mod ini;
mod racing;
mod rockstar;
#[cfg(test)]
mod tests;
mod unreal;
mod xml;

use crate::{catalog::Setting, running, updater};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    ops::Range,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use windows::Win32::{
    System::Com::CoTaskMemFree,
    UI::Shell::{
        FOLDERID_Documents, FOLDERID_LocalAppData, FOLDERID_RoamingAppData, KF_FLAG_DONT_VERIFY,
        SHGetKnownFolderPath,
    },
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
};

const MAX: u64 = 4 * 1024 * 1024;
// Hash characters in a backup name. Long profile names must stay below the
// Windows path limit.
const SHORT: usize = 16;

#[derive(Debug)]
struct Edit {
    range: Range<usize>,
    replacement: String,
}

#[derive(Debug)]
pub struct Mapping {
    pub current: String,
    /// The requested value as the game's menu shows it.
    pub target: String,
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
        "elden-ring" => (
            FOLDERID_RoamingAppData,
            r"EldenRing\GraphicsConfig.xml",
            &["eldenring.exe", "start_protected_game.exe"],
        ),
        "elden-ring-nightreign" => (
            FOLDERID_RoamingAppData,
            r"Nightreign\GraphicsConfig.xml",
            &["nightreign.exe", "start_protected_game.exe"],
        ),
        "assetto-corsa" => (
            FOLDERID_Documents,
            r"Assetto Corsa\cfg\video.ini",
            &[
                "acs.exe",
                "acs_x86.exe",
                "AssettoCorsa.exe",
                "Content Manager.exe",
            ],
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Store {
    Steam,
    Gog,
}

// The GOG release keeps its files in a folder of its own.
fn gog_path(id: &str, path: &Path) -> Option<PathBuf> {
    if id != "skyrim-special-edition" {
        return None;
    }
    let folder = path.parent()?.with_file_name("Skyrim Special Edition GOG");
    Some(folder.join(path.file_name()?))
}

/// The file to edit, and whether both exist. Unless one is chosen, take the
/// one written last. A game saves its preferences whenever it is played.
fn pick_store(steam: &Path, gog: &Path, wanted: Option<Store>) -> (Store, bool) {
    let written = |path: &Path| {
        let meta = fs::symlink_metadata(path).ok()?;
        meta.is_file().then(|| meta.modified().ok())?
    };
    match (written(steam), written(gog)) {
        (Some(a), Some(b)) => {
            let latest = if b > a { Store::Gog } else { Store::Steam };
            (wanted.unwrap_or(latest), true)
        }
        (None, Some(_)) => (Store::Gog, false),
        _ => (Store::Steam, false),
    }
}

fn plan(id: &str, text: &str, choices: &[(&str, &str)]) -> Result<Vec<Option<Mapping>>> {
    let mappings = match id {
        "cyberpunk-2077" => cyberpunk::plan(id, text, choices),
        "red-dead-redemption-2" | "grand-theft-auto-v-legacy" => rockstar::plan(id, text, choices),
        "fallout-4" => fallout::plan(id, text, choices),
        "skyrim-special-edition" | "starfield" => bethesda::plan(id, text, choices),
        "elden-ring" | "elden-ring-nightreign" => elden::plan(id, text, choices),
        "assetto-corsa" => racing::plan(text, choices),
        _ => unreal::game(id)
            .context("This title is view only.")?
            .plan(text, choices),
    }?;
    ensure!(mappings.len() == choices.len(), "Incomplete mapping");
    Ok(mappings)
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

// Elden Ring can save UTF-16LE with a BOM. Always hash and back up the
// original bytes, then use the original encoding for every reviewed edit.
#[derive(Copy, Clone, Eq, PartialEq)]
enum Codec {
    Utf8,
    Utf16Le,
}

impl Codec {
    fn decode(id: &str, bytes: Vec<u8>) -> Result<(Self, String)> {
        if matches!(id, "elden-ring" | "elden-ring-nightreign")
            && let Some(body) = bytes.strip_prefix(&[0xff, 0xfe])
        {
            let (words, tail) = body.as_chunks::<2>();
            ensure!(tail.is_empty(), "Truncated UTF-16 config.");
            let units = words
                .iter()
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect::<Vec<_>>();
            return Ok((Self::Utf16Le, String::from_utf16(&units)?));
        }
        Ok((Self::Utf8, String::from_utf8(bytes)?))
    }
    fn encode(self, text: &str) -> Cow<'_, [u8]> {
        match self {
            Self::Utf8 => Cow::Borrowed(text.as_bytes()),
            Self::Utf16Le => Cow::Owned(
                std::iter::once(0xfeff)
                    .chain(text.encode_utf16())
                    .flat_map(u16::to_le_bytes)
                    .collect(),
            ),
        }
    }
}

fn load_file(path: &Path) -> Result<(File, Vec<u8>)> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "The settings file must be a regular local file."
    );
    let f = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .open(path)?;
    let mut bytes = Vec::new();
    (&f).take(MAX + 1).read_to_end(&mut bytes)?;
    ensure!(
        !bytes.is_empty() && bytes.len() as u64 <= MAX,
        "Unexpected game settings size"
    );
    Ok((f, bytes))
}

/// `<time>-<new>-<old>.bak` holds the file with hash `old`, saved just before
/// `new` replaced it. Restores add `undo` after the time. Up to version 0.15
/// the names had whole hashes and no mark.
struct Backup {
    path: PathBuf,
    undo: bool,
    new: String,
    old: String,
}

impl Backup {
    fn parse(path: PathBuf) -> Option<Self> {
        let mut parts = path
            .file_name()?
            .to_str()?
            .strip_suffix(".bak")?
            .rsplit('-');
        let mut hash = || {
            parts
                .next()
                .filter(|s| {
                    matches!(s.len(), SHORT | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
                })
                .map(str::to_owned)
        };
        let old = hash()?;
        let new = hash()?;
        let undo = parts.next()? == "undo";
        Some(Self {
            path,
            undo,
            new,
            old,
        })
    }
    fn reverts(&self, step: &Self) -> bool {
        self.new[..SHORT] == step.old[..SHORT] && self.old[..SHORT] == step.new[..SHORT]
    }
}

// Replay the history, so that each Restore goes one step further back instead
// of swapping the last two versions. With no step left, it redoes the last one.
fn matching(mut list: Vec<Backup>, current: &str) -> Option<Backup> {
    list.sort_by(|a, b| a.path.cmp(&b.path));
    let mut steps: Vec<usize> = vec![];
    for (i, backup) in list.iter().enumerate() {
        if backup.undo
            && let Some(step) = steps.iter().rposition(|&step| backup.reverts(&list[step]))
        {
            steps.remove(step);
        } else {
            steps.push(i);
        }
    }
    let found = |i: &usize| current.starts_with(&list[*i].new);
    let i = steps
        .into_iter()
        .rev()
        .find(found)
        .or_else(|| (0..list.len()).rev().find(found))?;
    Some(list.swap_remove(i))
}

pub struct Config {
    id: String,
    target: Target,
    before: String,
    codec: Codec,
    fingerprint: String,
    dir: PathBuf,
    pub mappings: Vec<Option<Mapping>>,
    restore: Option<Backup>,
    store: Option<Store>,
}

pub struct Review {
    pub changes: Vec<(String, String, String)>,
    pub restoring: bool,
    replacement: String,
    expected: String,
}

impl Config {
    pub fn open(id: &str, settings: &[Setting]) -> Result<Option<Self>> {
        Self::open_copy(id, settings, None)
    }
    /// `wanted` only matters if the game has a settings file for each store.
    pub fn open_copy(
        id: &str,
        settings: &[Setting],
        wanted: Option<Store>,
    ) -> Result<Option<Self>> {
        let Some(mut target) = target(id)? else {
            return Ok(None);
        };
        let mut folder = id.to_owned();
        let mut store = None;
        if let Some(gog) = gog_path(id, &target.path) {
            let (active, both) = pick_store(&target.path, &gog, wanted);
            store = both.then_some(active);
            if active == Store::Gog {
                target.path = gog;
                folder.push_str("-gog");
            }
        }
        let dir = updater::data_dir()?.join("game-backups").join(folder);
        let mut config = Self::load(id, target, dir, settings)?;
        config.store = store;
        Ok(Some(config))
    }
    fn load(id: &str, target: Target, dir: PathBuf, settings: &[Setting]) -> Result<Self> {
        let (_, before) = load_file(&target.path).with_context(|| {
            format!(
                "Cannot read {}. Start the game once, then close it and reload.",
                target.path.display()
            )
        })?;
        let fingerprint = digest(&before);
        let (codec, before) = Codec::decode(id, before)?;
        let restore = match fs::read_dir(&dir) {
            Ok(list) => {
                let list = list
                    .filter_map(Result::ok)
                    .filter_map(|e| Backup::parse(e.path()))
                    .collect();
                matching(list, &fingerprint)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let mut config = Self {
            id: id.to_owned(),
            target,
            dir,
            before,
            codec,
            fingerprint,
            mappings: Vec::new(),
            restore,
            store: None,
        };
        config.remap(settings)?;
        Ok(config)
    }
    // Slider changes reuse the original snapshot. The usual stale-file check
    // still runs at commit even if the user changes several quality levels.
    pub fn remap(&mut self, settings: &[Setting]) -> Result<()> {
        let choices = settings
            .iter()
            .map(|s| (s.label.as_str(), s.value.as_str()))
            .collect::<Vec<_>>();
        let mut mappings = plan(&self.id, &self.before, &choices)?;
        for (setting, slot) in settings.iter().zip(&mut mappings) {
            if setting.unavailable {
                *slot = None;
            }
        }
        self.mappings = mappings;
        Ok(())
    }
    pub fn path(&self) -> &Path {
        &self.target.path
    }
    pub fn backup_dir(&self) -> &Path {
        &self.dir
    }
    /// The copy in use, if both stores have a settings file for this game.
    pub fn store(&self) -> Option<Store> {
        self.store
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
        let mut checked = vec![];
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
                mapping.target.clone(),
            ));
            checked.push((setting.label.as_str(), setting.value.as_str()));
            edits.extend(&mapping.edits);
        }
        ensure!(!edits.is_empty(), "Select a change first.");
        let replacement = apply_edits(&self.before, edits)?;
        let mapped = plan(&self.id, &replacement, &checked)?;
        for (item, (key, _)) in mapped.iter().zip(&checked) {
            ensure!(
                item.as_ref().is_some_and(|m| !m.changed()),
                "Could not verify {key} in the preview. No changes made."
            );
        }
        Ok(Review {
            changes,
            restoring: false,
            replacement,
            expected: self.fingerprint.clone(),
        })
    }
    pub fn restore_review(&self) -> Result<Review> {
        let backup = self
            .restore
            .as_ref()
            .context("No backup matches this file")?;
        let (_, replacement) = load_file(&backup.path)?;
        let expected = self.fingerprint.clone();
        ensure!(
            expected.starts_with(&backup.new) && digest(&replacement).starts_with(&backup.old),
            "Backup contents have changed."
        );
        let (codec, replacement) = Codec::decode(&self.id, replacement)?;
        ensure!(codec == self.codec, "Backup encoding changed.");
        plan(&self.id, &replacement, &[])?;
        Ok(Review {
            changes: vec![],
            restoring: true,
            replacement,
            expected,
        })
    }

    pub fn commit(&self, review: Review) -> Result<PathBuf> {
        ensure!(review.expected == self.fingerprint, "The preview is stale.");
        running::ensure_closed(self.target.processes)?;
        let path = self.path();
        let (lock, current) = load_file(path)?;
        ensure!(
            current == self.codec.encode(&self.before).as_ref(),
            "Game settings changed since preview. Reload before applying."
        );
        // Windows would refuse to replace the file, after the backup was made.
        ensure!(
            !lock.metadata()?.permissions().readonly(),
            "This file is read-only. Clear Read-only in its Properties, then reload."
        );
        let replacement = self.codec.encode(&review.replacement);
        ensure!(
            replacement.as_ref() != current && replacement.len() as u64 <= MAX,
            "Invalid replacement."
        );
        plan(&self.id, &review.replacement, &[])?;
        // Keep a byte-identical backup, including when undoing an earlier change.
        fs::create_dir_all(&self.dir)?;
        let name = format!(
            "{}-{}{}-{}.bak",
            chrono::Utc::now().format("%Y%m%dT%H%M%S%f"),
            if review.restoring { "undo-" } else { "" },
            &digest(&replacement)[..SHORT],
            &review.expected[..SHORT]
        );
        let backup = self.dir.join(name);
        let mut saved = tempfile::NamedTempFile::new_in(&self.dir)?;
        saved.write_all(&current)?;
        saved.as_file().sync_all()?;
        drop(saved.persist_noclobber(&backup)?);
        ensure!(
            load_file(&backup)?.1 == current,
            "Backup verification failed."
        );
        let replaced = self.replace(lock, &current, &replacement);
        if replaced.is_err() && review.restoring {
            // The step was not undone, so the history must not say it was.
            let _ = fs::remove_file(&backup);
        }
        replaced?;
        ensure!(
            load_file(path)?.1 == replacement.as_ref(),
            "Could not verify the write. Backup saved at {}",
            backup.display()
        );
        Ok(backup)
    }

    fn replace(&self, lock: File, current: &[u8], replacement: &[u8]) -> Result<()> {
        let path = self.path();
        let mut temp =
            tempfile::NamedTempFile::new_in(path.parent().context("Missing game directory")?)?;
        temp.write_all(replacement)?;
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
        Ok(())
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
