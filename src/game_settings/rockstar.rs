//! Rockstar writes both enum text and numeric attributes. Only replace
//! existing, allowlisted values. Preserve comments, formatting and every
//! unrelated option, including display, renderer and configSource.
//! RDR2 field reference: https://github.com/Forceflow/rdr2_settings_parser
//! Legacy menus: https://www.nvidia.com/en-us/geforce/news/grand-theft-auto-v-pc-graphics-and-performance-guide/
use super::{Edit, Mapping};
use anyhow::{Result, ensure};
use roxmltree::{Document, Node};
use std::ops::Range;

#[derive(Clone, Copy)]
enum Encoding {
    Level,
    Table(&'static [(&'static str, &'static str)]),
    Fraction(f64, f64),
    Percent,
}

use Encoding::{Fraction, Level, Percent, Table};
type Field = (&'static str, &'static str, Encoding);
const BOOL: Encoding = Table(&[("false", "Off"), ("true", "On")]);
const AF: Encoding = Table(&[
    ("0", "Off"),
    ("1", "2x"),
    ("2", "4x"),
    ("3", "8x"),
    ("4", "16x"),
]);
const RDR: &[Field] = &[
    ("Texture Quality", "textureQuality", Level),
    ("Anisotropic Filtering", "anisotropicFiltering", AF),
    ("Lighting Quality", "lightingQuality", Level),
    (
        "Global Illumination Quality",
        "ambientLightingQuality",
        Level,
    ),
    ("Shadow Quality", "shadowQuality", Level),
    ("Far Shadow Quality", "farShadowQuality", Level),
    ("Screen Space Ambient Occlusion", "ssao", Level),
    ("Reflection Quality", "reflectionQuality", Level),
    ("Mirror Quality", "mirrorQuality", Level),
    ("Particle Quality", "particleQuality", Level),
    ("Tessellation Quality", "tessellation", Level),
    ("TAA", "taa", Level),
    ("FXAA", "fxaaEnabled", BOOL),
    (
        "MSAA",
        "msaa",
        Table(&[("0", "Off"), ("2", "2x"), ("4", "4x"), ("8", "8x")]),
    ),
];

// Do not change aggregate water or volumetrics presets. They can require
// coordinated changes to game-generated subsettings on the next launch.
const ADVANCED: &[Field] = &[
    (
        "Near Volumetric Resolution",
        "scatteringVolumeQuality",
        Level,
    ),
    (
        "Far Volumetric Resolution",
        "volumetricsRaymarchQuality",
        Level,
    ),
    (
        "Volumetric Lighting Quality",
        "volumetricsLightingQuality",
        Level,
    ),
    (
        "Unlocked Volumetric Raymarch Resolution",
        "volumetricsRaymarchResolutionUnclamped",
        BOOL,
    ),
    (
        "Particle Lighting Quality",
        "particleLightingQuality",
        Level,
    ),
    ("Soft Shadows", "shadowSoftShadows", Level),
    ("Grass Shadows", "shadowGrassShadows", Level),
    ("Long Shadows", "shadowLongShadows", BOOL),
    (
        "Full Resolution Screen Space Ambient Occlusion",
        "ssaoFullScreenEnabled",
        BOOL,
    ),
    ("Water Refraction Quality", "waterRefractionQuality", Level),
    ("Water Reflection Quality", "waterReflectionQuality", Level),
    (
        "Water Physics Quality",
        "waterSimulationQuality",
        Table(&[("0", "0"), ("1", "1"), ("2", "2"), ("3", "3"), ("4", "4")]),
    ),
    ("Water Lighting Quality", "waterLightingQuality", Level),
    ("Motion Blur", "motionBlur", BOOL),
    (
        "Reflection MSAA",
        "reflectionMSAA",
        Table(&[("0", "Off"), ("1", "2x"), ("2", "4x"), ("3", "8x")]),
    ),
    ("Geometry Level of Detail", "lodScale", Fraction(0.75, 1.0)),
    ("Grass Level of Detail", "grassLod", Fraction(0.5, 3.0)),
    ("Tree Quality", "treeQuality", Level),
    ("Parallax Occlusion Mapping Quality", "POMQuality", Level),
    ("Decal Quality", "decalQuality", Level),
    ("Terrain Shadow Quality", "terrainShadowQuality", Level),
    ("Fur Quality", "furDisplayQuality", Level),
    ("Tree Tessellation", "treeTessellationEnabled", BOOL),
    ("TAA Sharpening", "sharpenIntensity", Fraction(0.0, 1.0)),
    (
        "World Height Shadow Quality",
        "worldHeightShadowQuality",
        Fraction(0.0, 1.0),
    ),
    (
        "Directional Screen Space Shadow Quality",
        "directionalScreenSpaceShadowQuality",
        Fraction(0.0, 1.0),
    ),
];

const QUALITY: Encoding = Table(&[("0", "Normal"), ("1", "High"), ("2", "Very High")]);
const QUALITY_ULTRA: Encoding = Table(&[
    ("0", "Normal"),
    ("1", "High"),
    ("2", "Very High"),
    ("3", "Ultra"),
]);
const GTA: &[Field] = &[
    ("Population Density", "CityDensity", Percent),
    ("Distance Scaling", "LodScale", Percent),
    ("Extended Distance Scaling", "MaxLodScale", Percent),
    ("Grass Quality", "GrassQuality", QUALITY_ULTRA),
    ("Reflection Quality", "ReflectionQuality", QUALITY_ULTRA),
    ("Post FX", "PostFX", QUALITY_ULTRA),
    ("Shader Quality", "ShaderQuality", QUALITY),
    ("Texture Quality", "TextureQuality", QUALITY),
    ("Water Quality", "WaterQuality", QUALITY),
    ("Particles Quality", "ParticleQuality", QUALITY),
    (
        "Shadow Quality",
        "ShadowQuality",
        Table(&[("1", "Normal"), ("2", "High"), ("3", "Very High")]),
    ),
    (
        "Tessellation",
        "Tessellation",
        Table(&[
            ("0", "Off"),
            ("1", "Normal"),
            ("2", "High"),
            ("3", "Very High"),
        ]),
    ),
    (
        "Ambient Occlusion",
        "SSAO",
        Table(&[("0", "Off"), ("1", "Normal"), ("2", "High")]),
    ),
    (
        "Anisotropic Filtering",
        "AnisotropicFiltering",
        Table(&[
            ("0", "Off"),
            ("2", "2x"),
            ("4", "4x"),
            ("8", "8x"),
            ("16", "16x"),
        ]),
    ),
    (
        "Reflection MSAA",
        "ReflectionMSAA",
        Table(&[("0", "Off"), ("2", "2x"), ("4", "4x"), ("8", "8x")]),
    ),
    (
        "High Detail Streaming While Flying",
        "HdStreamingInFlight",
        BOOL,
    ),
    ("High Resolution Shadows", "UltraShadows_Enabled", BOOL),
    ("In-Game Depth of Field Effects", "DoF", BOOL),
    ("Long Shadows", "Shadow_LongShadows", BOOL),
    ("FXAA", "FXAA_Enabled", BOOL),
];

fn unique<'d, 's>(parent: Node<'d, 's>, name: &str) -> Option<Node<'d, 's>> {
    let mut found = parent
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == name);
    let node = found.next()?;
    (found.next().is_none() && node.tag_name().namespace().is_none()).then_some(node)
}

