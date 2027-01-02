//! Both titles store individual quality enums in Roaming\...\GraphicsConfig.xml.
//! https://steamcommunity.com/app/1245620/discussions/0/3177859358967553889/
//! https://www.pcgamingwiki.com/wiki/Elden_Ring_Nightreign
//! https://github.com/EdwardRockingan/Elden-Ring-Nightreign-GraphicsConfig.xml-file
use super::{Edit, Mapping, xml::location};
use anyhow::{Result, ensure};
use roxmltree::Document;

const LEVELS: &[(&str, &str)] = &[
    ("Low", "LOW"),
    ("Medium", "MEDIUM"),
    ("High", "HIGH"),
    ("Maximum", "MAX"),
];

fn field(id: &str, name: &str) -> Option<&'static str> {
    Some(match name {
        "Texture Quality" => "TextureQuality",
        "SSAO" => "SSAO",
        "Shadow Quality" => "ShadowQuality",
        "Lighting Quality" => "LightingQuality",
        "Effects Quality" => "EffectsQuality",
        "Reflection Quality" => "ReflectionQuality",
        "Water Surface Quality" => "WaterSurfaceQuality",
        "Shader Quality" => "ShadeQuality",
        "Volumetric Quality" if id == "elden-ring" => "VolumetricEffectQuality",
        "Volumetric Lighting Quality" if id == "elden-ring-nightreign" => "VolumetricEffectQuality",
        "Global Illumination Quality" => "GIDataQuality",
        "Grass Quality" => "GrassQuality",
        "Ray Tracing Quality" if id == "elden-ring" => "RaytracingQuality",
        _ => return None,
    })
}

pub(super) fn plan(id: &str, text: &str, choices: &[(&str, &str)]) -> Result<Vec<Option<Mapping>>> {
    let doc = Document::parse(text)?;
    let root = doc.root_element();
    let value = |tag| location(root, tag, true, text).and_then(|range| text.get(range));
    ensure!(
        root.has_tag_name("config")
            && root.tag_name().namespace().is_none()
            && value("ScreenMode").is_some()
            && value("TextureQuality").is_some(),
        "Expected a supported GraphicsConfig.xml."
    );
    ensure!(
        value("Auto-detectBestRenderingSettings") == Some("OFF")
            && value("QualitySetting") == Some("CUSTOM"),
        "Turn off automatic detection and choose Custom quality in the game. Close it and reload."
    );
    Ok(choices
        .iter()
        .map(|&(name, target)| {
            let tag = field(id, name)?;
            let range = location(root, tag, true, text)?;
            let old = text.get(range.clone())?;
            let supports_off = matches!(tag, "SSAO" | "RaytracingQuality");
            let mut options = LEVELS
                .iter()
                .copied()
                .filter(|(level, _)| {
                    *level != "Maximum"
                        || !matches!(
                            tag,
                            "GIDataQuality" | "WaterSurfaceQuality" | "ShadeQuality"
                        )
                })
                .chain(supports_off.then_some(("Off", "DISABLE")));
            let current = options.clone().find(|(_, raw)| *raw == old)?.0;
            let wanted = options.find(|(label, _)| *label == target)?.1;
            Some(Mapping {
                current: current.into(),
                target: target.into(),
                edits: (old != wanted)
                    .then(|| Edit {
                        range,
                        replacement: wanted.into(),
                    })
                    .into_iter()
                    .collect(),
            })
        })
        .collect())
}
