//! NVIDIA NGX profile controls. These select driver-provided components for
//! games that already integrate them. They never replace files in a game.
//!
//! DRS DWORD encodings come from NVIDIA's NvApiDriverSettings.h. The policy
//! and user-facing model/count mappings are cross-checked against
//! Orbmu2k/nvidiaProfileInspector's CustomSettingNames.xml and RankFTW/RHI's
//! DlssPresetService. We deliberately omit reserved keys and unused presets.

use super::{Group, Spec};
use nvidia_profile_sys as nv;

const SR: u32 = nv::NGX_DLSS_SR_OVERRIDE_ID as u32;
const SR_MODEL: u32 = nv::NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION_ID as u32;
const SR_MODE: u32 = nv::NGX_DLSS_SR_MODE_ID as u32;
const SR_RATIO: u32 = nv::NGX_DLSS_SR_OVERRIDE_SCALING_RATIO_ID as u32;
const RR: u32 = nv::NGX_DLSS_RR_OVERRIDE_ID as u32;
const RR_MODEL: u32 = nv::NGX_DLSS_RR_OVERRIDE_RENDER_PRESET_SELECTION_ID as u32;
const RR_MODE: u32 = nv::NGX_DLSS_RR_MODE_ID as u32;
const RR_RATIO: u32 = nv::NGX_DLSS_RR_OVERRIDE_SCALING_RATIO_ID as u32;
const FG: u32 = nv::NGX_DLSS_FG_OVERRIDE_ID as u32;
const FG_MODEL: u32 = nv::NGX_DLSS_FG_OVERRIDE_RENDER_PRESET_SELECTION_ID as u32;
const FRAME_MODE: u32 = nv::NGX_DLSSG_MODE_ID as u32;
const FIXED_COUNT: u32 = nv::NGX_DLSSG_MULTI_FRAME_COUNT_ID as u32;
const DYNAMIC_COUNT: u32 = nv::NGX_DLSSG_DYNAMIC_MULTI_FRAME_COUNT_MAX_ID as u32;
const DYNAMIC_FPS: u32 = nv::NGX_DLSSG_DYNAMIC_TARGET_FRAME_RATE_ID as u32;
const NR: u32 = nv::NGX_DLSS_NR_OVERRIDE_ID as u32;
const NR_MODEL: u32 = nv::NGX_DLSS_NR_OVERRIDE_RENDER_PRESET_SELECTION_ID as u32;
const NR_STREAMLINE: u32 = nv::NGX_DLSS_NR_SL_OVERRIDE_ID as u32;
const STREAMLINE: u32 = nv::SL_DLSS_OVERRIDE_ID as u32;
const FORCE_DLAA: u32 = nv::NGX_DLAA_OVERRIDE_ID as u32;
const PERF_TO_ULTRA: u32 = nv::NGX_DLSS_OVERRIDE_OPTIMAL_SETTINGS_ID as u32;

// Driver-dependent companion for SR_MODEL. Not enumerated by public headers.
// 0 = no forced policy, 1 = recommended, 2 = explicit preset.
const SR_POLICY: u32 = 0x0063_4291;
const RECOMMENDED: u32 =
    nv::NGX_DLSS_SR_OVERRIDE_RENDER_PRESET_SELECTION_RENDER_PRESET_Latest as u32;
// Unlike SR, RR and NR, NVIDIA App's recommended FG preset is Default, not Latest.
const FG_RECOMMENDED: u32 =
    nv::NGX_DLSS_FG_OVERRIDE_RENDER_PRESET_SELECTION_RENDER_PRESET_Default as u32;