fn location(parent: Node<'_, '_>, tag: &str, level: bool, text: &str) -> Option<Range<usize>> {
    let field = unique(parent, tag)?;
    let (raw, range) = if level {
        let child = field.first_child()?;
        if !child.is_text() || child.next_sibling().is_some() || field.attributes().len() != 0 {
            return None;
        }
        (child.text()?, child.range())
    } else {
        if field.has_children() || field.attributes().len() != 1 {
            return None;
        }
        let attr = field.attribute_node("value")?;
        if attr.namespace().is_some() {
            return None;
        }
        (attr.value(), attr.range_value())
    };
    // Escaped entities and CDATA have decoded contents differing from the
    // byte range. Decline these instead of guessing the replacement span.
    (text.get(range.clone())? == raw).then_some(range)
}

fn level(value: &str) -> Option<&str> {
    let value = value.strip_prefix("kSettingLevel_")?;
    matches!(value, "Off" | "Low" | "Medium" | "High" | "Ultra").then_some(value)
}

fn number(value: &str, low: f64, high: f64) -> Option<f64> {
    if !value.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || value.len() > 12
        || value
            .split_once('.')
            .is_some_and(|(_, frac)| frac.len() > 6)
    {
        return None;
    }
    let v = value.parse().ok()?;
    (low..=high).contains(&v).then_some(v)
}

