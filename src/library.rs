//! Installed software discovery. Run on a worker, once per refresh. All sources
//! are best effort and read-only. Discovery never launches or resolves a shortcut.
mod games;
pub mod shelf;
mod shortcuts;
mod steam;

pub use games::in_library;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    env, fs,
    io::Read,
    path::{Component, Path, PathBuf, Prefix},
};
use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE};
use windows_sys::Win32::{
    Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives},
    System::{
        Environment::ExpandEnvironmentStringsW,
        Registry::{KEY_WOW64_32KEY, KEY_WOW64_64KEY},
    },
    UI::Shell::SHLoadIndirectString,
};

/// A switch controls whether we read a source. The same executable can still
/// be found through another enabled source, or added manually.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sources {
    pub steam: bool,
    pub epic: bool,
    pub xbox: bool,
    pub gog: bool,
    pub ubisoft: bool,
    pub shortcuts: bool,
    pub store: bool,
    pub desktop: bool,
    pub running: bool,
}

impl Default for Sources {
    fn default() -> Self {
        Self {
            steam: true,
            epic: true,
            xbox: true,
            gog: true,
            ubisoft: true,
            shortcuts: true,
            store: true,
            desktop: true,
            running: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Program {
    pub steam_id: Option<u32>,
    pub name: String,
    pub exe: String,
    pub source: String,
    pub game: bool,
}

pub fn discover(sources: Sources) -> Vec<Program> {
    let folders = shelf::Prefs::load().map(|p| p.folders).unwrap_or_default();
    discover_in(sources, &folders)
}

pub fn discover_in(sources: Sources, folders: &[PathBuf]) -> Vec<Program> {
    let mut index = Index::new();
    // Earlier entries win when multiple sources identify the same executable.
    if sources.steam {
        steam::collect(&mut index);
    }
    if sources.epic {
        games::epic(&mut index);
    }
    if sources.xbox {
        games::xbox(&mut index);
    }
    if sources.gog {
        games::gog(&mut index);
    }
    if sources.ubisoft {
        games::ubisoft(&mut index);
    }
    shelf::collect(&mut index, folders);
    if sources.shortcuts {
        shortcuts::collect(&mut index);
    }
    if sources.store {
        packaged_apps(&mut index);
    }
    if sources.desktop {
        registry_apps(&mut index);
    }
    if sources.running {
        shortcuts::running(&mut index);
    }
    let mut apps: Vec<_> = index.entries.into_values().collect();
    apps.sort_by_cached_key(|p| (p.name.to_lowercase(), p.exe.to_lowercase()));
    apps
}

struct Index {
    drives: u32,
    entries: HashMap<String, Program>,
}

impl Index {
    fn new() -> Self {
        // SAFETY: the drive bit mask needs no buffer. Paths here are NUL terminated.
        let logical = unsafe { GetLogicalDrives() };
        let mut drives = 0;
        for no in 0..26 {
            if logical & (1 << no) != 0 {
                let root = [b'A' as u16 + no, b':' as u16, b'\\' as u16, 0];
                // DRIVE_FIXED or DRIVE_REMOVABLE. Do not probe mapped network shares.
                if matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3) {
                    drives |= 1 << no;
                }
            }
        }
        Self {
            drives,
            entries: HashMap::new(),
        }
    }
    fn local(&self, path: &Path) -> bool {
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        let Prefix::Disk(letter) = prefix.kind() else {
            return false;
        };
        self.drives & (1 << (letter.to_ascii_uppercase() - b'A')) != 0
            && path.is_absolute()
            && !path.components().any(|c| c == Component::ParentDir)
    }
    fn add(&mut self, name: &str, path: &Path, source: &str, game: bool) {
        self.add_with_id(name, path, source, game, None);
    }
    fn add_with_id(
        &mut self,
        name: &str,
        path: &Path,
        source: &str,
        game: bool,
        steam_id: Option<u32>,
    ) {
        if !self.local(path) || !candidate(path) {
            return;
        }
        // Components normalize separators and harmless '.' segments without
        // following junctions or turning the path into a Win32 device name.
        let path = path.components().collect::<PathBuf>();
        let Some(exe) = path.to_str().map(str::to_owned) else {
            return;
        };
        let key = exe.to_lowercase();
        if self.entries.contains_key(&key) || !path.is_file() {
            return;
        }
        let name = name.trim();
        let fallback = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let name = if readable(name) { name } else { fallback };
        let game = game || games::in_library(&key);
        self.entries.insert(
            key,
            Program {
                steam_id,
                name: name.into(),
                exe,
                source: source.into(),
                game,
            },
        );
    }
}

fn candidate(path: &Path) -> bool {
    let Some(file) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let file = file.to_ascii_lowercase();
    file.ends_with(".exe")
        && ![
            "unins",
            "vcredist",
            "vc_redist",
            "dxsetup",
            "crashreport",
            "unitycrash",
            "crashpad",
            "easyanticheat",
            "ueprereq",
            "uninstall",
        ]
        .iter()
        .any(|s| file.starts_with(s))
        && !matches!(
            file.as_str(),
            "setup.exe"
                | "update.exe"
                | "updater.exe"
                | "installer.exe"
                | "install.exe"
                | "rundll32.exe"
                | "msiexec.exe"
                | "cmd.exe"
                | "explorer.exe"
                | "applicationframehost.exe"
                | "wscript.exe"
                | "cscript.exe"
                | "conhost.exe"
                | "dllhost.exe"
                | "werfault.exe"
                | "msedgewebview2.exe"
        )
}

fn expanded(path: &str) -> PathBuf {
    if !path.contains('%') {
        return PathBuf::from(path);
    }
    let input: Vec<_> = path.encode_utf16().chain([0]).collect();
    let mut out = vec![0u16; 32768];
    // SAFETY: input is NUL terminated. Output length includes the terminator.
    let len =
        unsafe { ExpandEnvironmentStringsW(input.as_ptr(), out.as_mut_ptr(), out.len() as u32) }
            as usize;
    if len == 0 || len > out.len() {
        return PathBuf::new();
    }
    String::from_utf16_lossy(&out[..len - 1]).into()
}

fn relative(root: &Path, entry: &str) -> Option<PathBuf> {
    let entry = Path::new(entry);
    entry
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        .then(|| root.join(entry))
}

fn read_small(path: &Path, max: u64) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    let mut data = Vec::new();
    file.take(max + 1).read_to_end(&mut data).ok()?;
    (data.len() as u64 <= max).then_some(data)
}

fn manifest(path: &Path) -> Option<String> {
    let bytes = read_small(path, 2 << 20)?;
    String::from_utf8(
        bytes
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(&bytes)
            .to_vec(),
    )
    .ok()
}

fn children(key: &Key, mut callback: impl FnMut(&str, &Key)) {
    if let Ok(names) = key.keys() {
        for name in names {
            if let Ok(child) = key.open(&name) {
                callback(&name, &child);
            }
        }
    }
}

fn registry_branches(path: &str, mut callback: impl FnMut(&str, &Key)) {
    for root in [CURRENT_USER, LOCAL_MACHINE] {
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            if let Ok(key) = root.options().read().access(view).open(path) {
                children(&key, &mut callback);
            }
        }
    }
}

