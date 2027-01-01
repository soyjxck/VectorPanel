//! All fixtures and backups for these tests live under the project target.
use super::*;
use crate::catalog;

const UNREAL: &[(&str, &str, usize)] = &[
    ("satisfactory", "/Script/FactoryGame.FGGameUserSettings", 5),
    ("borderlands-3", "/Script/OakGame.OakGameUserSettings", 12),
    (
        "black-myth-wukong",
        "/Script/GSGameSettings.GSGameUserSettings",
        10,
    ),
    (
        "clair-obscur-expedition-33",
        "/Script/SandFall.ConfigurableGameUserSettings",
        10,
    ),
    ("fortnite", "/Script/FortniteGame.FortGameUserSettings", 6),
    ("hogwarts-legacy", "/script/phoenix.phoenixgamesettings", 10),
    ("marvel-rivals", "/Script/Marvel.MarvelGameUserSettings", 6),
    (
        "remnant-ii",
        "/script/gunfireruntime.gameusersettingsgunfire",
        6,
    ),
    (
        "the-elder-scrolls-iv-oblivion-remastered",
        "/script/altar.altargameusersetting",
        9,
    ),
];
const ELDEN: &str = r#"<?xml version="1.0" encoding="UTF-16" ?>
<config><ScreenMode>BORDERLESS</ScreenMode>
<Auto-detectBestRenderingSettings>OFF</Auto-detectBestRenderingSettings>
<QualitySetting>CUSTOM</QualitySetting>
<TextureQuality>MEDIUM</TextureQuality>
<SSAO>MAX</SSAO>
<ShadowQuality>LOW</ShadowQuality>
<LightingQuality>MAX</LightingQuality>
<EffectsQuality>MAX</EffectsQuality>
<ReflectionQuality>MAX</ReflectionQuality>
<WaterSurfaceQuality>HIGH</WaterSurfaceQuality>
<ShadeQuality>HIGH</ShadeQuality>
<VolumetricEffectQuality>MAX</VolumetricEffectQuality>
<RaytracingQuality>DISABLE</RaytracingQuality>
<GIDataQuality>HIGH</GIDataQuality>
<GrassQuality>MAX</GrassQuality>
<!-- Keep motion blur, détails and 𐐷 -->
</config>"#;

const ASSETTO: &str = "[VIDEO]
ANISOTROPIC=4
AASAMPLES=2
[EFFECTS]
FXAA=1
RENDER_SMOKE_IN_MIRROR=0
[MIRROR]
HQ=0
[ASSETTOCORSA]
WORLD_DETAIL=4
[POST_PROCESS]
ENABLED=1
HEAT_SHIMMER=0
RAYS_OF_GOD=1
FXAA=0
QUALITY=4
GLARE=2
DOF=0";

const SKYRIM: &str = "[Display]
bUse64bitsHDRRenderTarget=1
bUsePrecipitationOcclusion=0
bSAOEnable=0
bScreenSpaceReflectionEnabled=0
bEnableImprovedSnow=0
bUseTAA=0
bFXAAEnabled=1
bVolumetricLightingEnable=1
iVolumetricLightingQuality=1
[Grass]
fGrassStartFadeDistance=2300
[LOD]
fLODFadeOutMultActors=9
fLODFadeOutMultItems=6.0
fLODFadeOutMultObjects=7.0000
[TerrainManager]
fBlockLevel0Distance=35000
fBlockLevel1Distance=70000
fBlockMaximumDistance=250000
fSplitDistanceMult=1.5";
const STARFIELD: &str = "[Display]
bDynamicResolutionEnabled=1
bUseReducedShadingRate=1
bEnableVsync=1
bLayeredMaterialAllSamplersForceUseAnisotropic=0
fMaxAnisotropy=8.000000
[Quality]
uShadows=5
bMotionBlurEnabled=1
[MotionBlur]
bEnableMotionBlur=1";

