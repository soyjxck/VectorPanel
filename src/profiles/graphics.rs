//! Additional 3D driver settings. Public IDs come from NvApiDriverSettings.h.
//! Other IDs and packed values follow NVIDIA Profile Inspector's metadata:
//! https://github.com/Orbmu2k/nvidiaProfileInspector/blob/master/nvidiaProfileInspector/CustomSettingNames.xml
//! These latter settings are driver-dependent and may lack NVAPI enumeration data.

use super::{Group, Spec};
use nvidia_profile_sys as nv;

const OFF_ON: &[(u32, &str)] = &[(0, "Off"), (1, "On")];
const QUEUE: &[(u32, &str)] = &[
    (0, "Application controlled"),
    (1, "1"),
    (2, "2"),
    (3, "3"),
    (4, "4"),
];
const GSYNC_MODES: &[(u32, &str)] = &[
    (0, "Off"),
    (1, "Fullscreen only"),
    (2, "Windowed and fullscreen"),
];

const BACKGROUND_FPS: u32 = 0x1083_5005;
const LOW_LATENCY: u32 = 0x0005_F543;
const ULTRA_SCHEDULING: u32 = 0x1083_5000;
const SMOOTH_MOTION: u32 = 0xB0D3_84C0;
const SMOOTH_MOTION_APIS: u32 = 0xB0CC_0875;
const AUTO_SHADER_COMPILATION: u32 = 0x00EA_D189;
const CUDA_MEMORY_FALLBACK: u32 = 0x10EC_ECC9;
const GSYNC_INDICATOR: u32 = 0x1002_9538;
const RTX_HDR_FLAGS: u32 = 0x0043_2F84;
const IMAGE_SHARPENING: u32 = 0x0059_8928;
const SHARPENING_STRENGTH: u32 = 0x002E_D8CD;
const SHARPENING_IGNORE_GRAIN: u32 = 0x002E_D8CE;
const RTX_DYNAMIC_VIBRANCE: u32 = 0x0098_0880;
const VIBRANCE_INTENSITY: u32 = 0x00AB_AB22;
const VIBRANCE_SATURATION: u32 = 0x00AB_AB13;
const RTX_HDR: u32 = 0x00DD_48FB;
const RESIZABLE_BAR: u32 = 0x000B_FA21;
// Both settings are named by the driver's extended ID table. See also
// https://github.com/Orbmu2k/nvidiaProfileInspector/issues/149
const IMAGE_SCALING: u32 = 0x00AB_AC21;
const SCALING_SHARPNESS: u32 = 0x00AB_AB21;

