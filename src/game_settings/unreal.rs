//! Unreal saves quality groups in GameUserSettings.ini. The same group can
//! have different names and tiers in different games. Require the game's
//! own settings section as well as the shared section before mapping either.
//! https://dev.epicgames.com/documentation/unreal-engine/scalability-reference-for-unreal-engine
use super::{
    Location, Mapping,
    ini::{Ini, Tier},
};
use anyhow::{Context, Result, ensure};
use std::collections::HashMap;
use windows::Win32::UI::Shell::{FOLDERID_Documents, FOLDERID_LocalAppData};

const GROUPS: &str = "ScalabilityGroups";
const EPIC: &[Tier] = &[
    ("Low", &["0"]),
    ("Medium", &["1"]),
    ("High", &["2"]),
    ("Epic", &["3"]),
];
const ULTRA: &[Tier] = &[
    ("Low", &["0"]),
    ("Medium", &["1"]),
    ("High", &["2"]),
    ("Ultra", &["3"]),
];
// Wukong also keeps a one-based copy of the quality levels in UISettingData.
const CINEMATIC: &[Tier] = &[
    ("Low", &["0", "1"]),
    ("Medium", &["1", "2"]),
    ("High", &["2", "3"]),
    ("Very High", &["3", "4"]),
    ("Cinematic", &["4", "5"]),
];

pub(super) struct Game {
    pub id: &'static str,
    pub location: Location,
    section: &'static str,
    levels: &'static [Tier],
    groups: &'static [(&'static str, &'static str)],
}

