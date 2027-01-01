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

pub struct Config {
    id: String,
    target: Target,
    before: String,
    codec: Codec,
    fingerprint: String,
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
        let fingerprint = digest(&before);
        let (codec, before) = Codec::decode(id, before)?;
        let key = format!("-{fingerprint}-");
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
        let mut config = Self {
            id: id.to_owned(),
            target,
            dir,
            before,
            codec,
            fingerprint,
            mappings: Vec::new(),
            restore,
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
            expected: self.fingerprint.clone(),
        })
    }
    pub fn restore_review(&self) -> Result<Review> {
        let backup = self
            .restore
            .as_ref()
            .context("No backup matches this file")?;
        let (_, replacement) = load_file(backup)?;
        let expected = self.fingerprint.clone();
        ensure!(
            backup
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.ends_with(&format!("-{expected}-{}.bak", digest(&replacement)))),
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
        let replacement = self.codec.encode(&review.replacement);
        ensure!(
            replacement.as_ref() != current && replacement.len() as u64 <= MAX,
            "Invalid replacement."
        );
        plan(&self.id, &review.replacement, &[])?;
        // Keep a byte-identical backup, including when undoing an earlier change.
        fs::create_dir_all(&self.dir)?;
        let name = format!(
            "{}-{}-{}.bak",
            chrono::Utc::now().format("%Y%m%dT%H%M%S%f"),
            digest(&replacement),
            review.expected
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
        let mut temp =
            tempfile::NamedTempFile::new_in(path.parent().context("Missing game directory")?)?;
        temp.write_all(&replacement)?;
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
            load_file(path)?.1 == replacement.as_ref(),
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
