//! Fallout 4 PC launcher preferences. Edit existing values only. A profile is
//! eligible for a setting when all fields of its current tuple are recognized.
//! Vanilla quality tiers and godray/AO switches were checked against
//! https://github.com/DoubleYouC/Bethini-Pie-Fallout-4-Plugin/tree/7f327ea8491fa18e9a072d9aadf6309ea9c5425b
use super::{Edit, Mapping};
use anyhow::{Context, Result, ensure};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

type Fields = HashMap<(String, String), Option<Range<usize>>>;

fn parse(text: &str) -> Result<Fields> {
    ensure!(
        !text.contains('\0'),
        "Unsupported Fallout 4 preferences encoding."
    );
    let mut fields = Fields::new();
    let mut sections = HashSet::new();
    let mut section = String::new();
    let body = text.strip_prefix('\u{feff}').unwrap_or(text);
    for line in body.split_inclusive('\n') {
        let line = line.strip_suffix('\n').unwrap_or(line);
        let line = line.strip_suffix('\r').unwrap_or(line);
        ensure!(
            !line.contains('\r'),
            "Invalid Fallout 4 preferences line ending."
        );
        let content = line
            .split([';', '#'])
            .next()
            .unwrap_or_default()
            .trim_ascii();
        if content.is_empty() {
            continue;
        }
        if content.starts_with('[') {
            let name = content
                .strip_prefix('[')
                .and_then(|s| s.strip_suffix(']'))
                .filter(|s| !s.is_empty() && !s.contains(['[', ']']) && s.trim_ascii() == *s)
                .context("Invalid Fallout 4 section header.")?;
            section = name.to_ascii_lowercase();
            ensure!(
                sections.insert(section.clone()),
                "Duplicate Fallout 4 section."
            );
            continue;
        }
        let Some((key, raw)) = content.split_once('=') else {
            continue;
        };
        let value = raw.trim_ascii();
        // Compute the byte offset from the original slice, including whitespace
        // and any multibyte characters before this line.
        let range = text
            .substr_range(value)
            .context("Invalid Fallout 4 option.")?;
        let key = (section.clone(), key.trim_ascii().to_ascii_lowercase());
        fields
            .entry(key)
            .and_modify(|entry| *entry = None)
            .or_insert(Some(range.into()));
    }
    Ok(fields)
}

