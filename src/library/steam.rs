//! Steam's per-app text manifests identify installed games. When a current
//! v42 app cache is available, use its Windows launch paths as well. Layout:
//! https://github.com/xPaw/SteamAppInfo#shard-files-version-42
use super::{Index, games, manifest, read_small, relative};
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::PathBuf,
};
use windows_registry::{CURRENT_USER, LOCAL_MACHINE};

fn values<'a>(text: &'a str, key: &'a str) -> impl Iterator<Item = String> + 'a {
    text.lines().filter_map(move |line| {
        let (field, value) = line.trim().strip_prefix('"')?.split_once('"')?;
        if !field.eq_ignore_ascii_case(key) {
            return None;
        }
        let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
        Some(value.replace(r"\\", r"\").replace("\\\"", "\""))
    })
}

fn clients(index: &Index) -> Vec<PathBuf> {
    let installs = [
        CURRENT_USER
            .open(r"Software\Valve\Steam")
            .and_then(|k| k.get_string("SteamPath"))
            .ok()
            .map(PathBuf::from),
        LOCAL_MACHINE
            .open(r"Software\WOW6432Node\Valve\Steam")
            .and_then(|k| k.get_string("InstallPath"))
            .ok()
            .map(PathBuf::from),
        env::var_os("ProgramFiles(x86)").map(|p| PathBuf::from(p).join("Steam")),
    ];
    let mut clients = Vec::<PathBuf>::new();
    for client in installs.into_iter().flatten() {
        if !index.local(&client)
            || !client.is_dir()
            || clients
                .iter()
                .any(|c| c.as_os_str().eq_ignore_ascii_case(client.as_os_str()))
        {
            continue;
        }
        clients.push(client);
    }
    clients
}

pub(super) fn caches() -> Vec<PathBuf> {
    clients(&Index::new())
        .into_iter()
        .map(|client| client.join(r"appcache\librarycache"))
        .collect()
}

fn roots(index: &Index) -> (Vec<PathBuf>, HashSet<PathBuf>) {
    let clients = clients(index);
    let mut roots = HashSet::new();
    for client in &clients {
        roots.insert(client.clone());
        if let Some(vdf) = manifest(&client.join(r"steamapps\libraryfolders.vdf")) {
            roots.extend(
                values(&vdf, "path")
                    .map(PathBuf::from)
                    .filter(|p| index.local(p)),
            );
        }
    }
    for i in 0..26 {
        if index.drives & (1 << i) != 0 {
            let drive = (b'A' + i) as char;
            roots.insert(PathBuf::from(format!(r"{drive}:\SteamLibrary")));
        }
    }
    (clients, roots)
}

pub(super) fn collect(index: &mut Index) {
    let (clients, libraries) = roots(index);
    let mut apps = HashMap::new();
    for library in libraries {
        let steamapps = library.join("steamapps");
        let Ok(files) = fs::read_dir(&steamapps) else {
            continue;
        };
        for file in files.flatten() {
            let filename = file.file_name();
            let Some(appid) = filename
                .to_str()
                .and_then(|s| s.strip_prefix("appmanifest_"))
                .and_then(|s| s.strip_suffix(".acf"))
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            let Some(vdf) = manifest(&file.path()) else {
                continue;
            };
            let (Some(folder), Some(name)) = (
                values(&vdf, "installdir").next(),
                values(&vdf, "name").next(),
            ) else {
                continue;
            };
            if folder.is_empty() || name.is_empty() || appid == 228980 {
                continue;
            }
            let Some(dir) = relative(&steamapps.join("common"), &folder) else {
                continue;
            };
            if dir.is_dir() {
                apps.insert(appid, (dir, name));
            }
        }
    }
    // Process each shard once and release it before opening the next one.
    let mut shards = HashMap::<_, Vec<_>>::new();
    for (id, (dir, name)) in apps {
        shards
            .entry(shard_number(id))
            .or_default()
            .push((id, dir, name));
    }
    for (no, apps) in shards {
        let data = clients.iter().find_map(|client| {
            read_small(
                &client.join(format!(r"appcache\appinfo\appinfo_{no:02x}.vdf")),
                8 << 20,
            )
        });
        for (id, dir, name) in apps {
            let paths = data
                .as_deref()
                .and_then(|bytes| executables(bytes, id))
                .unwrap_or_default()
                .into_iter()
                .filter_map(|s| relative(&dir, s))
                .collect();
            games::game(index, &name, &dir, "Steam", paths, Some(id));
        }
    }
}

fn shard_number(id: u32) -> u8 {
    let a = (id ^ (id >> 16)).wrapping_mul(0x85ebca6b);
    let b = (a ^ (a >> 13)).wrapping_mul(0xc2b2ae35);
    (b ^ (b >> 16)) as u8
}

fn number(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn executables(bytes: &[u8], id: u32) -> Option<Vec<&str>> {
    if number(bytes, 0)? != 0x0756442a {
        return None;
    }
    let table = 44 + number(bytes, 20)?;
    let data = table + number(bytes, 28)?;
    let key = bytes
        .get(table..data)?
        .split(|&b| b == 0)
        .position(|k| k.eq_ignore_ascii_case(b"executable"))? as u32;
    let mut entries = bytes.get(44..table)?;
    for _ in 0..number(bytes, 16)? {
        if number(entries, 0)? != id as usize {
            entries = entries.get(16 + number(entries, 12)?..)?;
            continue;
        }
        let offset = data + number(entries, 4)?;
        let app = bytes.get(offset + 20..offset + number(entries, 8)?)?;
        // Binary VDF stores string fields as a one-byte type, a little-endian
        // key index, then a NUL-terminated value. Keep only existing relative
        // .exe paths below this app's installation in the game selector.
        let mut paths = Vec::new();
        for (at, item) in app.windows(5).enumerate() {
            if item[0] != 1 || item[1..] != key.to_le_bytes() {
                continue;
            }
            let text = &app[at + 5..];
            let end = text.iter().take(2048).position(|&b| b == 0)?;
            if let Ok(path) = std::str::from_utf8(&text[..end])
                && path.to_ascii_lowercase().ends_with(".exe")
            {
                paths.push(path);
                if paths.len() >= 32 {
                    break;
                }
            }
        }
        return Some(paths);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_paths_and_quotes() {
        let cfg =
            "\"path\"  \"D:\\\\Steam Library\"\n\"other\"  \"ignored\"\n\"path\"  \"F:\\\\Steam\"";
        assert_eq!(
            values(cfg, "path").collect::<Vec<_>>(),
            [r"D:\Steam Library", r"F:\Steam"]
        );
        assert_eq!(
            values(r#""name"   "Game \"Deluxe\"""#, "name")
                .next()
                .unwrap(),
            r#"Game "Deluxe""#
        );
    }

    #[test]
    fn bounded_shard_lookup() {
        let mut data = vec![0u8; 44 + 16];
        let table = b"foo\0executable\0";
        let entry = b"\x01\x01\0\0\0bin\\game.exe\0";
        for (at, value) in [
            (0, 0x0756442a_u32),
            (16, 1),
            (20, 16),
            (28, table.len() as u32),
            (44, 4321),
            (52, 20 + entry.len() as u32),
        ] {
            data[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        data.extend(table);
        data.extend([0; 20]);
        data.extend(entry);
        assert_eq!(executables(&data, 4321).unwrap(), [r"bin\game.exe"]);
        assert!(executables(&data, 1).is_none());
        for len in 0..data.len() {
            assert!(executables(&data[..len], 4321).is_none());
        }
    }
}
