//! Standard Windows launcher preferences. Match complete, known tuples even
//! where only one of the fields would change. Field and vanilla preset references:
//! https://github.com/DoubleYouC/Bethini-Pie-Skyrim-Special-Edition-Plugin/tree/244438de588cab26a59ca7bbe5c723f58e5d5199
//! https://github.com/DoubleYouC/Bethini-Pie-Starfield-Plugin/tree/909ea686c164b6295201bdda11a0826688643a6b
use super::{
    Mapping,
    ini::{Ini, Key, Tier},
};
use anyhow::{Result, bail, ensure};

const DISPLAY: &str = "Display";
type Mapper = fn(&Ini<'_>, &str, &str) -> Option<Mapping>;

pub(super) fn plan(id: &str, text: &str, choices: &[(&str, &str)]) -> Result<Vec<Option<Mapping>>> {
    let ini = Ini::parse(text)?;
    let (section, map): (_, Mapper) = match id {
        "skyrim-special-edition" => ("LOD", skyrim),
        "starfield" => ("Quality", starfield),
        _ => bail!("Unsupported preferences file."),
    };
    ensure!(
        ini.has_section(DISPLAY) && ini.has_section(section),
        "Expected [Display] and [{section}] in the game preferences."
    );
    Ok(choices
        .iter()
        .map(|&(name, target)| map(&ini, name, target))
        .collect())
}

fn skyrim(ini: &Ini<'_>, name: &str, target: &str) -> Option<Mapping> {
    let tier = |keys: &[Key], options: &[Tier]| ini.tier(keys, options, target);
    let flag = |key| tier(&[(DISPLAY, key)], &[("False", &["0"]), ("True", &["1"])]);
    match name {
        "64-bit Render Targets" => flag("bUse64bitsHDRRenderTarget"),
        "Precipitation Occlusion" => flag("bUsePrecipitationOcclusion"),
        "Screen Space Ambient Occlusion" => flag("bSAOEnable"),
        "Screen Space Reflections" => flag("bScreenSpaceReflectionEnabled"),
        "Snow Shader" => flag("bEnableImprovedSnow"),
        "Anti-aliasing" => tier(
            &[(DISPLAY, "bUseTAA"), (DISPLAY, "bFXAAEnabled")],
            &[
                ("Off", &["0", "0"]),
                ("FXAA", &["0", "1"]),
                ("TAA (Best Quality)", &["1", "0"]),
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
            ],
        ),
        "Distant Object Detail" => tier(
            &[
                ("TerrainManager", "fBlockLevel0Distance"),
                ("TerrainManager", "fBlockLevel1Distance"),
                ("TerrainManager", "fBlockMaximumDistance"),
                ("TerrainManager", "fSplitDistanceMult"),
            ],
            &[
                (
                    "Low",
                    &["15000.0000", "25000.0000", "100000.0000", "0.5000"],
                ),
                (
                    "Medium",
                    &["20000.0000", "32000.0000", "100000.0000", "1.1000"],
                ),
                (
                    "High",
                    &["35000.0000", "70000.0000", "250000.0000", "1.5000"],
                ),
                (
                    "Ultra",
                    &["60000.0000", "90000.0000", "250000.0000", "1.5000"],
                ),
            ],
        ),
        "Grass Fade" => tier(
            &[("Grass", "fGrassStartFadeDistance")],
            &[
                ("1000", &["1000.0000"]),
                ("2300", &["2300.0000"]),
                ("7000", &["7000.0000"]),
            ],
        ),
        "Actor Fade" => tier(
            &[("LOD", "fLODFadeOutMultActors")],
            &[
                ("5.000", &["5.0000"]),
                ("7.000", &["7.0000"]),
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
                ("7.000", &["7.0000"]),
                ("9.000", &["9.0000"]),
                ("30.000", &["30.0000"]),
            ],
        ),
        _ => None,
    }
}

fn starfield(ini: &Ini<'_>, name: &str, target: &str) -> Option<Mapping> {
    let flag = |key| {
        ini.tier(
            &[(DISPLAY, key)],
            &[("Off", &["0"]), ("On", &["1"])],
            target,
        )
    };
    match name {
        "Dynamic Resolution" => flag("bDynamicResolutionEnabled"),
        "Enable VRS" => flag("bUseReducedShadingRate"),
        "VSync" => flag("bEnableVsync"),
        "All Layers Use Anisotropic" => flag("bLayeredMaterialAllSamplersForceUseAnisotropic"),
        "Anisotropic Filtering" => ini.tier(
            &[(DISPLAY, "fMaxAnisotropy")],
            &[
                ("2x", &["2.0000"]),
                ("4x", &["4.0000"]),
                ("8x", &["8.0000"]),
                ("16x", &["16.0000"]),
            ],
            target,
        ),
        "Motion Blur" if target == "Off" => ini.tier(
            &[
                ("MotionBlur", "bEnableMotionBlur"),
                ("Quality", "bMotionBlurEnabled"),
            ],
            &[("Off", &["0", "0"]), ("On", &["1", "1"])],
            target,
        ),
        // The numeric renderer quality fields can inherit values from
        // separate preset files. Do not infer slider positions from them.
        _ => None,
    }
}