pub const SPECS: &[Spec] = &[
    Spec::new(
        BACKGROUND_FPS,
        Group::Performance,
        "Background application max frame rate",
        "Limit rendering when a game loses focus to save power and free GPU resources.",
        &[(0, "Off")],
    )
    .range(5, 60, "FPS")
    .fallback(0),
    Spec::new(
        LOW_LATENCY,
        Group::Performance,
        "Low latency mode",
        "On limits the render queue to one frame. Ultra also schedules frames just in time. In-game Reflex takes priority.",
        &[(0, "Off"), (1, "On"), (2, "Ultra")],
    )
    .fallback(0),
    Spec::new(
        ULTRA_SCHEDULING,
        Group::Performance,
        "Ultra low latency scheduling",
        "Use just-in-time submission for low latency mode.",
        OFF_ON,
    )
    .fallback(0)
    .internal(),
    Spec::new(
        nv::PRERENDERLIMIT_ID as u32,
        Group::Advanced,
        "Maximum pre-rendered frames",
        "Limit the number of frames the CPU can queue. Changing low latency mode also sets this limit.",
        QUEUE,
    ),
    Spec::new(
        nv::VRPRERENDERLIMIT_ID as u32,
        Group::Performance,
        "Virtual reality pre-rendered frames",
        "Limit the number of frames the CPU prepares ahead of the GPU in VR.",
        QUEUE,
    ),
    Spec::new(
        SMOOTH_MOTION,
        Group::Performance,
        "Smooth Motion",
        "Generate an intermediate frame in supported games. Disable in-game frame generation first.",
        OFF_ON,
    )
    .since(40)
    .fallback(0),
    Spec::new(
        SMOOTH_MOTION_APIS,
        Group::Advanced,
        "Smooth Motion graphics APIs",
        "Choose which rendering APIs can use Smooth Motion when enabled.",
        &[
            (0, "None"),
            (1, "DirectX 12"),
            (2, "DirectX 11"),
            (3, "DirectX 11 and 12"),
            (4, "Vulkan"),
            (5, "DirectX 12 and Vulkan"),
            (6, "DirectX 11 and Vulkan"),
            (7, "All supported APIs"),
        ],
    )
    .since(40)
    .fallback(7),
    Spec::new(
        RESIZABLE_BAR,
        Group::Performance,
        "Resizable BAR",
        "Choose the game's Resizable BAR policy. Requires firmware and hardware support. Forcing it on may reduce performance.",
        &[(0, "Off"), (1, "Auto"), (2, "On")],
    )
    .program()
    .since(30)
    .fallback(1),
    Spec::new(
        nv::BATTERY_BOOST_APP_FPS_ID as u32,
        Group::Performance,
        "Battery Boost frame rate",
        "Set a target for supported laptops when Battery Boost is active on battery power.",
        &[(0, "No override")],
    )
    .range(30, 60, "FPS"),
    Spec::new(
        nv::PS_SHADERDISKCACHE_ID as u32,
        Group::Performance,
        "Shader cache",
        "Store compiled Direct3D shaders on disk so games can reuse them on subsequent runs.",
        OFF_ON,
    ),
    Spec::new(
        nv::PS_SHADERDISKCACHE_MAX_SIZE_ID as u32,
        Group::Performance,
        "Shader cache size",
        "Limit how much disk space the shader cache can use. Older entries are evicted as the cache fills.",
        &[
            (0, "Disabled"),
            (128, "128 MB"),
            (256, "256 MB"),
            (512, "512 MB"),
            (1024, "1 GB"),
            (4096, "4 GB"),
            (5120, "5 GB"),
            (8192, "8 GB"),
            (10240, "10 GB"),
            (16384, "16 GB"),
            (24576, "24 GB"),
            (32768, "32 GB"),
            (49152, "48 GB"),
            (65536, "64 GB"),
            (102400, "100 GB"),
            (u32::MAX, "Unlimited"),
        ],
    )
    .global(),
    Spec::new(
        AUTO_SHADER_COMPILATION,
        Group::Performance,
        "Auto shader compilation",
        "Choose CPU usage for rebuilding DirectX 12 shaders while idle. Requires a driver with Auto Shader Compilation.",
        &[(0, "Off"), (1, "Low"), (2, "Medium"), (3, "High")],
    )
    .global()
    .fallback(0),
    Spec::new(
        nv::PS_OFFLINE_SHADER_COMPILER_ID as u32,
        Group::Advanced,
        "Offline shader compiler",
        "Allow the driver to compile shaders offline for supported applications.",
        &[
            (nv::PS_OFFLINE_SHADER_COMPILER_OFF as u32, "Off"),
            (nv::PS_OFFLINE_SHADER_COMPILER_ON as u32, "On"),
        ],
    ),
    Spec::new(
        nv::AO_MODE_ID as u32,
        Group::Quality,
        "Ambient occlusion",
        "Add contact shadows around nearby surfaces in games with driver support.",
        &[(0, "Off"), (1, "Performance"), (2, "Quality")],
    ),
    Spec::new(
        nv::AO_MODE_ACTIVE_ID as u32,
        Group::Quality,
        "Ambient occlusion enabled",
        "Activate the chosen ambient occlusion quality mode.",
        OFF_ON,
    )
    .internal(),
    Spec::new(
        nv::AA_MODE_SELECTOR_ID as u32,
        Group::Quality,
        "Antialiasing - mode",
        "Override replaces the game's antialiasing. Enhance requires antialiasing in the game.",
        &[
            (nv::AA_MODE_SELECTOR_APP_CONTROL as u32, "Application controlled"),
            (nv::AA_MODE_SELECTOR_OVERRIDE as u32, "Override"),
            (nv::AA_MODE_SELECTOR_ENHANCE as u32, "Enhance"),
        ],
    ),
    Spec::new(
        nv::AA_MODE_METHOD_ID as u32,
        Group::Quality,
        "Antialiasing - setting",
        "Choose the multisampling level for Override or Enhance in compatible games.",
        &[
            (nv::AA_MODE_METHOD_NONE as u32, "Off"),
            (nv::AA_MODE_METHOD_MULTISAMPLE_2X_DIAGONAL as u32, "2x MSAA"),
            (nv::AA_MODE_METHOD_MULTISAMPLE_4X as u32, "4x MSAA"),
            (nv::AA_MODE_METHOD_MULTISAMPLE_8X as u32, "8x MSAA"),
        ],
    ),
    Spec::new(
        nv::AA_MODE_GAMMACORRECTION_ID as u32,
        Group::Quality,
        "Antialiasing - gamma correction",
        "Correct brightness when blending samples along polygon edges.",
        &[
            (nv::AA_MODE_GAMMACORRECTION_OFF as u32, "Off"),
            (nv::AA_MODE_GAMMACORRECTION_ON_ALWAYS as u32, "On"),
        ],
    ),
    Spec::new(
        nv::AA_MODE_ALPHATOCOVERAGE_ID as u32,
        Group::Quality,
        "Antialiasing - transparency multisampling",
        "Smooth cutout textures such as fences and foliage. Enabling this turns off transparency supersampling.",
        &[
            (nv::AA_MODE_ALPHATOCOVERAGE_MODE_OFF as u32, "Off"),
            (nv::AA_MODE_ALPHATOCOVERAGE_MODE_ON as u32, "On"),
        ],
    ),
    Spec::new(
        nv::AA_MODE_REPLAY_ID as u32,
        Group::Quality,
        "Antialiasing - transparency supersampling",
        "Sample cutout textures at higher resolution. Enabling this turns off transparency multisampling.",
        &[
            (0, "Off"),
            (0x14, "2x supersampling"),
            (0x24, "4x supersampling"),
            (0x34, "8x supersampling"),
            (nv::AA_MODE_REPLAY_TRANSPARENCY as u32, "Supersampling"),
        ],
    ),
    Spec::new(
        nv::MAXWELL_B_SAMPLE_INTERLEAVE_ID as u32,
        Group::Quality,
        "Multi-frame sampled AA (MFAA)",
        "Vary sample positions between frames to improve antialiasing in supported games using MSAA.",
        OFF_ON,
    ),
    Spec::new(
        nv::PS_TEXFILTER_BILINEAR_IN_ANISO_ID as u32,
        Group::Quality,
        "Anisotropic filter optimisation",
        "Allow simpler filtering on some texture layers to reduce GPU work.",
        OFF_ON,
    ),
    Spec::new(
        nv::PS_TEXFILTER_DISABLE_TRILIN_SLOPE_ID as u32,
        Group::Quality,
        "Trilinear optimisation",
        "Allow bilinear filtering where the driver expects little visual difference.",
        // The DRS bit disables the optimisation.
        &[(1, "Off"), (0, "On")],
    ),
    Spec::new(
        nv::AUTO_LODBIASADJUST_ID as u32,
        Group::Quality,
        "Automatic LOD bias",
        "Let the driver adjust texture detail automatically when supersampling.",
        OFF_ON,
    ),
    Spec::new(
        nv::LODBIASADJUST_ID as u32,
        Group::Advanced,
        "Texture LOD bias",
        "Negative offsets sharpen distant textures but can increase shimmering. Positive offsets soften textures.",
        // The signed offset is encoded in eighths of one mip level.
        &[
            (-16_i32 as u32, "-2.00"),
            (-12_i32 as u32, "-1.50"),
            (-8_i32 as u32, "-1.00"),
            (-4_i32 as u32, "-0.50"),
            (-2_i32 as u32, "-0.25"),
            (0, "0.00"),
            (2, "+0.25"),
            (4, "+0.50"),
            (8, "+1.00"),
            (12, "+1.50"),
            (16, "+2.00"),
        ],
    ),
    Spec::new(
        nv::OGL_QUALITY_ENHANCEMENTS_ID as u32,
        Group::Quality,
        "OpenGL texture filtering quality",
        "Choose how much filtering work the driver can skip in OpenGL applications.",
        &[
            (nv::OGL_QUALITY_ENHANCEMENTS_HQUAL as u32, "High quality"),
            (nv::OGL_QUALITY_ENHANCEMENTS_QUAL as u32, "Quality"),
            (nv::OGL_QUALITY_ENHANCEMENTS_PERF as u32, "Performance"),
            (nv::OGL_QUALITY_ENHANCEMENTS_HPERF as u32, "High performance"),
        ],
    ),
    Spec::new(
        IMAGE_SCALING,
        Group::Quality,
        "NVIDIA Image Scaling",
        "Request scaling and sharpening for lower game resolutions. Display scaling and available resolutions are managed separately.",
        OFF_ON,
    )
    .fallback(0),
    Spec::new(
        SCALING_SHARPNESS,
        Group::Quality,
        "Image Scaling - sharpness",
        "Adjust sharpening applied by NVIDIA Image Scaling.",
        &[],
    )
    .range(0, 100, "%")
    .extended(),
    Spec::new(
        nv::NV_QUALITY_UPSCALING_ID as u32,
        Group::Quality,
        "NVIDIA quality upscaling",
        "Request the driver's quality upscaling path for supported lower-resolution content.",
        OFF_ON,
    ),
    Spec::new(
        IMAGE_SHARPENING,
        Group::Quality,
        "Image sharpening",
        "Apply the legacy sharpening filter on drivers that still support it.",
        OFF_ON,
    )
    .fallback(0),
    Spec::new(
        SHARPENING_STRENGTH,
        Group::Quality,
        "Image sharpening - strength",
        "Adjust the strength of the legacy image sharpening filter when enabled.",
        &[],
    )
    .range(0, 100, "%")
    .fallback(50),
    Spec::new(
        SHARPENING_IGNORE_GRAIN,
        Group::Quality,
        "Image sharpening - ignore film grain",
        "Increase to keep the legacy sharpening filter from amplifying film grain.",
        &[],
    )
    .range(0, 100, "%")
    .fallback(17),
    Spec::new(
        RTX_DYNAMIC_VIBRANCE,
        Group::Display,
        "RTX Dynamic Vibrance",
        "Enhance colour contrast in supported games. Requires compatible NVIDIA game filter components.",
        OFF_ON,
    )
    .since(20)
    .fallback(0),
    Spec::new(
        VIBRANCE_INTENSITY,
        Group::Display,
        "RTX Dynamic Vibrance - intensity",
        "Adjust how strongly the filter enhances colours when Dynamic Vibrance is on.",
        &[],
    )
    .since(20)
    .range(0, 100, "%")
    .extended(),
    Spec::new(
        VIBRANCE_SATURATION,
        Group::Display,
        "RTX Dynamic Vibrance - saturation boost",
        "Adjust the additional colour saturation applied by Dynamic Vibrance.",
        &[],
    )
    .since(20)
    .range(0, 100, "%")
    .extended(),
    Spec::new(
        nv::VRRREQUESTSTATE_ID as u32,
        Group::Display,
        "G-SYNC mode",
        "Choose when the driver can use variable refresh on a compatible display with VRR enabled.",
        GSYNC_MODES,
    )
    .global(),
    Spec::new(
        nv::VRR_MODE_ID as u32,
        Group::Display,
        "G-SYNC presentation mode",
        "Match the driver's active presentation mode to the requested G-SYNC mode.",
        GSYNC_MODES,
    )
    .global()
    .internal(),
    Spec::new(
        nv::VRRFEATUREINDICATOR_ID as u32,
        Group::Display,
        "G-SYNC global feature",
        "Enable the driver's global variable refresh feature.",
        OFF_ON,
    )
    .global()
    .internal(),
    Spec::new(
        nv::VRR_APP_OVERRIDE_REQUEST_STATE_ID as u32,
        Group::Display,
        "G-SYNC requested policy",
        "Keep the requested refresh policy in sync with the application policy.",
        &[
            (nv::VRR_APP_OVERRIDE_REQUEST_STATE_ALLOW as u32, "Allow"),
            (nv::VRR_APP_OVERRIDE_REQUEST_STATE_FORCE_OFF as u32, "Force off"),
            (nv::VRR_APP_OVERRIDE_REQUEST_STATE_FIXED_REFRESH as u32, "Fixed refresh"),
        ],
    )
    .internal(),
    Spec::new(
        GSYNC_INDICATOR,
        Group::Display,
        "G-SYNC indicator",
        "Show an on-screen indicator when G-SYNC is active.",
        OFF_ON,
    )
    .global()
    .fallback(0),
    Spec::new(
        nv::VSYNCTEARCONTROL_ID as u32,
        Group::Display,
        "Vertical sync - tear control",
        "Adaptive enables V-Sync and allows tearing when the frame rate drops below the refresh rate.",
        &[
            (nv::VSYNCTEARCONTROL_DISABLE as u32, "Standard"),
            (nv::VSYNCTEARCONTROL_ENABLE as u32, "Adaptive"),
        ],
    ),
    Spec::new(
        RTX_HDR,
        Group::Display,
        "RTX HDR",
        "Convert supported SDR games to HDR. Requires Windows HDR, a compatible display and NVIDIA game filter components.",
        OFF_ON,
    )
    .since(20)
    .fallback(0),
    Spec::new(
        RTX_HDR_FLAGS,
        Group::Display,
        "RTX HDR - driver mode",
        "Convert SDR games to HDR with a choice of debanding strength. Requires Windows HDR. Overlay colour controls do not apply.",
        &[
            (0, "Off"),
            (0x06, "No debanding"),
            (0x0A, "Medium debanding"),
            (0x02, "Very high debanding"),
        ],
    )
    .since(20)
    .fallback(0),
    Spec::new(
        CUDA_MEMORY_FALLBACK,
        Group::Advanced,
        "CUDA - system memory fallback policy",
        "Choose whether CUDA can use slower system memory when video memory runs out. Disabling fallback can cause allocation errors.",
        &[(0, "Driver default"), (1, "Prefer no fallback"), (2, "Prefer fallback")],
    )
    .fallback(0),
    Spec::new(
        nv::OGL_CPL_PREFER_DXPRESENT_ID as u32,
        Group::Advanced,
        "Vulkan/OpenGL present method",
        "Choose how Vulkan and OpenGL applications present frames to Windows.",
        &[(2, "Auto"), (0, "Prefer native"), (1, "Prefer layered on DXGI swapchain")],
    ),
    Spec::new(
        nv::OGL_CPL_GDI_COMPATIBILITY_ID as u32,
        Group::Advanced,
        "OpenGL GDI compatibility",
        "Balance performance and compatibility when applications mix OpenGL with Windows GDI drawing.",
        &[(2, "Auto"), (0, "Prefer performance"), (1, "Prefer compatibility")],
    ),
    Spec::new(
        nv::OGL_DEEP_COLOR_SCANOUT_ID as u32,
        Group::Display,
        "OpenGL deep colour",
        "Allow higher colour depth in compatible OpenGL applications and displays.",
        OFF_ON,
    ),
    Spec::new(
        nv::FXAA_INDICATOR_ENABLE_ID as u32,
        Group::Advanced,
        "FXAA indicator",
        "Display an indicator when the driver applies FXAA.",
        OFF_ON,
    ),
    Spec::new(
        nv::PHYSXINDICATOR_ID as u32,
        Group::Advanced,
        "PhysX visual indicator",
        "Show which processor handles physics in supported PhysX applications.",
        &[
            (nv::PHYSXINDICATOR_DISABLED as u32, "Off"),
            (nv::PHYSXINDICATOR_ENABLED as u32, "On"),
        ],
    ),
    Spec::new(
        nv::ANSEL_ENABLE_ID as u32,
        Group::Advanced,
        "NVIDIA Ansel",
        "Allow Ansel photo mode in supported games when the required NVIDIA components are installed.",
        OFF_ON,
    ),
];