fn convert(
    kind: Encoding,
    old: &str,
    requested: &str,
    historical: bool,
) -> Option<(String, String)> {
    match kind {
        Level => {
            let new = if historical {
                requested.to_owned()
            } else {
                format!("kSettingLevel_{requested}")
            };
            level(&new)?;
            Some((level(old)?.to_owned(), new))
        }
        Table(pairs) => {
            let current = pairs.iter().find(|(key, _)| *key == old)?.1;
            let val = pairs
                .iter()
                .find(|(key, name)| {
                    if historical {
                        return *key == requested;
                    }
                    *name == requested
                        || name
                            .strip_suffix('x')
                            .is_some_and(|n| Some(n) == requested.strip_prefix('x'))
                })?
                .0;
            Some((current.into(), val.into()))
        }
        Fraction(lo, hi) => {
            let current = number(old, lo, hi)?;
            let value = number(requested, lo, hi)?;
            Some((
                current.to_string(),
                if current == value {
                    old.into()
                } else {
                    format!("{value:.6}")
                },
            ))
        }
        Percent => {
            let current = number(old, 0., 1.)?;
            let percent = number(requested.strip_suffix('%')?, 0., 100.)?;
            if percent.fract() != 0. {
                return None;
            }
            let value = percent / 100.;
            Some((
                format!("{}%", (current * 1e6).round() / 1e4),
                if current == value {
                    old.into()
                } else {
                    format!("{value:.6}")
                },
            ))
        }
    }
}

fn field(
    section: Node<'_, '_>,
    table: &[Field],
    text: &str,
    label: &str,
    requested: &str,
) -> Option<Mapping> {
    let scope = section.tag_name().name();
    let historical = label.strip_prefix(scope).and_then(|n| n.strip_prefix('.'));
    if historical.is_some()
        && !section
            .parent_element()?
            .has_tag_name("rage__fwuiSystemSettingsCollection")
    {
        return None;
    }
    let (_, tag, kind) = *table.iter().find(|&&(name, tag, kind)| {
        name == label
            || historical.is_some_and(|path| {
                if matches!(kind, Level) {
                    path == tag
                } else {
                    path.strip_suffix(".value") == Some(tag)
                }
            })
    })?;
    let range = location(section, tag, matches!(kind, Level), text)?;
    let old = &text[range.clone()];
    let (current, replacement) = convert(kind, old, requested, historical.is_some())?;
    if matches!(kind, Level) {
        let target = level(&replacement)?;
        if target == "Off"
            || (matches!(tag, "taa" | "furDisplayQuality") && !matches!(target, "Medium" | "High"))
            || (matches!(
                tag,
                "shadowGrassShadows" | "waterRefractionQuality" | "waterReflectionQuality"
            ) && target == "Ultra")
        {
            return None;
        }
    }
    let edits = if old == replacement {
        vec![]
    } else {
        vec![Edit { range, replacement }]
    };
    Some(Mapping { current, edits })
}

fn dlss(graphics: Node<'_, '_>, text: &str, requested: &str) -> Option<Mapping> {
    // Change only the quality of already active DLSS. Enabling the upscaler
    // can also require changes to scaling, AA and FSR fields.
    const MODES: &[(&str, &str, &str)] = &[
        ("Quality", "2", "2"),
        ("Balanced", "3", "1"),
        ("Performance", "4", "0"),
        ("Ultra Performance", "5", "3"),
    ];
    let index = location(graphics, "dlssIndex", false, text)?;
    let quality = location(graphics, "dlssQuality", false, text)?;
    let current = MODES
        .iter()
        .find(|(_, i, q)| &text[index.clone()] == *i && &text[quality.clone()] == *q)?
        .0;
    let (_, i, q) = MODES.iter().find(|(name, _, _)| *name == requested)?;
    let mut edits = vec![];
    if current != requested {
        edits.push(Edit {
            range: index,
            replacement: (*i).into(),
        });
        edits.push(Edit {
            range: quality,
            replacement: (*q).into(),
        });
    }
    Some(Mapping {
        current: current.into(),
        edits,
    })
}

