use super::{Index, candidate, manifest, registry_branches, relative, steam};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

pub(super) fn collect(index: &mut Index) {
    steam::collect(index);
    epic(index);
    xbox(index);
    registry_branches(r"Software\GOG.com\Games", |_, key| {
        let (Ok(name), Ok(path)) = (key.get_string("gameName"), key.get_string("path")) else {
            return;
        };
        let root = PathBuf::from(path);
        let exe = key
            .get_string("exe")
            .ok()
            .map(PathBuf::from)
            .filter(|exe| exe.starts_with(&root))
            .or_else(|| relative(&root, &key.get_string("exeFile").ok()?));
        game(index, &name, &root, "GOG", exe.into_iter().collect(), None);
    });
    registry_branches(r"Software\Ubisoft\Launcher\Installs", |_, key| {
        let Ok(path) = key.get_string("InstallDir") else {
            return;
        };
        let root = PathBuf::from(path);
        if let Some(name) = root.file_name().and_then(|s| s.to_str()) {
            game(index, name, &root, "Ubisoft Connect", vec![], None);
        }
    });
}

// A shortcut or registry entry may point straight into a game library on
// another drive, even when the launcher doesn't expose its installed titles.
// Input is the normalized lowercase key used by Index.
pub(super) fn in_library(key: &str) -> bool {
    let Some((dir, file)) = key.rsplit_once('\\') else {
        return false;
    };
    if matches!(
        file,
        "steam.exe"
            | "galaxyclient.exe"
            | "epicgameslauncher.exe"
            | "ubisoftconnect.exe"
            | "ubisoftgamelauncher.exe"
            | "upc.exe"
            | "uplay.exe"
            | "battle.net.exe"
            | "battle.net launcher.exe"
            | "riotclientservices.exe"
            | "hoyoplay.exe"
            | "eadesktop.exe"
            | "ealauncher.exe"
            | "origin.exe"
            | "launcher.exe"
            | "unrealeditor.exe"
            | "ue4editor.exe"
            | "socialclubhelper.exe"
    ) || file.contains("uninstall")
        || file.contains("updater")
        || file.contains("crashreport")
        || [
            r"\epic games\launcher\",
            r"\epic games\ue_",
            r"\riot games\riot client\",
            r"\rockstar games\launcher\",
            r"\rockstar games\social club\",
            r"\steamworks shared\",
            r"\steam\bin\",
            r"\tools\",
            r"\redist\",
        ]
        .iter()
        .any(|folder| key.contains(folder))
    {
        return false;
    }
    dir.get(2..)
        .is_some_and(|tail| tail.starts_with(r"\games\"))
        || [
            r"\steamapps\common\",
            r"\xboxgames\",
            r"\gog games\",
            r"\ea games\",
            r"\origin games\",
            r"\riot games\",
            r"\epic games\",
            r"\rockstar games\",
            r"\ubisoft game launcher\games\",
            r"\hoyoplay\games\",
            r"\battle.net\games\",
        ]
        .iter()
        .any(|library| dir.contains(library))
        || (file.ends_with("-shipping.exe") && dir.ends_with(r"\binaries\win64"))
}

fn xbox(index: &mut Index) {
    for i in 0..26 {
        if index.drives & (1 << i) == 0 {
            continue;
        }
        let drive = (b'A' + i) as char;
        let Ok(dirs) = fs::read_dir(format!(r"{drive}:\XboxGames")) else {
            continue;
        };
        for folder in dirs
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        {
            let root = folder.path().join("Content");
            let Some(text) = manifest(&root.join("MicrosoftGame.config")) else {
                continue;
            };
            let Ok(doc) = roxmltree::Document::parse(&text) else {
                continue;
            };
            let folder_name = folder.file_name();
            let title = doc
                .descendants()
                .find(|n| n.tag_name().name() == "ShellVisuals")
                .and_then(|n| n.attribute("DefaultDisplayName"))
                .filter(|s| super::readable(s))
                .or_else(|| folder_name.to_str())
                .unwrap_or_default();
            let declared = doc
                .descendants()
                .filter(|n| {
                    n.tag_name().name() == "Executable" && n.attribute("IsDevOnly") != Some("true")
                })
                .filter_map(|n| relative(&root, n.attribute("Name")?))
                .collect();
            game(index, title, &root, "Xbox", declared, None);
        }
    }
}

fn epic(index: &mut Index) {
    let Some(base) = env::var_os("ProgramData").map(PathBuf::from) else {
        return;
    };
    let dir = base.join(r"Epic\EpicGamesLauncher\Data\Manifests");
    if !index.local(&dir) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("item"))
        {
            continue;
        }
        let Some(text) = manifest(&path) else {
            continue;
        };
        let Ok(app) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        if app["bIsIncompleteInstall"] == true
            || app["bIsExecutable"] == false
            || matches!((app["MainGameAppName"].as_str(), app["AppName"].as_str()),
                (Some(parent), Some(item)) if !parent.is_empty() && parent != item)
        {
            continue;
        }
        let (Some(name), Some(dir), Some(exe)) = (
            app["DisplayName"].as_str(),
            app["InstallLocation"].as_str(),
            app["LaunchExecutable"].as_str(),
        ) else {
            continue;
        };
        let root = Path::new(dir);
        let Some(launch) = relative(root, exe) else {
            continue;
        };
        if matches!(
            stem(&launch).as_str(),
            "epicgameslauncher" | "unrealeditor" | "ue4editor" | "epiconlineservices"
        ) {
            index.add(name, &launch, "Epic Games", false);
        } else {
            game(index, name, root, "Epic Games", vec![launch], None);
        }
    }
}