const GAME: u32 = nv::NGX_DLSS_SR_MODE_NGX_DLSS_SR_MODE_SNIPPET_CONTROLLED as u32;
const CUSTOM: u32 = nv::NGX_DLSS_SR_MODE_NGX_DLSS_SR_MODE_CUSTOM as u32;
const FIXED: u32 = nv::NGX_DLSSG_MODE_ON as u32;
const DYNAMIC: u32 = nv::NGX_DLSSG_MODE_DYNAMIC as u32;
const REFRESH: u32 = nv::NGX_DLSSG_DYNAMIC_TARGET_FRAME_RATE_AUTO as u32;
const COMPONENT: &[(u32, &str)] = &[(0, "Use game version"), (1, "Use driver version")];
const TOGGLE: &[(u32, &str)] = &[(0, "Off"), (1, "On")];
const QUALITIES: &[(u32, &str)] = &[
    (GAME, "Game controlled"),
    (4, "DLAA"),
    (2, "Quality"),
    (1, "Balanced"),
    (0, "Performance"),
    (5, "Ultra Performance"),
    (CUSTOM, "Custom scale"),
];

pub const SPECS: &[Spec] = &[
    Spec::new(
        SR,
        Group::Dlss,
        "Super Resolution override",
        "Select the DLSS Super Resolution version for compatible games.",
        COMPONENT,
    )
    .since(20),
    Spec::new(
        SR_MODEL,
        Group::Dlss,
        "Super Resolution model",
        "Recommended lets the driver choose a preset for each quality mode.",
        &[
            (0, "Game controlled"),
            (RECOMMENDED, "NVIDIA recommended"),
            (13, "M · Performance"),
            (12, "L · Ultra Performance"),
            (11, "K · Transformer"),
            (10, "J · Transformer"),
            (6, "F · Legacy"),
            (5, "E · Legacy"),
            (4, "D · Legacy"),
            (3, "C · Legacy"),
            (2, "B · Legacy"),
            (1, "A · Legacy"),
        ],
    )
    .since(20),
    Spec::new(
        SR_POLICY,
        Group::Dlss,
        "SR preset policy",
        "Driver-dependent. Some games require this to honour a custom model.",
        &[
            (0, "Game controlled"),
            (1, "NVIDIA recommended"),
            (2, "Custom model"),
        ],
    )
    .since(20)
    .fallback(0),
    Spec::new(
        SR_MODE,
        Group::Dlss,
        "Super Resolution quality",
        "Choose a DLSS quality mode. Use the scale control for a custom percentage.",
        QUALITIES,
    )
    .since(20),
    Spec::new(
        SR_RATIO,
        Group::Dlss,
        "Super Resolution scale",
        "Setting a percentage selects custom quality. Higher values render more pixels.",
        &[(0, "Off")],
    )
    .range(33, 100, "%")
    .since(20),
    Spec::new(
        RR,
        Group::Dlss,
        "Ray Reconstruction override",
        "Select the DLSS Ray Reconstruction version in supported ray-traced games.",
        COMPONENT,
    )
    .since(20),
    Spec::new(
        RR_MODEL,
        Group::Dlss,
        "Ray Reconstruction model",
        "Choose the model used when Ray Reconstruction is active.",
        &[
            (0, "Game controlled"),
            (RECOMMENDED, "NVIDIA recommended"),
            (6, "F · Transformer"),
            (5, "E · Transformer"),
            (4, "D · Transformer"),
            (3, "C · Legacy"),
            (2, "B · Legacy"),
            (1, "A · Legacy"),
        ],
    )
    .since(20),
    Spec::new(
        RR_MODE,
        Group::Dlss,
        "Ray Reconstruction quality",
        "Choose a quality mode for Ray Reconstruction, independently of Super Resolution.",
        QUALITIES,
    )
    .since(20),
    Spec::new(
        RR_RATIO,
        Group::Dlss,
        "Ray Reconstruction scale",
        "Setting a percentage selects custom Ray Reconstruction quality.",
        &[(0, "Off")],
    )
    .range(33, 100, "%")
    .since(20),
    Spec::new(
        FG,
        Group::Dlss,
        "Frame Generation override",
        "Select the DLSS Frame Generation version. Enable Frame Generation in the game.",
        COMPONENT,
    )
    .since(40),
    Spec::new(
        FG_MODEL,
        Group::Dlss,
        "Frame Generation model",
        "Choose the model for generated frames. Availability varies by game and driver.",
        &[
            (0, "Game controlled"),
            (FG_RECOMMENDED, "NVIDIA recommended"),
            (3, "C · Performance"),
            (2, "B · Quality"),
            (1, "A"),
            (RECOMMENDED, "Latest"),
        ],
    )
    .since(40),
    Spec::new(
        STREAMLINE,
        Group::Dlss,
        "Streamline override",
        "Select the Streamline integration for supported DLSS games.",
        COMPONENT,
    )
    .since(20)
    .optional(),
    Spec::new(
        FORCE_DLAA,
        Group::Dlss,
        "Force DLAA",
        "Map all Super Resolution modes to native-resolution anti-aliasing.",
        TOGGLE,
    )
    .since(20),
    Spec::new(
        PERF_TO_ULTRA,
        Group::Dlss,
        "Performance remap",
        "Use Ultra Performance when the game requests DLSS Performance.",
        TOGGLE,
    )
    .since(20),
    Spec::new(
        FRAME_MODE,
        Group::Dlss,
        "Multi Frame Generation",
        "Use a fixed multiplier or adapt to a target frame rate on RTX 50 series and later.",
        &[
            (0, "Game controlled"),
            (FIXED, "Fixed"),
            (DYNAMIC, "Dynamic"),
        ],
    )
    .since(50),
    // NVAPI stores the number of generated frames, excluding the real frame.
    Spec::new(
        FIXED_COUNT,
        Group::Dlss,
        "Fixed multiplier",
        "Choose a multiplier to activate fixed Multi Frame Generation.",
        &[
            (0, "Game controlled"),
            (1, "2×"),
            (2, "3×"),
            (3, "4×"),
            (4, "5×"),
            (5, "6×"),
        ],
    )
    .since(50),
    Spec::new(
        DYNAMIC_COUNT,
        Group::Dlss,
        "Dynamic multiplier limit",
        "Choose the highest multiplier Dynamic Multi Frame Generation can use.",
        &[
            (0, "Game controlled"),
            (1, "Up to 2×"),
            (2, "Up to 3×"),
            (3, "Up to 4×"),
            (4, "Up to 5×"),
            (5, "Up to 6×"),
        ],
    )
    .since(50),
    Spec::new(
        DYNAMIC_FPS,
        Group::Dlss,
        "Dynamic target frame rate",
        "Target the display refresh rate or a specific FPS with Dynamic Multi Frame Generation.",
        &[(0, "Game controlled"), (REFRESH, "Max refresh rate")],
    )
    .range(20, 1000, "FPS")
    .since(50),
    Spec::new(
        NR,
        Group::Dlss,
        "Neural Rendering override",
        "Select the DLSS Neural Rendering version for games with native support.",
        COMPONENT,
    )
    .since(50),
    Spec::new(
        NR_MODEL,
        Group::Dlss,
        "Neural Rendering model",
        "Select the driver-recommended model in compatible games.",
        &[(0, "Game controlled"), (RECOMMENDED, "NVIDIA recommended")],
    )
    .since(50),
    Spec::new(
        NR_STREAMLINE,
        Group::Dlss,
        "Neural Rendering Streamline",
        "Choose the Streamline component for DLSS Neural Rendering.",
        COMPONENT,
    )
    .since(50),
];