pub(super) fn plan(
    game: &str,
    text: &str,
    choices: &[(&str, &str)],
) -> Result<Vec<Option<Mapping>>> {
    let doc = Document::parse(text)?;
    let root = doc.root_element();
    let rdr = game == "red-dead-redemption-2";
    let (root_tag, version) = match game {
        "red-dead-redemption-2" => ("rage__fwuiSystemSettingsCollection", "37"),
        "grand-theft-auto-v-legacy" => ("Settings", "27"),
        _ => anyhow::bail!("Unsupported Rockstar game"),
    };
    ensure!(
        root.has_tag_name(root_tag)
            && root.tag_name().namespace().is_none()
            && location(root, "version", false, text).is_some_and(|r| &text[r] == version),
        "Unrecognized Rockstar settings format or version"
    );
    let graphics =
        unique(root, "graphics").ok_or_else(|| anyhow::anyhow!("Expected one graphics section"))?;
    let advanced = unique(root, "advancedGraphics")
        .filter(|s| location(*s, "locked", false, text).is_some_and(|r| &text[r] == "false"));
    let inactive = |tag| location(graphics, tag, false, text).is_some_and(|r| &text[r] == "0");
    Ok(choices
        .iter()
        .map(|&(label, value)| {
            if !rdr {
                return field(graphics, GTA, text, label, value);
            }
            if label == "NVIDIA DLSS" && inactive("fsr2Index") {
                return dlss(graphics, text, value);
            }
            if !(inactive("dlssIndex") && inactive("fsr2Index"))
                && matches!(
                    label,
                    "FXAA"
                        | "TAA"
                        | "MSAA"
                        | "TAA Sharpening"
                        | "graphics.taa"
                        | "graphics.msaa.value"
                        | "graphics.fxaaEnabled.value"
                        | "advancedGraphics.sharpenIntensity.value"
                )
            {
                return None;
            }
            field(graphics, RDR, text, label, value)
                .or_else(|| field(advanced?, ADVANCED, text, label, value))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RDR_ID: &str = "red-dead-redemption-2";
    const GTA_ID: &str = "grand-theft-auto-v-legacy";
    const GTA_XML: &str = r#"<Settings><version value="27"/><graphics><!-- untouched -->
<CityDensity value="0.500000"/><GrassQuality value='1'/><ReflectionMSAA value="2"/>
<AnisotropicFiltering value="16"/><TXAA_Enabled value="true"/></graphics>
<video><GrassQuality value="3"/></video></Settings>"#;
    const RDR_XML: &str = r#"<rage__fwuiSystemSettingsCollection><version value="37"/>
<graphics><lightingQuality>kSettingLevel_Ultra</lightingQuality><taa>kSettingLevel_High</taa>
<dlssIndex value="2"/><dlssQuality value="2"/><fsr2Index value="0"/></graphics>
<advancedGraphics><locked value="false"/><API>kSettingAPI_Vulkan</API>
<treeTessellationEnabled value="true"/><reflectionMSAA value="1"/><lodScale value="0.900000"/>
</advancedGraphics></rage__fwuiSystemSettingsCollection>"#;

    fn roundtrip(game: &str, xml: &str, choices: &[(&str, &str)]) -> String {
        let mut result = xml.to_owned();
        let mut edits = plan(game, xml, choices)
            .unwrap()
            .into_iter()
            .flat_map(|row| row.unwrap().edits)
            .collect::<Vec<_>>();
        edits.sort_by_key(|e| std::cmp::Reverse(e.range.start));
        for e in edits {
            result.replace_range(e.range, &e.replacement);
        }
        assert!(
            plan(game, &result, choices)
                .unwrap()
                .into_iter()
                .all(|r| r.unwrap().edits.is_empty())
        );
        result
    }

    #[test]
    fn gta_edits_only_exact_ranges_and_supports_both_filter_spellings() {
        let choices = [
            ("Grass Quality", "Ultra"),
            ("Anisotropic Filtering", "x16"),
            ("Population Density", "75%"),
            ("Reflection MSAA", "Off"),
        ];
        let original = GTA_XML
            .replace("untouched", "entrée – 🎮")
            .replace('\n', "\r\n");
        let updated = roundtrip(GTA_ID, &original, &choices);
        assert_eq!(
            updated,
            original
                .replace("0.500000", "0.750000")
                .replace("'1'", "'3'")
                .replace("\"2\"", "\"0\"")
        );
        let rows = plan(GTA_ID, &updated, &[("Anisotropic Filtering", "16x")]).unwrap();
        assert!(rows[0].as_ref().unwrap().edits.is_empty());
    }

    #[test]
    fn rdr_history_matches_only_known_fields_and_parses_paired_dlss() {
        let settings = [
            ("graphics.lightingQuality", "kSettingLevel_Medium"),
            ("advancedGraphics.treeTessellationEnabled.value", "false"),
            ("Reflection MSAA", "8x"),
            ("Geometry Level of Detail", "1.00"),
            ("NVIDIA DLSS", "Balanced"),
        ];
        let original = plan(RDR_ID, RDR_XML, &settings).unwrap();
        assert_eq!(original[0].as_ref().unwrap().current, "Ultra");
        assert_eq!(original[4].as_ref().unwrap().current, "Quality");
        assert_eq!(original[4].as_ref().unwrap().edits.len(), 2);
        let updated = roundtrip(RDR_ID, RDR_XML, &settings);
        assert_eq!(
            updated,
            RDR_XML
                .replace("Ultra", "Medium")
                .replace("\"true\"", "\"false\"")
                .replace("reflectionMSAA value=\"1\"", "reflectionMSAA value=\"3\"")
                .replace("0.900000", "1.000000")
                .replace("dlssIndex value=\"2\"", "dlssIndex value=\"3\"")
                .replace("dlssQuality value=\"2\"", "dlssQuality value=\"1\"")
        );
    }

    #[test]
    fn reject_wrong_game_version_duplicate_and_malformed_xml() {
        assert!(plan(RDR_ID, GTA_XML, &[]).is_err());
        assert!(plan("grand-theft-auto-v-enhanced", GTA_XML, &[]).is_err());
        assert!(plan(GTA_ID, &GTA_XML.replace("27", "28"), &[]).is_err());
        assert!(
            plan(
                GTA_ID,
                &GTA_XML.replace("<graphics>", "<graphics/><graphics>"),
                &[]
            )
            .is_err()
        );
        assert!(plan(GTA_ID, "<Settings>", &[]).is_err());
        for replacement in [
            "<GrassQuality value='1'/><GrassQuality value='2'/>",
            "<GrassQuality value='91'/>",
            "<GrassQuality value='&#49;'/>",
        ] {
            let xml = GTA_XML.replace("<GrassQuality value='1'/>", replacement);
            assert!(plan(GTA_ID, &xml, &[("Grass Quality", "Ultra")]).unwrap()[0].is_none());
        }
    }

    #[test]
    fn skip_unsafe_unknown_and_upscaler_controlled_fields() {
        let unsafe_choices = [
            ("API", "Vulkan"),
            ("advancedGraphics.API", "kSettingAPI_DX12"),
            ("advancedGraphics.locked.value", "true"),
            ("graphics.taa", "kSettingLevel_Medium"),
            ("NVIDIA DLSS", "Off"),
            ("Lighting Quality", "High</lightingQuality>"),
            ("advancedGraphics.lodScale.value", "1.1"),
        ];
        assert!(
            plan(RDR_ID, RDR_XML, &unsafe_choices)
                .unwrap()
                .iter()
                .all(Option::is_none)
        );
        let locked = RDR_XML.replace("locked value=\"false\"", "locked value=\"true\"");
        assert!(plan(RDR_ID, &locked, &[("Tree Tessellation", "Off")]).unwrap()[0].is_none());
        let invalid = [
            ("Population Density", "110%"),
            ("Grass Quality", "0"),
            ("graphics.GrassQuality.value", "2"),
            ("Post FX", "Low"),
        ];
        assert!(
            plan(GTA_ID, GTA_XML, &invalid)
                .unwrap()
                .iter()
                .all(Option::is_none)
        );
    }
}