fn launcher(stem: &str) -> bool {
    [
        "launcher",
        "start_protected_game",
        "bootstrap",
        "_eac",
        "_be",
        "playgtav",
    ]
    .iter()
    .any(|n| stem.contains(n))
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_lowercase()
}

fn simplify(s: &str) -> String {
    s.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

// Start with the launcher's own executable. Check a small set of conventional
// game locations for the renderer behind e.g. an Unreal Engine bootstrapper.
// Never recurse through content, downloadable assets, mods or a whole drive.
pub(super) fn game(
    index: &mut Index,
    title: &str,
    root: &Path,
    source: &str,
    declared: Vec<PathBuf>,
    steam_id: Option<u32>,
) {
    if !index.local(root) || root.file_name().is_none() || !root.is_dir() {
        return;
    }
    let declared: Vec<_> = declared
        .into_iter()
        .filter(|path| path.starts_with(root) && candidate(path) && path.is_file())
        .map(|path| path.components().collect::<PathBuf>())
        .collect();
    let mut options = declared.clone();
    // Avoid opening dozens of directories on cold disks for a normal, full-size
    // game binary. Small bootstrap executables often hide the actual renderer.
    if !declared
        .iter()
        .any(|path| !launcher(&stem(path)) && path.metadata().is_ok_and(|m| m.len() >= 8 << 20))
    {
        find_binaries(root, &mut options);
    }
    let name = simplify(title);
    let dir = simplify(&root.file_name().unwrap().to_string_lossy());
    let mut scored: Vec<_> = options
        .into_iter()
        .filter_map(|path| {
            let stem = stem(&path);
            let shipping = stem.ends_with("-shipping");
            let matched = declared
                .iter()
                .any(|exe| exe.as_os_str().eq_ignore_ascii_case(path.as_os_str()));
            if !matched
                && [
                    "helper",
                    "server",
                    "crash",
                    "reporter",
                    "_setup",
                    "benchmark",
                    "configurator",
                    "configtool",
                    "editor",
                    "updater",
                    "redist",
                    "patcher",
                    "diagnostic",
                    "cefprocess",
                    "webview",
                    "_debug",
                    "activationui",
                ]
                .iter()
                .any(|word| stem.contains(word))
            {
                return None;
            }
            let is_launcher = launcher(&stem);
            let key = simplify(&stem);
            let exact = key == name || key == dir;
            let score = if shipping {
                110
            } else if matched && !is_launcher {
                100
            } else if is_launcher {
                10
            } else if exact {
                90
            } else if path.parent() != Some(root) {
                70
            } else {
                60
            };
            let size = path.metadata().ok()?.len();
            if !matched && !is_launcher && !exact && size < 128 * 1024 {
                return None;
            }
            Some((score, size, path, matched))
        })
        .collect();
    scored.sort_unstable_by(|a, b| b.cmp(a));
    let Some((_, _, main, _)) = scored.first() else {
        return;
    };
    index.add_with_id(title, main, source, true, steam_id);
    let alt = scored.iter().skip(1).find(|(_, _, path, matched)| {
        !main.as_os_str().eq_ignore_ascii_case(path.as_os_str())
            && (*matched
                || ["dx11", "dx12", "vulkan", "d3d11", "d3d12"]
                    .iter()
                    .any(|v| stem(path).contains(v)))
    });
    if let Some((_, _, path, _)) = alt {
        let filename = path.file_name().unwrap_or_default().to_string_lossy();
        index.add_with_id(
            &format!("{title} ({filename})"),
            path,
            source,
            true,
            steam_id,
        );
    }
}

fn find_binaries(root: &Path, options: &mut Vec<PathBuf>) {
    let mut dirs = vec![root.to_path_buf()];
    dirs.extend(
        [
            r"bin",
            r"bin\x64",
            r"bin\win64",
            r"Bin64",
            r"Win64",
            r"x64",
            r"Binaries\Win64",
            r"Binaries\Win32",
            r"Game",
            r"Game\Bin",
        ]
        .map(|p| root.join(p)),
    );
    if let Ok(entries) = fs::read_dir(root) {
        dirs.extend(
            entries
                .flatten()
                .filter(|e| {
                    e.file_type().is_ok_and(|t| t.is_dir())
                        && !e.file_name().eq_ignore_ascii_case("Engine")
                })
                .take(48)
                .map(|e| e.path().join(r"Binaries\Win64")),
        );
    }
    for dir in dirs {
        let Ok(items) = fs::read_dir(dir) else {
            continue;
        };
        for item in items.flatten().take(2048) {
            let file = item.path();
            if candidate(&file) && item.file_type().is_ok_and(|t| t.is_file()) {
                options.push(file);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn game_libraries_on_other_drives_exclude_launchers() {
        for game in [
            r"f:\games\foo\bar.exe",
            r"d:\program files\ubisoft\ubisoft game launcher\games\foo\foo.exe",
            r"g:\games\steam\steamapps\common\bar\run.exe",
            r"d:\xboxgames\foo\content\game.exe",
            r"d:\foo\binaries\win64\foo-win64-shipping.exe",
        ] {
            assert!(in_library(game));
        }
        for tool in [
            r"f:\games\steam\steam.exe",
            r"f:\games\tools\custom\foo.exe",
            r"g:\epic games\launcher\portal\binaries\win64\epicgameslauncher.exe",
            r"f:\games\riot games\riot client\riotclientservices.exe",
            r"c:\program files\my games\app.exe",
        ] {
            assert!(!in_library(tool));
        }
    }

    #[test]
    fn choose_renderer_and_keep_launcher() {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let root = dir.path();
        let render = root.join(r"Foo\Binaries\Win64");
        fs::create_dir_all(&render).unwrap();
        let main = render.join("Foo-Win64-Shipping.exe");
        let loader = root.join("Launch.exe");
        for path in [&main, &loader, &root.join("CrashReportClient.exe")] {
            fs::File::create(path).unwrap().set_len(512 * 1024).unwrap();
        }
        let mut index = Index::new();
        game(&mut index, "Foo", root, "Steam", vec![loader], Some(1234));
        assert!(index.entries.values().all(|p| p.steam_id == Some(1234)));
        assert_eq!(index.entries.len(), 2);
        assert!(
            index
                .entries
                .values()
                .any(|p| p.name == "Foo" && Path::new(&p.exe) == main)
        );
    }
}