pub(super) const GAMES: &[Game] = &[
    Game {
        id: "borderlands-3",
        location: (
            FOLDERID_Documents,
            r"My Games\Borderlands 3\Saved\Config\WindowsNoEditor\GameUserSettings.ini",
            &["Borderlands3.exe", "OakGame-Win64-Shipping.exe"],
        ),
        // Borderlands stores menu values as named enums in its own section.
        // https://gist.github.com/tjayr/8d0427376eb4192670f2256922727f8b
        section: "/Script/OakGame.OakGameUserSettings",
        levels: &[
            ("Very Low", &["VeryLow"]),
            ("Low", &["Low"]),
            ("Medium", &["Medium"]),
            ("High", &["High"]),
            ("Ultra", &["Ultra"]),
        ],
        groups: &[
            ("Texture Streaming", "TextureStreamingQuality"),
            ("Material Complexity", "MaterialQuality"),
            ("Shadows", "ShadowQualityMode"),
            ("Draw Distance", "DrawDistanceMode"),
            ("Environment Detail", "EnvironmentDetailMode"),
            ("Terrain Detail", "TerrainMode"),
            ("Foliage", "FoliageMode"),
            ("Character Detail", "CharacterDetailMode"),
            ("Ambient Occlusion", "AmbientOcclusionQualityMode"),
        ],
    },
    Game {
        id: "satisfactory",
        location: (
            FOLDERID_LocalAppData,
            r"FactoryGame\Saved\Config\Windows\GameUserSettings.ini",
            &[
                "FactoryGame.exe",
                "FactoryGame-Win64-Shipping.exe",
                "FactoryGameSteam.exe",
                "FactoryGameSteam-Win64-Shipping.exe",
                "FactoryGameEGS.exe",
                "FactoryGameEGS-Win64-Shipping.exe",
            ],
        ),
        // https://steamcommunity.com/app/526870/discussions/0/532101209809502693/
        section: "/Script/FactoryGame.FGGameUserSettings",
        levels: ULTRA,
        groups: &[
            ("Shadow Quality", "sg.ShadowQuality"),
            ("Post Processing", "sg.PostProcessQuality"),
            ("Texture Quality", "sg.TextureQuality"),
            ("VFX Quality", "sg.EffectsQuality"),
            ("Foliage Quality", "sg.FoliageQuality"),
        ],
    },
    Game {
        id: "black-myth-wukong",
        location: (
            FOLDERID_LocalAppData,
            r"b1\Saved\Config\Windows\GameUserSettings.ini",
            &["b1.exe", "b1-Win64-Shipping.exe"],
        ),
        section: "/Script/GSGameSettings.GSGameUserSettings",
        levels: CINEMATIC,
        groups: &[
            ("View Distance Quality", "sg.ViewDistanceQuality"),
            ("Anti-aliasing", "sg.AntiAliasingQuality"),
            ("Shadow Quality", "sg.ShadowQuality"),
            (
                "Global Illumination Quality",
                "sg.GlobalIlluminationQuality",
            ),
            ("Reflection Quality", "sg.ReflectionQuality"),
            ("Post-Effects Quality", "sg.PostProcessQuality"),
            ("Texture Quality", "sg.TextureQuality"),
            ("Visual Effect Quality", "sg.EffectsQuality"),
            ("Vegetation Quality", "sg.FoliageQuality"),
        ],
    },
    Game {
        id: "clair-obscur-expedition-33",
        location: (
            FOLDERID_LocalAppData,
            r"Sandfall\Saved\Config\Windows\GameUserSettings.ini",
            &["Sandfall.exe", "Sandfall-Win64-Shipping.exe"],
        ),
        section: "/Script/SandFall.ConfigurableGameUserSettings",
        levels: EPIC,
        groups: &[
            ("Anti-aliasing", "sg.AntiAliasingQuality"),
            ("Shadows", "sg.ShadowQuality"),
            ("Global Illumination", "sg.GlobalIlluminationQuality"),
            ("Reflection", "sg.ReflectionQuality"),
            ("Post-processing", "sg.PostProcessQuality"),
            ("Texture", "sg.TextureQuality"),
            ("Visual Effects", "sg.EffectsQuality"),
            ("Foliage", "sg.FoliageQuality"),
            ("Shading", "sg.ShadingQuality"),
        ],
    },
    Game {
        id: "fortnite",
        location: (
            FOLDERID_LocalAppData,
            r"FortniteGame\Saved\Config\WindowsClient\GameUserSettings.ini",
            &[
                "FortniteLauncher.exe",
                "FortniteClient-Win64-Shipping.exe",
                "FortniteClient-Win64-Shipping_BE.exe",
                "FortniteClient-Win64-Shipping_EAC.exe",
                "FortniteClient-Win64-Shipping_EAC_EOS.exe",
            ],
        ),
        section: "/Script/FortniteGame.FortGameUserSettings",
        levels: EPIC,
        // GI and reflection depend on Nanite and have separate desired values.
        groups: &[
            ("Effects", "sg.EffectsQuality"),
            ("Post-processing", "sg.PostProcessQuality"),
            ("Textures", "sg.TextureQuality"),
        ],
    },
    Game {
        id: "hogwarts-legacy",
        location: (
            FOLDERID_LocalAppData,
            r"Hogwarts Legacy\Saved\Config\WindowsNoEditor\GameUserSettings.ini",
            &["HogwartsLegacy.exe", "HogwartsLegacy-Win64-Shipping.exe"],
        ),
        section: "/Script/Phoenix.PhoenixGameSettings",
        levels: ULTRA,
        // https://steamcommunity.com/sharedfiles/filedetails/?id=3421273706
        groups: &[
            ("Effects Quality", "sg.EffectsQuality"),
            ("Fog Quality", "sg.VolumetricsQuality"),
            ("Sky Quality", "sg.SkyQuality"),
            ("Foliage Quality", "sg.FoliageQuality"),
            ("Shadow Quality", "sg.ShadowQuality"),
            ("View Distance Quality", "sg.ViewDistanceQuality"),
            ("Population Quality", "sg.PopulationQuality"),
            ("Material Quality", "sg.ShadingQuality"),
            ("Post-process Quality", "sg.PostProcessQuality"),
        ],
    },
    Game {
        id: "marvel-rivals",
        location: (
            FOLDERID_LocalAppData,
            r"Marvel\Saved\Config\Windows\GameUserSettings.ini",
            &[
                "Marvel.exe",
                "Marvel-Win64-Shipping.exe",
                "MarvelRivals_Launcher.exe",
            ],
        ),
        section: "/Script/Marvel.MarvelGameUserSettings",
        levels: ULTRA,
        groups: &[
            ("Effects Detail", "sg.EffectsQuality"),
            ("Foliage Quality", "sg.FoliageQuality"),
            ("Post Processing", "sg.PostProcessQuality"),
            ("Shadow Detail", "sg.ShadowQuality"),
            ("Texture Detail", "sg.TextureQuality"),
        ],
    },
    Game {
        id: "remnant-ii",
        location: (
            FOLDERID_LocalAppData,
            r"Remnant2\Saved\Config\Windows\GameUserSettings.ini",
            &["Remnant2.exe", "Remnant2-Win64-Shipping.exe"],
        ),
        section: "/Script/GunfireRuntime.GameUserSettingsGunfire",
        levels: ULTRA,
        groups: &[
            ("Effects Quality", "sg.EffectsQuality"),
            ("Foliage Quality", "sg.FoliageQuality"),
            ("Post Processing", "sg.PostProcessQuality"),
            ("Shadow Quality", "sg.ShadowQuality"),
            ("View Distance Quality", "sg.ViewDistanceQuality"),
        ],
    },
    Game {
        id: "the-elder-scrolls-iv-oblivion-remastered",
        location: (
            FOLDERID_Documents,
            r"My Games\Oblivion Remastered\Saved\Config\Windows\GameUserSettings.ini",
            &[
                "OblivionRemastered.exe",
                "OblivionRemastered-Win64-Shipping.exe",
            ],
        ),
        section: "/Script/Altar.AltarGameUserSetting",
        levels: ULTRA,
        groups: &[
            ("Effects Quality", "sg.EffectsQuality"),
            ("Foliage Quality", "sg.FoliageQuality"),
            (
                "Global Illumination Quality",
                "sg.GlobalIlluminationQuality",
            ),
            ("Post-Processing Quality", "sg.PostProcessQuality"),
            ("Reflection Quality", "sg.ReflectionQuality"),
            ("Shadow Quality", "sg.ShadowQuality"),
            ("Texture Quality", "sg.TextureQuality"),
            ("View Distance Quality", "sg.ViewDistanceQuality"),
        ],
    },
];

