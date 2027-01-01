//! All fixtures and backups for these tests live under the project target.
use super::*;
use crate::catalog;

const UNREAL: &[(&str, &str, usize)] = &[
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
        }
        assert_eq!(fs::read(&path)?, input.as_bytes());
        assert!(!dir.path().join("backups").exists());
    }
    assert_eq!(
        catalog::games()
            .iter()
            .filter(|game| supports(&game.id))
            .count(),
        UNREAL.len() + 6
    );
    assert!(!supports("grand-theft-auto-v-enhanced"));
    assert!(!supports("skyrim-vr"));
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