/// Companion settings for an explicit edit. Restores must preserve the exact
/// original bytes, including any independently configured companion values.
pub fn related(id: u32, value: u32) -> Vec<(u32, u32)> {
    match id {
        // The CPL preference alone does not affect driver scheduling.
        LOW_LATENCY => vec![
            (nv::PRERENDERLIMIT_ID as u32, u32::from(value != 0)),
            (ULTRA_SCHEDULING, u32::from(value == 2)),
        ],
        id if id == nv::AO_MODE_ID as u32 => {
            vec![(nv::AO_MODE_ACTIVE_ID as u32, u32::from(value != 0))]
        }
        id if id == nv::PS_SHADERDISKCACHE_MAX_SIZE_ID as u32 => {
            vec![(nv::PS_SHADERDISKCACHE_ID as u32, u32::from(value != 0))]
        }
        id if id == nv::AA_MODE_ALPHATOCOVERAGE_ID as u32 && value != 0 => {
            vec![(nv::AA_MODE_REPLAY_ID as u32, 0)]
        }
        id if id == nv::AA_MODE_REPLAY_ID as u32 && value != 0 => {
            vec![(nv::AA_MODE_ALPHATOCOVERAGE_ID as u32, 0)]
        }
        id if id == nv::VRRREQUESTSTATE_ID as u32 => vec![
            (nv::VRR_MODE_ID as u32, value),
            (nv::VRRFEATUREINDICATOR_ID as u32, u32::from(value != 0)),
        ],
        id if id == nv::VRR_APP_OVERRIDE_ID as u32 => {
            vec![(nv::VRR_APP_OVERRIDE_REQUEST_STATE_ID as u32, value)]
        }
        id if id == nv::VSYNCTEARCONTROL_ID as u32
            && value == nv::VSYNCTEARCONTROL_ENABLE as u32 =>
        {
            vec![(nv::VSYNCMODE_ID as u32, nv::VSYNCMODE_FORCEON as u32)]
        }
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_latency_modes_set_both_driver_controls() {
        for (mode, depth, ultra) in [(0, 0, 0), (1, 1, 0), (2, 1, 1)] {
            assert_eq!(
                related(LOW_LATENCY, mode),
                [
                    (nv::PRERENDERLIMIT_ID as u32, depth),
                    (ULTRA_SCHEDULING, ultra)
                ]
            );
        }
    }

    #[test]
    fn background_cap_allows_only_off_or_five_to_sixty() {
        let cap = super::super::spec(BACKGROUND_FPS).unwrap();
        for (value, valid) in [
            (0, true),
            (1, false),
            (4, false),
            (5, true),
            (60, true),
            (61, false),
        ] {
            assert_eq!(cap.allows(value), valid);
        }
    }

    #[test]
    fn every_hidden_companion_is_reachable_on_reset_even_when_off() {
        for hidden in SPECS.iter().filter(|spec| spec.hidden) {
            let owners: Vec<_> = super::super::SPECS
                .iter()
                .filter(|spec| !spec.hidden && spec.group != Group::Dlss)
                .filter(|spec| {
                    spec.choices.iter().any(|&(value, _)| {
                        related(spec.id, value)
                            .iter()
                            .any(|&(id, _)| id == hidden.id)
                    })
                })
                .collect();
            assert_eq!(owners.len(), 1, "{}", hidden.name);
            let owner = owners[0];
            for &(original_value, _) in owner.choices {
                assert!(
                    related(owner.id, original_value)
                        .iter()
                        .any(|&(id, _)| id == hidden.id),
                    "{} at {original_value} must reset {}",
                    owner.name,
                    hidden.name
                );
            }
        }
    }

    #[test]
    fn coupled_changes_stay_in_scope_and_use_supported_values() {
        for source in super::super::SPECS
            .iter()
            .filter(|s| s.group != Group::Dlss)
        {
            for &(value, _) in source.choices {
                for (id, v) in related(source.id, value) {
                    let companion = super::super::spec(id).unwrap();
                    assert!(source.global_only || !companion.global_only);
                    assert_ne!(id, source.id);
                    assert!(companion.allows(v), "{} -> {}", source.name, companion.name);
                }
            }
        }
    }
}