/// Return a complete set of companion edits for an *explicit* selection. The
/// editor shows them for review and can skip already-effective values. A reset
/// or backup restore must preserve inheritance instead of invoking this helper.
pub fn related(id: u32, value: u32) -> Vec<(u32, u32)> {
    let mut edits = Vec::new();
    let component = match (id, value) {
        (SR_MODEL, 0) => return vec![(SR_POLICY, 0)],
        (SR_MODEL, _) => {
            edits.push((SR_POLICY, if value == RECOMMENDED { 1 } else { 2 }));
            SR
        }
        (SR_MODE | RR_MODE, GAME) => return edits,
        (SR_MODE, _) => SR,
        (RR_MODE, _) => RR,
        (_, 0) => return edits,
        (SR_RATIO, _) => {
            edits.push((SR_MODE, CUSTOM));
            SR
        }
        (RR_RATIO, _) => {
            edits.push((RR_MODE, CUSTOM));
            RR
        }
        (FORCE_DLAA, _) => {
            edits.push((PERF_TO_ULTRA, 0));
            SR
        }
        (PERF_TO_ULTRA, _) => {
            edits.push((FORCE_DLAA, 0));
            SR
        }
        (RR_MODEL, _) => RR,
        (FG_MODEL | FRAME_MODE, _) => FG,
        (FIXED_COUNT, _) => {
            edits.push((FRAME_MODE, FIXED));
            FG
        }
        (DYNAMIC_COUNT | DYNAMIC_FPS, _) => {
            edits.push((FRAME_MODE, DYNAMIC));
            FG
        }
        (NR_MODEL, _) => return vec![(NR, 1), (NR_STREAMLINE, 1)],
        _ => return edits,
    };
    edits.push((component, 1));
    edits.push((STREAMLINE, 1));
    edits
}