fn unreal_file(section: &str) -> String {
    let ui = if section == "/Script/GSGameSettings.GSGameUserSettings" {
        r#"UISettingData=(("QualityLevel", "6"),("Vsync","1"),("ViewDistance","2"),("AntiAliasing","2"),("PostProcessing","2"),("ShadowQuality", "2"),("TextureQuality","2"),("FxQuality","2"),("VegetationQuality","2"),("GlobalIllumination","2"),("ReflectionQuality","2"))"#
    } else if section == "/Script/FactoryGame.FGGameUserSettings" {
        r#"mIntValues=(("FG.ConveyorVisualQuality", 3),("sg.GlobalIlluminationQuality", 1))"#
    } else if section == "/Script/OakGame.OakGameUserSettings" {
        "GraphicsQualityMode=Custom
TextureStreamingQuality=Low
MaterialQuality=Low
AnisotropicFilteringMode=FourX
ShadowQualityMode=Medium
DrawDistanceMode=Medium
EnvironmentDetailMode=Medium
TerrainMode=Medium
FoliageMode=Medium
VolumetricFogMode=Medium
ScreenSpaceReflectionsMode=Medium
CharacterDetailMode=Medium
AmbientOcclusionQualityMode=Medium"
    } else {
        ""
    };
    format!(
        "[{section}]
{ui}
bUseVSync=True
LastCPUBenchmarkSteps=32.345
LastCPUBenchmarkSteps=35.571
[ScalabilityGroups]
sg.ResolutionQuality=85.500000
sg.ShadowQuality=1
sg.EffectsQuality=1
sg.FoliageQuality=1
sg.TextureQuality=1
sg.ViewDistanceQuality=1
sg.VolumetricsQuality=1
sg.PopulationQuality=1
sg.SkyQuality=1
sg.AntiAliasingQuality=1
sg.PostProcessQuality=1
sg.ShadingQuality=1
sg.GlobalIlluminationQuality=1
sg.ReflectionQuality=1"
    )
}

#[test]
fn expanded_adapters_preview_the_bundled_profiles() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    let dir = tempfile::tempdir_in(root)?;
    let cases = UNREAL
        .iter()
        .map(|&(id, section, count)| (id, unreal_file(section), count))
        .chain([
            ("elden-ring", ELDEN.replace("UTF-16", "UTF-8"), 12),
            (
                "elden-ring-nightreign",
                ELDEN.replace("UTF-16", "UTF-8"),
                11,
            ),
            ("assetto-corsa", ASSETTO.into(), 11),
            ("starfield", STARFIELD.into(), 5),
            ("skyrim-special-edition", SKYRIM.into(), 12),
        ]);
    for (id, input, expected) in cases {
        let game = catalog::games()
            .iter()
            .find(|g| g.id == id)
            .context("Missing catalog title")?;
        let (_, relative, processes) = location(id).context("Missing adapter")?;
        assert!(supports(id) && !processes.is_empty() && Path::new(relative).is_relative());
        assert!(
            game.executables
                .iter()
                .all(|exe| processes.iter().any(|p| p.eq_ignore_ascii_case(exe)))
        );
        let path = dir.path().join(id);
        fs::write(&path, &input)?;
        let preview = |rows: &[Setting], minimum: usize| -> Result<()> {
            let config = Config::load(
                id,
                Target {
                    path: path.clone(),
                    processes: &[],
                },
                dir.path().join("backups"),
                rows,
            )?;
            let mapped = config.mappings.iter().flatten().count();
            assert!(
                mapped >= minimum,
                "{id}: {mapped} mapped, expected at least {minimum}"
            );
            let checked = config
                .mappings
                .iter()
                .map(|slot| slot.as_ref().is_some_and(Mapping::changed))
                .collect::<Vec<_>>();
            if checked.contains(&true) {
                let review = config.review(rows, &checked)?;
                assert_eq!(review.changes.len(), checked.iter().filter(|&&v| v).count());
            }
            Ok(())
        };
        for profile in &game.profiles {
            preview(&profile.settings, 1)?;
        }
        let nvidia = game.nvidia.as_ref().context("Missing NVIDIA presets")?;
        for gpu in &nvidia.results {
            for mode in gpu.resolutions() {
                preview(&nvidia.rows(gpu, mode), expected)?;
            }
            if let Some(plan) = catalog::optimize::build(
                nvidia,
                &catalog::gpu_key(&gpu.gpu),
                "3840x2160",
                catalog::optimize::Resources {
                    threads: 8,
                    ram: 12,
                    vram: 6,
                },
            ) {
                for suggestion in plan.variants {
                    preview(&suggestion.rows, expected)?;
                }
            }
        }
        assert_eq!(fs::read(&path)?, input.as_bytes());
        assert!(!dir.path().join("backups").exists());
    }
    assert_eq!(
        catalog::games()
            .iter()
            .filter(|game| supports(&game.id))
            .count(),
        UNREAL.len() + 9
    );
    assert!(!supports("grand-theft-auto-v-enhanced"));
    assert!(!supports("skyrim-vr"));
    Ok(())
}

