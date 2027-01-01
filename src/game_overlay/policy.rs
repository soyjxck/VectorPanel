//! Local display permissions. Neither a matching filename nor an IPC event
//! can opt an executable into in-game rendering.
use crate::running;
use anyhow::{Context, Result};
use serde::{Deserialize, Deserializer, Serialize};
use std::{
    os::windows::io::{AsRawHandle, OwnedHandle},
    path::{Path, PathBuf},
};
use windows_sys::Win32::{Foundation::WAIT_TIMEOUT, System::Threading::WaitForSingleObject};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    #[default]
    Desktop,
    Automatic,
    InGameOnly,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub path: PathBuf,
    pub mode: Mode,
    #[serde(skip)]
    key: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Catalog(Vec<Entry>);

fn key(path: &Path) -> Option<String> {
    running::key(path.to_str()?)
}

impl Catalog {
    pub fn entries(&self) -> &[Entry] {
        &self.0
    }

    pub fn mode(&self, path: &Path) -> Mode {
        key(path).map_or(Mode::Desktop, |key| self.lookup(&key))
    }

    fn lookup(&self, key: &str) -> Mode {
        self.0
            .iter()
            .find(|e| e.key == key)
            .map_or(Mode::Desktop, |e| e.mode)
    }

    pub fn set(&mut self, path: PathBuf, mode: Mode) -> Result<()> {
        let key = key(&path).context("Choose a full game executable path ending in .exe.")?;
        if let Some(entry) = self.0.iter_mut().find(|e| e.key == key) {
            entry.mode = mode;
        } else {
            self.0.push(Entry { path, mode, key });
        }
        Ok(())
    }

    pub fn remove(&mut self, path: &Path) -> bool {
        let Some(key) = key(path) else { return false };
        let old = self.0.len();
        self.0.retain(|e| e.key != key);
        self.0.len() != old
    }
}

// Malformed rules must not reset unrelated app settings or silently grant
// access. A duplicate path in a hand-edited file is ambiguous, so disable it.
impl<'de> Deserialize<'de> for Catalog {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut rules = Self::default();
        if let serde_json::Value::Array(rows) = serde_json::Value::deserialize(d)? {
            for row in rows {
                let Some(path) = row["path"].as_str().map(PathBuf::from) else {
                    continue;
                };
                let Some(key) = key(&path) else { continue };
                if let Some(entry) = rules.0.iter_mut().find(|e| e.key == key) {
                    entry.mode = Mode::Desktop;
                    continue;
                }
                let mode = serde_json::from_value(row["mode"].clone()).unwrap_or_default();
                rules.0.push(Entry { path, mode, key });
            }
        }
        Ok(rules)
    }
}

// Query the focused image once per process. Keep a synchronizable handle so a
// recycled numeric PID never inherits an earlier program's permission.
struct Image {
    pid: u32,
    handle: OwnedHandle,
    key: String,
}

impl Image {
    fn read(pid: u32) -> Option<Self> {
        let (handle, key) = running::track_image(pid)?;
        let image = Self { pid, handle, key };
        image.matches(pid).then_some(image)
    }

    fn matches(&self, pid: u32) -> bool {
        // SAFETY: the image owns this synchronizable handle. Never block.
        self.pid == pid
            && unsafe { WaitForSingleObject(self.handle.as_raw_handle(), 0) } == WAIT_TIMEOUT
    }
}

#[derive(Default)]
pub(super) struct Focus {
    image: Option<Image>,
    denied: Option<u32>,
}

impl Focus {
    pub(super) fn mode(&mut self, pid: Option<u32>, catalog: &Catalog) -> Mode {
        let Some(pid) = pid.filter(|_| catalog.0.iter().any(|e| e.mode != Mode::Desktop)) else {
            *self = Self::default();
            return Mode::Desktop;
        };
        // Never repeatedly query a protected process on every UI tick.
        if self.denied == Some(pid) {
            return Mode::Desktop;
        }
        if !self.matches(pid) {
            self.image = Image::read(pid);
            self.denied = self.image.is_none().then_some(pid);
        }
        self.image
            .as_ref()
            .map_or(Mode::Desktop, |img| catalog.lookup(&img.key))
    }

    pub(super) fn matches(&self, pid: u32) -> bool {
        self.image.as_ref().is_some_and(|img| img.matches(pid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_paths_only_and_revocation_survives_restart() {
        let mut games = Catalog::default();
        let path = Path::new(r"D:\Jeux\Été\game.exe");
        assert_eq!(games.mode(path), Mode::Desktop);
        for p in [r"game.exe", r"D:\..\game.exe", r"C:\Steam\id.dll", ""] {
            assert!(games.set(p.into(), Mode::InGameOnly).is_err());
        }
        games.set(path.into(), Mode::Automatic).unwrap();
        let spelling = Path::new(r"\\?\D:\Jeux\Été\GAME.EXE");
        assert_eq!(games.mode(spelling), Mode::Automatic);
        assert_eq!(games.mode(Path::new(r"C:\Other\game.exe")), Mode::Desktop);
        games.set(spelling.into(), Mode::InGameOnly).unwrap();
        assert_eq!(games.entries().len(), 1);
        let mut loaded: Catalog =
            serde_json::from_slice(&serde_json::to_vec(&games).unwrap()).unwrap();
        assert_eq!(loaded, games);
        assert!(loaded.remove(Path::new("d:/jeux/été/Game.exe")));
        assert_eq!(loaded.mode(path), Mode::Desktop);
    }

    #[test]
    fn bad_entries_cannot_grant_access_or_reset_settings() {
        let options: crate::preferences::Options = serde_json::from_value(serde_json::json!({
            "game_overlay":true, "alt_z":true,
            "overlay_games":[
                {"path":"game.exe","mode":"automatic"},
                {"path":"C:/game.exe","mode":"in_game_only"},
                {"path":"c:/GAME.EXE","mode":"automatic"},
                {"path":"c:/other.exe","mode":"future"},
                {"path":"d:/play.exe","mode":"automatic"},
                null
            ]
        }))
        .unwrap();
        assert!(options.game_overlay && options.alt_z);
        let games = options.overlay_games;
        assert_eq!(games.entries().len(), 3);
        assert_eq!(games.mode(Path::new("C:/game.exe")), Mode::Desktop);
        assert_eq!(games.mode(Path::new("C:/other.exe")), Mode::Desktop);
        assert_eq!(games.mode(Path::new("D:/play.exe")), Mode::Automatic);
    }

    #[test]
    fn running_image_is_rechecked_against_current_permissions() {
        let pid = Some(std::process::id());
        let mut focus = Focus::default();
        let mut catalog = Catalog::default();
        let exe = std::env::current_exe().unwrap();
        assert_eq!(focus.mode(pid, &catalog), Mode::Desktop);
        assert!(focus.image.is_none());
        catalog.set(exe.clone(), Mode::Automatic).unwrap();
        assert_eq!(focus.mode(pid, &catalog), Mode::Automatic);
        catalog.set(exe.clone(), Mode::InGameOnly).unwrap();
        assert_eq!(focus.mode(pid, &catalog), Mode::InGameOnly);
        assert_eq!(focus.mode(None, &catalog), Mode::Desktop);
        assert_eq!(focus.mode(Some(0), &catalog), Mode::Desktop);
        assert_eq!(focus.mode(pid, &catalog), Mode::InGameOnly);
        catalog.remove(&exe);
        assert_eq!(focus.mode(pid, &catalog), Mode::Desktop);
        assert!(focus.image.is_none());
    }
}
