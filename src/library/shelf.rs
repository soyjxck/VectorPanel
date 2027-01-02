//! Local library preferences and explicitly chosen folders. A library scan
//! never executes a program, resolves a shortcut or downloads cover art.
use super::{Index, Program, candidate};
use crate::settings;
use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    ffi::OsStr,
    fs, io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    process::Command,
    ptr::null,
    thread,
};
use windows_sys::Win32::{
    Foundation::ERROR_ELEVATION_REQUIRED,
    Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT,
    System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    },
    UI::{
        Shell::{SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

const FILE: &str = "library.json";
pub const MAX_FOLDERS: usize = 12;
const HISTORY: usize = 32;

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Prefs {
    pub folders: Vec<PathBuf>,
    pub favourites: BTreeSet<String>,
    pub hidden: BTreeSet<String>,
    pub art: BTreeMap<String, PathBuf>,
    pub recent: Vec<String>,
    pub history: bool,
    pub follow: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            folders: vec![],
            favourites: Default::default(),
            hidden: Default::default(),
            art: Default::default(),
            recent: vec![],
            history: true,
            follow: false,
        }
    }
}

impl Prefs {
    pub fn load() -> Result<Self> {
        if cfg!(any(test, feature = "ui-smoke-test")) {
            return Ok(Self::default());
        }
        Ok(settings::load(&crate::updater::data_dir()?.join(FILE))?.unwrap_or_default())
    }
    pub fn save(&self) -> Result<()> {
        if cfg!(any(test, feature = "ui-smoke-test")) {
            return Ok(());
        }
        settings::save(&crate::updater::data_dir()?.join(FILE), self)
    }
    pub fn played(&mut self, key: &str) -> bool {
        if !self.history || self.recent.first().is_some_and(|item| item == key) {
            return false;
        }
        self.recent.retain(|item| item != key);
        self.recent.insert(0, key.to_owned());
        self.recent.truncate(HISTORY);
        true
    }
    pub fn add_folder(&mut self, root: PathBuf) -> Result<()> {
        check_root(&root)?;
        ensure!(
            self.folders.len() < MAX_FOLDERS,
            "Remove a folder before adding another."
        );
        ensure!(
            !self
                .folders
                .iter()
                .any(|p| p.as_os_str().eq_ignore_ascii_case(root.as_os_str())),
            "This folder is already included."
        );
        self.folders.push(root);
        Ok(())
    }
}

pub fn key(program: &Program) -> String {
    if let Some(id) = program.steam_id {
        format!("steam/{id}")
    } else {
        crate::running::key(&program.exe).unwrap_or_else(|| program.exe.to_lowercase())
    }
}

fn check_root(root: &Path) -> Result<()> {
    ensure!(
        root.file_name().is_some(),
        "Select a game folder rather than a whole drive."
    );
    crate::capture::storage::check_directory(root)
        .context("Choose a local game folder without links or junctions.")
}

fn usable(path: &Path) -> bool {
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    candidate(path)
        && !name.contains([':', '"', '\0'])
        && ![
            "helper",
            "reporter",
            "redist",
            "patcher",
            "handler",
            "webview",
            "cefprocess",
            "crash",
            "diagnostic",
            "benchmark",
            "updater",
            "_setup",
            "uninstall",
            "anticheat",
            "_server",
            "installer",
        ]
        .iter()
        .any(|word| name.contains(word))
}

// Bounded breadth-first search gives every game at the root a chance before
// deeper engine subfolders. The scanner ignores reparse points at every level.
pub(super) fn collect(index: &mut Index, folders: &[PathBuf]) {
    for root in folders.iter().take(MAX_FOLDERS) {
        if check_root(root).is_err() {
            continue;
        }
        let mut queue = VecDeque::from([(root.clone(), 0)]);
        let mut budget = 25_000;
        let mut added = 0;
        while let Some((dir, depth)) = queue.pop_front() {
            if budget == 0 || added >= 512 {
                break;
            }
            let Ok(items) = fs::read_dir(&dir) else {
                continue;
            };
            for item in items.take(budget) {
                budget -= 1;
                let Ok(item) = item else { continue };
                let Ok(meta) = item.metadata() else { continue };
                if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                    continue;
                }
                let path = item.path();
                if meta.is_dir() && depth < 5 && queue.len() < 2048 {
                    if !matches!(
                        item.file_name()
                            .to_string_lossy()
                            .to_ascii_lowercase()
                            .as_str(),
                        "content"
                            | "data"
                            | "mods"
                            | "saves"
                            | "logs"
                            | "redist"
                            | "windows"
                            | "node_modules"
                            | ".git"
                            | "assets"
                            | "support"
                            | "_commonredist"
                            | "engine"
                            | "plugins"
                            | "resources"
                    ) {
                        queue.push_back((path, depth + 1));
                    }
                } else if meta.is_file() && usable(&path) {
                    let name = path.file_stem().unwrap_or_default().to_string_lossy();
                    let name = name.strip_suffix("-Win64-Shipping").unwrap_or(&name);
                    index.add(name, &path, "Game folder", true);
                    added += 1;
                    if added >= 512 {
                        break;
                    }
                }
            }
        }
    }
}

pub fn local_file(path: &Path) -> Result<()> {
    ensure!(
        path.file_name()
            .is_some_and(|p| !p.to_string_lossy().contains([':', '"', '\0'])),
        "Invalid local filename."
    );
    crate::capture::storage::check_directory(path.parent().context("Missing parent folder")?)
        .context("Choose a local file outside links and junctions.")?;
    let meta = fs::symlink_metadata(path).context("File unavailable. Rescan your games.")?;
    ensure!(
        meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Choose a regular local file."
    );
    Ok(())
}