type Key = (&'static str, &'static str);
type Tier = (&'static str, &'static [&'static str]);
const DISPLAY: &str = "Display";
const SWITCH: &[Tier] = &[("Off", &["0"]), ("On", &["1"])];

// Compare only canonical decimal spellings (including trailing zeros).
// Never pass a downloaded value or name to the INI writer.
fn same(actual: &str, expected: &str) -> bool {
    fn decimal(s: &str) -> &str {
        if let Some((whole, frac)) = s.split_once('.')
            && !whole.is_empty()
            && !frac.is_empty()
            && whole
                .bytes()
                .chain(frac.bytes())
                .all(|c| c.is_ascii_digit())
        {
            s.trim_end_matches('0').trim_end_matches('.')
        } else {
            s
        }
    }
    actual == expected || (expected.contains('.') && decimal(actual) == decimal(expected))
}

fn map(fields: &Fields, text: &str, name: &str, target: &str) -> Option<Mapping> {
    let field = |&(section, key): &Key| {
        fields
            .get(&(section.to_ascii_lowercase(), key.to_ascii_lowercase()))?
            .clone()
    };
    let tier = |keys: &[Key], options: &[Tier]| {
        let ranges: Vec<_> = keys.iter().map(field).collect::<Option<_>>()?;
        let &(current, _) = options.iter().find(|(_, values)| {
            values.len() == ranges.len()
                && ranges
                    .iter()
                    .zip(*values)
                    .all(|(r, v)| same(&text[r.clone()], v))
        })?;
        let &(_, wanted) = options.iter().find(|(label, _)| *label == target)?;
        if wanted.len() != ranges.len() {
            return None;
        }
        let edits = ranges
            .into_iter()
            .zip(wanted)
            .filter_map(|(range, &v)| {
                (!same(&text[range.clone()], v)).then(|| Edit {
                    range,
                    replacement: v.into(),
                })
            })
            .collect();
        Some(Mapping {
            current: current.to_owned(),
            edits,
        })
    };
    let switch = |section, key| tier(&[(section, key)], SWITCH);
    match name {
        "Wetness" => switch(DISPLAY, "bEnableWetnessMaterials"),
        "Screen Space Reflections" => switch("LightingShader", "bScreenSpaceReflections"),
        "Lens Flare" => switch("Imagespace", "bLensFlare"),
        "Rain Occlusion" => switch(DISPLAY, "bEnableRainOcclusion"),
        // Never turn on the older Flex effects from a catalog entry.
        "Weapon Debris" if target == "Off" => switch("NVFlex", "bNVFlexEnable"),
        "Anti-Aliasing" | "Anti-aliasing" => tier(
            &[(DISPLAY, "sAntiAliasing")],
            &[("TAA", &["TAA"]), ("FXAA", &["FXAA"])],
        ),
        "Anisotropic Filtering" => tier(
            &[(DISPLAY, "iMaxAnisotropy")],
            &[
                ("Off", &["0"]),
                ("2x", &["2"]),
                ("4x", &["4"]),
                ("8x", &["8"]),
                (
                    if target == "16 Samples" {
                        "16 Samples"
                    } else {
                        "16x"
                    },
                    &["16"],
                ),
            ],
        ),
        "Godrays Quality" => tier(
            &[
                (DISPLAY, "bVolumetricLightingEnable"),
                (DISPLAY, "iVolumetricLightingQuality"),
            ],
            &[
                ("Off", &["0", "0"]),
                ("Low", &["1", "0"]),
                ("Medium", &["1", "1"]),
                ("High", &["1", "2"]),
                ("Ultra", &["1", "3"]),
            ],
        ),
        "Shadow Distance" => tier(
            &[
                (DISPLAY, "fDirShadowDistance"),
                (DISPLAY, "fShadowDistance"),
                (DISPLAY, "iDirShadowSplits"),
            ],
            &[
                ("Medium", &["3000.0000", "3000.0000", "2"]),
                ("High", &["14000.0000", "14000.0000", "3"]),
                ("Ultra", &["20000.0000", "20000.0000", "3"]),
            ],
        ),
        "Shadow Quality" => tier(
            &[
                (DISPLAY, "iShadowMapResolution"),
                (DISPLAY, "uiShadowFilter"),
                (DISPLAY, "uiOrthoShadowFilter"),
            ],
            &[
                ("Low", &["1024", "1", "1"]),
                ("Medium", &["2048", "2", "2"]),
                ("High", &["2048", "3", "3"]),
                ("Ultra", &["4096", "3", "3"]),
            ],
        ),
        "Distant Object Detail" => tier(
            &[
                ("TerrainManager", "fBlockLevel0Distance"),
                ("TerrainManager", "fBlockLevel1Distance"),
                ("TerrainManager", "fBlockLevel2Distance"),
                ("TerrainManager", "fBlockMaximumDistance"),
                ("TerrainManager", "fSplitDistanceMult"),
            ],
            &[
                (
                    "Medium",
                    &[
                        "20000.0000",
                        "32000.0000",
                        "80000.0000",
                        "100000.0000",
                        "1.1000",
                    ],
                ),
                (
                    "High",
                    &[
                        "30000.0000",
                        "60000.0000",
                        "110000.0000",
                        "180000.0000",
                        "1.1000",
                    ],
                ),
                (
                    "Ultra",
                    &[
                        "60000.0000",
                        "90000.0000",
                        "110000.0000",
                        "250000.0000",
                        "1.5000",
                    ],
                ),
            ],
        ),
        "Ambient Occlusion" => tier(
            &[(DISPLAY, "bSAOEnable"), ("NVHBAO", "bEnable")],
            &[
                ("Off", &["0", "0"]),
                ("SSAO", &["1", "0"]),
                ("NVIDIA HBAO+", &["1", "1"]),
            ],
        ),
        "Depth of Field" => tier(
            &[
                ("Imagespace", "bDoDepthOfField"),
                ("Imagespace", "bScreenSpaceBokeh"),
            ],
            &[("Standard", &["1", "0"]), ("Bokeh", &["1", "1"])],
        ),
        "Texture Quality" => tier(
            &[(DISPLAY, "iTexMipMapSkip")],
            &[("Medium", &["2"]), ("High", &["1"]), ("Ultra", &["0"])],
        ),
        "Object Detail Fade" => tier(
            &[
                (DISPLAY, "fMeshLODLevel1FadeDist"),
                (DISPLAY, "fMeshLODLevel2FadeDist"),
            ],
            &[
                ("Low", &["4000.0000", "1600.0000"]),
                ("Medium", &["4000.0000", "3000.0000"]),
                ("High", &["6000.0000", "4000.0000"]),
                ("Ultra", &["999999.0000", "999999.0000"]),
            ],
        ),
        // The launcher exposes grass distance in thousands of INI units.
        "Grass Fade" => tier(
            &[("Grass", "fGrassStartFadeDistance")],
            &[
                ("1.000", &["1000.0000"]),
                ("2.000", &["2000.0000"]),
                ("4.000", &["4000.0000"]),
                ("7.000", &["7000.0000"]),
            ],
        ),
        "Actor Fade" => tier(
            &[("LOD", "fLODFadeOutMultActors")],
            &[
                ("5.000", &["5.0000"]),
                ("9.000", &["9.0000"]),
                ("15.000", &["15.0000"]),
            ],
        ),
        "Item Fade" => tier(
            &[("LOD", "fLODFadeOutMultItems")],
            &[
                ("1.500", &["1.5000"]),
                ("3.000", &["3.0000"]),
                ("6.000", &["6.0000"]),
                ("10.000", &["10.0000"]),
            ],
        ),
        "Object Fade" => tier(
            &[("LOD", "fLODFadeOutMultObjects")],
            &[
                ("5.000", &["5.0000"]),
                ("9.000", &["9.0000"]),
                ("30.000", &["30.0000"]),
            ],
        ),
        _ => None,
    }
}

pub(super) fn plan(
    game: &str,
    text: &str,
    choices: &[(&str, &str)],
) -> Result<Vec<Option<Mapping>>> {
    ensure!(game == "fallout-4", "Expected Fallout 4.");
    let fields = parse(text)?;
    Ok(choices
        .iter()
        .map(|&(name, target)| map(&fields, text, name, target))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(input: &str, options: &[(&str, &str)]) -> Result<String> {
        let mut edits = Vec::new();
        for mapping in plan("fallout-4", input, options)? {
            edits.extend(mapping.context("Missing test mapping")?.edits);
        }
        edits.sort_by_key(|e| std::cmp::Reverse(e.range.start));
        let mut output = input.to_owned();
        for edit in edits {
            output.replace_range(edit.range, &edit.replacement);
        }
        for mapping in plan("fallout-4", &output, options)? {
            assert!(mapping.context("Re-read failed")?.edits.is_empty());
        }
        Ok(output)
    }

    #[test]
    fn edits_only_value_spans_even_with_bom_and_comments() -> Result<()> {
        let ini = "\u{feff}; Détails\r\n[display]\r\n\tBEnableWetnessMaterials = 1 ; keep\r\n[Other]\r\nbEnableWetnessMaterials=1\r\n[LightingShader]\r\nbScreenSpaceReflections=0";
        let output = preview(
            ini,
            &[("Wetness", "Off"), ("Screen Space Reflections", "On")],
        )?;
        assert_eq!(
            output,
            ini.replace(" = 1 ;", " = 0 ;")
                .replace("Reflections=0", "Reflections=1")
        );
        Ok(())
    }

    #[test]
    fn recognizes_exact_quality_tuples_only() -> Result<()> {
        let ini = "[Display]\nfDirShadowDistance=20000.0000\nfShadowDistance=20000\niDirShadowSplits=3\nbVolumetricLightingEnable=1\niVolumetricLightingQuality=3\n";
        let output = preview(
            ini,
            &[("Shadow Distance", "Medium"), ("Godrays Quality", "Low")],
        )?;
        assert_eq!(
            output,
            "[Display]\nfDirShadowDistance=3000.0000\nfShadowDistance=3000.0000\niDirShadowSplits=2\nbVolumetricLightingEnable=1\niVolumetricLightingQuality=0\n"
        );
        assert_eq!(
            preview(&output, &[("Godrays Quality", "Off")])?,
            output.replace("Enable=1", "Enable=0")
        );
        for changed in [
            ini.replacen("20000", "17500", 1),
            ini.replace("iDirShadowSplits", "other"),
        ] {
            assert!(plan("fallout-4", &changed, &[("Shadow Distance", "High")])?[0].is_none());
        }
        Ok(())
    }

    #[test]
    fn rejects_ambiguous_or_unsupported_values() -> Result<()> {
        let ini = "[Display]\nbEnableWetnessMaterials=1\nbenablewetnessmaterials=0\niMaxAnisotropy=16\n[NVFlex]\nbNVFlexEnable=0";
        let invalid = [
            ("Wetness", "On"),
            ("Anisotropic Filtering", "1\nnew=1"),
            ("Weapon Debris", "On"),
            ("Display Mode", "Fullscreen"),
        ];
        assert!(
            plan("fallout-4", ini, &invalid)?
                .iter()
                .all(Option::is_none)
        );
        assert!(plan("fallout-4", &format!("{ini}\n[DISPLAY]"), &invalid).is_err());
        assert!(plan("fallout-4", "[Display]\0", &invalid).is_err());
        assert!(plan("fallout-4-vr", ini, &invalid).is_err());
        Ok(())
    }

    #[test]
    fn accepts_catalog_aliases_and_converts_fade_units() -> Result<()> {
        let ini = "[Display]\niMaxAnisotropy=16\nsAntiAliasing=TAA\n[Grass]\nfGrassStartFadeDistance=7000.0";
        for option in ["16 Samples", "16x"] {
            assert_eq!(preview(ini, &[("Anisotropic Filtering", option)])?, ini);
        }
        assert_eq!(
            preview(ini, &[("Anti-Aliasing", "TAA"), ("Grass Fade", "1.000")])?,
            ini.replace("7000.0", "1000.0000")
        );
        Ok(())
    }
}
