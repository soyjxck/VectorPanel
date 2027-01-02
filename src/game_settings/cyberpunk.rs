//! Cyberpunk stores a selected list item twice (value and zero-based index).
//! Borrow the original JSON tokens so edits preserve formatting, key bindings,
//! unknown fields, and the game's precise float representations byte for byte.
use super::{Edit, Mapping};
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use std::collections::{HashMap, HashSet};

#[derive(Deserialize)]
struct Document<'a> {
    #[serde(borrow)]
    data: Vec<Group<'a>>,
}

#[derive(Deserialize)]
struct Group<'a> {
    group_name: String,
    #[serde(borrow)]
    options: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
struct OptionRecord<'a> {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(borrow)]
    value: &'a RawValue,
    #[serde(borrow)]
    index: Option<&'a RawValue>,
    is_dynamic: Option<bool>,
    values: Option<Vec<Value>>,
}

const ADV: &str = "/graphics/advanced";
const RT: &str = "/graphics/raytracing";
const PRE: &str = "/graphics/presets";
const PERF: &str = "/graphics/performance";
const OLD_PERF: &str = "/gameplay/performance";
const VIDEO: &str = "/video/display";

fn field(label: &str) -> Option<(&'static str, &'static str)> {
    Some(match label {
        "Crowd Density" => (PERF, "CrowdDensity"),
        "Contact Shadows" => (ADV, "ContactShadows"),
        "Improved Facial Lighting Geometry" => (ADV, "FacialTangentUpdates"),
        "Anisotropy" => (ADV, "Anisotropy"),
        "Local Shadow Mesh Quality" => (ADV, "ShadowMeshQuality"),
        "Local Shadow Quality" => (ADV, "LocalShadowsQuality"),
        "Cascaded Shadows Range" => (ADV, "CascadedShadowsRange"),
        "Cascaded Shadows Resolution" => (ADV, "CascadedShadowsResolution"),
        "Distant Shadows Resolution" => (ADV, "DistantShadowsResolution"),
        "Volumetric Fog Resolution" => (ADV, "VolumetricFogResolution"),
        "Volumetric Cloud Quality" => (ADV, "VolumetricCloudsQuality"),
        "Max Dynamic Decals" => (ADV, "MaxDynamicDecals"),
        "Screen Space Reflections Quality" => (ADV, "ScreenSpaceReflectionsQuality"),
        "Subsurface Scattering Quality" => (ADV, "SubsurfaceScatteringQuality"),
        "Ambient Occlusion" => (ADV, "AmbientOcclusion"),
        "Color Precision" => (ADV, "ColorPrecision"),
        "Mirror Quality" => (ADV, "MirrorQuality"),
        "Level of Detail (LOD)" => (ADV, "LODPreset"),
        "Ray Tracing" | "NVIDIA RTX: Ray Tracing" => (RT, "RayTracing"),
        "NVIDIA RTX: Ray Traced Lighting" => (RT, "RayTracedLighting"),
        "NVIDIA RTX: Ray Traced Reflections" => (RT, "RayTracedReflections"),
        "NVIDIA RTX: Ray Traced Sun Shadows" => (RT, "RayTracedSunShadows"),
        "NVIDIA RTX: Ray Traced Local Shadows" => (RT, "RayTracedLocalShadows"),
        "NVIDIA RTX: Path Tracing" => (RT, "RayTracedPathTracing"),
        "NVIDIA RTX: DLSS Ray Reconstruction" => (PRE, "DLSS_D"),
        "NVIDIA RTX: DLSS Super Resolution Preset" => (PRE, "DLSS_BackendPreset"),
        "Texture Quality" => (PRE, "TextureQuality"),
        "NVIDIA Reflex" => (VIDEO, "ReflexMode"),
        _ => return None,
    })
}

fn display(key: &str, item: &Value) -> Option<String> {
    if key == "Anisotropy" {
        return Some(item.as_u64()?.to_string());
    }
    let text = item.as_str()?;
    Some(
        match (key, text) {
            ("ScreenSpaceReflectionsQuality", "Insane") => "Psycho",
            ("DLSS_BackendPreset", "Transformer") => "Transformer Model",
            ("DLSS_BackendPreset", "Legacy") => "CNN Model",
            ("ReflexMode", "Enabled") => "On",
            ("ReflexMode", "Disabled") => "Off",
            ("ReflexMode", "Enabled + Boost") => "On + Boost",
            _ => text,
        }
        .to_owned(),
    )
}