pub(super) fn game(id: &str) -> Option<&'static Game> {
    GAMES.iter().find(|game| game.id == id)
}

// Parse only the flat quoted pairs emitted by Wukong. Borrow the original
// slices so the review changes just the selected digits within the map.
fn ui_settings(data: &str) -> Option<HashMap<&str, &str>> {
    fn token(raw: &str) -> Option<&str> {
        let token = raw.trim_ascii().strip_prefix('"')?.strip_suffix('"')?;
        (!token.contains(['"', '\\', '(', ')'])).then_some(token)
    }
    let mut values = HashMap::new();
    let mut rest = data.strip_prefix('(')?.strip_suffix(')')?.trim_ascii();
    loop {
        let (pair, tail) = rest.strip_prefix('(')?.split_once(')')?;
        let (key, value) = pair.split_once(',')?;
        let key = token(key)?;
        if key.is_empty() || values.insert(key, token(value)?).is_some() {
            return None;
        }
        if tail.trim_ascii().is_empty() {
            return Some(values);
        }
        rest = tail
            .trim_ascii_start()
            .strip_prefix(',')?
            .trim_ascii_start();
    }
}

fn ui_key(key: &str) -> Option<&'static str> {
    Some(match key {
        "sg.ViewDistanceQuality" => "ViewDistance",
        "sg.AntiAliasingQuality" => "AntiAliasing",
        "sg.ShadowQuality" => "ShadowQuality",
        "sg.GlobalIlluminationQuality" => "GlobalIllumination",
        "sg.ReflectionQuality" => "ReflectionQuality",
        "sg.PostProcessQuality" => "PostProcessing",
        "sg.TextureQuality" => "TextureQuality",
        "sg.EffectsQuality" => "FxQuality",
        "sg.FoliageQuality" => "VegetationQuality",
        "bUseVSync" => "Vsync",
        _ => return None,
    })
}