fn icon_path(s: &str) -> PathBuf {
    let s = s.trim();
    let s = s
        .rsplit_once(',')
        .filter(|(_, index)| index.trim().parse::<i32>().is_ok())
        .map_or(s, |(path, _)| path);
    expanded(s.trim().trim_matches('"'))
}

fn registry_apps(index: &mut Index) {
    registry_branches(
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
        |_, key| {
            if key.get_u32("SystemComponent").ok() == Some(1) {
                return;
            }
            if let (Ok(title), Ok(icon)) =
                (key.get_string("DisplayName"), key.get_string("DisplayIcon"))
            {
                index.add(&title, &icon_path(&icon), "Windows", false);
            }
        },
    );
    registry_branches(
        r"Software\Microsoft\Windows\CurrentVersion\App Paths",
        |_, key| {
            if let Ok(value) = key.get_string("") {
                index.add(
                    "",
                    &expanded(value.trim().trim_matches('"')),
                    "Windows",
                    false,
                );
            }
        },
    );
}

fn readable(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 512
        && !label.chars().any(char::is_control)
        && !label.starts_with("@{")
        && !label.to_ascii_lowercase().starts_with("ms-resource:")
}

// Ask Windows to localize the registered package resource. Only accept the
// current package ID here. Indirect strings can also reference arbitrary DLLs.
fn package_resource(package: &str, value: &str) -> Option<String> {
    let resource = if let Some(indirect) = value.strip_prefix("@{") {
        let (owner, resource) = indirect.strip_suffix('}')?.split_once('?')?;
        if !owner.eq_ignore_ascii_case(package) {
            return None;
        }
        resource.trim()
    } else {
        value
    };
    if !resource.to_ascii_lowercase().starts_with("ms-resource:")
        || resource.contains(['\0', '{', '}'])
        || !package
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return None;
    }
    let input: Vec<_> = format!("@{{{package}?{resource}}}")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut out = [0u16; 512];
    // SAFETY: NUL-terminated source, writable output in UTF-16 units, no reserved arguments.
    if unsafe {
        SHLoadIndirectString(
            input.as_ptr(),
            out.as_mut_ptr(),
            out.len() as u32,
            std::ptr::null(),
        )
    } < 0
    {
        return None;
    }
    let end = out.iter().position(|c| *c == 0)?;
    let text = String::from_utf16(&out[..end]).ok()?;
    readable(text.trim()).then(|| text.trim().to_owned())
}

