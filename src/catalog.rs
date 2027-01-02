//! Read the reviewed Open Game Settings snapshot included with the executable.
//! No discovery data, hardware details or installed title names leave this PC.
use crate::library::Program;
use anyhow::{Context, Result, ensure};
use flate2::read::GzDecoder;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashSet},
    io::Read,
    path::Path,
    sync::OnceLock,
};

pub mod optimize;

#[derive(Deserialize)]
struct Catalog {
    schema_version: u32,
    games: Vec<Game>,
}

#[derive(Deserialize)]
pub struct Game {
    pub id: String,
    pub title: String,
    pub steam: Option<u32>,
    pub executables: Vec<String>,
    pub edition: Option<String>,
    pub profiles: Vec<Profile>,
    pub sources: Vec<Source>,
    pub nvidia: Option<Nvidia>,
    pub historical: Option<History>,
    #[serde(default)]
    pub vendor_tips: Vec<Setting>,
}
#[derive(Deserialize)]
pub struct Source {
    pub id: String,
    pub author: String,
    pub title: String,
    pub url: String,
}
#[derive(Deserialize)]
pub struct History {
    pub profiles: Vec<Profile>,
}
#[derive(Deserialize)]
pub struct Profile {
    pub name: String,
    pub notes: String,
    pub settings: Vec<Setting>,
    #[serde(default)]
    pub base: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub sources: Vec<String>,
    pub source: Option<String>,
}
#[derive(Clone, Deserialize)]
pub struct Setting {
    pub label: String,
    pub value: String,
    #[serde(default, alias = "note")]
    pub why: String,
    pub source: Option<String>,
    #[serde(skip)]
    pub unavailable: bool,
}
#[derive(Deserialize)]
pub struct Nvidia {
    pub observed: String,
    pub cpu: String,
    pub ram_gb: u32,
    pub results: Vec<Reference>,
    settings: BTreeMap<String, BTreeMap<String, String>>,
}
#[derive(Deserialize)]
pub struct Reference {
    pub gpu: String,
    pub modes: BTreeMap<String, String>,
    #[serde(default)]
    unavailable: BTreeMap<String, String>,
}

impl Reference {
    pub fn resolutions(&self) -> Vec<&str> {
        let mut list = self.modes.keys().map(String::as_str).collect::<Vec<_>>();
        list.sort_by_cached_key(|s| {
            s.split_once('x')
                .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
        });
        list
    }
}

impl Nvidia {
    pub fn rows(&self, reference: &Reference, mode: &str) -> Vec<Setting> {
        let Some(fields) = reference.modes.get(mode).and_then(|k| self.settings.get(k)) else {
            return vec![];
        };
        fields
            .iter()
            .map(|(label, value)| {
                let reason = reference.unavailable.get(label);
                Setting {
                    label: label.clone(),
                    value: value.clone(),
                    why: reason.cloned().unwrap_or_default(),
                    unavailable: reason.is_some(),
                    source: None,
                }
            })
            .collect()
    }
}

fn decode(bytes: &[u8]) -> Result<Catalog> {
    let mut json = Vec::new();
    GzDecoder::new(bytes)
        .take(16 * 1024 * 1024)
        .read_to_end(&mut json)?;
    let mut catalog: Catalog = serde_json::from_slice(&json).context("Invalid game data")?;
    ensure!(
        catalog.schema_version == 1 && !catalog.games.is_empty(),
        "Unsupported game catalogue"
    );
    let mut ids = HashSet::new();
    let mut apps = HashSet::new();
    for g in &mut catalog.games {
        // Supplement missing executable metadata for non-Steam installations.
        // Keep shared launchers out of the library lookup. These aliases do
        // not grant access to any path or change the editor's process checks.
        let binaries: &[&str] = match g.id.as_str() {
            "elden-ring" => &["eldenring.exe"],
            "elden-ring-nightreign" => &["nightreign.exe"],
            "borderlands-3" => &["Borderlands3.exe"],
            // Keep the ambiguous ACS.exe name out of executable matching.
            // Steam AppID and exact title matches still work.
            "assetto-corsa" => &["acs_x86.exe", "AssettoCorsa.exe"],
            "satisfactory" => &[
                "FactoryGame.exe",
                "FactoryGame-Win64-Shipping.exe",
                "FactoryGameSteam.exe",
                "FactoryGameSteam-Win64-Shipping.exe",
                "FactoryGameEGS.exe",
                "FactoryGameEGS-Win64-Shipping.exe",
            ],
            "clair-obscur-expedition-33" => &["Sandfall.exe", "Sandfall-Win64-Shipping.exe"],
            "fortnite" => &["FortniteClient-Win64-Shipping.exe"],
            "marvel-rivals" => &["Marvel-Win64-Shipping.exe"],
            "remnant-ii" => &["Remnant2.exe", "Remnant2-Win64-Shipping.exe"],
            "the-elder-scrolls-iv-oblivion-remastered" => &[
                "OblivionRemastered.exe",
                "OblivionRemastered-Win64-Shipping.exe",
            ],
            "skyrim-special-edition" => &["SkyrimSE.exe"],
            _ => &[],
        };
        for &name in binaries {
            if !g
                .executables
                .iter()
                .any(|exe| exe.eq_ignore_ascii_case(name))
            {
                g.executables.push(name.into());
            }
        }
        ensure!(
            ids.insert(&g.id) && g.steam.is_none_or(|id| apps.insert(id)),
            "Duplicate game"
        );
        ensure!(
            !g.profiles.is_empty() || g.nvidia.is_some(),
            "No presets for {}",
            g.title
        );
        if let Some(n) = &g.nvidia {
            ensure!(
                !n.results.is_empty()
                    && n.results.iter().all(|r| !r.modes.is_empty()
                        && r.modes
                            .values()
                            .all(|k| n.settings.get(k).is_some_and(|m| !m.is_empty()))),
                "Invalid NVIDIA preset"
            );
        }
    }
    Ok(catalog)
}
pub fn games() -> &'static [Game] {
    static DATA: OnceLock<Vec<Game>> = OnceLock::new();
    DATA.get_or_init(|| {
        decode(include_bytes!("../assets/game-settings.json.gz"))
            .map(|c| c.games)
            .unwrap_or_default()
    })
}