#[test]
fn changing_a_slider_only_reparses_the_original_snapshot() -> Result<()> {
    let dir = tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))?;
    let path = dir.path().join("GameUserSettings.ini");
    let original = unreal_file("/Script/OakGame.OakGameUserSettings");
    fs::write(&path, &original)?;
    let game = catalog::games()
        .iter()
        .find(|g| g.id == "borderlands-3")
        .unwrap();
    let plan = catalog::optimize::build(
        game.nvidia.as_ref().unwrap(),
        "rtx 4090",
        "3840x2160",
        Default::default(),
    )
    .unwrap();
    let mut config = Config::load(
        &game.id,
        Target {
            path: path.clone(),
            processes: &[],
        },
        dir.path().join("backups"),
        &plan.variants[0].rows,
    )?;
    let externally_edited = format!("{original}\n; changed by game");
    fs::write(&path, &externally_edited)?;
    let rows = &plan.variants.last().unwrap().rows;
    config.remap(rows)?;
    let checked = config
        .mappings
        .iter()
        .map(|m| m.as_ref().is_some_and(Mapping::changed))
        .collect::<Vec<_>>();
    let review = config.review(rows, &checked)?;
    assert!(review.replacement.contains("ShadowQualityMode=Ultra"));
    assert!(config.commit(review).is_err());
    assert!(!config.backup_dir().exists());
    assert_eq!(fs::read_to_string(path)?, externally_edited);
    Ok(())
}

#[test]
fn elden_utf16_preserves_bytes_across_preview_commit_and_restore() -> Result<()> {
    let dir = tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))?;
    let path = dir.path().join("GraphicsConfig.xml");
    let original = Codec::Utf16Le.encode(ELDEN);
    fs::write(&path, &original)?;
    let rows = [Setting {
        label: "Shadow Quality".into(),
        value: "Medium".into(),
        why: String::new(),
        source: None,
        unavailable: false,
    }];
    let load = || {
        Config::load(
            "elden-ring",
            Target {
                path: path.clone(),
                processes: &[],
            },
            dir.path().join("backup"),
            &rows,
        )
    };
    let config = load()?;
    let review = config.review(&rows, &[true])?;
    assert_eq!(fs::read(&path)?, original.as_ref());
    let backup = config.commit(review)?;
    assert_eq!(fs::read(backup)?, original.as_ref());
    let expected = ELDEN.replace(">LOW<", ">MEDIUM<");
    assert_eq!(fs::read(&path)?, Codec::Utf16Le.encode(&expected).as_ref());
    let config = load()?;
    config.commit(config.restore_review()?)?;
    assert_eq!(fs::read(&path)?, original.as_ref());
    assert!(Codec::decode("elden-ring", vec![0xff, 0xfe, 0]).is_err());
    assert!(Codec::decode("elden-ring", vec![0xff, 0xfe, 0, 0xd8]).is_err());
    Ok(())
}