fn package_label(package: &str, visual: &str, title: &str, exe: &Path) -> String {
    let visual = visual.trim();
    let title = title.trim();
    if readable(visual) {
        return visual.to_owned();
    }
    if readable(title) {
        return title.to_owned();
    }
    if let Some(resolved) =
        package_resource(package, title).or_else(|| package_resource(package, visual))
    {
        return resolved;
    }
    // Some optional language packs are absent. Make a stable, readable label
    // from the executable instead of exposing an opaque package identifier.
    let stem = exe.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    let mut label = String::new();
    let mut lower = false;
    for c in stem.chars() {
        if c.is_uppercase() && lower {
            label.push(' ');
        }
        label.push(if c == '_' { ' ' } else { c });
        lower = c.is_lowercase();
    }
    label
}

fn packaged_apps(index: &mut Index) {
    const PACKAGES: &str = concat!(
        r"Software\Classes\Local Settings\Software\Microsoft\Windows\",
        r"CurrentVersion\AppModel\Repository\Packages",
    );
    let Ok(root) = CURRENT_USER.open(PACKAGES) else {
        return;
    };
    let windows = env::var_os("SystemRoot").map(PathBuf::from);
    children(&root, |package, key| {
        let Ok(path) = key.get_string("PackageRootFolder") else {
            return;
        };
        let path = PathBuf::from(path);
        if !index.local(&path) || windows.as_ref().is_some_and(|w| path.starts_with(w)) {
            return;
        }
        let Some(text) = manifest(&path.join("AppxManifest.xml")) else {
            return;
        };
        let Ok(doc) = roxmltree::Document::parse(&text) else {
            return;
        };
        let title = key.get_string("DisplayName").unwrap_or_default();
        for app in doc
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "Application")
        {
            let Some(exe) = app.attribute("Executable").and_then(|s| relative(&path, s)) else {
                continue;
            };
            let visual = app
                .children()
                .find(|n| n.is_element() && n.tag_name().name() == "VisualElements");
            if visual.and_then(|v| v.attribute("AppListEntry")) == Some("none") {
                continue;
            }
            let visual = visual
                .and_then(|v| v.attribute("DisplayName"))
                .unwrap_or_default();
            let name = package_label(package, visual, &title, &exe);
            index.add(&name, &exe, "Microsoft Store", false);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_source_preferences_preserve_other_scanners() {
        let preferences: Sources =
            serde_json::from_str(r#"{"steam":false,"running":false}"#).unwrap();
        assert_eq!(
            preferences,
            Sources {
                steam: false,
                running: false,
                ..Sources::default()
            }
        );
        assert!(preferences.store && preferences.epic && preferences.gog);
        let bytes = serde_json::to_vec(&preferences).unwrap();
        assert_eq!(
            serde_json::from_slice::<Sources>(&bytes).unwrap(),
            preferences
        );
    }

    #[test]
    fn disabling_every_source_returns_no_detected_entries() {
        let sources = Sources {
            steam: false,
            epic: false,
            xbox: false,
            gog: false,
            ubisoft: false,
            shortcuts: false,
            store: false,
            desktop: false,
            running: false,
        };
        assert!(discover(sources).is_empty());
    }

    #[test]
    fn metadata_paths() {
        let p = Path::new(r"D:\Games\Odd, Name\main.exe");
        for input in [
            r#""D:\Games\Odd, Name\main.exe",-2"#,
            r"D:\Games\Odd, Name\main.exe",
        ] {
            assert_eq!(icon_path(input), p);
        }
        assert!(relative(p, r"..\app.exe").is_none());
        assert!(relative(p, r"C:\bad.exe").is_none());
        assert!(!candidate(Path::new("unins000.exe")));
        let index = Index {
            drives: u32::MAX,
            entries: HashMap::new(),
        };
        assert!(!index.local(Path::new(r"\\server\library\app.exe")));
        assert!(!index.local(Path::new(r"C:app.exe")));
        assert!(index.local(p));
    }
    #[test]
    fn store_names_use_literals_or_readable_fallback() {
        let exe = Path::new("PhotoEditor.exe");
        let missing = "@{OtherPackage?ms-resource://OtherPackage/name}";
        assert_eq!(
            package_label("Example", "Photo Lab", missing, exe),
            "Photo Lab"
        );
        assert_eq!(
            package_label("Example", "", "Photo Tool", exe),
            "Photo Tool"
        );
        assert_eq!(package_label("Example", "", missing, exe), "Photo Editor");
        assert!(!readable("ms-resource:Title"));
        assert!(!readable(missing));
        assert!(package_resource("Example", "@example.dll,-1").is_none());
    }

    #[test]
    fn dedup_keeps_first_source() {
        let path = env::current_exe().unwrap();
        let mut index = Index::new();
        index.add("Original", &path, "First", true);
        let alternate = path.to_str().unwrap().replace('\\', "/./").to_lowercase();
        index.add("Duplicate", Path::new(&alternate), "Second", false);
        assert_eq!(index.entries.len(), 1);
        assert!(index.entries.values().next().unwrap().game);
    }
    #[test]
    #[ignore = "reads local installed apps and game manifests"]
    fn live_discovery() {
        let start = std::time::Instant::now();
        let apps = discover(Sources::default());
        let elapsed = start.elapsed();
        let mut stats = std::collections::BTreeMap::new();
        for app in &apps {
            *stats.entry(&app.source).or_insert(0usize) += 1;
            assert!(Path::new(&app.exe).is_file());
            assert!(readable(&app.name));
        }
        println!(
            "{} programs, {} games, {elapsed:?} {stats:?}",
            apps.len(),
            apps.iter().filter(|p| p.game).count()
        );
        assert!(!apps.is_empty());
    }
}
