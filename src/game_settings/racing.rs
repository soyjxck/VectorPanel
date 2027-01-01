//! Assetto Corsa, original Windows edition. Use the existing graphics file
//! only. Ignore Content Manager profile files and Custom Shaders Patch options.
//! https://steamcommunity.com/app/244210/discussions/0/594032928485482687/
use super::{
    Mapping,
    ini::{Ini, Tier},
};
use anyhow::{Result, ensure};

const TOGGLE: &[Tier] = &[("Off", &["0"]), ("On", &["1"])];
const QUALITY: &[Tier] = &[
    ("Off", &["0"]),
    ("Very Low", &["1"]),
    ("Low", &["2"]),
    ("Medium", &["3"]),
    ("High", &["4"]),
    ("Ultra", &["5"]),
];

pub(super) fn plan(text: &str, choices: &[(&str, &str)]) -> Result<Vec<Option<Mapping>>> {
    let ini = Ini::parse(text)?;
    ensure!(
        ["VIDEO", "EFFECTS", "ASSETTOCORSA", "POST_PROCESS"]
            .into_iter()
            .all(|s| ini.has_section(s)),
        "Expected Assetto Corsa video.ini. Close Content Manager and reload."
    );
    Ok(choices
        .iter()
        .map(|&(name, target)| {
            let (section, key, levels): (_, _, &[Tier]) = match name {
                "Anti-aliasing" => (
                    "VIDEO",
                    "AASAMPLES",
                    &[
                        ("Off", &["1"]),
                        ("2x", &["2"]),
                        ("4x", &["4"]),
                        ("8x", &["8"]),
                    ],
                ),
                "Anisotropic Filtering" => (
                    "VIDEO",
                    "ANISOTROPIC",
                    &[
                        ("Off", &["1"]),
                        ("2x", &["2"]),
                        ("4x", &["4"]),
                        ("8x", &["8"]),
                        ("16x", &["16"]),
                    ],
                ),
                "Show Smoke In Mirror" => ("EFFECTS", "RENDER_SMOKE_IN_MIRROR", TOGGLE),
                "High Quality Mirror Reflection" => ("MIRROR", "HQ", TOGGLE),
                "Enable Post Process Effect" => ("POST_PROCESS", "ENABLED", TOGGLE),
                "Heat Shimmering Effect" => ("POST_PROCESS", "HEAT_SHIMMER", TOGGLE),
                "Crepuscular Rays" => ("POST_PROCESS", "RAYS_OF_GOD", TOGGLE),
                "Fast Approximate Anti-aliasing" => ("POST_PROCESS", "FXAA", TOGGLE),
                "Depth of Field" => ("POST_PROCESS", "DOF", QUALITY),
                "Glare Quality" => ("POST_PROCESS", "GLARE", QUALITY),
                "Overall Effect Quality" => ("POST_PROCESS", "QUALITY", QUALITY),
                _ => return None,
            };
            ini.tier(&[(section, key)], levels, target)
        })
        .collect())
}