impl Game {
    pub(super) fn plan(
        &self,
        text: &str,
        choices: &[(&str, &str)],
    ) -> Result<Vec<Option<Mapping>>> {
        let ini = Ini::parse_unreal(text)?;
        ensure!(
            ini.has_section(self.section) && ini.has_section(GROUPS),
            "Expected [{}] and [ScalabilityGroups] in GameUserSettings.ini. Check the game edition and reload.",
            self.section,
        );
        let saved_groups = if self.id == "satisfactory" {
            Some(
                ini.value(self.section, "mIntValues")
                    .context("Expected a unique Satisfactory mIntValues map.")?
                    .to_ascii_lowercase(),
            )
        } else {
            None
        };
        let mirrors = if self.id == "black-myth-wukong" {
            Some(
                ini.value(self.section, "UISettingData")
                    .and_then(ui_settings)
                    .context("Expected a unique, well-formed Wukong UISettingData map.")?,
            )
        } else {
            None
        };
        Ok(choices
            .iter()
            .map(|&(name, target)| {
                let (section, key, levels): (_, _, &[Tier]) = match (self.id, name) {
                    ("borderlands-3", "Screen Space Reflections" | "Volumetric Fog") => (
                        self.section,
                        if name == "Volumetric Fog" {
                            "VolumetricFogMode"
                        } else {
                            "ScreenSpaceReflectionsMode"
                        },
                        &[
                            ("Off", &["Off"]),
                            ("Medium", &["Medium"]),
                            ("High", &["High"]),
                            ("Ultra", &["Ultra"]),
                        ],
                    ),
                    ("borderlands-3", "Anisotropic Filtering") => (
                        self.section,
                        "AnisotropicFilteringMode",
                        &[
                            ("2x", &["TwoX"]),
                            ("4x", &["FourX"]),
                            ("8x", &["EightX"]),
                            ("16x", &["SixteenX"]),
                        ],
                    ),
                    ("clair-obscur-expedition-33", "VSync") => (
                        self.section,
                        "bUseVSync",
                        &[("Disabled", &["False"]), ("Enabled", &["True"])],
                    ),
                    ("black-myth-wukong", "VSync") => (
                        self.section,
                        "bUseVSync",
                        &[("Off", &["False", "0"]), ("On", &["True", "1"])],
                    ),
                    (_, "VSync") => (
                        self.section,
                        "bUseVSync",
                        &[("Off", &["False"]), ("On", &["True"])],
                    ),
                    ("fortnite", "View Distance") => (
                        GROUPS,
                        "sg.ViewDistanceQuality",
                        &[
                            ("Near", &["0"]),
                            ("Medium", &["1"]),
                            ("Far", &["2"]),
                            ("Epic", &["3"]),
                        ],
                    ),
                    ("fortnite", "Shadows") => (
                        GROUPS,
                        "sg.ShadowQuality",
                        &[
                            ("Off", &["0"]),
                            ("Medium", &["1"]),
                            ("High", &["2"]),
                            ("Epic", &["3"]),
                        ],
                    ),
                    _ => {
                        let &(_, key) = self.groups.iter().find(|(label, _)| *label == name)?;
                        // Satisfactory also has a game-specific settings map.
                        // Skip any field with a second copy in that map.
                        if saved_groups
                            .as_ref()
                            .is_some_and(|map| map.contains(&key.to_ascii_lowercase()))
                        {
                            return None;
                        }
                        (
                            if self.id == "borderlands-3" {
                                self.section
                            } else {
                                GROUPS
                            },
                            key,
                            self.levels,
                        )
                    }
                };
                if let Some(mirrors) = &mirrors {
                    ini.tuple(
                        &[ini.value(section, key)?, mirrors.get(ui_key(key)?)?],
                        levels,
                        target,
                    )
                } else {
                    ini.tier(&[(section, key)], levels, target)
                }
            })
            .collect())
    }
}