fn unique(mut it: impl Iterator<Item = &'static Game>) -> Option<&'static Game> {
    let game = it.next()?;
    it.next().is_none().then_some(game)
}

pub fn matched(program: &Program) -> Option<&'static Game> {
    if let Some(id) = program.steam_id {
        // A named edition from a different AppID must never be substituted.
        return games().iter().find(|g| g.steam == Some(id));
    }
    let by_exe = for_exe(&program.exe);
    if by_exe.is_some() || !program.game {
        return by_exe;
    }
    by_name(&program.name)
}
pub fn for_exe(exe: &str) -> Option<&'static Game> {
    let name = Path::new(exe).file_name()?.to_str()?;
    unique(
        games()
            .iter()
            .filter(|g| g.executables.iter().any(|e| e.eq_ignore_ascii_case(name))),
    )
}
pub fn by_name(name: &str) -> Option<&'static Game> {
    unique(
        games()
            .iter()
            .filter(|g| g.title.eq_ignore_ascii_case(name)),
    )
}
pub fn gpu_key(name: &str) -> String {
    let mut name = name.to_ascii_lowercase();
    for prefix in ["nvidia ", "geforce "] {
        if let Some(rest) = name.strip_prefix(prefix) {
            name = rest.to_owned()
        }
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bundled_catalog_is_consistent() {
        let games = games();
        assert!(games.len() >= 100);
        let mut modes = 0;
        for g in games {
            if let Some(n) = &g.nvidia {
                for reference in &n.results {
                    for mode in reference.modes.keys() {
                        assert!(!n.rows(reference, mode).is_empty());
                        modes += 1;
                    }
                    assert!(n.rows(reference, "0x0").is_empty());
                }
            }
        }
        assert!(modes >= 3500);
        let n = by_name("Cyberpunk 2077").unwrap().nvidia.as_ref().unwrap();
        let r = n.results.iter().find(|r| r.gpu == "RTX 4090").unwrap();
        assert!(
            n.rows(r, "3840x2160")
                .iter()
                .any(|s| s.label.contains("Multi Frame Generation") && s.unavailable)
        );
    }
    #[test]
    fn matches_non_steam_copies_but_never_a_shared_launcher() {
        for (exe, id) in [
            (r"D:\Game\NIGHTREIGN.exe", "elden-ring-nightreign"),
            ("EldenRing.exe", "elden-ring"),
            ("FactoryGameEGS-Win64-Shipping.exe", "satisfactory"),
            ("FortniteClient-Win64-Shipping.exe", "fortnite"),
            ("Borderlands3.exe", "borderlands-3"),
            ("acs_x86.exe", "assetto-corsa"),
        ] {
            assert_eq!(for_exe(exe).unwrap().id, id);
        }
        assert!(for_exe("start_protected_game.exe").is_none());
        assert!(for_exe("ACS.exe").is_none());
    }
    #[test]
    fn ids_precede_exe_matches() {
        let mut game = Program {
            steam_id: Some(1174180),
            name: "Launcher".into(),
            exe: r"X:\Games\Cyberpunk2077.exe".into(),
            source: "Steam".into(),
            game: true,
        };
        assert_eq!(matched(&game).unwrap().id, "red-dead-redemption-2");
        game.steam_id = Some(u32::MAX);
        assert!(matched(&game).is_none());
        game.steam_id = None;
        assert_eq!(matched(&game).unwrap().id, "cyberpunk-2077");
        game.exe = "launcher.exe".into();
        assert!(matched(&game).is_none());
        assert_ne!(gpu_key("NVIDIA GeForce RTX 4070 Ti"), gpu_key("RTX 4070"));
    }
}