fn replace(text: &str, token: &RawValue, replacement: String) -> Option<Edit> {
    let raw = token.get();
    let start = (raw.as_ptr() as usize).checked_sub(text.as_ptr() as usize)?;
    let range = start..start.checked_add(raw.len())?;
    (text.get(range.clone())? == raw).then_some(Edit { range, replacement })
}

fn plan_record(text: &str, row: &OptionRecord<'_>, target: &str) -> Option<Mapping> {
    let mut edits = Vec::new();
    let key = row.name.as_str();
    let expected = match key {
        "CrowdDensity" => "name_list",
        "Anisotropy" => "int_list",
        "ContactShadows"
        | "FacialTangentUpdates"
        | "RayTracing"
        | "RayTracedReflections"
        | "RayTracedSunShadows"
        | "RayTracedLocalShadows"
        | "RayTracedPathTracing"
        | "DLSS_D" => "bool",
        _ => "string_list",
    };
    if row.kind != expected || row.is_dynamic == Some(true) {
        return None;
    }
    if expected == "bool" {
        if row.index.is_some() || row.values.is_some() {
            return None;
        }
        let enabled = serde_json::from_str::<bool>(row.value.get()).ok()?;
        let next = match target {
            "On" => true,
            "Off" => false,
            _ => return None,
        };
        if next != enabled {
            edits.push(replace(text, row.value, next.to_string())?);
        }
        return Some(Mapping {
            current: if enabled { "On" } else { "Off" }.into(),
            target: target.into(),
            edits,
        });
    }

    // Dynamic lists omit the supported value/index pairs. Never guess them.
    let index = row.index?;
    let old = serde_json::from_str::<usize>(index.get()).ok()?;
    let values = row.values.as_ref()?;
    let selected = values.get(old)?;
    if row.is_dynamic != Some(false)
        || &serde_json::from_str::<Value>(row.value.get()).ok()? != selected
    {
        return None;
    }
    let names = values
        .iter()
        .map(|v| display(key, v))
        .collect::<Option<Vec<_>>>()?;
    if names.iter().collect::<HashSet<_>>().len() != names.len() {
        return None;
    }
    let new = names.iter().position(|v| v == target)?;
    if old != new {
        edits.push(replace(text, row.value, values[new].to_string())?);
        edits.push(replace(text, index, new.to_string())?);
    }
    Some(Mapping {
        current: names[old].clone(),
        target: target.into(),
        edits,
    })
}