#[test]
fn new_adapters_reject_wrong_schemas_and_ambiguous_or_manual_fields() -> Result<()> {
    let query = [("Shadow Quality", "Medium")];
    for input in [
        ELDEN.replace("CUSTOM", "HIGH"),
        ELDEN.replace("OFF", "ON"),
        ELDEN.replace("TextureQuality", "Other"),
    ] {
        assert!(plan("elden-ring", &input, &query).is_err());
    }
    for input in [
        ELDEN.replace(">LOW<", ">CUSTOM<"),
        ELDEN.replace(">LOW<", "><![CDATA[LOW]]><"),
        ELDEN.replace("</config>", "<ShadowQuality>LOW</ShadowQuality></config>"),
    ] {
        assert!(plan("elden-ring", &input, &query)?[0].is_none());
    }
    let r = plan(
        "assetto-corsa",
        ASSETTO,
        &[
            ("Fast Approximate Anti-aliasing", "On"),
            ("Display Mode", "Full-screen"),
        ],
    )?;
    assert!(r[1].is_none());
    assert_eq!(
        apply_edits(ASSETTO, r.iter().flatten().flat_map(|m| &m.edits).collect())?,
        ASSETTO.replace("FXAA=0", "FXAA=1")
    );
    assert!(plan("assetto-corsa", SKYRIM, &query).is_err());
    let sat = unreal_file("/Script/FactoryGame.FGGameUserSettings")
        .replace("sg.GlobalIlluminationQuality\"", "sg.ShadowQuality\"");
    assert!(plan("satisfactory", &sat, &query)?[0].is_none());
    let bl3 = unreal_file("/Script/OakGame.OakGameUserSettings");
    let mappings = plan("borderlands-3", &bl3, &[("Shadows", "Ultra")])?;
    assert_eq!(
        apply_edits(
            &bl3,
            mappings.iter().flatten().flat_map(|m| &m.edits).collect()
        )?,
        bl3.replace("ShadowQualityMode=Medium", "ShadowQualityMode=Ultra")
    );
    Ok(())
}

#[test]
fn unreal_preserves_bytes_and_uses_the_regular_backup_and_restore() -> Result<()> {
    let dir = tempfile::tempdir_in(Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))?;
    let path = dir.path().join("GameUserSettings.ini");
    let input = "\u{feff}; D\u{e9}tails\r\n[/script/phoenix.phoenixgamesettings]\r\nbUseVSync=True\r\n\
        [ScalabilityGroups]\r\n\tSG.VolumetricsQuality = 0 ; keep\r\nsg.ShadowQuality=1\r\n\
        [Other]\r\nsg.VolumetricsQuality=0";
    fs::write(&path, input)?;
    let rows = [
        ("Fog Quality", "Ultra"),
        ("Shadow Quality", "High"),
        ("VSync", "Off"),
    ]
    .map(|(label, value)| Setting {
        label: label.into(),
        value: value.into(),
        why: String::new(),
        source: None,
        unavailable: false,
    });
    let load = || {
        Config::load(
            "hogwarts-legacy",
            Target {
                path: path.clone(),
                processes: &[],
            },
            dir.path().join("backups"),
            &rows,
        )
    };
    let config = load()?;
    let review = config.review(&rows, &[true, false, true])?;
    let expected = input
        .replace(" = 0 ;", " = 3 ;")
        .replace("VSync=True", "VSync=False");
    assert_eq!(review.replacement, expected);
    assert_eq!(review.changes[0].1, "Low");
    let backup = config.commit(review)?;
    assert_eq!(fs::read(&backup)?, input.as_bytes());
    assert_eq!(fs::read(&path)?, expected.as_bytes());
    let updated = load()?;
    updated.commit(updated.restore_review()?)?;
    assert_eq!(fs::read(&path)?, input.as_bytes());
    Ok(())
}