/// A scale or multiplier switches on a mode that means nothing without it.
pub struct Mode {
    pub id: u32,
    pub on: u32,
    pub off: u32,
    /// The mode is still useful while one of these has a value.
    pub needed_by: &'static [u32],
}

pub fn mode_for(id: u32) -> Option<Mode> {
    let (id, on, off, needed_by): (_, _, _, &[u32]) = match id {
        SR_RATIO => (SR_MODE, CUSTOM, GAME, &[SR_RATIO]),
        RR_RATIO => (RR_MODE, CUSTOM, GAME, &[RR_RATIO]),
        FIXED_COUNT => (FRAME_MODE, FIXED, 0, &[FIXED_COUNT]),
        DYNAMIC_COUNT | DYNAMIC_FPS => (FRAME_MODE, DYNAMIC, 0, &[DYNAMIC_COUNT, DYNAMIC_FPS]),
        _ => return None,
    };
    Some(Mode {
        id,
        on,
        off,
        needed_by,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_have_distinct_recommended_values() {
        assert_eq!(RECOMMENDED, 0x00ff_ffff);
        assert_eq!(FG_RECOMMENDED, 0x00ff_fffe);
        assert!(related(SR_MODEL, 13).contains(&(SR_POLICY, 2)));
        assert!(related(SR_MODEL, RECOMMENDED).contains(&(SR_POLICY, 1)));
        assert_eq!(related(SR_MODEL, 0), [(SR_POLICY, 0)]);
    }

    #[test]
    fn quality_zero_is_performance_and_custom_ratios_select_custom_mode() {
        assert!(related(SR_MODE, 0).contains(&(SR, 1)));
        assert!(related(RR_MODE, 0).contains(&(RR, 1)));
        assert!(related(SR_MODE, GAME).is_empty());
        assert!(related(RR_MODE, GAME).is_empty());
        for (id, mode) in [(SR_RATIO, SR_MODE), (RR_RATIO, RR_MODE)] {
            assert!(related(id, 67).contains(&(mode, CUSTOM)));
            let spec = SPECS.iter().find(|s| s.id == id).unwrap();
            assert!(spec.allows(0) && spec.allows(33) && spec.allows(100));
            assert!(!spec.allows(32) && !spec.allows(101));
        }
    }

    #[test]
    fn multipliers_exclude_the_real_frame() {
        assert_eq!(REFRESH, 0x0100_0000);
        for (id, mode) in [(FIXED_COUNT, FIXED), (DYNAMIC_COUNT, DYNAMIC)] {
            let spec = SPECS.iter().find(|s| s.id == id).unwrap();
            assert!(spec.allows(1) && spec.allows(5) && !spec.allows(6));
            assert!(related(id, 5).contains(&(FRAME_MODE, mode)));
            assert!(related(id, 0).is_empty());
        }
    }

    #[test]
    fn every_linked_edit_is_known_and_reversible() {
        for s in SPECS {
            for &(value, _) in s.choices {
                for (id, v) in related(s.id, value) {
                    assert_ne!(id, s.id);
                    assert!(
                        SPECS
                            .iter()
                            .any(|target| target.id == id && target.allows(v))
                    );
                }
            }
        }
    }
}