pub fn launch(program: &Program) -> Result<()> {
    ensure!(
        !cfg!(any(test, feature = "ui-smoke-test")),
        "Launching games is disabled during tests."
    );
    let path = Path::new(&program.exe);
    ensure!(candidate(path), "Choose a game executable.");
    local_file(path)?;
    if let Some(id) = program.steam_id {
        ensure!(id > 0, "Missing Steam app ID.");
        let url: Vec<_> = format!("steam://rungameid/{id}")
            .encode_utf16()
            .chain([0])
            .collect();
        // SAFETY: a fixed Steam URI with a numeric ID, valid until the call returns.
        let rc = unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                std::ptr::null_mut(),
                std::ptr::null(),
                url.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        ensure!(
            (rc as isize) > 32,
            "Steam couldn't open the game. Check that Steam is installed."
        );
    } else {
        let mut command = Command::new(path);
        command.current_dir(path.parent().context("Missing game folder")?);
        start(command)
            .context("Couldn't start the game. Some games require their store launcher.")?;
    }
    Ok(())
}

/// Start a program as Explorer would. If it needs administrator rights, Windows
/// asks for them, and declining isn't an error.
pub fn start(mut command: Command) -> io::Result<()> {
    match command.spawn() {
        Err(e) if e.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED as i32) => {
            let wide = |s: &OsStr| s.encode_wide().chain([0]).collect::<Vec<_>>();
            let file = wide(command.get_program());
            let args = arguments(command.get_args());
            let dir = command.get_current_dir().map(|dir| wide(dir.as_os_str()));
            // The call returns only after the user has answered the prompt.
            thread::Builder::new()
                .name("administrator prompt".into())
                .spawn(move || elevate(&file, &args, dir.as_deref()))?;
            Ok(())
        }
        result => result.map(drop),
    }
}

// Quoted the way programs split their command line, NUL terminated.
fn arguments<'a>(args: impl Iterator<Item = &'a OsStr>) -> Vec<u16> {
    const QUOTE: u16 = b'"' as u16;
    const SLASH: u16 = b'\\' as u16;
    let mut line = vec![];
    for arg in args {
        if !line.is_empty() {
            line.push(b' ' as u16);
        }
        line.push(QUOTE);
        let mut slashes = 0;
        for ch in arg.encode_wide() {
            if ch == QUOTE {
                line.extend(vec![SLASH; slashes + 1]);
            }
            slashes = if ch == SLASH { slashes + 1 } else { 0 };
            line.push(ch);
        }
        line.extend(vec![SLASH; slashes]);
        line.push(QUOTE);
    }
    line.push(0);
    line
}

fn elevate(file: &[u16], args: &[u16], dir: Option<&[u16]>) {
    // SAFETY: a new thread with paired COM teardown. The strings are NUL
    // terminated and live until the call returns. Without SEE_MASK_FLAG_NO_UI
    // Windows shows a failure itself.
    unsafe {
        let flags = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        if CoInitializeEx(null(), flags) < 0 {
            return;
        }
        ShellExecuteExW(&mut SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC,
            lpVerb: windows_sys::w!("runas"),
            lpFile: file.as_ptr(),
            lpParameters: args.as_ptr(),
            lpDirectory: dir.map_or(null(), |dir| dir.as_ptr()),
            nShow: SW_SHOWNORMAL,
            ..Default::default()
        });
        CoUninitialize();
    }
}

pub fn cache_dirs() -> Vec<PathBuf> {
    super::steam::caches()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scan_is_bounded_local_and_deduplicated() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let nested = root.join(r"Game\Binaries\Win64");
        fs::create_dir_all(&nested).unwrap();
        for name in [
            "Hero-Win64-Shipping.exe",
            "Helper.exe",
            "unins01.exe",
            "setup.exe",
            "Hero.dll",
        ] {
            fs::write(nested.join(name), b"test").unwrap();
        }
        let mut prefs = Prefs::default();
        assert!(prefs.add_folder(PathBuf::from(r"F:\")).is_err());
        prefs.add_folder(root.into()).unwrap();
        assert!(prefs.add_folder(root.into()).is_err());
        let mut index = Index::new();
        collect(&mut index, &prefs.folders);
        collect(&mut index, &prefs.folders);
        assert_eq!(index.entries.len(), 1);
        let p = index.entries.values().next().unwrap();
        assert_eq!(p.name, "Hero");
        assert!(p.game);
        assert!(launch(p).is_err());
        assert!(local_file(&root.join("nonexistent.exe")).is_err());
    }
    #[test]
    fn elevated_arguments_keep_their_boundaries() {
        let line = |args: &[&str]| {
            let line = arguments(args.iter().map(OsStr::new));
            String::from_utf16(line.strip_suffix(&[0]).unwrap()).unwrap()
        };
        assert_eq!(line(&[]), "");
        assert_eq!(
            line(&["--compare", r"D:\My reports\a b.csv", r"D:\end\"]),
            r#""--compare" "D:\My reports\a b.csv" "D:\end\\""#
        );
        assert_eq!(line(&[r#"a\"b"#, ""]), r#""a\\\"b" """#);
    }
    #[test]
    fn preferences_keep_only_recent_unique_games() {
        let mut p = Prefs::default();
        for i in 0..50 {
            p.played(&format!("steam/{i}"));
        }
        assert!(!p.played("steam/49"));
        assert!(p.played("steam/43"));
        assert_eq!(p.recent.len(), HISTORY);
        assert_eq!(p.recent[0], "steam/43");
        assert_eq!(p.recent[1], "steam/49");
        p.history = false;
        assert!(!p.played("steam/60"));
        let saved: Prefs = serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap();
        assert_eq!(p.recent, saved.recent);
        assert!(!saved.history);
        assert!(!saved.follow);
    }
}