#[test]
fn unreal_rejects_other_games_ambiguous_fields_and_custom_values() -> Result<()> {
    let id = "fortnite";
    let file = unreal_file("/Script/FortniteGame.FortGameUserSettings");
    for wrong in [
        file.replace("ScalabilityGroups", "ScalabilityGroupsOther"),
        file.replace(
            "/Script/FortniteGame.FortGameUserSettings",
            "/Script/Engine.GameUserSettings",
        ),
        file.replace("sg.ShadowQuality=1", "Other=abc\\\nsg.ShadowQuality=1"),
        format!("{file}\n[SCALABILITYGROUPS]"),
    ] {
        assert!(plan(id, &wrong, &[]).is_err());
    }
    assert!(plan("marvel-rivals", &file, &[]).is_err());
    for altered in [
        file.replace("sg.ShadowQuality=1", "sg.ShadowQuality=4"),
        file.replace("sg.ShadowQuality=1", "sg.ShadowQuality=1.0"),
        file.replace("sg.ShadowQuality=1", "sg.ShadowQuality=0oops"),
        file.replace("sg.ShadowQuality=1", "[Other]\nsg.ShadowQuality=1"),
        format!("{file}\nSG.SHADOWQUALITY=3"),
        format!("{file}\n!sg.ShadowQuality=ClearArray"),
    ] {
        assert!(plan(id, &altered, &[("Shadows", "Off")])?[0].is_none());
    }
    let bad = [
        ("Shadows", "Epic\nother=0"),
        ("Shadows", "Ultra"),
        ("Shadow Quality", "High"),
        ("View Distance", "Low"),
        ("sg.TextureQuality", "High"),
        ("Display Mode", "Borderless"),
    ];
    assert!(plan(id, &file, &bad)?.iter().all(Option::is_none));
    let mapped = plan(id, &file, &[("View Distance", "Near"), ("Shadows", "Off")])?;
    assert!(
        mapped
            .iter()
            .flatten()
            .all(|m| m.current == "Medium" && m.edits[0].replacement == "0")
    );
    assert_eq!(mapped.iter().flatten().count(), 2);
    Ok(())
}

#[test]
fn bethesda_matches_complete_tuples_and_leaves_inherited_quality_alone() -> Result<()> {
    let skyrim = "skyrim-special-edition";
    let options = [
        ("Anti-aliasing", "TAA (Best Quality)"),
        ("Distant Object Detail", "Ultra"),
    ];
    let mappings = plan(skyrim, SKYRIM, &options)?;
    let edits = mappings.iter().flatten().flat_map(|m| &m.edits).collect();
    assert_eq!(
        apply_edits(SKYRIM, edits)?,
        SKYRIM
            .replace("bUseTAA=0", "bUseTAA=1")
            .replace("bFXAAEnabled=1", "bFXAAEnabled=0")
            .replace("35000", "60000.0000")
            .replace("70000", "90000.0000")
    );
    let custom = SKYRIM
        .replace("35000", "35555")
        .replace("bFXAAEnabled", "other");
    assert!(plan(skyrim, &custom, &options)?.iter().all(Option::is_none));
    assert!(plan(skyrim, STARFIELD, &[]).is_err());
    let options = [
        ("Shadow Quality", "High"),
        ("Motion Blur", "Off"),
        ("Anisotropic Filtering", "16x"),
    ];
    let mappings = plan("starfield", STARFIELD, &options)?;
    assert!(mappings[0].is_none());
    let edits = mappings.iter().flatten().flat_map(|m| &m.edits).collect();
    assert_eq!(
        apply_edits(STARFIELD, edits)?,
        STARFIELD
            .replace("BlurEnabled=1", "BlurEnabled=0")
            .replace("MotionBlur=1", "MotionBlur=0")
            .replace("8.000000", "16.0000")
    );
    let mixed = STARFIELD.replace("BlurEnabled=1", "BlurEnabled=0");
    assert!(plan("starfield", &mixed, &options)?[1].is_none());
    Ok(())
}

#[test]
fn wukong_updates_only_agreeing_pairs_in_both_representations() -> Result<()> {
    let id = "black-myth-wukong";
    let file = unreal_file("/Script/GSGameSettings.GSGameUserSettings");
    let options = [("Shadow Quality", "Cinematic"), ("VSync", "Off")];
    let mappings = plan(id, &file, &options)?;
    let edits = mappings.iter().flatten().flat_map(|m| &m.edits).collect();
    assert_eq!(
        apply_edits(&file, edits)?,
        file.replace("sg.ShadowQuality=1", "sg.ShadowQuality=4")
            .replace(r#""ShadowQuality", "2""#, r#""ShadowQuality", "5""#)
            .replace("bUseVSync=True", "bUseVSync=False")
            .replace(r#""Vsync","1""#, r#""Vsync","0""#)
    );
    let mixed = file.replace("sg.ShadowQuality=1", "sg.ShadowQuality=3");
    assert!(plan(id, &mixed, &options)?[0].is_none());
    let duplicate = file.replace("QualityLevel", "ShadowQuality");
    assert!(plan(id, &duplicate, &[]).is_err());
    assert!(plan(id, &file.replace("UISettingData=", "Other="), &[]).is_err());
    Ok(())
}