pub(super) fn plan(
    game: &str,
    text: &str,
    choices: &[(&str, &str)],
) -> Result<Vec<Option<Mapping>>> {
    ensure!(
        game == "cyberpunk-2077",
        "Unexpected game for Cyberpunk settings"
    );
    let doc: Document<'_> = serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text))?;
    let mut groups = HashMap::new();
    for block in doc.data {
        let group = block.group_name.as_str();
        if !matches!(group, ADV | RT | PRE | PERF | OLD_PERF | VIDEO) {
            continue;
        }
        let mut options = HashMap::new();
        for raw in block.options {
            let option: OptionRecord<'_> = serde_json::from_str(raw.get())?;
            ensure!(
                options.insert(option.name.clone(), option).is_none(),
                "Duplicate Cyberpunk setting in {group}"
            );
        }
        ensure!(
            groups.insert(block.group_name, options).is_none(),
            "Duplicate Cyberpunk settings group"
        );
    }
    Ok(choices
        .iter()
        .map(|&(label, target)| {
            let (group, key) = field(label)?;
            let find = |section: &str| groups.get(section)?.get(key);
            let current = find(group);
            if group != PERF {
                return plan_record(text, current?, target);
            }
            // Some versions keep both the old and new CrowdDensity records.
            // An inconsistent mirror cannot safely be treated as authoritative.
            let legacy = find(OLD_PERF);
            let mut mapping = plan_record(text, current.or(legacy)?, target)?;
            if let (Some(_), Some(other)) = (current, legacy) {
                let second = plan_record(text, other, target)?;
                if second.current != mapping.current {
                    return None;
                }
                mapping.edits.extend(second.edits);
            }
            Some(mapping)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAME: &str = "cyberpunk-2077";
    const CONFIG: &str = r#"{
      "data": [
        {"group_name":"/key_bindings/unknown","options":[{"name":"ContactShadows","value":false}]},
        {"group_name":"/graphics/advanced","options":[
          {"name":"ContactShadows","type":"bool","value":false,"default_value":false},
          {"name":"Anisotropy","type":"int_list","value":4,"index":1,"is_dynamic":false,"values":[1,4,8,16]},
          {"name":"ScreenSpaceReflectionsQuality","type":"string_list","value":"Ultra","index":0,"is_dynamic":false,"values":["Ultra","Insane"]}
        ]}
      ],
      "unknown":{"text":"こんにちは","number":0.2000000029}
    }"#;

    fn apply(text: &str, choices: &[(&str, &str)]) -> String {
        let mut edits = plan(GAME, text, choices)
            .unwrap()
            .into_iter()
            .flat_map(|m| m.unwrap().edits)
            .collect::<Vec<_>>();
        edits.sort_by_key(|e| e.range.start);
        let mut result = text.to_owned();
        let mut end = text.len();
        for e in edits.into_iter().rev() {
            assert!(e.range.end <= end);
            end = e.range.start;
            result.replace_range(e.range, &e.replacement);
        }
        let verified = plan(GAME, &result, choices).unwrap();
        for (mapping, (_, target)) in verified.into_iter().zip(choices) {
            let m = mapping.unwrap();
            assert_eq!(m.current, *target);
            assert!(m.edits.is_empty());
        }
        result
    }

    #[test]
    fn patches_only_the_exact_tokens_including_indices() {
        let text = format!("\u{feff}{}", CONFIG.replace('\n', "\r\n"));
        let updated = apply(
            &text,
            &[
                ("Contact Shadows", "On"),
                ("Anisotropy", "16"),
                ("Screen Space Reflections Quality", "Psycho"),
            ],
        );
        let expected = text
            .replace(
                r#""value":false,"default_value""#,
                r#""value":true,"default_value""#,
            )
            .replace(r#""value":4,"index":1"#, r#""value":16,"index":3"#)
            .replace(
                r#""value":"Ultra","index":0"#,
                r#""value":"Insane","index":1"#,
            );
        assert_eq!(updated, expected);
    }

    #[test]
    fn refuses_unknown_labels_values_and_untrusted_indexes() {
        let list = plan(
            GAME,
            CONFIG,
            &[
                ("OutputMonitor", "2"),
                ("Anisotropy", "32"),
                ("Contact Shadows", "True"),
                ("Display Mode", "Windowed"),
                ("ContactShadows", "On"),
            ],
        )
        .unwrap();
        assert!(list.iter().all(Option::is_none));
        for invalid in [
            CONFIG.replace("1,4,8,16", "1,4,16,16"),
            CONFIG.replace("is_dynamic\":false", "is_dynamic\":true"),
            CONFIG.replace("\"index\":1", "\"index\":2"),
            CONFIG.replace("\"index\":1", "\"index\":300"),
        ] {
            assert!(plan(GAME, &invalid, &[("Anisotropy", "16")]).unwrap()[0].is_none());
        }
        assert!(plan("unrelated", CONFIG, &[]).is_err());
        assert!(plan(GAME, &CONFIG.replace("Anisotropy", "ContactShadows"), &[]).is_err());
    }

    #[test]
    fn reconciles_only_consistent_crowd_settings() {
        let text = r#"{"data":[
            {"group_name":"/graphics/performance","options":[{"name":"CrowdDensity","type":"name_list","value":"High","index":1,"values":["Low","High"],"is_dynamic":false}]},
            {"group_name":"/gameplay/performance","options":[{"name":"CrowdDensity","type":"name_list","value":"High","index":1,"values":["Low","High"],"is_dynamic":false}]}
        ]}"#;
        let choices = [("Crowd Density", "Low")];
        assert_eq!(
            apply(text, &choices)
                .matches(r#""value":"Low","index":0"#)
                .count(),
            2
        );
        let different = text.replacen(
            r#""value":"High","index":1"#,
            r#""value":"Low","index":0"#,
            1,
        );
        assert!(plan(GAME, &different, &choices).unwrap()[0].is_none());
    }

    #[test]
    #[ignore = "reads an installed Cyberpunk settings file, simulates edits in memory only"]
    fn read_live_graphics() -> Result<()> {
        let path = std::path::PathBuf::from(std::env::var("LOCALAPPDATA")?)
            .join("CD Projekt Red/Cyberpunk 2077/UserSettings.json");
        let text = std::fs::read_to_string(path)?;
        apply(
            &text,
            &[
                ("Ray Tracing", "Off"),
                ("Screen Space Reflections Quality", "High"),
                ("Volumetric Fog Resolution", "Medium"),
                ("Volumetric Cloud Quality", "Medium"),
                ("Local Shadow Quality", "High"),
                ("Cascaded Shadows Resolution", "Medium"),
                ("Contact Shadows", "On"),
                ("Crowd Density", "Low"),
            ],
        );
        Ok(())
    }
}
